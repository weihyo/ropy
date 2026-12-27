//! Linux session detection and single-instance activation from compositor shortcuts.

/// Compositor-issued focus tokens for native Wayland surfaces.
pub mod activation;
/// Hyprland IPC and session integration.
pub mod hyprland;
/// Opt-in Wayland presentation-time observer for activation tracing.
pub mod presentation;

use std::{
    ffi::OsStr,
    fs::{DirBuilder, File, OpenOptions, TryLockError},
    io,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        net::UnixDatagram,
    },
    path::{Path, PathBuf},
    time::Duration,
};

use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum StartupError {
    #[error("Linux popup windows require WAYLAND_DISPLAY or DISPLAY")]
    MissingDisplay,
    #[error("activation directory must be owned by the current user with mode 0700: {0}")]
    UnsafeActivationDirectory(PathBuf),
    #[error("failed to initialize Linux activation: {0}")]
    Activation(#[from] io::Error),
}

/// The lock lives for the whole GUI session, including while the popup is hidden.
/// Socket cleanup happens only after acquiring the lock, so an old socket from a
/// crashed process can never cause us to unlink another running instance's socket.
#[derive(Debug)]
pub(crate) struct Instance {
    _lock: File,
    socket: UnixDatagram,
    show_on_start: bool,
}

impl gpui_kit::Global for Instance {}

pub(crate) fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty())
}

impl Instance {
    pub(crate) fn start(show_on_start: bool) -> Result<Option<Self>, StartupError> {
        if !is_wayland() && std::env::var_os("DISPLAY").is_none_or(|display| display.is_empty()) {
            return Err(StartupError::MissingDisplay);
        }
        let runtime = std::env::var_os("XDG_RUNTIME_DIR");
        let display = std::env::var_os("WAYLAND_DISPLAY")
            .filter(|display| !display.is_empty())
            .or_else(|| std::env::var_os("DISPLAY"))
            .unwrap_or_default();
        let directory = activation_directory(
            runtime.as_deref().map(Path::new),
            &std::env::temp_dir(),
            &display,
        )?;
        let token = std::env::var("XDG_ACTIVATION_TOKEN")
            .ok()
            .filter(|token| !token.is_empty());
        let mut instance = Self::acquire(&directory, token.as_deref())?;
        if let Some(instance) = &mut instance {
            instance.show_on_start = show_on_start;
        }
        Ok(instance)
    }

    fn acquire(directory: &Path, activation_token: Option<&str>) -> io::Result<Option<Self>> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(directory.join("instance.lock"))?;
        let socket_path = directory.join("activation.sock");
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                forward_activation(&socket_path, activation_token)?;
                return Ok(None);
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
        match std::fs::remove_file(&socket_path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let socket = UnixDatagram::bind(socket_path)?;
        Ok(Some(Self {
            _lock: lock,
            socket,
            show_on_start: false,
        }))
    }

    pub(crate) const fn show_on_start(&self) -> bool {
        self.show_on_start
    }

    pub(crate) fn install(self, cx: &mut gpui_kit::App) {
        let socket = match self.socket.try_clone() {
            Ok(socket) => socket,
            Err(error) => {
                tracing::error!(%error, "failed to start activation listener");
                cx.set_global(self);
                return;
            }
        };
        let (tx, rx) = async_channel::bounded::<ActivationRequest>(1);
        if self.show_on_start {
            // GPUI already applies the startup token to the first surface.
            let _ = tx.try_send((
                None,
                crate::gui::activation_trace::ActivationSpan::start("cli_show_start"),
            ));
        }
        let result = std::thread::Builder::new()
            .name("linux-activation".into())
            .spawn(move || {
                let mut message = [0; MAX_ACTIVATION_BYTES + 1];
                loop {
                    let size = match socket.recv(&mut message) {
                        Ok(size) => size,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => {
                            tracing::warn!(%error, "Linux activation listener stopped");
                            break;
                        }
                    };
                    if let Ok(token) = decode_activation(&message[..size])
                        && !queue_activation(&tx, token)
                    {
                        break;
                    }
                }
            });
        if let Err(error) = result {
            tracing::error!(%error, "failed to start activation listener");
        }
        cx.set_global(self);
        cx.spawn(async move |cx| {
            while let Ok((token, trace)) = rx.recv().await {
                cx.update(|cx| {
                    crate::gui::window::show_with_token_traced(token.as_deref(), trace, cx);
                });
            }
        })
        .detach();
    }
}

type ActivationRequest = (
    Option<String>,
    Option<crate::gui::activation_trace::ActivationSpan>,
);

/// A tokenless show is redundant while an open is pending. Never take the
/// pending request out of the channel to merge it: the UI may be receiving it.
fn queue_activation(tx: &async_channel::Sender<ActivationRequest>, token: Option<String>) -> bool {
    let trace = crate::gui::activation_trace::ActivationSpan::start("cli_show");
    if token.is_some() {
        tx.force_send((token, trace)).is_ok()
    } else {
        match tx.try_send((None, trace)) {
            Ok(()) | Err(async_channel::TrySendError::Full(_)) => true,
            Err(async_channel::TrySendError::Closed(_)) => false,
        }
    }
}

fn activation_directory(
    runtime: Option<&Path>,
    temporary: &Path,
    display: &OsStr,
) -> Result<PathBuf, StartupError> {
    // Hash display names so they cannot introduce path components.
    let session = seahash::hash(display.as_encoded_bytes());
    if let Some(runtime) = runtime.filter(|path| path.is_absolute()) {
        let directory = runtime.join(format!("ropy-{session:016x}"));
        match create_private_directory(&directory) {
            Ok(()) => return Ok(directory),
            // Keep the temporary-root fallback when the runtime directory itself
            // is unavailable; the ownership checks below still apply there.
            Err(StartupError::Activation(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }

    // X11 does not require XDG_RUNTIME_DIR. A deterministic private directory
    // in the temporary root keeps activation and stale-socket recovery available.
    let directory = temporary.join(format!("ropy-{}-{session:016x}", effective_uid()));
    create_private_directory(&directory)?;
    Ok(directory)
}

/// Create the per-session endpoint directory with private permissions, then
/// prove it is the directory this user can safely bind a socket in.
fn create_private_directory(directory: &Path) -> Result<(), StartupError> {
    match DirBuilder::new().mode(0o700).create(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    // Do not follow symlinks or repair an untrusted pre-existing path: no lock
    // or socket inside it may be opened or removed before this check succeeds.
    let metadata = std::fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || metadata.uid() != effective_uid() || metadata.mode() & 0o777 != 0o700 {
        return Err(StartupError::UnsafeActivationDirectory(
            directory.to_path_buf(),
        ));
    }
    Ok(())
}

fn effective_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and only reads the effective user ID.
    unsafe { libc::geteuid() }
}

const MAX_ACTIVATION_BYTES: usize = 4096;

fn encode_activation(token: Option<&str>) -> io::Result<Vec<u8>> {
    let message = token.map_or_else(
        || b"show".to_vec(),
        |token| format!("show\n{token}").into_bytes(),
    );
    decode_activation(&message)?;
    Ok(message)
}

fn decode_activation(message: &[u8]) -> io::Result<Option<String>> {
    if message == b"show" {
        return Ok(None);
    }
    let token = message
        .strip_prefix(b"show\n")
        .filter(|token| {
            !token.is_empty() && !token.contains(&0) && message.len() <= MAX_ACTIVATION_BYTES
        })
        .and_then(|token| std::str::from_utf8(token).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid activation request"))?;
    Ok(Some(token.to_owned()))
}

fn forward_activation(path: &Path, token: Option<&str>) -> io::Result<()> {
    let message = encode_activation(token)?;
    let socket = UnixDatagram::unbound()?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    // A concurrent first launch may hold the lock before binding its socket.
    for attempt in 0..20 {
        match socket.send_to(&message, path) {
            Ok(_) => return Ok(()),
            Err(error)
                if attempt < 19
                    && matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
            {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("the final send attempt returns its result")
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "Valid activation messages must round-trip through the wire format"
)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use rstest::rstest;

    use super::*;

    #[test]
    fn test_pending_activation_retains_the_latest_token_until_consumed() {
        let (tx, rx) = async_channel::bounded(1);
        assert!(queue_activation(&tx, Some("first".into())));
        assert!(queue_activation(&tx, None));
        assert_eq!(rx.try_recv().unwrap().0.as_deref(), Some("first"));

        assert!(queue_activation(&tx, None));
        assert!(queue_activation(&tx, Some("second".into())));
        assert!(queue_activation(&tx, Some("latest".into())));
        assert_eq!(rx.try_recv().unwrap().0.as_deref(), Some("latest"));
        assert!(queue_activation(&tx, None));
        assert_eq!(rx.try_recv().unwrap().0, None);

        drop(rx);
        assert!(!queue_activation(&tx, None));
        assert!(!queue_activation(&tx, Some("closed".into())));
    }

    #[test]
    fn test_activation_message_preserves_token_and_legacy_show() {
        assert_eq!(decode_activation(b"show").unwrap(), None);
        assert_eq!(
            decode_activation(&encode_activation(Some("compositor-token")).unwrap()).unwrap(),
            Some("compositor-token".into())
        );
        for invalid in [
            b"unknown".as_slice(),
            b"show\n",
            b"show\n\xff",
            b"show\na\0b",
        ] {
            assert!(decode_activation(invalid).is_err());
        }
        assert!(encode_activation(Some(&"x".repeat(MAX_ACTIVATION_BYTES))).is_err());
    }

    #[rstest]
    #[case(None)]
    #[case(Some(Path::new("")))]
    fn test_activation_directory_missing_runtime_supports_single_instance(
        #[case] runtime: Option<&Path>,
    ) {
        let temporary = tempfile::tempdir().unwrap();
        let directory = activation_directory(runtime, temporary.path(), OsStr::new(":0")).unwrap();
        assert!(directory.starts_with(temporary.path()));
        let metadata = std::fs::symlink_metadata(&directory).unwrap();
        assert_eq!(metadata.mode() & 0o777, 0o700);
        assert_eq!(metadata.uid(), temporary.path().metadata().unwrap().uid());
        let first = Instance::acquire(&directory, None).unwrap().unwrap();
        first
            .socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let same = activation_directory(runtime, temporary.path(), OsStr::new(":0")).unwrap();
        assert!(Instance::acquire(&same, None).unwrap().is_none());
        let mut message = [0; 16];
        let size = first.socket.recv(&mut message).unwrap();
        assert_eq!(
            decode_activation(&message[..size]).unwrap().as_deref(),
            None
        );
        let other = activation_directory(runtime, temporary.path(), OsStr::new(":1")).unwrap();
        assert!(Instance::acquire(&other, None).unwrap().is_some());
        drop(first);
        assert!(Instance::acquire(&directory, None).unwrap().is_some());
    }

    #[test]
    fn test_activation_directory_configured_runtime_preserves_endpoint() {
        let runtime = tempfile::tempdir().unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let display = OsStr::new("wayland-1");
        let directory =
            activation_directory(Some(runtime.path()), temporary.path(), display).unwrap();
        assert_eq!(
            directory,
            runtime.path().join(format!(
                "ropy-{:016x}",
                seahash::hash(display.as_encoded_bytes())
            ))
        );
    }

    #[rstest]
    #[case(false)]
    #[case(true)]
    fn test_activation_directory_unsafe_existing_path_rejected(#[case] link: bool) {
        let temporary = tempfile::tempdir().unwrap();
        let display = OsStr::new(":0");
        let directory = activation_directory(None, temporary.path(), display).unwrap();
        if link {
            std::fs::remove_dir(&directory).unwrap();
            symlink(temporary.path(), &directory).unwrap();
        } else {
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o777)).unwrap();
        }
        assert!(activation_directory(None, temporary.path(), display).is_err());
    }

    #[rstest]
    #[case(false)]
    #[case(true)]
    fn test_activation_directory_unsafe_configured_runtime_rejected(#[case] link: bool) {
        let runtime = tempfile::tempdir().unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let display = OsStr::new("wayland-1");
        let directory = runtime.path().join(format!(
            "ropy-{:016x}",
            seahash::hash(display.as_encoded_bytes())
        ));
        if link {
            symlink(temporary.path(), &directory).unwrap();
        } else {
            std::fs::create_dir(&directory).unwrap();
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o777)).unwrap();
        }
        assert!(matches!(
            activation_directory(Some(runtime.path()), temporary.path(), display),
            Err(StartupError::UnsafeActivationDirectory(_))
        ));
    }

    #[test]
    fn test_activation_directory_missing_runtime_root_uses_private_temporary_root() {
        let runtime = tempfile::tempdir().unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let display = OsStr::new("wayland-1");
        let missing = runtime.path().join("absent");

        let directory = activation_directory(Some(&missing), temporary.path(), display).unwrap();

        assert!(directory.starts_with(temporary.path()));
        assert_eq!(
            std::fs::symlink_metadata(&directory).unwrap().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn test_activation_directory_relative_runtime_uses_private_temporary_root() {
        let temporary = tempfile::tempdir().unwrap();
        let display = OsStr::new("wayland-1");

        let relative = Path::new("relative/runtime");

        let directory = activation_directory(Some(relative), temporary.path(), display).unwrap();

        assert!(directory.starts_with(temporary.path()));
        assert_eq!(
            std::fs::symlink_metadata(&directory).unwrap().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn test_activation_directory_reuses_existing_private_runtime_directory() {
        let runtime = tempfile::tempdir().unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let display = OsStr::new("wayland-1");

        let first = activation_directory(Some(runtime.path()), temporary.path(), display).unwrap();
        let second = activation_directory(Some(runtime.path()), temporary.path(), display).unwrap();

        assert!(first.starts_with(runtime.path()));
        assert_eq!(first, second);
        let metadata = std::fs::symlink_metadata(&first).unwrap();
        assert_eq!(metadata.mode() & 0o777, 0o700);
    }

    #[rstest]
    #[case(None)]
    #[case(Some("compositor-issued-token"))]
    fn test_instance_second_launch_forwards_show_to_first(#[case] token: Option<&str>) {
        let directory = tempfile::tempdir().unwrap();
        let first = Instance::acquire(directory.path(), None).unwrap().unwrap();
        first
            .socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        assert!(
            Instance::acquire(directory.path(), token)
                .unwrap()
                .is_none()
        );
        let mut message = [0; MAX_ACTIVATION_BYTES];
        let size = first.socket.recv(&mut message).unwrap();
        assert_eq!(
            decode_activation(&message[..size]).unwrap().as_deref(),
            token
        );
    }

    #[test]
    fn test_instance_after_exit_reclaims_stale_socket() {
        let directory = tempfile::tempdir().unwrap();
        drop(Instance::acquire(directory.path(), None).unwrap().unwrap());
        assert!(Instance::acquire(directory.path(), None).unwrap().is_some());
    }

    #[test]
    fn test_instance_independent_sessions_do_not_forward() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let _first = Instance::acquire(first.path(), None).unwrap().unwrap();
        assert!(Instance::acquire(second.path(), None).unwrap().is_some());
    }
}
