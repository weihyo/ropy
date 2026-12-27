//! Durable staging and a separate restart helper that can restore the old install.

use std::{
    fs::{self, File},
    io::{self, Read as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::{errors::UpdateError, installation::Installation};

mod identity;
mod parent;

const HELPER_ARG: &str = "--ropy-update-helper";
const CONFIRM_ARG: &str = "--ropy-update-confirm";

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Transaction {
    target: PathBuf,
    bundle: bool,
    // Legacy metadata remains readable for interrupted-update rollback only.
    #[serde(default)]
    origin: Option<UpdateOrigin>,
}

#[derive(Debug, Serialize, Deserialize)]
struct UpdateOrigin {
    installed_version: String,
    release_version: String,
    executable_sha256: String,
    #[serde(default)]
    alternate_slot: bool,
}

impl Transaction {
    fn root(&self) -> PathBuf {
        transaction_root(&self.target)
    }

    fn uses_alternate_slot(&self) -> bool {
        self.origin
            .as_ref()
            .is_some_and(|origin| origin.alternate_slot)
    }

    fn staged(&self) -> PathBuf {
        self.root().join(if self.uses_alternate_slot() {
            "staged-alt"
        } else {
            "staged"
        })
    }
    fn backup(&self) -> PathBuf {
        self.root().join("backup")
    }
    fn executable(&self) -> PathBuf {
        if self.bundle {
            self.target.join("Contents/MacOS/ropy")
        } else {
            self.target.clone()
        }
    }

    pub(crate) fn stage(
        target: &Path,
        source: &Path,
        bundle: bool,
        release_version: &str,
    ) -> Result<Self, UpdateError> {
        Self::stage_with(
            target,
            source,
            bundle,
            release_version,
            crate::utils::write_atomic,
        )
    }

    fn stage_with(
        target: &Path,
        source: &Path,
        bundle: bool,
        release_version: &str,
        publish: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
    ) -> Result<Self, UpdateError> {
        let mut transaction = Self {
            target: target.to_path_buf(),
            bundle,
            origin: None,
        };
        let root = transaction.root();
        fs::create_dir_all(&root)?;
        let _lock = Self::lock(&root)?;
        if transaction.backup().exists() {
            if transaction.root().join("healthy").exists() {
                remove_if_exists(&transaction.backup())?;
            } else {
                return Err(UpdateError::Replace(
                    "a previous update requires recovery".into(),
                ));
            }
        }
        // Never replace the slot named by the published metadata, even if a
        // rollback removed its payload. One atomic metadata rename commits both.
        let previous = match Self::load(&root) {
            Ok(previous) => Some(previous),
            Err(UpdateError::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
            // A moved installation may carry unusable metadata from its old
            // path. Never follow it for cleanup or block a fresh download.
            Err(UpdateError::Parse(_) | UpdateError::Replace(_)) => None,
            Err(error) => return Err(error),
        };
        transaction.origin = Some(UpdateOrigin {
            alternate_slot: previous
                .as_ref()
                .is_some_and(|old| !old.uses_alternate_slot()),
            installed_version: env!("CARGO_PKG_VERSION").into(),
            release_version: release_version.into(),
            executable_sha256: super::downloader::compute_sha256_hex(&transaction.executable())?,
        });
        transaction.validate_origin()?;
        let bytes =
            serde_json::to_vec(&transaction).map_err(|e| UpdateError::Parse(e.to_string()))?;
        let staged = transaction.staged();
        remove_if_exists(&staged)?;
        if let Err(error) = copy_tree(source, &staged).and_then(|()| {
            publish(&root.join("transaction.json"), &bytes).map_err(UpdateError::from)
        }) {
            if let Err(cleanup) = remove_if_exists(&staged) {
                tracing::warn!(%cleanup, "could not remove unpublished update");
            }
            return Err(error);
        }
        if let Some(previous) = previous
            && let Err(error) = remove_if_exists(&previous.staged())
        {
            tracing::warn!(%error, "could not remove superseded update");
        }
        Ok(transaction)
    }

    fn load(root: &Path) -> Result<Self, UpdateError> {
        let value: Self = serde_json::from_slice(&fs::read(root.join("transaction.json"))?)
            .map_err(|e| UpdateError::Parse(e.to_string()))?;
        if !value.target.is_absolute() || value.root() != root {
            return Err(UpdateError::Replace(
                "invalid update transaction location".into(),
            ));
        }
        Ok(value)
    }

    fn lock(root: &Path) -> Result<File, UpdateError> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("lock"))?;
        lock.try_lock()
            .map_err(|e| UpdateError::Replace(e.to_string()))?;
        Ok(lock)
    }

    fn matches_version(&self, current: &str) -> bool {
        self.origin.as_ref().is_some_and(|origin| {
            origin.installed_version == current
                && semver::Version::parse(&origin.release_version)
                    .ok()
                    .zip(semver::Version::parse(current).ok())
                    .is_some_and(|(release, installed)| super::is_newer(&release, &installed))
        })
    }

    fn validate_origin(&self) -> Result<(), UpdateError> {
        if !self.matches_version(env!("CARGO_PKG_VERSION")) {
            return Err(UpdateError::StaleUpdate);
        }
        let hash = super::downloader::compute_sha256_hex(&self.executable())?;
        if self
            .origin
            .as_ref()
            .is_none_or(|origin| origin.executable_sha256 != hash)
        {
            return Err(UpdateError::StaleUpdate);
        }
        Ok(())
    }

    fn install(&self) -> Result<(), UpdateError> {
        if self.backup().exists() || !self.staged().exists() {
            return Err(UpdateError::Replace(
                "update is not ready for replacement".into(),
            ));
        }
        self.validate_origin()?;
        // Both renames stay on the installation filesystem. Never delete the old
        // installation until the replacement has acknowledged successful startup.
        fs::rename(&self.target, self.backup())?;
        if let Err(error) = fs::rename(self.staged(), &self.target) {
            fs::rename(self.backup(), &self.target)?;
            return Err(error.into());
        }
        Ok(())
    }

    fn rollback(&self) -> Result<(), UpdateError> {
        self.rollback_with(|from, to| fs::rename(from, to))
    }

    fn rollback_with(
        &self,
        restore_backup: impl FnOnce(&Path, &Path) -> io::Result<()>,
    ) -> Result<(), UpdateError> {
        if !self.backup().exists() {
            return Ok(());
        }
        let displaced = match fs::symlink_metadata(&self.target) {
            Ok(_) => {
                let displaced = self.root().join("rollback-target");
                remove_if_exists(&displaced)?;
                fs::rename(&self.target, &displaced)?;
                Some(displaced)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = restore_backup(&self.backup(), &self.target) {
            if let Some(displaced) = displaced {
                let _ = fs::rename(displaced, &self.target);
            }
            return Err(error.into());
        }
        if let Some(displaced) = displaced {
            let _ = remove_if_exists(&displaced);
        }
        Ok(())
    }
}

fn transaction_root(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!(".{name}-update"))
}

fn remove_if_exists(path: &Path) -> Result<(), UpdateError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        remove_symlink(path, &metadata)?;
    } else if file_type.is_dir() {
        clear_readonly_tree(path);
        fs::remove_dir_all(path)?;
    } else {
        clear_readonly(path, &metadata);
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(windows)]
fn remove_symlink(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_dir() {
        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
    } else {
        fs::remove_file(path).or_else(|_| fs::remove_dir(path))
    }
}

#[cfg(not(windows))]
fn remove_symlink(path: &Path, _metadata: &fs::Metadata) -> io::Result<()> {
    fs::remove_file(path)
}

#[cfg(windows)]
#[expect(
    clippy::permissions_set_readonly_false,
    reason = "Windows-only path clearing FILE_ATTRIBUTE_READONLY before removal"
)]
fn clear_readonly(path: &Path, metadata: &fs::Metadata) {
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

#[cfg(not(windows))]
const fn clear_readonly(_path: &Path, _metadata: &fs::Metadata) {}

#[cfg(windows)]
fn clear_readonly_tree(dir: &Path) {
    if let Ok(metadata) = fs::symlink_metadata(dir) {
        if metadata.file_type().is_symlink() {
            return;
        }
        clear_readonly(dir, &metadata);
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            clear_readonly_tree(&path);
        } else {
            clear_readonly(&path, &metadata);
        }
    }
}

#[cfg(not(windows))]
const fn clear_readonly_tree(_dir: &Path) {}

fn copy_tree(source: &Path, target: &Path) -> Result<(), UpdateError> {
    let metadata = fs::symlink_metadata(source)?;
    // Update payloads deliberately contain no links: never copy outside the
    // validated archive tree or turn a bundle link into an arbitrary write.
    if metadata.file_type().is_symlink() {
        return Err(UpdateError::Extract(
            "symbolic links are not supported in update payloads".into(),
        ));
    }
    if metadata.is_dir() {
        fs::create_dir(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_tree(&entry.path(), &target.join(entry.file_name()))?;
        }
    } else {
        let mut src = File::open(source)?;
        let mut dst = File::create(target)?;
        io::copy(&mut src, &mut dst)?;
        dst.sync_all()?;
    }
    fs::set_permissions(target, metadata.permissions())?;
    Ok(())
}

pub(crate) fn is_staged() -> bool {
    Installation::current()
        .ok()
        .and_then(|install| install.target().ok().map(transaction_root))
        .and_then(|root| Transaction::load(&root).ok())
        .is_some_and(|transaction| {
            transaction.staged().exists() && transaction.matches_version(env!("CARGO_PKG_VERSION"))
        })
}

pub(crate) fn start_restart() -> Result<Child, UpdateError> {
    let installation = Installation::current()?;
    start_helper(&transaction_root(installation.target()?))
}

fn install_helper_binary(source: &Path, root: &Path) -> Result<PathBuf, UpdateError> {
    let helper = root.join(if cfg!(windows) {
        "helper.exe"
    } else {
        "helper"
    });
    let mut src = File::open(source)?;
    let permissions = src.metadata()?.permissions();
    let mut temp = tempfile::Builder::new()
        .prefix(".helper-")
        .tempfile_in(root)?;
    io::copy(&mut src, temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    #[cfg(unix)]
    temp.as_file().set_permissions(permissions)?;
    #[cfg(not(unix))]
    remove_if_exists(&helper)?;
    temp.persist(&helper).map_err(|error| error.error)?;
    #[cfg(not(unix))]
    fs::set_permissions(&helper, permissions)?;
    Ok(helper)
}

fn start_helper(root: &Path) -> Result<Child, UpdateError> {
    let lock = Transaction::lock(root)?;
    let transaction = Transaction::load(root)?;
    if !transaction.backup().exists() {
        transaction.validate_origin()?;
    }
    let helper = install_helper_binary(&std::env::current_exe()?, root)?;
    remove_if_exists(&root.join("ready"))?;
    drop(lock);
    let mut child = Command::new(helper)
        .arg(HELPER_ARG)
        .arg(root)
        .arg(std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(File::create(root.join("helper.log"))?)
        .spawn()
        .map_err(|e| UpdateError::Restart(e.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if child.try_wait()?.is_some() {
            return Err(UpdateError::Restart(
                "update helper exited before handoff".into(),
            ));
        }
        if fs::read_to_string(root.join("ready")).is_ok_and(|pid| pid == child.id().to_string()) {
            return Ok(child);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(UpdateError::Restart(
        "update helper did not become ready".into(),
    ))
}

/// Run before initializing the GUI or acquiring the Windows single-instance lock.
pub(crate) fn handle_startup() -> Result<bool, UpdateError> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == HELPER_ARG) {
        let root = args
            .get(1)
            .ok_or_else(|| UpdateError::Restart("missing transaction path".into()))?;
        let pid = args
            .get(2)
            .and_then(|value| value.to_str())
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| UpdateError::Restart("missing parent PID".into()))?;
        run_helper(Path::new(root), pid)?;
        return Ok(true);
    }
    if args.first().is_some_and(|arg| arg == CONFIRM_ARG) {
        return Ok(false);
    }
    let installation = Installation::current()?;
    let Ok(target) = installation.target() else {
        return Ok(false);
    };
    let root = transaction_root(target);
    // A live helper already owns recovery. An interrupted transaction
    // is resumed by a helper outside the installation being replaced.
    Ok(recover_interrupted_transaction(&root))
}

/// Resume an interrupted replacement, or discard metadata this version cannot
/// read. Returns `true` when a helper now owns recovery and this process exits.
fn recover_interrupted_transaction(root: &Path) -> bool {
    if !root.join("backup").exists() {
        return false;
    }
    let Ok(lock) = Transaction::lock(root) else {
        // A live helper already owns this transaction.
        return false;
    };
    if !root.join("backup").exists() {
        return false;
    }
    let transaction = match Transaction::load(root) {
        Ok(transaction) => transaction,
        Err(error) => {
            // Recovery needs the recorded target. A payload this version cannot
            // read is kept aside instead of blocking every later launch, because
            // startup has no UI that could explain or repair it.
            tracing::warn!(%error, path = %root.display(), "setting unreadable update transaction aside");
            drop(lock);
            discard_transaction(root);
            return false;
        }
    };
    if root.join("healthy").exists() {
        // A failed backup cleanup must not roll back an acknowledged
        // healthy version on the next launch.
        if let Err(error) = remove_if_exists(&transaction.backup()) {
            tracing::warn!(%error, "could not remove acknowledged update backup");
        }
        return false;
    }
    drop(lock);
    match start_helper(root) {
        Ok(_child) => true,
        Err(error) => {
            tracing::warn!(%error, "could not start update recovery helper");
            false
        }
    }
}

fn discard_transaction(root: &Path) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let quarantined = root.with_file_name(format!("{name}.unreadable-{stamp}"));
    if let Err(error) = fs::rename(root, &quarantined) {
        tracing::warn!(%error, path = %root.display(), "could not set unreadable update transaction aside");
    }
}

fn run_helper(root: &Path, pid: u32) -> Result<(), UpdateError> {
    let _lock = Transaction::lock(root)?;
    let transaction = Transaction::load(root)?;
    let parent = parent::ParentProcess::open(pid)?;
    fs::write(root.join("ready"), std::process::id().to_string())?;
    // The parent retains the pipe until it exits. This avoids launching the new
    // process while the old Windows instance still owns its mutex.
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    parent.wait()?;
    if transaction.backup().exists() {
        return restore_and_launch(&transaction);
    }
    remove_if_exists(&root.join("healthy"))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match transaction.install() {
            Ok(()) => break,
            Err(error)
                if matches!(error, UpdateError::StaleUpdate)
                    || Instant::now() >= deadline
                    || transaction.backup().exists() =>
            {
                tracing::error!(%error, "could not install staged update");
                return restore_and_launch(&transaction);
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let launch = Command::new(transaction.executable())
        .arg(CONFIRM_ARG)
        .arg(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = launch {
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            if child.try_wait()?.is_some() || root.join("healthy").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !root.join("healthy").exists() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // A normal exit, or an acknowledgement racing the timeout, must not
        // roll back a healthy version. Recheck after the child has stopped.
        if root.join("healthy").exists() {
            remove_if_exists(&transaction.backup())?;
            return Ok(());
        }
    }
    restore_and_launch(&transaction)
}

fn restore_and_launch(transaction: &Transaction) -> Result<(), UpdateError> {
    transaction.rollback()?;
    remove_if_exists(&transaction.staged())?;
    fs::write(transaction.root().join("rolled-back"), b"update failed")?;
    Command::new(transaction.executable())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

pub(crate) fn take_rollback_notice() -> bool {
    Installation::current()
        .ok()
        .and_then(|installation| installation.target().ok().map(transaction_root))
        .is_some_and(|root| fs::remove_file(root.join("rolled-back")).is_ok())
}

pub(crate) fn confirm_startup() -> Result<(), UpdateError> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == CONFIRM_ARG) {
        let root = args
            .get(1)
            .ok_or_else(|| UpdateError::Restart("missing confirmation path".into()))?;
        let root = Path::new(root);
        let transaction = Transaction::load(root)?;
        if !identity::is_running_executable(&transaction.executable())? {
            return Err(UpdateError::Restart(
                "confirmation executable mismatch".into(),
            ));
        }
        fs::write(root.join("healthy"), b"healthy")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_startup_recovery_discards_unreadable_transaction_and_keeps_starting()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        fs::write(&target, "installed")?;
        let transaction = Transaction {
            target: target.clone(),
            bundle: false,
            origin: None,
        };
        fs::create_dir_all(transaction.backup())?;
        fs::write(transaction.backup().join("ropy"), "backup")?;
        fs::write(
            transaction.root().join("transaction.json"),
            b"{ not a transaction",
        )?;

        let helper_lock = Transaction::lock(&transaction.root())?;
        assert!(!recover_interrupted_transaction(&transaction.root()));
        assert!(transaction.backup().exists(), "a live helper owns recovery");
        drop(helper_lock);
        assert!(!recover_interrupted_transaction(&transaction.root()));
        assert!(
            !transaction.root().exists(),
            "unreadable metadata must not block startup"
        );
        assert_eq!(fs::read_to_string(&target)?, "installed");
        Ok(())
    }

    #[test]
    fn test_startup_recovery_removes_backup_of_acknowledged_update()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        fs::write(&target, "old")?;
        let transaction = Transaction {
            target: target.clone(),
            bundle: false,
            origin: None,
        };
        fs::create_dir_all(transaction.root())?;
        fs::rename(&target, transaction.backup())?;
        fs::write(&target, "new")?;
        let metadata = serde_json::to_vec(&transaction)?;
        fs::write(transaction.root().join("transaction.json"), metadata)?;
        fs::write(transaction.root().join("healthy"), b"healthy")?;

        assert!(!recover_interrupted_transaction(&transaction.root()));
        assert!(!transaction.backup().exists());
        assert_eq!(fs::read_to_string(&target)?, "new");
        Ok(())
    }

    #[test]
    fn test_transaction_version_change_and_legacy_metadata_require_redownload()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let source = dir.path().join("new");
        fs::write(&target, "original")?;
        fs::write(&source, "new")?;
        let transaction = Transaction::stage(&target, &source, false, "999.0.0")?;
        assert!(transaction.matches_version(env!("CARGO_PKG_VERSION")));
        assert!(!transaction.matches_version("998.0.0"));
        assert!(Transaction::stage(&target, &source, false, env!("CARGO_PKG_VERSION")).is_err());
        let build = format!("{}+build.2", env!("CARGO_PKG_VERSION"));
        assert!(matches!(
            Transaction::stage(&target, &source, false, &build),
            Err(UpdateError::StaleUpdate)
        ));
        assert_eq!(fs::read_to_string(transaction.staged())?, "new");

        fs::write(
            transaction.root().join("transaction.json"),
            serde_json::to_vec(&serde_json::json!({"target": target, "bundle": false}))?,
        )?;
        let legacy = Transaction::load(&transaction.root())?;
        assert!(legacy.install().is_err());
        assert_eq!(fs::read_to_string(&target)?, "original");
        // Origin-less transactions still recover an interrupted replacement.
        fs::rename(&target, legacy.backup())?;
        fs::write(&target, "failed update")?;
        legacy.rollback()?;
        assert_eq!(fs::read_to_string(&target)?, "original");
        Ok(())
    }

    #[test]
    fn test_transaction_manual_replacement_rejects_stale_payload()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let source = dir.path().join("new");
        fs::write(&target, "original")?;
        fs::write(&source, "downloaded")?;
        let transaction = Transaction::stage(&target, &source, false, "999.0.0")?;
        fs::write(&target, "manual replacement")?;
        assert!(transaction.install().is_err());
        assert_eq!(fs::read_to_string(&target)?, "manual replacement");
        assert!(!transaction.backup().exists());
        Ok(())
    }

    #[test]
    fn test_transaction_failed_staging_preserves_previous_complete_payload()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let source = dir.path().join("new");
        fs::write(&target, "old")?;
        fs::write(&source, "complete")?;
        let transaction = Transaction::stage(&target, &source, false, "999.0.0")?;
        assert!(
            Transaction::stage(&target, &dir.path().join("missing"), false, "999.0.0").is_err()
        );
        assert_eq!(fs::read_to_string(transaction.staged())?, "complete");
        Ok(())
    }

    #[rstest::rstest]
    #[case::prior_update(true)]
    #[case::after_rollback(false)]
    fn test_failed_metadata_publish_never_offers_the_new_payload_under_old_metadata(
        #[case] prior_payload: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let source = dir.path().join("candidate");
        fs::write(&target, "installed")?;
        fs::write(&source, "first")?;
        let first = Transaction::stage(&target, &source, false, "998.0.0")?;
        if !prior_payload {
            fs::remove_file(first.staged())?;
        }

        fs::write(&source, "second")?;
        let failed = Transaction::stage_with(&target, &source, false, "999.0.0", |_, _| {
            Err(io::Error::other("metadata write failed"))
        });
        assert!(matches!(failed, Err(UpdateError::Io(_))));
        let loaded = Transaction::load(&first.root())?;
        assert_eq!(
            loaded
                .origin
                .as_ref()
                .map(|origin| origin.release_version.as_str()),
            Some("998.0.0")
        );
        assert_eq!(loaded.staged().exists(), prior_payload);
        if prior_payload {
            assert_eq!(fs::read_to_string(loaded.staged())?, "first");
        }
        assert_eq!(fs::read_to_string(&target)?, "installed");

        Transaction::stage(&target, &source, false, "999.0.0")?;
        let retry = Transaction::load(&first.root())?;
        assert!(!first.staged().exists());
        assert_eq!(fs::read_to_string(retry.staged())?, "second");
        retry.install()?;
        assert_eq!(fs::read_to_string(target)?, "second");
        Ok(())
    }

    #[test]
    fn test_restaging_after_a_move_never_cleans_the_old_installation()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let source = dir.path().join("candidate");
        fs::write(&target, "installed")?;
        fs::write(&source, "first")?;
        let first = Transaction::stage(&target, &source, false, "998.0.0")?;

        let moved = dir.path().join("moved/ropy");
        let root = transaction_root(&moved);
        fs::create_dir_all(&root)?;
        fs::copy(&target, &moved)?;
        fs::copy(
            first.root().join("transaction.json"),
            root.join("transaction.json"),
        )?;
        assert!(Transaction::load(&root).is_err());
        fs::write(&source, "second")?;
        let fresh = Transaction::stage(&moved, &source, false, "999.0.0")?;
        assert_eq!(fs::read_to_string(fresh.staged())?, "second");
        assert_eq!(fs::read_to_string(first.staged())?, "first");
        Ok(())
    }

    #[test]
    fn test_transaction_missing_staged_payload_keeps_original_installation()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        fs::write(&target, "old")?;
        let transaction = Transaction {
            target: target.clone(),
            bundle: false,
            origin: None,
        };
        fs::create_dir_all(transaction.root())?;
        assert!(transaction.install().is_err());
        assert_eq!(fs::read_to_string(&target)?, "old");
        assert!(!transaction.backup().exists());
        Ok(())
    }

    #[test]
    fn test_transaction_install_and_rollback_restore_original()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let new = dir.path().join("new");
        fs::write(&target, "old")?;
        fs::write(&new, "new")?;
        let transaction = Transaction::stage(&target, &new, false, "999.0.0")?;
        assert_eq!(fs::read_to_string(&target)?, "old");
        transaction.install()?;
        assert_eq!(fs::read_to_string(&target)?, "new");
        transaction.rollback()?;
        assert_eq!(fs::read_to_string(&target)?, "old");
        Ok(())
    }

    #[test]
    fn test_transaction_bundle_replaces_resources_and_restores_them()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("Ropy.app");
        let new = dir.path().join("new.app");
        for (path, text) in [(&target, "old"), (&new, "new")] {
            fs::create_dir_all(path.join("Contents/MacOS"))?;
            fs::write(path.join("Contents/MacOS/ropy"), text)?;
            fs::write(path.join("Contents/Info.plist"), text)?;
        }
        let transaction = Transaction::stage(&target, &new, true, "999.0.0")?;
        transaction.install()?;
        assert_eq!(
            fs::read_to_string(target.join("Contents/Info.plist"))?,
            "new"
        );
        transaction.rollback()?;
        assert_eq!(
            fs::read_to_string(target.join("Contents/Info.plist"))?,
            "old"
        );
        Ok(())
    }

    #[test]
    fn test_copy_tree_readonly_source_preserves_contents_and_permissions()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source");
        let target = dir.path().join("target");
        fs::write(&source, b"readonly payload")?;
        let mut permissions = fs::metadata(&source)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&source, permissions)?;

        copy_tree(&source, &target)?;

        assert_eq!(fs::read(&target)?, b"readonly payload");
        assert!(fs::metadata(&target)?.permissions().readonly());
        remove_if_exists(&source)?;
        remove_if_exists(&target)?;
        Ok(())
    }

    #[test]
    fn test_transaction_stage_cleans_acknowledged_backup_and_rejects_unacknowledged_backup()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let source = dir.path().join("new");
        fs::write(&target, "installed")?;
        fs::write(&source, "next")?;

        let root = transaction_root(&target);
        fs::create_dir_all(&root)?;
        fs::write(root.join("backup"), "stale backup")?;
        assert!(Transaction::stage(&target, &source, false, "999.0.0").is_err());

        fs::write(root.join("healthy"), "healthy")?;
        let transaction = Transaction::stage(&target, &source, false, "999.0.0")?;
        assert!(!transaction.backup().exists());
        assert_eq!(fs::read_to_string(transaction.staged())?, "next");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn test_remove_if_exists_removes_dangling_and_directory_symlinks_without_following()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let dangling = dir.path().join("dangling");
        std::os::unix::fs::symlink(dir.path().join("missing-target"), &dangling)?;
        assert!(fs::symlink_metadata(&dangling).is_ok());

        remove_if_exists(&dangling)?;
        assert_eq!(
            fs::symlink_metadata(&dangling)
                .map(|_| ())
                .map_err(|error| error.kind()),
            Err(io::ErrorKind::NotFound)
        );

        let real_dir = dir.path().join("real-dir");
        fs::create_dir(&real_dir)?;
        fs::write(real_dir.join("keep.txt"), "keep")?;
        let dir_link = dir.path().join("dir-link");
        std::os::unix::fs::symlink(&real_dir, &dir_link)?;

        remove_if_exists(&dir_link)?;
        assert_eq!(
            fs::symlink_metadata(&dir_link)
                .map(|_| ())
                .map_err(|error| error.kind()),
            Err(io::ErrorKind::NotFound)
        );
        assert_eq!(fs::read_to_string(real_dir.join("keep.txt"))?, "keep");
        Ok(())
    }

    #[test]
    fn test_transaction_rollback_when_rename_fails_preserves_target()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let transaction = Transaction {
            target: target.clone(),
            bundle: false,
            origin: None,
        };
        fs::create_dir_all(transaction.root())?;
        fs::write(&target, "current")?;
        fs::write(transaction.backup(), "backup")?;

        let result = transaction.rollback_with(|_, _| Err(io::Error::other("rename failed")));

        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&target)?, "current");
        assert_eq!(fs::read_to_string(transaction.backup())?, "backup");
        assert!(!transaction.root().join("rollback-target").exists());
        Ok(())
    }

    #[test]
    fn test_transaction_rollback_when_target_exists_replaces_and_cleans_displaced()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("ropy");
        let transaction = Transaction {
            target: target.clone(),
            bundle: false,
            origin: None,
        };
        fs::create_dir_all(transaction.root())?;
        fs::write(&target, "failed")?;
        fs::write(transaction.backup(), "original")?;
        fs::write(transaction.root().join("rollback-target"), "stale")?;

        transaction.rollback()?;

        assert_eq!(fs::read_to_string(&target)?, "original");
        assert!(!transaction.backup().exists());
        assert!(!transaction.root().join("rollback-target").exists());
        Ok(())
    }

    #[test]
    fn test_install_helper_binary_repeat_install_replaces_readonly_helper_with_fresh_inode()
    -> Result<(), Box<dyn std::error::Error>> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;

        let dir = tempfile::tempdir()?;
        let root = dir.path().join(".ropy-update");
        fs::create_dir_all(&root)?;

        let first_source = dir.path().join("ropy-v1");
        fs::write(&first_source, b"helper-v1")?;
        let mut first_perms = fs::metadata(&first_source)?.permissions();
        first_perms.set_readonly(true);
        fs::set_permissions(&first_source, first_perms)?;

        let helper = install_helper_binary(&first_source, &root)?;
        assert_eq!(fs::read(&helper)?, b"helper-v1");
        #[cfg(unix)]
        let first_ino = fs::metadata(&helper)?.ino();

        let second_source = dir.path().join("ropy-v2");
        fs::write(&second_source, b"helper-v2")?;
        let mut second_perms = fs::metadata(&second_source)?.permissions();
        second_perms.set_readonly(true);
        fs::set_permissions(&second_source, second_perms)?;

        let second_helper = install_helper_binary(&second_source, &root)?;
        assert_eq!(second_helper, helper);
        assert_eq!(fs::read(&second_helper)?, b"helper-v2");
        #[cfg(unix)]
        assert_ne!(fs::metadata(&second_helper)?.ino(), first_ino);

        remove_if_exists(&first_source)?;
        remove_if_exists(&second_source)?;
        remove_if_exists(&second_helper)?;
        Ok(())
    }
}
