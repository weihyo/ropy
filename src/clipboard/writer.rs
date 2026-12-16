use std::io::Read as _;

use clipkit::{Clipboard, ClipboardBatch, ClipboardError, WriteError};

use super::{ClipboardBackend, ClipboardWriteError, ClipboardWriteResult, CopyRequest};

/// Own the single writer for the application's lifetime. On X11 it also
/// supplies bytes to other applications after write acknowledgement.
pub(crate) async fn write_clipboard(
    rx: async_channel::Receiver<CopyRequest>,
    backend: ClipboardBackend,
) {
    let mut clipboard = None;
    while let Ok(request) = rx.recv().await {
        let reply = request.completion().cloned();
        if reply.as_ref().is_some_and(async_channel::Sender::is_closed) {
            continue;
        }
        let result = write_request(request, &mut clipboard, &backend, reply.as_ref());
        notify_completion(reply, result);
    }
}

fn write_request(
    request: CopyRequest,
    clipboard: &mut Option<Clipboard>,
    backend: &ClipboardBackend,
    reply: Option<&async_channel::Sender<ClipboardWriteResult>>,
) -> ClipboardWriteResult {
    let mut write = |batch: &ClipboardBatch| {
        if clipboard.is_none() {
            *clipboard = Some(Clipboard::new_with_backend(backend.get()?)?);
        }
        let clipboard = clipboard.as_mut().ok_or(ClipboardError::Unavailable)?;
        let reply = reply.cloned();
        clipboard.write_if(batch, move || reply.is_none_or(|tx| !tx.is_closed()))
    };
    match request {
        CopyRequest::Text { text, .. } => {
            write(&ClipboardBatch::new().text(text)).map_err(clipboard_error)
        }
        CopyRequest::Image { path, .. } => write_image(&path, write),
        CopyRequest::Files { paths, .. } => write_files(&paths, write),
        CopyRequest::RichText {
            plain_text,
            html,
            rtf,
            ..
        } => write_rich_text(plain_text, html, rtf, write),
    }
}

fn clipboard_error(error: impl std::fmt::Display) -> ClipboardWriteError {
    ClipboardWriteError::Clipboard(error.to_string())
}

fn write_image(
    path: &str,
    write: impl FnOnce(&ClipboardBatch) -> Result<(), WriteError>,
) -> ClipboardWriteResult {
    // The original selection can be a small JPEG. Its cached PNG can use the
    // full 256 MiB pixel budget, one filter byte per row (at worst one per
    // pixel for a single column), plus DEFLATE and PNG framing.
    const MAX_CACHED_PNG_BYTES: usize = (2 * 256 + 16) * 1024 * 1024;

    let file = std::fs::File::open(path)?;
    let size = usize::try_from(file.metadata()?.len())
        .ok()
        .filter(|&size| size <= MAX_CACHED_PNG_BYTES)
        .ok_or_else(|| clipboard_error(ClipboardError::TooLarge))?;
    // Detect growth without accepting a truncated prefix or reading the rest.
    let mut png = Vec::with_capacity(size);
    file.take(size as u64 + 1).read_to_end(&mut png)?;
    let batch = ClipboardBatch::new()
        .validated_png_with_limit(png, size)
        .map_err(clipboard_error)?;
    write(&batch).map_err(clipboard_error)
}

fn write_files(
    paths: &[String],
    write: impl FnMut(&ClipboardBatch) -> Result<(), WriteError>,
) -> ClipboardWriteResult {
    if paths.is_empty() {
        return Err(ClipboardWriteError::EmptyFileList);
    }
    let files = || ClipboardBatch::new().files(paths);
    write_with_fallback(&files().text(paths.join("\n")), files, write)
}

fn write_rich_text(
    text: String,
    html: Option<String>,
    rtf: Option<String>,
    write: impl FnMut(&ClipboardBatch) -> Result<(), WriteError>,
) -> ClipboardWriteResult {
    let mut batch = ClipboardBatch::new().text(text.clone());
    if let Some(html) = html {
        batch = batch.html(html);
    }
    if let Some(rtf) = rtf {
        batch = batch.rtf(rtf);
    }
    write_with_fallback(&batch, || ClipboardBatch::new().text(text), write)
}

fn write_with_fallback(
    batch: &ClipboardBatch,
    fallback: impl FnOnce() -> ClipboardBatch,
    mut write: impl FnMut(&ClipboardBatch) -> Result<(), WriteError>,
) -> ClipboardWriteResult {
    match write(batch) {
        Err(WriteError::NotWritten(ClipboardError::UnsupportedCombination)) => write(&fallback()),
        other => other,
    }
    .map_err(clipboard_error)
}

fn notify_completion(
    completion: Option<async_channel::Sender<ClipboardWriteResult>>,
    result: ClipboardWriteResult,
) {
    if let Err(error) = &result {
        tracing::warn!(error = %error, "failed to write clipboard content");
    }
    if let Some(tx) = completion {
        let _ = tx.try_send(result);
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "The writer tests require readable source files in a temporary directory"
)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[rstest::rstest]
    #[case(WriteError::Partial(clipkit::StandardFormat::Html))]
    #[case(WriteError::Unknown)]
    #[case(WriteError::NotWritten(ClipboardError::Busy))]
    #[case(WriteError::NotWritten(ClipboardError::InvalidInput))]
    fn test_failed_write_without_safe_fallback_does_not_retry(#[case] failure: WriteError) {
        let mut calls = 0;
        let mut write = |_: &ClipboardBatch| {
            calls += 1;
            Err(failure)
        };
        assert!(
            write_rich_text(
                "hello".into(),
                Some("<b>hello</b>".into()),
                None,
                &mut write
            )
            .is_err()
        );
        assert!(write_files(&["document".into()], &mut write).is_err());
        assert_eq!(calls, 2);
    }

    #[test]
    fn test_unsupported_combination_retries_once_and_propagates_final_result() {
        let unsupported = Err(WriteError::NotWritten(
            ClipboardError::UnsupportedCombination,
        ));
        let mut results = [unsupported, Ok(())].into_iter();
        assert!(
            write_rich_text("hello".into(), None, Some("rtf".into()), |_| {
                results.next().expect("at most one retry")
            })
            .is_ok()
        );
        let mut results = [
            unsupported,
            Err(WriteError::Partial(clipkit::StandardFormat::Files)),
        ]
        .into_iter();
        assert!(
            write_files(&["report.txt".into()], |_| {
                results.next().expect("at most one retry")
            })
            .is_err()
        );
        assert_eq!(results.len(), 0);
    }

    #[test]
    fn test_write_image_validates_cached_png_before_native_submission() {
        let dir = tempfile::tempdir().expect("image cache");
        let file = dir.path().join("test.png");
        let path = file.to_str().expect("fixture path");
        let mut calls = 0;
        let mut submit = |batch: &ClipboardBatch| {
            calls += 1;
            batch.validate()?;
            Ok(())
        };
        assert_matches!(
            write_image(path, &mut submit),
            Err(ClipboardWriteError::Image(_))
        );
        std::fs::write(&file, b"\x89PNG\r\n\x1a\ncorrupt").expect("truncate cache");
        assert!(write_image(path, &mut submit).is_err());
        image::DynamicImage::new_rgba8(2, 3)
            .save(&file)
            .expect("encode");
        write_image(path, &mut submit).expect("submit cached PNG");
        assert_eq!(calls, 1);
    }

    #[test]
    #[ignore = "allocates a cached PNG larger than the clipboard read budget"]
    fn test_write_image_submits_valid_cached_png_larger_than_read_budget()
    -> Result<(), Box<dyn std::error::Error>> {
        use image::{
            ExtendedColorType, ImageEncoder as _,
            codecs::png::{CompressionType, FilterType, PngEncoder},
        };

        let dir = tempfile::tempdir()?;
        let file = dir.path().join("expanded.png");
        // The pixels fit the decode budget. Scanline and chunk overhead alone
        // push this uncompressed PNG past the external read limit.
        PngEncoder::new_with_quality(
            std::fs::File::create(&file)?,
            CompressionType::Uncompressed,
            FilterType::NoFilter,
        )
        .write_image(
            &vec![0; 4096 * 4096 * 4],
            4096,
            4096,
            ExtendedColorType::Rgba8,
        )?;
        assert!(file.metadata()?.len() > clipkit::MAX_READ_BYTES as u64);
        let mut submitted = false;
        write_image(file.to_str().expect("fixture path"), |batch| {
            batch.validate()?;
            submitted = true;
            Ok(())
        })?;
        assert!(submitted);
        Ok(())
    }

    #[test]
    fn test_abandoned_write_is_discarded_before_opening_the_clipboard() {
        let backend = ClipboardBackend::default();
        let (tx, rx) = async_channel::bounded(1);
        let (reply, completion) = async_channel::bounded(1);
        tx.try_send(CopyRequest::text_with_completion(
            "obsolete\0".into(),
            reply,
        ))
        .expect("enqueue");
        drop(completion);
        drop(tx);
        let mut writer = std::pin::pin!(write_clipboard(rx, backend.clone()));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(writer.as_mut().poll(&mut cx).is_ready());
        assert!(crate::utils::lock_or_recover(&backend.0).is_none());
    }

    #[test]
    fn test_notify_completion_when_sender_exists_sends_result() {
        let (completion_tx, completion_rx) = async_channel::bounded(1);

        notify_completion(Some(completion_tx), Err(ClipboardWriteError::EmptyFileList));

        assert_matches!(
            completion_rx.try_recv(),
            Ok(Err(ClipboardWriteError::EmptyFileList))
        );
    }

    #[test]
    fn test_notify_completion_when_sender_missing_returns_without_panic() {
        notify_completion(None, Ok(()));
    }
}
