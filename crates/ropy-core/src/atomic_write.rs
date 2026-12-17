//! Durable replacement of persisted state files.

use std::{fs::File, path::Path};

fn non_empty_parent(path: &Path) -> Option<&Path> {
    path.parent().filter(|parent| !parent.is_empty())
}

/// Replace `path` with the bytes produced by `write`.
///
/// The staging file lives in the destination directory (or `.` when `path` has
/// no explicit parent), so the final rename stays on one filesystem and a crash
/// leaves either the previous file or the complete new one.
///
/// # Errors
/// Returns an error if creating the parent directory, staging or syncing the
/// temporary file, running `write`, or persisting the staged file fails.
pub fn write_atomic<E>(path: &Path, write: impl FnOnce(&mut File) -> Result<(), E>) -> Result<(), E>
where
    E: From<std::io::Error>,
{
    let parent = non_empty_parent(path);
    if let Some(parent) = parent {
        std::fs::create_dir_all(parent)?;
    }
    let mut staging = tempfile::NamedTempFile::new_in(parent.unwrap_or_else(|| Path::new(".")))?;
    write(staging.as_file_mut())?;
    staging.as_file().sync_all()?;
    staging.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "Atomic write tests require a writable fixture directory"
)]
mod tests {
    use std::{io::Write as _, path::Path};

    use tempfile::tempdir;

    use super::{non_empty_parent, write_atomic};

    #[test]
    fn test_non_empty_parent_ignores_empty_or_root_parents() {
        assert_eq!(non_empty_parent(Path::new("file.txt")), None);
        assert_eq!(non_empty_parent(Path::new("")), None);
        assert_eq!(non_empty_parent(Path::new("/")), None);
        assert_eq!(
            non_empty_parent(Path::new("nested/file.txt")),
            Some(Path::new("nested"))
        );
    }

    #[rstest::rstest]
    #[case(false)]
    #[case(true)]
    fn test_write_atomic_failed_write_preserves_destination_and_cleans_staging(
        #[case] existing: bool,
    ) {
        let dir = tempdir().expect("fixture directory");
        let path = dir.path().join("nested").join("state.bin");
        if existing {
            write_atomic(&path, |file| file.write_all(b"committed")).expect("initial write");
        }
        let before = std::fs::read(&path).ok();

        let result: Result<(), std::io::Error> = write_atomic(&path, |file| {
            file.write_all(b"partial")?;
            Err(std::io::Error::other("injected write failure"))
        });

        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).ok(), before);
        assert_eq!(
            std::fs::read_dir(dir.path().join("nested"))
                .expect("list nested dir")
                .count(),
            usize::from(existing)
        );
    }
}
