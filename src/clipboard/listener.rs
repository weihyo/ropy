//! A simple clipboard change listener using event-driven watching.

use std::{
    hash::Hasher,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::Sender;
use clipkit::{
    ClipboardAccess, ClipboardError, ClipboardImage, ClipboardWatcher, StandardFormat, WatchEvent,
    WatchOptions,
};
use image::DynamicImage;

use super::{ClipboardCapture, ClipboardEvent, CopyTracker, LastCopyState, capture::CopyAttempt};
use crate::{
    config::{CaptureFormat, CaptureSettings},
    repository::{
        ContentType,
        assets::{ImageSaveError, PendingImage},
        content_hash,
    },
    utils::lock_or_recover,
};

// The worker decodes one image at a time. Keep only the latest waiting
// encoded selection; force_send drops the evicted attempt without blocking.
const IMAGE_PROCESSING_CHANNEL_CAPACITY: usize = 1;

fn write_optional_content(hasher: &mut seahash::SeaHasher, content: Option<&str>) {
    match content {
        Some(value) => {
            hasher.write_u8(1);
            hasher.write_usize(value.len());
            hasher.write(value.as_bytes());
        }
        None => hasher.write_u8(0),
    }
}

fn rich_text_content_hash(plain_text: &str, html: Option<&str>, rtf: Option<&str>) -> u64 {
    let mut hasher = seahash::SeaHasher::new();
    hasher.write_usize(plain_text.len());
    hasher.write(plain_text.as_bytes());
    write_optional_content(&mut hasher, html);
    write_optional_content(&mut hasher, rtf);
    hasher.finish()
}

fn image_content_hash(image: &DynamicImage) -> u64 {
    let mut hasher = seahash::SeaHasher::new();
    hasher.write_u32(image.width());
    hasher.write_u32(image.height());
    let color = image.color();
    hasher.write_u8(color.bytes_per_pixel());
    hasher.write_u8(u8::from(color.has_alpha()));
    hasher.write_u8(u8::from(color.has_color()));
    hasher.write(image.as_bytes());
    hasher.finish()
}

#[cfg_attr(test, derive(Debug))]
enum ClipboardPayload {
    Files(Vec<String>),
    RichText {
        plain_text: String,
        html: Option<String>,
        rtf: Option<String>,
    },
    Image(ClipboardImage),
    Text(String),
}

fn ignore_format_error<T>(
    result: Result<Option<T>, ClipboardError>,
) -> Result<Option<T>, ClipboardError> {
    match result {
        Err(
            ClipboardError::InvalidData | ClipboardError::TooLarge | ClipboardError::Unsupported,
        ) => Ok(None),
        other => other,
    }
}

trait ClipboardReader {
    fn has_format(&self, format: StandardFormat) -> bool;
    fn files(&mut self) -> Result<Option<Vec<PathBuf>>, ClipboardError>;
    fn text(&mut self) -> Result<Option<String>, ClipboardError>;
    fn html(&mut self) -> Result<Option<String>, ClipboardError>;
    fn rtf(&mut self) -> Result<Option<String>, ClipboardError>;
    fn image_with_fallback(&mut self) -> Result<Option<ClipboardImage>, ClipboardError>;
}

impl ClipboardReader for ClipboardAccess<'_> {
    fn has_format(&self, format: StandardFormat) -> bool {
        self.has(format)
    }

    fn files(&mut self) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
        self.read_files()
    }

    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        self.read_text()
    }

    fn html(&mut self) -> Result<Option<String>, ClipboardError> {
        self.read_html()
    }

    fn rtf(&mut self) -> Result<Option<String>, ClipboardError> {
        self.read_rtf()
    }

    fn image_with_fallback(&mut self) -> Result<Option<ClipboardImage>, ClipboardError> {
        self.read_image_with_fallback()
    }
}

fn detect_clipboard_payload(
    access: &mut impl ClipboardReader,
    capture: &CaptureSettings,
) -> Result<Option<ClipboardPayload>, ClipboardError> {
    let formats = &capture.formats;
    if formats.contains(&CaptureFormat::Files) {
        // Native paths have already crossed the URI boundary. Preserve literal
        // percent escapes and skip paths the history format cannot represent.
        let files: Vec<_> = ignore_format_error(access.files())?
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| path.into_os_string().into_string().ok())
            .filter(|path| !path.trim().is_empty())
            .collect();
        if !files.is_empty() {
            return Ok(Some(ClipboardPayload::Files(files)));
        }
    }

    let text = access.has_format(StandardFormat::Text);
    let fallback_text = if formats.contains(&CaptureFormat::RichText)
        && text
        && (access.has_format(StandardFormat::Html) || access.has_format(StandardFormat::Rtf))
    {
        let plain_text = access.text()?.ok_or(ClipboardError::InvalidData)?;
        let html = ignore_format_error(access.html())?;
        let rtf = ignore_format_error(access.rtf())?;
        if html.is_some() || rtf.is_some() {
            return Ok(Some(ClipboardPayload::RichText {
                plain_text,
                html,
                rtf,
            }));
        }
        Some(plain_text)
    } else {
        None
    };

    if formats.contains(&CaptureFormat::Image)
        && access.has_format(StandardFormat::Image)
        && let Some(image) = ignore_format_error(access.image_with_fallback())?
    {
        return Ok(Some(ClipboardPayload::Image(image)));
    }
    if formats.contains(&CaptureFormat::Text) && text {
        if let Some(plain_text) = fallback_text {
            return Ok(Some(ClipboardPayload::Text(plain_text)));
        }
        return Ok(access.text()?.map(ClipboardPayload::Text));
    }
    Ok(None)
}

#[derive(Debug)]
struct QueuedImage {
    image: ClipboardImage,
    attempt: CopyAttempt,
}

impl QueuedImage {
    fn decode(self) -> Result<Option<ImageCapture>, ClipboardError> {
        let image = self.image.decode()?;
        let hash = image_content_hash(&image);
        Ok(self.attempt.identify_image(hash).then_some(ImageCapture {
            image,
            hash,
            attempt: self.attempt,
        }))
    }
}

#[derive(Debug)]
struct ImageCapture {
    image: DynamicImage,
    hash: u64,
    attempt: CopyAttempt,
}

impl ImageCapture {
    fn encode(
        self,
        save: impl FnOnce(&DynamicImage, u64) -> Result<PendingImage, ImageSaveError>,
    ) -> Result<ClipboardCapture, ImageSaveError> {
        let image = save(&self.image, self.hash)?;
        Ok(ClipboardCapture {
            event: ClipboardEvent::Image(image),
            attempt: self.attempt,
        })
    }
}

fn dispatch_payload(
    payload: ClipboardPayload,
    tx: &Sender<ClipboardCapture>,
    image_tx: &Sender<QueuedImage>,
    last_copy: &Arc<Mutex<CopyTracker>>,
) {
    let (event, identity, record_id) = match payload {
        ClipboardPayload::Image(image) => {
            let queued = QueuedImage {
                image,
                attempt: CopyTracker::queue_image(last_copy),
            };
            if let Err(error) = image_tx.force_send(queued) {
                tracing::warn!(%error, "dropping image capture (processing channel unavailable)");
            }
            return;
        }
        ClipboardPayload::Text(text) => {
            let id = content_hash(&text, &ContentType::Text);
            let identity = LastCopyState::text(&text);
            (ClipboardEvent::Text(text), identity, id)
        }
        ClipboardPayload::Files(files) => {
            let Ok(content) = serde_json::to_string(&files) else {
                return;
            };
            let id = content_hash(&content, &ContentType::FilePath);
            let identity = LastCopyState::Files(seahash::hash(content.as_bytes()));
            (ClipboardEvent::Files(content), identity, id)
        }
        ClipboardPayload::RichText {
            plain_text,
            html,
            rtf,
        } => {
            let id = content_hash(&plain_text, &ContentType::RichText);
            let identity = LastCopyState::RichText(rich_text_content_hash(
                &plain_text,
                html.as_deref(),
                rtf.as_deref(),
            ));
            (
                ClipboardEvent::RichText {
                    plain_text,
                    html,
                    rtf,
                },
                identity,
                id,
            )
        }
    };
    if let Some(attempt) = CopyTracker::begin(last_copy, identity, record_id)
        && let Err(error) = tx.try_send(ClipboardCapture { event, attempt })
    {
        tracing::warn!(%error, "dropping clipboard capture (channel full or closed)");
    }
}

/// Prepare image encoding and blocking OS-watcher work for the application to schedule.
///
/// The returned watcher owns its native context. The encoder owns queued images;
/// dropping an unpersisted capture keeps that copy attempt retryable.
pub(crate) fn prepare_clipboard_monitor(
    images_dir: PathBuf,
    tx: Sender<ClipboardCapture>,
    last_copy: Arc<Mutex<CopyTracker>>,
    backend: super::ClipboardBackend,
    capture: Arc<Mutex<CaptureSettings>>,
) -> (impl Future<Output = ()>, impl FnOnce()) {
    let (image_tx, image_rx) =
        async_channel::bounded::<QueuedImage>(IMAGE_PROCESSING_CHANNEL_CAPACITY);
    let capture_tx = tx.clone();

    let encode = async move {
        while let Ok(queued) = image_rx.recv().await {
            let image = match queued.decode() {
                Ok(Some(image)) => image,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(%error, "failed to decode clipboard image");
                    continue;
                }
            };
            match image.encode(|image, hash| PendingImage::encode(image, hash, &images_dir)) {
                Ok(capture) => {
                    if let Err(error) = tx.send(capture).await {
                        tracing::warn!(%error, "failed to send image capture");
                    }
                }
                Err(error) => tracing::warn!(%error, "failed to encode clipboard image"),
            }
        }
    };

    let watch = move || {
        let result = watch_with_recovery(
            |received| {
                let selected = backend.get()?;
                let options = WatchOptions::default()
                    .polling(Duration::from_millis(100), Duration::from_millis(250));
                let watcher = ClipboardWatcher::new_with_backend(selected, options);
                watcher.run(|event| {
                    *received = true;
                    let WatchEvent::Changed(change) = event else {
                        return;
                    };
                    // Keep one policy for the whole change, without holding a lock during I/O.
                    let settings = lock_or_recover(&capture).clone();
                    if settings.formats.is_empty() {
                        return;
                    }
                    match change.read(|access| detect_clipboard_payload(access, &settings)) {
                        Ok(Some(payload)) => {
                            dispatch_payload(payload, &capture_tx, &image_tx, &last_copy);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            tracing::warn!(%error, "discarding unreadable clipboard change");
                        }
                    }
                })
            },
            std::thread::sleep,
        );
        if let Err(error) = result {
            tracing::error!(%error, "clipboard monitoring stopped");
        }
    };
    (encode, watch)
}

// Reopen the same backend, never replay the current clipboard as a fresh
// event. Exhausted reconnects still close the capture channel for the UI.
fn watch_with_recovery(
    mut run: impl FnMut(&mut bool) -> Result<(), ClipboardError>,
    mut sleep: impl FnMut(Duration),
) -> Result<(), ClipboardError> {
    let mut retries = 0;
    loop {
        let mut received = false;
        let result = run(&mut received);
        if received {
            retries = 0;
        }
        match result {
            Err(
                error @ (ClipboardError::Unavailable
                | ClipboardError::Transfer
                | ClipboardError::Busy),
            ) if retries < 3 => {
                tracing::warn!(%error, "reconnecting clipboard monitor");
                sleep(Duration::from_millis(250 << retries));
                retries += 1;
            }
            other => return other,
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "Capture tests require a writable fixture and delivery of the queued capture"
)]
mod tests {
    use async_channel::Receiver;

    use rstest::rstest;

    use super::*;

    fn encoded_image(seed: u8) -> ClipboardPayload {
        let mut bytes = std::io::Cursor::new(Vec::new());
        make_test_image(seed)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("fixture PNG");
        ClipboardPayload::Image(ClipboardImage::from_bytes(
            clipkit::ImageEncoding::Png,
            bytes.into_inner(),
        ))
    }

    #[test]
    fn test_dispatch_payload_failed_capture_allows_identical_retry() {
        let fixture = CaptureFixture::new();
        fixture.text("retry");
        drop(fixture.rx.try_recv().expect("first capture"));
        fixture.text("retry");
        assert!(fixture.rx.try_recv().is_ok());
    }

    struct CaptureFixture {
        _dir: tempfile::TempDir,
        backend: crate::repository::backend::memory::MemoryBackend,
        repo: crate::repository::ClipboardRepository<
            crate::repository::backend::memory::MemoryBackend,
        >,
        tracker: Arc<Mutex<CopyTracker>>,
        tx: Sender<ClipboardCapture>,
        rx: Receiver<ClipboardCapture>,
        image_tx: Sender<QueuedImage>,
        image_rx: Receiver<QueuedImage>,
    }

    impl CaptureFixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("fixture directory");
            let backend = crate::repository::backend::memory::MemoryBackend::new();
            let repo = crate::repository::ClipboardRepository::from_backend(
                backend.clone(),
                dir.path().join("images"),
            )
            .expect("fixture repository");
            let (tx, rx) = async_channel::bounded(1);
            let (image_tx, image_rx) = async_channel::bounded(1);
            Self {
                _dir: dir,
                backend,
                repo,
                tracker: Arc::default(),
                tx,
                rx,
                image_tx,
                image_rx,
            }
        }

        fn dispatch(&self, payload: ClipboardPayload) {
            dispatch_payload(payload, &self.tx, &self.image_tx, &self.tracker);
        }

        fn decode(&self) -> Option<ImageCapture> {
            self.image_rx
                .try_recv()
                .expect("queued image")
                .decode()
                .expect("valid image")
        }

        fn text(&self, text: &str) {
            self.dispatch(ClipboardPayload::Text(text.into()));
        }
    }

    fn fixture_payload(kind: CaptureFormat) -> ClipboardPayload {
        match kind {
            CaptureFormat::Text => ClipboardPayload::Text("retry".into()),
            CaptureFormat::Files => ClipboardPayload::Files(vec!["/fixture/a".into()]),
            CaptureFormat::RichText => ClipboardPayload::RichText {
                plain_text: "retry".into(),
                html: Some("<b>retry</b>".into()),
                rtf: None,
            },
            CaptureFormat::Image => encoded_image(1),
        }
    }

    #[test]
    fn test_delayed_image_persistence_preserves_capture_order() {
        let fixture = CaptureFixture::new();
        let captured_at = chrono::Local::now();
        let image_captured_at = captured_at - chrono::TimeDelta::milliseconds(10);
        fixture.dispatch(encoded_image(1));
        let mut pending = fixture.image_rx.try_recv().expect("image capture");
        pending.attempt.set_captured_at(image_captured_at);
        fixture.text("copied after image");
        let mut text_capture = fixture.rx.try_recv().expect("text capture");
        text_capture.attempt.set_captured_at(captured_at);
        let text = text_capture
            .persist(&fixture.repo)
            .expect("persist text")
            .expect("text");
        let image = pending
            .decode()
            .expect("decode")
            .expect("still current")
            .encode(|image, hash| PendingImage::encode(image, hash, fixture.repo.images_dir()))
            .expect("encode")
            .persist(&fixture.repo)
            .expect("persist image")
            .expect("image");
        assert!(image.created_at < text.created_at);
        assert_eq!(
            fixture.repo.get_display_records(1).expect("history")[0].id,
            text.id
        );
    }

    #[rstest]
    #[case(false)]
    #[case(true)]
    fn test_dispatch_clear_cancels_queued_text_and_delayed_image(#[case] ordinary_only: bool) {
        let fixture = CaptureFixture::new();
        fixture.dispatch(encoded_image(1));
        let image = fixture.decode().expect("pending image");
        fixture.text("before clear");
        let text = fixture.rx.try_recv().expect("pending text");

        if ordinary_only {
            super::super::clear_tracked_ordinary_history(&fixture.repo, &fixture.tracker)
                .expect("clear ordinary");
        } else {
            super::super::clear_tracked_history(&fixture.repo, &fixture.tracker)
                .expect("clear all");
        }

        text.persist(&fixture.repo).expect("discard stale text");
        image
            .encode(|image, hash| PendingImage::encode(image, hash, fixture.repo.images_dir()))
            .expect("encode delayed image")
            .persist(&fixture.repo)
            .expect("discard stale image");
        assert_eq!(
            fixture.repo.count().expect("count"),
            0,
            "old captures must not restore history"
        );
        assert_eq!(
            std::fs::read_dir(fixture.repo.images_dir())
                .expect("image directory")
                .count(),
            0,
            "discarded images must not leave staged assets"
        );
        fixture.text("before clear");
        fixture
            .rx
            .try_recv()
            .expect("new capture")
            .persist(&fixture.repo)
            .expect("new copy");
        assert_eq!(fixture.repo.count().expect("count"), 1);
    }

    #[rstest]
    #[case(false)]
    #[case(true)]
    fn test_dispatch_delete_cancels_older_matching_capture_only(#[case] already_removed: bool) {
        let fixture = CaptureFixture::new();
        let record = fixture
            .repo
            .save_text("deleted".into())
            .expect("stored record");
        if already_removed {
            fixture.repo.delete(record.id).expect("earlier cleanup");
        }
        fixture.text("deleted");
        let deleted = fixture.rx.try_recv().expect("pending deleted content");
        fixture.text("unrelated");
        let unrelated = fixture.rx.try_recv().expect("pending unrelated content");
        super::super::delete_tracked_record(&fixture.repo, record.id, &fixture.tracker)
            .expect("delete record");

        deleted
            .persist(&fixture.repo)
            .expect("discard stale capture");
        unrelated
            .persist(&fixture.repo)
            .expect("persist unrelated capture");
        assert!(fixture.repo.get_by_id(record.id).expect("lookup").is_none());
        assert_eq!(fixture.repo.count().expect("count"), 1);
        fixture.text("deleted");
        fixture
            .rx
            .try_recv()
            .expect("recaptured")
            .persist(&fixture.repo)
            .expect("new copy");
        assert_eq!(fixture.repo.count().expect("count"), 2);
    }

    #[test]
    fn test_dispatch_failed_clear_preserves_pending_capture_and_dedup() {
        let fixture = CaptureFixture::new();
        fixture.text("kept after failure");
        let capture = fixture.rx.try_recv().expect("pending capture");
        fixture.backend.fail_next_batch();
        assert!(super::super::clear_tracked_history(&fixture.repo, &fixture.tracker).is_err());
        assert!(capture.persist(&fixture.repo).expect("persist").is_some());
        assert_eq!(fixture.repo.count().expect("count"), 1);
        fixture.text("kept after failure");
        assert!(
            fixture.rx.is_empty(),
            "failed clear must preserve deduplication"
        );
    }

    #[test]
    fn test_dispatch_failed_ordinary_clear_cancels_pending_capture_and_allows_retry() {
        let fixture = CaptureFixture::new();
        fixture
            .repo
            .save_text("retry".into())
            .expect("stored record");
        fixture.text("retry");
        let capture = fixture.rx.try_recv().expect("pending capture");
        fixture.backend.fail_next_batch();
        assert!(
            super::super::clear_tracked_ordinary_history(&fixture.repo, &fixture.tracker).is_err()
        );
        assert!(
            capture
                .persist(&fixture.repo)
                .expect("discard stale capture")
                .is_none()
        );
        fixture.text("retry");
        assert!(
            fixture
                .rx
                .try_recv()
                .expect("retry")
                .persist(&fixture.repo)
                .expect("persist")
                .is_some()
        );
    }

    #[rstest]
    #[case(CaptureFormat::Text)]
    #[case(CaptureFormat::Files)]
    #[case(CaptureFormat::RichText)]
    fn test_dispatch_committed_then_deleted_same_content_is_recaptured(
        #[case] kind: CaptureFormat,
    ) {
        let fixture = CaptureFixture::new();
        fixture.dispatch(fixture_payload(kind));
        let record = fixture
            .rx
            .try_recv()
            .expect("capture")
            .persist(&fixture.repo)
            .expect("persist")
            .expect("record");
        fixture.dispatch(fixture_payload(kind));
        assert!(fixture.rx.is_empty(), "committed duplicates are suppressed");
        super::super::delete_tracked_record(&fixture.repo, record.id, &fixture.tracker)
            .expect("delete");
        fixture.dispatch(fixture_payload(kind));
        fixture
            .rx
            .try_recv()
            .expect("recaptured")
            .persist(&fixture.repo)
            .expect("persist retry");
        assert_eq!(fixture.repo.count().expect("count"), 1);
    }

    #[test]
    fn test_dispatch_database_failure_same_content_is_retryable() {
        let fixture = CaptureFixture::new();
        fixture.text("retry");
        fixture.backend.fail_next_batch();
        assert!(
            fixture
                .rx
                .try_recv()
                .expect("capture")
                .persist(&fixture.repo)
                .is_err()
        );
        fixture.text("retry");
        fixture
            .rx
            .try_recv()
            .expect("retry")
            .persist(&fixture.repo)
            .expect("persist retry");
        assert_eq!(fixture.repo.count().expect("count"), 1);
    }

    #[test]
    fn test_dispatch_failed_or_unrelated_deletion_retains_dedup() {
        let fixture = CaptureFixture::new();
        let other = fixture
            .repo
            .save_text("other".into())
            .expect("other record");
        fixture.text("retry");
        let record = fixture
            .rx
            .try_recv()
            .expect("capture")
            .persist(&fixture.repo)
            .expect("persist")
            .expect("record");
        super::super::delete_tracked_record(&fixture.repo, other.id, &fixture.tracker)
            .expect("unrelated deletion");
        fixture.backend.fail_next_batch();
        assert!(
            super::super::delete_tracked_record(&fixture.repo, record.id, &fixture.tracker)
                .is_err()
        );
        fixture.text("retry");
        assert!(fixture.rx.is_empty());
    }

    #[test]
    fn test_dispatch_late_failure_does_not_invalidate_new_generation_of_same_content() {
        let fixture = CaptureFixture::new();
        fixture.text("a");
        let old_a = fixture.rx.try_recv().expect("old a");
        fixture.text("b");
        let b = fixture.rx.try_recv().expect("b");
        fixture.text("a");
        fixture
            .rx
            .try_recv()
            .expect("new a")
            .persist(&fixture.repo)
            .expect("commit new a");
        drop(old_a);
        drop(b);
        fixture.text("a");
        assert!(fixture.rx.is_empty());
    }

    #[rstest]
    #[case(CaptureFormat::Text)]
    #[case(CaptureFormat::Files)]
    #[case(CaptureFormat::RichText)]
    fn test_dispatch_full_channel_allows_retry_after_drain(#[case] kind: CaptureFormat) {
        let fixture = CaptureFixture::new();
        fixture.text("filler");
        fixture.dispatch(fixture_payload(kind));
        drop(fixture.rx.try_recv().expect("drain filler"));
        fixture.dispatch(fixture_payload(kind));
        assert!(fixture.rx.try_recv().is_ok());
    }

    #[test]
    fn test_dispatch_image_database_failure_removes_uncommitted_payloads() {
        let fixture = CaptureFixture::new();
        fixture.dispatch(fixture_payload(CaptureFormat::Image));
        let capture = fixture
            .decode()
            .expect("image capture")
            .encode(|image, hash| PendingImage::encode(image, hash, fixture.repo.images_dir()))
            .expect("encode image");
        fixture.backend.fail_next_batch();
        assert!(capture.persist(&fixture.repo).is_err());
        assert_eq!(fixture.repo.count().expect("count"), 0);
        assert_eq!(
            std::fs::read_dir(fixture.repo.images_dir())
                .expect("read images directory")
                .count(),
            0
        );
        fixture.dispatch(fixture_payload(CaptureFormat::Image));
        assert!(fixture.image_rx.try_recv().is_ok());
    }

    #[rstest]
    #[case(false)]
    #[case(true)]
    fn test_dispatch_abandoned_encoded_image_removes_uncommitted_payloads(
        #[case] delivery_failed: bool,
    ) {
        let fixture = CaptureFixture::new();
        fixture.dispatch(fixture_payload(CaptureFormat::Image));
        let capture = fixture
            .decode()
            .expect("image capture")
            .encode(|image, hash| PendingImage::encode(image, hash, fixture.repo.images_dir()))
            .expect("encode image");
        if delivery_failed {
            fixture.rx.close();
            let result = fixture.tx.try_send(capture);
            assert!(result.is_err());
            drop(result);
        } else {
            drop(capture);
        }
        assert_eq!(
            std::fs::read_dir(fixture.repo.images_dir())
                .expect("read images directory")
                .count(),
            0
        );
    }

    #[test]
    fn test_dispatch_image_encoding_failure_then_delete_allows_retry() {
        let fixture = CaptureFixture::new();
        fixture.dispatch(fixture_payload(CaptureFormat::Image));
        let capture = fixture.decode().expect("image capture");
        assert!(
            capture
                .encode(|_, _| Err(std::io::Error::other("injected encoder failure").into()))
                .is_err()
        );
        fixture.dispatch(fixture_payload(CaptureFormat::Image));
        let capture = fixture.decode().expect("image retry");
        let record = capture
            .encode(|image, hash| PendingImage::encode(image, hash, fixture.repo.images_dir()))
            .expect("encode")
            .persist(&fixture.repo)
            .expect("persist image")
            .expect("record");
        let path = std::path::Path::new(&record.content);
        let thumbnail = crate::repository::assets::thumb_path_for(path);
        assert_eq!(path.parent(), Some(fixture.repo.images_dir()));
        assert!(path.is_file());
        assert!(thumbnail.is_file());
        super::super::delete_tracked_record(&fixture.repo, record.id, &fixture.tracker)
            .expect("delete image");
        assert!(!path.exists());
        assert!(!thumbnail.exists());
        fixture.dispatch(fixture_payload(CaptureFormat::Image));
        assert!(fixture.image_rx.try_recv().is_ok());
    }

    #[test]
    fn test_dispatch_image_overwrite_and_late_failure_preserves_newest_attempt() {
        let fixture = CaptureFixture::new();
        fixture.dispatch(encoded_image(1));
        let encoding = fixture.decode().expect("encoding image");
        fixture.dispatch(encoded_image(2));
        fixture.dispatch(encoded_image(3));
        assert!(
            encoding
                .encode(|_, _| Err(std::io::Error::other("late failure").into()))
                .is_err()
        );
        let newest = fixture.decode().expect("newest image");
        assert_eq!(newest.hash, image_content_hash(&make_test_image(3)));
        fixture.dispatch(encoded_image(3));
        assert!(
            fixture.decode().is_none(),
            "pending identical copy is suppressed"
        );
        drop(newest);
        fixture.dispatch(encoded_image(3));
        assert!(fixture.image_rx.try_recv().is_ok());
    }

    #[test]
    fn test_clear_and_delete_while_image_id_is_unknown_do_not_restore_history() {
        let fixture = CaptureFixture::new();
        fixture.dispatch(encoded_image(1));
        super::super::clear_tracked_history(&fixture.repo, &fixture.tracker).expect("clear");
        assert!(fixture.decode().is_none());
        fixture.dispatch(encoded_image(1));
        let id = image_content_hash(&make_test_image(1));
        super::super::delete_tracked_record(&fixture.repo, id, &fixture.tracker).expect("delete");
        assert!(fixture.decode().is_none());
        fixture.dispatch(encoded_image(1));
        super::super::delete_tracked_record(&fixture.repo, id.wrapping_add(1), &fixture.tracker)
            .expect("delete unrelated");
        assert!(fixture.decode().is_some());
    }

    #[test]
    fn test_late_decoding_does_not_replace_newer_text_identity() {
        let fixture = CaptureFixture::new();
        fixture.dispatch(encoded_image(1));
        fixture.text("later");
        let image = fixture.decode().expect("older image");
        fixture.text("later");
        assert_eq!(fixture.rx.len(), 1);
        let text = fixture.rx.try_recv().expect("pending text");
        fixture.text("later");
        assert!(fixture.rx.is_empty());
        drop((text, image));
    }

    #[test]
    fn test_reconnect_is_bounded_and_resets_after_delivery() {
        let mut calls = 0;
        let mut delays = Vec::new();
        let result = watch_with_recovery(
            |received| {
                calls += 1;
                *received = calls == 3;
                Err(ClipboardError::Unavailable)
            },
            |delay| delays.push(delay.as_millis()),
        );
        assert_eq!(result, Err(ClipboardError::Unavailable));
        assert_eq!(delays, [250, 500, 250, 500, 1000]);
    }

    #[test]
    fn test_dispatch_rich_text_changed_markup_is_recaptured() {
        let fixture = CaptureFixture::new();
        fixture.dispatch(fixture_payload(CaptureFormat::RichText));
        fixture
            .rx
            .try_recv()
            .expect("capture")
            .persist(&fixture.repo)
            .expect("persist");
        fixture.dispatch(ClipboardPayload::RichText {
            plain_text: "retry".into(),
            html: Some("<i>retry</i>".into()),
            rtf: None,
        });
        assert!(fixture.rx.try_recv().is_ok());
    }

    #[test]
    fn test_capture_uses_highest_priority_enabled_representation() {
        let mut reader = FakeReader::plain_text("mixed");
        reader.formats.extend([
            StandardFormat::Files,
            StandardFormat::Html,
            StandardFormat::Image,
        ]);
        reader.files = Ok(Some(vec![PathBuf::from("/fixture/a")]));
        reader.html = Ok(Some("<b>mixed</b>".into()));
        let mut capture = CaptureSettings::default();
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(Some(ClipboardPayload::Files(_)))
        ));
        capture.formats.remove(&CaptureFormat::Files);
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(Some(ClipboardPayload::RichText { .. }))
        ));
        reader.html = Err(ClipboardError::InvalidData);
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(Some(ClipboardPayload::Image(_)))
        ));
        reader.html = Ok(Some("<b>mixed</b>".into()));
        capture.formats.remove(&CaptureFormat::RichText);
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(Some(ClipboardPayload::Image(_)))
        ));
        reader.formats = vec![StandardFormat::Html];
        capture.formats.insert(CaptureFormat::RichText);
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(None)
        ));
    }

    #[test]
    fn test_text_only_capture_skips_other_payloads_and_saves_without_sidecars() {
        let mut reader = FakeReader::plain_text("keep this");
        reader.formats.extend([
            StandardFormat::Files,
            StandardFormat::Html,
            StandardFormat::Rtf,
            StandardFormat::Image,
        ]);
        reader.files = Err(ClipboardError::Transfer);
        reader.html = Err(ClipboardError::Transfer);
        reader.rtf = Err(ClipboardError::Transfer);
        let mut capture = CaptureSettings::default();
        capture.formats = [CaptureFormat::Text].into();
        let payload = detect_clipboard_payload(&mut reader, &capture)
            .expect("disabled formats must not be read")
            .expect("plain text");
        let fixture = CaptureFixture::new();
        fixture.dispatch(payload);
        let record = fixture
            .rx
            .try_recv()
            .expect("capture")
            .persist(&fixture.repo)
            .expect("persist")
            .expect("record");
        assert_eq!(record.content_type, ContentType::Text);
        assert_eq!(record.content, "keep this");
        assert!(record.rich_text_meta.is_none());
        assert!(fixture.image_rx.is_empty());
    }

    #[test]
    fn test_rich_text_only_capture_requires_readable_markup() {
        let mut capture = CaptureSettings::default();
        capture.formats = [CaptureFormat::RichText].into();
        let mut reader = FakeReader::plain_text("mixed");
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(None)
        ));
        reader.formats.push(StandardFormat::Rtf);
        reader.rtf = Err(ClipboardError::InvalidData);
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(None)
        ));
        reader.rtf = Ok(Some("{\\rtf1 mixed}".into()));
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(Some(ClipboardPayload::RichText { plain_text, rtf: Some(_), .. })) if plain_text == "mixed"
        ));
        capture.formats.clear();
        assert!(matches!(
            detect_clipboard_payload(&mut reader, &capture),
            Ok(None)
        ));
    }

    #[test]
    fn test_image_content_hash_when_dimensions_differ_returns_different_hashes() {
        let horizontal = DynamicImage::ImageRgba8(
            image::ImageBuffer::from_raw(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8])
                .expect("valid horizontal image"),
        );
        let vertical = DynamicImage::ImageRgba8(
            image::ImageBuffer::from_raw(1, 2, vec![1, 2, 3, 4, 5, 6, 7, 8])
                .expect("valid vertical image"),
        );

        assert_ne!(
            image_content_hash(&horizontal),
            image_content_hash(&vertical)
        );
    }

    /// Build a tiny `DynamicImage` for tests. Avoids decoding real image data.
    fn make_test_image(seed: u8) -> DynamicImage {
        let buf = image::ImageBuffer::from_pixel(1, 1, image::Rgba([seed, seed, seed, 255]));
        DynamicImage::ImageRgba8(buf)
    }

    #[test]
    fn test_invalid_image_is_rejected_by_worker_without_losing_next_capture() {
        let fixture = CaptureFixture::new();
        fixture.dispatch(ClipboardPayload::Image(ClipboardImage::from_bytes(
            clipkit::ImageEncoding::Png,
            b"invalid image".to_vec(),
        )));
        let queued = fixture
            .image_rx
            .try_recv()
            .expect("callback must not decode");
        assert!(queued.decode().is_err());
        fixture.dispatch(encoded_image(1));
        assert!(fixture.decode().is_some());
    }

    struct FakeReader {
        formats: Vec<StandardFormat>,
        files: Result<Option<Vec<PathBuf>>, ClipboardError>,
        text: Result<Option<String>, ClipboardError>,
        html: Result<Option<String>, ClipboardError>,
        rtf: Result<Option<String>, ClipboardError>,
        image_error: Option<ClipboardError>,
    }

    impl FakeReader {
        fn plain_text(text: &str) -> Self {
            Self {
                formats: vec![StandardFormat::Text],
                files: Ok(None),
                text: Ok(Some(text.to_owned())),
                html: Ok(None),
                rtf: Ok(None),
                image_error: None,
            }
        }
    }

    impl ClipboardReader for FakeReader {
        fn has_format(&self, format: StandardFormat) -> bool {
            self.formats.contains(&format)
        }

        fn files(&mut self) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
            self.files.clone()
        }

        fn text(&mut self) -> Result<Option<String>, ClipboardError> {
            self.text.clone()
        }

        fn html(&mut self) -> Result<Option<String>, ClipboardError> {
            self.html.clone()
        }

        fn rtf(&mut self) -> Result<Option<String>, ClipboardError> {
            self.rtf.clone()
        }

        fn image_with_fallback(&mut self) -> Result<Option<ClipboardImage>, ClipboardError> {
            if let Some(error) = self.image_error {
                return Err(error);
            }
            Ok(Some(ClipboardImage::from_bytes(
                clipkit::ImageEncoding::Png,
                vec![],
            )))
        }
    }

    #[rstest]
    #[case(ClipboardError::InvalidData)]
    #[case(ClipboardError::TooLarge)]
    #[case(ClipboardError::Unsupported)]
    fn test_detect_payload_degrades_malformed_secondary_formats_to_plain_text(
        #[case] error: ClipboardError,
    ) {
        let mut bad_files = FakeReader::plain_text("fallback text");
        bad_files.formats.push(StandardFormat::Files);
        bad_files.files = Err(error);
        assert!(matches!(
            detect_clipboard_payload(&mut bad_files, &CaptureSettings::default()),
            Ok(Some(ClipboardPayload::Text(text))) if text == "fallback text"
        ));

        let mut bad_html = FakeReader::plain_text("html fallback");
        bad_html.formats.push(StandardFormat::Html);
        bad_html.html = Err(error);
        assert!(matches!(
            detect_clipboard_payload(&mut bad_html, &CaptureSettings::default()),
            Ok(Some(ClipboardPayload::Text(text))) if text == "html fallback"
        ));

        let mut bad_rtf = FakeReader::plain_text("rtf fallback");
        bad_rtf.formats.push(StandardFormat::Rtf);
        bad_rtf.rtf = Err(error);
        assert!(matches!(
            detect_clipboard_payload(&mut bad_rtf, &CaptureSettings::default()),
            Ok(Some(ClipboardPayload::Text(text))) if text == "rtf fallback"
        ));

        bad_html.formats.push(StandardFormat::Image);
        bad_html.image_error = Some(error);
        assert!(matches!(
            detect_clipboard_payload(&mut bad_html, &CaptureSettings::default()),
            Ok(Some(ClipboardPayload::Text(text))) if text == "html fallback"
        ));

        let mut bad_html_valid_rtf = FakeReader::plain_text("mixed");
        bad_html_valid_rtf
            .formats
            .extend([StandardFormat::Html, StandardFormat::Rtf]);
        bad_html_valid_rtf.html = Err(error);
        bad_html_valid_rtf.rtf = Ok(Some("{\\rtf1 mixed}".into()));
        assert!(matches!(
            detect_clipboard_payload(&mut bad_html_valid_rtf, &CaptureSettings::default()),
            Ok(Some(ClipboardPayload::RichText {
                plain_text,
                html: None,
                rtf: Some(rtf),
            })) if plain_text == "mixed" && rtf == "{\\rtf1 mixed}"
        ));
    }

    #[test]
    fn test_detect_payload_propagates_selection_change_during_read() {
        let mut files_changed = FakeReader::plain_text("text");
        files_changed.formats.push(StandardFormat::Files);
        files_changed.files = Err(ClipboardError::ChangedDuringRead);
        assert!(matches!(
            detect_clipboard_payload(&mut files_changed, &CaptureSettings::default()),
            Err(ClipboardError::ChangedDuringRead)
        ));

        let mut html_changed = FakeReader::plain_text("text");
        html_changed.formats.push(StandardFormat::Html);
        html_changed.html = Err(ClipboardError::ChangedDuringRead);
        assert!(matches!(
            detect_clipboard_payload(&mut html_changed, &CaptureSettings::default()),
            Err(ClipboardError::ChangedDuringRead)
        ));

        let mut image_changed = FakeReader::plain_text("text");
        image_changed.formats.push(StandardFormat::Image);
        image_changed.image_error = Some(ClipboardError::ChangedDuringRead);
        assert!(matches!(
            detect_clipboard_payload(&mut image_changed, &CaptureSettings::default()),
            Err(ClipboardError::ChangedDuringRead)
        ));

        let mut rtf_changed = FakeReader::plain_text("text");
        rtf_changed.formats.push(StandardFormat::Rtf);
        rtf_changed.rtf = Err(ClipboardError::ChangedDuringRead);
        assert!(matches!(
            detect_clipboard_payload(&mut rtf_changed, &CaptureSettings::default()),
            Err(ClipboardError::ChangedDuringRead)
        ));
    }
}
