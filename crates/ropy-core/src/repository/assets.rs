use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
};

use image::{DynamicImage, GenericImageView};
use thiserror::Error;

use crate::repository::RichTextMeta;

const THUMBNAIL_MAX_DIMENSION: u32 = 180;

fn create_thumbnail(image: &DynamicImage) -> Cow<'_, DynamicImage> {
    let (width, height) = image.dimensions();
    if width <= THUMBNAIL_MAX_DIMENSION && height <= THUMBNAIL_MAX_DIMENSION {
        return Cow::Borrowed(image);
    }

    Cow::Owned(image.thumbnail(THUMBNAIL_MAX_DIMENSION, THUMBNAIL_MAX_DIMENSION))
}

pub(super) fn image_path_for_hash(images_dir: &Path, image_content_hash: u64) -> PathBuf {
    images_dir.join(format!("{image_content_hash}.png"))
}

/// Derive the sibling thumbnail path for an image payload.
#[must_use]
pub fn thumb_path_for(original: &Path) -> PathBuf {
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();

    original.extension().map_or_else(
        || original.with_file_name(format!("{stem}_thumb")),
        |extension| {
            let extension = extension.to_string_lossy();
            original.with_file_name(format!("{stem}_thumb.{extension}"))
        },
    )
}

/// Failure to encode or atomically persist an image payload.
#[derive(Debug, Error)]
pub enum ImageSaveError {
    /// A payload file could not be staged or committed.
    #[error("failed to write image cache: {0}")]
    Io(#[from] std::io::Error),
    /// Image encoding failed.
    #[error("failed to encode image cache: {0}")]
    Encode(#[from] image::ImageError),
}

/// Encoded capture payloads owned until the repository commits their record.
///
/// Dropping a pending image removes its private staging directory, including
/// when encoding, queue delivery or database persistence fails.
#[derive(Debug)]
pub struct PendingImage {
    directory: tempfile::TempDir,
    hash: u64,
}

impl PendingImage {
    /// Encode a capture in a private directory on the repository filesystem.
    /// Existing hash-named cache files are never changed during preparation.
    ///
    /// # Errors
    /// Returns an error if staging or image encoding fails.
    pub fn encode(
        image: &DynamicImage,
        hash: u64,
        images_dir: &Path,
    ) -> Result<Self, ImageSaveError> {
        fs::create_dir_all(images_dir)?;
        let directory = tempfile::Builder::new()
            .prefix(".capture-")
            .tempdir_in(images_dir)?;
        let file_path = image_path_for_hash(directory.path(), hash);
        write_png_file(image, &file_path)?;
        write_png_file(&create_thumbnail(image), &thumb_path_for(&file_path))?;
        Ok(Self { directory, hash })
    }

    pub(super) const fn hash(&self) -> u64 {
        self.hash
    }

    pub(super) fn install(&self, destination: &Path) -> std::io::Result<()> {
        let source = image_path_for_hash(self.directory.path(), self.hash);
        fs::rename(&source, destination)?;
        fs::rename(thumb_path_for(&source), thumb_path_for(destination))
    }
}

fn write_png_file(image: &DynamicImage, path: &Path) -> Result<(), ImageSaveError> {
    let mut file = fs::File::create_new(path)?;
    image.write_to(&mut file, image::ImageFormat::Png)?;
    file.sync_all()?;
    Ok(())
}

fn write_rich_text_file(
    directory: &Path,
    record_id: u64,
    extension: &str,
    content: &str,
) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::Builder::new()
        .prefix(&format!("{record_id}-"))
        .suffix(&format!(".{extension}"))
        .tempfile_in(directory)?;
    file.write_all(content.as_bytes())?;
    file.as_file().sync_all()?;
    Ok(file)
}

fn keep_rich_text_file(file: tempfile::NamedTempFile) -> std::io::Result<String> {
    let (_, path) = file.keep().map_err(|error| error.error)?;
    Ok(path.to_string_lossy().into_owned())
}

pub(crate) fn save_rich_text_files_to_dir(
    record_id: u64,
    html: Option<&str>,
    rtf: Option<&str>,
    data_dir: &Path,
) -> std::io::Result<Option<RichTextMeta>> {
    // Stage both formats before retaining either file. On a write failure,
    // NamedTempFile removes every new artifact and the record stays unchanged.
    let html_file = html
        .map(|content| write_rich_text_file(data_dir, record_id, "html", content))
        .transpose()?;
    let rtf_file = rtf
        .map(|content| write_rich_text_file(data_dir, record_id, "rtf", content))
        .transpose()?;
    let html_path = html_file.map(keep_rich_text_file).transpose()?;
    let rtf_path = match rtf_file.map(keep_rich_text_file).transpose() {
        Ok(path) => path,
        Err(error) => {
            if let Some(path) = html_path.as_ref() {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
    };

    if html_path.is_none() && rtf_path.is_none() {
        Ok(None)
    } else {
        Ok(Some(RichTextMeta {
            html_path,
            rtf_path,
        }))
    }
}

/// Read the HTML sidecar, returning `None` if absent or unreadable.
#[must_use]
pub fn load_rich_text_html(meta: &RichTextMeta) -> Option<String> {
    meta.html_path
        .as_deref()
        .and_then(|path| fs::read_to_string(path).ok())
}

/// Read the RTF sidecar, returning `None` if absent or unreadable.
#[must_use]
pub fn load_rich_text_rtf(meta: &RichTextMeta) -> Option<String> {
    meta.rtf_path
        .as_deref()
        .and_then(|path| fs::read_to_string(path).ok())
}

pub(crate) fn remove_rich_text_files(meta: &RichTextMeta) {
    if let Some(path) = meta.html_path.as_deref() {
        let _ = fs::remove_file(path);
    }
    if let Some(path) = meta.rtf_path.as_deref() {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "The asset tests require a writable fixture directory and known file contents"
)]
mod tests {
    use std::path::Path;

    use image::{DynamicImage, GenericImageView};
    use tempfile::tempdir;

    use super::{
        PendingImage, THUMBNAIL_MAX_DIMENSION, create_thumbnail, image_path_for_hash,
        load_rich_text_html, load_rich_text_rtf, remove_rich_text_files,
        save_rich_text_files_to_dir, thumb_path_for,
    };

    #[rstest::rstest]
    #[case(b"")]
    #[case(b"\x89PNG\r\n\x1a\n")]
    fn test_pending_image_install_repairs_corrupt_cache_pixels(#[case] corrupt: &[u8]) {
        let dir = tempdir().expect("fixture directory");
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            20,
            10,
            image::Rgba([12, 34, 56, 255]),
        ));
        let path = image_path_for_hash(dir.path(), 42);
        std::fs::write(&path, corrupt).expect("corrupt fixture");
        std::fs::write(thumb_path_for(&path), corrupt).expect("corrupt thumbnail");

        let pending = PendingImage::encode(&image, 42, dir.path()).expect("encode pending image");
        pending.install(&path).expect("install pending image");
        drop(pending);

        assert_eq!(
            image::open(&path).expect("decode original").to_rgba8(),
            image.to_rgba8()
        );
        assert_eq!(
            image::open(thumb_path_for(&path))
                .expect("decode thumbnail")
                .to_rgba8(),
            image.to_rgba8()
        );
        assert_eq!(std::fs::read_dir(dir.path()).expect("list dir").count(), 2);
    }

    #[test]
    fn test_pending_image_install_writes_scaled_thumbnail_and_recreates_missing() {
        let temp_dir = tempdir().expect("Failed to create temp dir");
        let image = DynamicImage::new_rgba8(400, 100);
        let hash = 7_u64;
        let file_path = image_path_for_hash(temp_dir.path(), hash);
        let thumb_path = thumb_path_for(&file_path);

        let first = PendingImage::encode(&image, hash, temp_dir.path()).expect("encode first");
        first.install(&file_path).expect("install first");
        drop(first);
        std::fs::remove_file(&thumb_path).expect("Failed to remove thumbnail");

        let second = PendingImage::encode(&image, hash, temp_dir.path()).expect("encode second");
        second.install(&file_path).expect("install second");
        drop(second);

        assert_eq!(
            image::open(&file_path)
                .expect("decode original")
                .dimensions(),
            (400, 100)
        );
        assert_eq!(
            image::open(&thumb_path)
                .expect("decode recreated thumbnail")
                .dimensions(),
            (180, 45)
        );
    }

    #[test]
    fn test_create_thumbnail_scales_large_image_within_limit() {
        let image = DynamicImage::new_rgba8(400, 100);

        let thumbnail = create_thumbnail(&image);

        assert_eq!(thumbnail.dimensions(), (THUMBNAIL_MAX_DIMENSION, 45));
    }

    #[test]
    fn test_create_thumbnail_keeps_small_image_size() {
        let image = DynamicImage::new_rgba8(90, 60);

        let thumbnail = create_thumbnail(&image);

        assert_eq!(thumbnail.dimensions(), (90, 60));
    }

    #[rstest::rstest]
    #[case(90, 60)]
    #[case(180, 180)]
    fn test_create_thumbnail_within_limit_reuses_pixel_buffer(
        #[case] width: u32,
        #[case] height: u32,
    ) {
        let image = DynamicImage::new_rgba8(width, height);

        let thumbnail = create_thumbnail(&image);

        assert_eq!(thumbnail.as_bytes().as_ptr(), image.as_bytes().as_ptr());
    }

    #[test]
    fn test_image_path_for_hash_uses_content_hash_as_file_name() {
        let path = image_path_for_hash(Path::new("/tmp/ropy/images"), 42);

        assert_eq!(path, Path::new("/tmp/ropy/images/42.png"));
    }

    #[test]
    fn test_thumb_path_for_appends_suffix_before_extension() {
        let thumb_path = thumb_path_for(Path::new("/tmp/ropy/images/42.png"));

        assert_eq!(thumb_path, Path::new("/tmp/ropy/images/42_thumb.png"));
    }

    #[test]
    fn test_save_rich_text_files_to_dir_writes_present_payloads() {
        let temp_dir = tempdir().expect("Failed to create temp dir");

        let meta = save_rich_text_files_to_dir(
            42,
            Some("<p>hello</p>"),
            Some("{\\rtf1 hello}"),
            temp_dir.path(),
        )
        .expect("Failed to save rich text")
        .expect("Expected rich text metadata");

        assert_eq!(load_rich_text_html(&meta).as_deref(), Some("<p>hello</p>"));
        assert_eq!(load_rich_text_rtf(&meta).as_deref(), Some("{\\rtf1 hello}"));
    }

    #[test]
    fn test_remove_rich_text_files_deletes_saved_sidecars() {
        let temp_dir = tempdir().expect("Failed to create temp dir");

        let meta = save_rich_text_files_to_dir(
            7,
            Some("<p>hello</p>"),
            Some("{\\rtf1 hello}"),
            temp_dir.path(),
        )
        .expect("Failed to save rich text")
        .expect("Expected rich text metadata");
        let html_path = meta.html_path.clone().expect("Expected html path");
        let rtf_path = meta.rtf_path.clone().expect("Expected rtf path");

        remove_rich_text_files(&meta);

        assert!(!Path::new(&html_path).exists());
        assert!(!Path::new(&rtf_path).exists());
    }
}
