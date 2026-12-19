//! Installation ownership and update artifact selection.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Installation {
    Standalone(PathBuf),
    Bundle(PathBuf),
    Managed,
}

#[cfg(target_os = "macos")]
const HOMEBREW_CASKROOM_ROOTS: [&str; 2] = ["/opt/homebrew/Caskroom", "/usr/local/Caskroom"];

impl Installation {
    pub(crate) fn current() -> Result<Self, super::errors::UpdateError> {
        Ok(Self::detect(&std::env::current_exe()?))
    }

    pub(crate) fn detect(exe: &Path) -> Self {
        Self::detect_for_executable(
            exe,
            &Self::default_caskroom_roots(),
            cfg!(target_os = "macos"),
        )
    }

    fn detect_for_executable(
        exe: &Path,
        caskroom_roots: &[PathBuf],
        detect_macos_bundles: bool,
    ) -> Self {
        let raw = Self::detect_with_options(exe, caskroom_roots, detect_macos_bundles);
        if raw == Self::Managed {
            return Self::Managed;
        }
        if let Ok(canonical) = std::fs::canonicalize(exe)
            && canonical != exe
        {
            return Self::detect_with_options(&canonical, caskroom_roots, detect_macos_bundles);
        }
        raw
    }

    #[cfg(target_os = "macos")]
    fn default_caskroom_roots() -> Vec<PathBuf> {
        let mut roots = Vec::with_capacity(HOMEBREW_CASKROOM_ROOTS.len() + 1);
        if let Some(prefix) = std::env::var_os("HOMEBREW_PREFIX").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(prefix).join("Caskroom"));
        }
        for root in HOMEBREW_CASKROOM_ROOTS {
            let candidate = PathBuf::from(root);
            if !roots.contains(&candidate) {
                roots.push(candidate);
            }
        }
        roots
    }

    #[cfg(not(target_os = "macos"))]
    const fn default_caskroom_roots() -> Vec<PathBuf> {
        Vec::new()
    }

    fn detect_with_options(
        exe: &Path,
        caskroom_roots: &[PathBuf],
        detect_macos_bundles: bool,
    ) -> Self {
        if exe
            .parent()
            .is_some_and(|parent| parent.join(".ropy-managed").exists())
        {
            return Self::Managed;
        }
        let text = exe
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        if text.contains("/scoop/apps/")
            || text.contains("/cellar/")
            || text.contains("/caskroom/")
            || text.contains("/nix/store/")
            || text.starts_with("/usr/bin/")
            || text.starts_with("/usr/lib/")
            || text.starts_with("/snap/")
            || text.starts_with("/app/")
        {
            return Self::Managed;
        }
        if detect_macos_bundles && let Some(bundle) = macos_bundle_root(exe) {
            // Package publishers can opt out when their bundle lives outside
            // the package manager's own installation prefix.
            if bundle.join("Contents/.ropy-managed").exists()
                || Self::is_linked_from_caskroom(bundle, caskroom_roots)
            {
                return Self::Managed;
            }
            return Self::Bundle(bundle.to_path_buf());
        }
        Self::Standalone(exe.to_path_buf())
    }

    fn is_linked_from_caskroom(bundle: &Path, caskroom_roots: &[PathBuf]) -> bool {
        let Ok(canonical_bundle) = std::fs::canonicalize(bundle) else {
            return false;
        };
        let casks = caskroom_roots
            .iter()
            .flat_map(|root| ["ropy", "ropy@prerelease"].map(|name| root.join(name)));
        for cask in casks {
            let Ok(versions) = std::fs::read_dir(cask) else {
                continue;
            };
            for version in versions.flatten() {
                if version.file_name() == ".metadata"
                    || !version.file_type().is_ok_and(|ft| ft.is_dir())
                {
                    continue;
                }
                let Ok(entries) = std::fs::read_dir(version.path()) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    let is_app_link = entry.file_type().is_ok_and(|ft| ft.is_symlink())
                        && path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
                    if is_app_link
                        && std::fs::canonicalize(&path)
                            .is_ok_and(|target| target == canonical_bundle)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(crate) const fn is_bundle(&self) -> bool {
        matches!(self, Self::Bundle(_))
    }

    pub(crate) fn target(&self) -> Result<&Path, super::errors::UpdateError> {
        match self {
            Self::Standalone(path) | Self::Bundle(path) => Ok(path),
            Self::Managed => Err(super::errors::UpdateError::ManagedInstallation),
        }
    }
}

fn macos_bundle_root(exe: &Path) -> Option<&Path> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name() != Some(OsStr::new("MacOS")) {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name() != Some(OsStr::new("Contents")) {
        return None;
    }
    let bundle = contents_dir.parent()?;
    bundle
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        .then_some(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest::rstest]
    #[case("C:\\Users\\me\\scoop\\apps\\ropy\\0.5.6\\ropy.exe")]
    #[case("/opt/homebrew/Cellar/ropy/0.5.6/bin/ropy")]
    #[case("/usr/bin/ropy")]
    fn test_installation_managed_path_rejects_replacement(#[case] path: &str) {
        assert!(Installation::detect(Path::new(path)).target().is_err());
    }

    #[test]
    fn test_installation_external_marker_blocks_custom_prefix() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let executable = dir.path().join("ropy");
        std::fs::write(dir.path().join(".ropy-managed"), b"")?;
        assert_eq!(Installation::detect(&executable), Installation::Managed);
        Ok(())
    }

    #[test]
    fn test_installation_homebrew_bundle_marker_rejects_replacement() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let contents = dir.path().join("Ropy.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS"))?;
        std::fs::write(contents.join(".ropy-managed"), b"")?;
        let installation =
            Installation::detect_with_options(&contents.join("MacOS/ropy"), &[], true);
        assert_eq!(installation, Installation::Managed);
        assert!(installation.target().is_err());
        Ok(())
    }

    #[test]
    fn test_installation_bundle_targets_whole_app() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let bundle = dir.path().join("Ropy.app");
        assert_eq!(
            Installation::detect_with_options(&bundle.join("Contents/MacOS/ropy"), &[], true),
            Installation::Bundle(bundle)
        );
        Ok(())
    }

    #[test]
    fn test_installation_macos_case_insensitive_app_bundle_targets_whole_app() -> std::io::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let bundle = dir.path().join("Ropy.APP");
        assert_eq!(
            Installation::detect_with_options(&bundle.join("Contents/MacOS/ropy"), &[], true),
            Installation::Bundle(bundle)
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case("work.app/bin/ropy")]
    #[case("work.app/ropy")]
    #[case("Ropy.app/Contents/MacOS/sub/ropy")]
    fn test_installation_macos_non_bundle_app_ancestor_stays_standalone(
        #[case] relative: &str,
    ) -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join(relative);
        assert_eq!(
            Installation::detect_with_options(&exe, &[], true),
            Installation::Standalone(exe)
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case("work.app/ropy")]
    #[case("Ropy.app/Contents/MacOS/ropy")]
    fn test_installation_non_macos_app_directory_stays_standalone(
        #[case] relative: &str,
    ) -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join(relative);
        assert_eq!(
            Installation::detect_with_options(&exe, &[], false),
            Installation::Standalone(exe)
        );
        Ok(())
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case("Cellar/ropy/0.8.0/bin/ropy")]
    #[case("nix/store/012345-ropy/bin/ropy")]
    fn test_installation_symlinked_managed_binary_resolves_to_managed(
        #[case] managed_relative: &str,
    ) -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let real_exe = dir.path().join(managed_relative);
        let Some(real_parent) = real_exe.parent() else {
            return Err(std::io::Error::other("missing test parent"));
        };
        std::fs::create_dir_all(real_parent)?;
        std::fs::write(&real_exe, b"")?;

        let bin_dir = dir.path().join("local/bin");
        std::fs::create_dir_all(&bin_dir)?;
        let link = bin_dir.join("ropy");
        std::os::unix::fs::symlink(&real_exe, &link)?;

        assert_eq!(
            Installation::detect_for_executable(&link, &[], false),
            Installation::Managed
        );
        Ok(())
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case("ropy/0.7.5")]
    #[case("ropy@prerelease/0.8.0-rc.1")]
    fn test_installation_homebrew_caskroom_symlink_rejects_replacement(
        #[case] installed_cask: &str,
    ) -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let bundle = dir.path().join("Custom Apps/Ropy.app");
        let exe = bundle.join("Contents/MacOS/ropy");
        std::fs::create_dir_all(bundle.join("Contents/MacOS"))?;
        std::fs::write(&exe, b"")?;

        let caskroom = dir.path().join("Caskroom");
        let version_dir = caskroom.join(installed_cask);
        std::fs::create_dir_all(&version_dir)?;
        std::os::unix::fs::symlink(&bundle, version_dir.join("Ropy.app"))?;

        let installation = Installation::detect_with_options(&exe, &[caskroom], true);
        assert_eq!(installation, Installation::Managed);
        assert!(installation.target().is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn test_installation_unrelated_caskroom_symlink_keeps_bundle() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let managed_bundle = dir.path().join("Applications/Ropy.app");
        std::fs::create_dir_all(managed_bundle.join("Contents/MacOS"))?;

        let standalone_bundle = dir.path().join("Standalone/Ropy.app");
        let standalone_exe = standalone_bundle.join("Contents/MacOS/ropy");
        std::fs::create_dir_all(standalone_bundle.join("Contents/MacOS"))?;
        std::fs::write(&standalone_exe, b"")?;

        let caskroom = dir.path().join("Caskroom");
        let version_dir = caskroom.join("ropy@prerelease/0.8.0-rc.1");
        std::fs::create_dir_all(&version_dir)?;
        std::os::unix::fs::symlink(&managed_bundle, version_dir.join("Ropy.app"))?;

        assert_eq!(
            Installation::detect_with_options(&standalone_exe, &[caskroom], true),
            Installation::Bundle(standalone_bundle)
        );
        Ok(())
    }
}
