//! Filesystem side-effects for clipboard records.
//!
//! `repo.rs` owns database/index transactions; `assets.rs` owns payload reads,
//! writes and thumbnail paths. This module composes best-effort removal for a
//! record, superseded payload or whole repository. Callers hold the repository
//! operation lock when cleanup is part of a mutation.

use std::{
    fs,
    io::{ErrorKind, Write as _},
    path::{Path, PathBuf},
};

use super::{
    assets::thumb_path_for,
    backend::{KvTree, StorageBackend},
    errors::RepositoryError,
    models::{ClipboardRecord, ContentType, RichTextMeta},
    repo::ClipboardRepository,
};

/// Resolve the canonical path of `directory`, falling back to canonicalizing its
/// parent when the leaf directory has not been created yet.
pub(super) fn canonicalize_directory(directory: &Path) -> Option<PathBuf> {
    directory.canonicalize().ok().or_else(|| {
        let name = directory.file_name()?;
        let parent = directory
            .parent()
            .filter(|parent| !parent.is_empty())
            .unwrap_or_else(|| Path::new("."));
        Some(parent.canonicalize().ok()?.join(name))
    })
}

/// Check whether `parent` refers to `directory` either lexically or via its
/// cached canonical location.
pub(super) fn directory_matches(
    parent: &Path,
    directory: &Path,
    canonical_directory: Option<&Path>,
) -> bool {
    if parent == directory {
        return true;
    }
    let Some(canonical_directory) = canonical_directory else {
        return false;
    };
    if parent == canonical_directory {
        return true;
    }
    parent
        .canonicalize()
        .is_ok_and(|canonical_parent| canonical_parent == canonical_directory)
}

/// Publish the complete ownership marker atomically, including on a racing first open.
pub(super) fn claim_image_directory(
    directory: &Path,
    database: &Path,
) -> Result<PathBuf, RepositoryError> {
    let open_error = |error: std::io::Error| RepositoryError::DatabaseOpen(error.to_string());
    fs::create_dir_all(directory).map_err(open_error)?;
    let directory = directory.canonicalize().map_err(open_error)?;
    let marker = directory.join(".ropy-database");
    // Keep a database and its sibling image directory relocatable together.
    let owner = directory
        .parent()
        .and_then(|parent| database.strip_prefix(parent).ok())
        .unwrap_or(database)
        .as_os_str()
        .as_encoded_bytes();
    match fs::read(&marker) {
        Ok(bytes) if bytes == owner => return Ok(directory),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let mut staged = tempfile::NamedTempFile::new_in(&directory).map_err(open_error)?;
            staged.write_all(owner).map_err(open_error)?;
            staged.as_file().sync_all().map_err(open_error)?;
            match staged.persist_noclobber(&marker) {
                Ok(_) => return Ok(directory),
                Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                    if fs::read(&marker).map_err(open_error)? == owner {
                        return Ok(directory);
                    }
                }
                Err(error) => return Err(open_error(error.error)),
            }
        }
        Err(error) => return Err(open_error(error)),
    }
    Err(RepositoryError::DatabaseOpen(format!(
        "image directory {} belongs to another database",
        directory.display()
    )))
}

/// Best-effort cleanup of orphaned `.capture-*` staging directories left in an
/// owned image directory after a process crash.
pub(super) fn sweep_stale_capture_dirs(images_dir: &Path) {
    let entries = match fs::read_dir(images_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(
                %error,
                path = %images_dir.display(),
                "failed to list image directory for stale capture sweep"
            );
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %images_dir.display(),
                    "failed to read image directory entry during stale capture sweep"
                );
                continue;
            }
        };
        if !entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b".capture-")
        {
            continue;
        }
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %path.display(),
                    "failed to inspect stale capture entry"
                );
                continue;
            }
        };
        if !metadata.is_dir() {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(&path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(
                %error,
                path = %path.display(),
                "failed to remove stale capture directory"
            );
        }
    }
}

/// A sibling directory is not evidence of ownership: a copied database can
/// still refer to the original's files. Remember which database actually used
/// the conventional layout before it switched to a custom image directory.
pub(super) fn legacy_rich_text_directory(
    meta: &impl KvTree,
    database: &Path,
    images: &Path,
) -> Result<Option<PathBuf>, RepositoryError> {
    let directory = images.with_file_name("rich_text");
    let absolute = images
        .canonicalize()
        .map_err(|error| RepositoryError::DatabaseOpen(error.to_string()))?
        .with_file_name("rich_text");
    let key = [
        b"rich-text-owner:".as_slice(),
        absolute.as_os_str().as_encoded_bytes(),
    ]
    .concat();
    let owner = database.as_os_str().as_encoded_bytes();
    let recorded = meta.get(&key)?;
    if images.ends_with("images") {
        if recorded.as_deref() != Some(owner) {
            meta.insert(&key, owner)?;
        }
    } else if recorded.as_deref() == Some(owner) {
        return Ok(Some(directory));
    }
    Ok(None)
}

fn remove_file_best_effort(path: &Path, kind: &str) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %path.display(), "failed to remove {kind}");
    }
}

/// Remove an image file together with its generated thumbnail.
///
/// Both removals are best-effort: missing files are ignored because callers
/// (delete / dedup) treat sidecar cleanup as advisory.
pub(super) fn remove_image_files(path: &str) {
    let path = Path::new(path);
    remove_file_best_effort(path, "image sidecar");
    let thumb_path = thumb_path_for(path);
    remove_file_best_effort(&thumb_path, "image thumbnail");
}

impl<B: StorageBackend> ClipboardRepository<B> {
    pub(super) fn remove_owned_image(&self, path: &str) {
        if self.backend.database_path().is_none() || self.owns_image_file(path) {
            remove_image_files(path);
        }
    }

    /// Old records can still point into a different database's image directory.
    pub(super) fn remove_record_sidecars(&self, record: &ClipboardRecord) {
        if record.content_type == ContentType::Image {
            self.remove_owned_image(&record.content);
        }
        if let Some(meta) = record.rich_text_meta.as_ref() {
            self.remove_owned_rich_text(meta, None);
        }
    }

    pub(super) fn remove_owned_rich_text(
        &self,
        previous: &RichTextMeta,
        next: Option<&RichTextMeta>,
    ) {
        for path in [&previous.html_path, &previous.rtf_path]
            .into_iter()
            .flatten()
        {
            if self.owns_rich_text_file(path)
                && !next.is_some_and(|meta| {
                    meta.html_path.as_ref() == Some(path) || meta.rtf_path.as_ref() == Some(path)
                })
            {
                remove_file_best_effort(Path::new(path), "rich-text sidecar");
            }
        }
    }
}
