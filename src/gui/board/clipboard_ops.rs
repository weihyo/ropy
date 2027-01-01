use std::{future::poll_fn, pin::pin, sync::Arc, task::Poll, time::Duration};

use gpui_kit::{
    AppContext, BackgroundExecutor, Context, ReadGlobal, Window,
    component::{WindowExt, notification::Notification},
};
use rust_i18n::t;

use super::{RopyBoard, history::RecordSource, multi_selection::is_text};
use crate::{
    clipboard::{ClipboardWriteResult, CopyRequest},
    config::ConfirmMode,
    gui::{SharedRecords, paste, repository::GlobalRepository},
    repository::{
        ClipboardRecord, ClipboardRepository, ContentType,
        assets::{load_rich_text_html, load_rich_text_rtf},
        deserialize_file_paths,
        errors::RepositoryError,
    },
    utils::read_or_recover,
};

const CLIPBOARD_WRITE_COMPLETION_TIMEOUT_MS: u64 = 500;

struct BatchConfirmNotification;

enum CopySource {
    Single(RecordSource),
    Stored(Arc<ClipboardRepository>, Arc<Vec<u64>>),
    Supplied(SharedRecords, Arc<Vec<u64>>),
}

#[derive(Debug, thiserror::Error)]
enum PrepareError {
    #[error("record unavailable")]
    Unavailable,
    #[error("combined text exceeds the clipboard read budget")]
    TooLarge,
    #[error(transparent)]
    Read(#[from] RepositoryError),
}

fn append_text_with_limit(
    text: &mut String,
    record: &ClipboardRecord,
    first: bool,
    limit: usize,
) -> Result<(), PrepareError> {
    if !is_text(record) {
        return Err(PrepareError::Unavailable);
    }
    let next_len = text
        .len()
        .saturating_add(usize::from(!first))
        .saturating_add(record.content.len());
    if next_len > limit {
        return Err(PrepareError::TooLarge);
    }
    if !first {
        text.push('\n');
    }
    text.push_str(&record.content);
    Ok(())
}

impl CopySource {
    fn prepare(
        self,
        format: ConfirmFormat,
        completion: async_channel::Sender<ClipboardWriteResult>,
    ) -> Result<CopyRequest, PrepareError> {
        self.prepare_with_limit(format, completion, clipkit::MAX_READ_BYTES)
    }

    fn prepare_with_limit(
        self,
        format: ConfirmFormat,
        completion: async_channel::Sender<ClipboardWriteResult>,
        limit: usize,
    ) -> Result<CopyRequest, PrepareError> {
        let mut text = String::new();
        match self {
            Self::Single(source) => {
                let record = source.load()?.ok_or(PrepareError::Unavailable)?;
                return build_copy_request_for_record(&record, format, completion)
                    .ok_or(PrepareError::Unavailable);
            }
            Self::Stored(repo, ids) => {
                // Bound temporary storage even when many large records are selected.
                for chunk in ids.chunks(4) {
                    let rows = repo
                        .get_records_by_id(chunk, || completion.is_closed())?
                        .ok_or(PrepareError::Unavailable)?;
                    for record in rows {
                        append_text_with_limit(&mut text, &record, record.id == ids[0], limit)?;
                    }
                }
            }
            Self::Supplied(records, ids) => {
                let records = read_or_recover(&records);
                for &id in ids.iter() {
                    let record = records
                        .iter()
                        .find(|row| row.id == id)
                        .ok_or(PrepareError::Unavailable)?;
                    append_text_with_limit(&mut text, record, id == ids[0], limit)?;
                }
                drop(records);
            }
        }
        Ok(CopyRequest::text_with_completion(text, completion))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::gui::board) enum ConfirmFormat {
    #[default]
    Default,
    PlainText,
}

pub(in crate::gui::board) fn build_copy_request_for_record(
    record: &ClipboardRecord,
    confirm_format: ConfirmFormat,
    completion: async_channel::Sender<ClipboardWriteResult>,
) -> Option<CopyRequest> {
    match record.content_type {
        ContentType::Text => Some(CopyRequest::text_with_completion(
            record.content.clone(),
            completion,
        )),
        ContentType::Image => Some(CopyRequest::image_with_completion(
            record.content.clone(),
            completion,
        )),
        ContentType::FilePath => {
            let paths = deserialize_file_paths(&record.content);
            if paths.is_empty() {
                None
            } else {
                Some(CopyRequest::files_with_completion(paths, completion))
            }
        }
        ContentType::RichText if confirm_format == ConfirmFormat::PlainText => Some(
            CopyRequest::text_with_completion(record.content.clone(), completion),
        ),
        ContentType::RichText => {
            let (html, rtf) = record
                .rich_text_meta
                .as_ref()
                .map_or_default(|meta| (load_rich_text_html(meta), load_rich_text_rtf(meta)));

            Some(CopyRequest::rich_text_with_completion(
                record.content.clone(),
                html,
                rtf,
                completion,
            ))
        }
    }
}

pub(in crate::gui::board) async fn wait_for_clipboard_write(
    rx: &async_channel::Receiver<ClipboardWriteResult>,
    executor: &BackgroundExecutor,
) -> bool {
    let mut result = pin!(rx.recv());
    let mut timeout =
        pin!(executor.timer(Duration::from_millis(CLIPBOARD_WRITE_COMPLETION_TIMEOUT_MS)));
    poll_fn(|cx| {
        if let Poll::Ready(result) = result.as_mut().poll(cx) {
            return Poll::Ready(match result {
                Ok(Ok(())) => true,
                error => {
                    tracing::warn!(?error, "clipboard write failed");
                    false
                }
            });
        }
        if timeout.as_mut().poll(cx).is_ready() {
            rx.close();
            tracing::warn!("timed out waiting for clipboard write completion");
            return Poll::Ready(false);
        }
        Poll::Pending
    })
    .await
}

impl RopyBoard {
    /// Release this popup's confirmation state without accepting its old result.
    pub(super) fn invalidate_copy_confirmation(&mut self) {
        if let Some(reply) = self.pending_write.take().and_then(|weak| weak.upgrade()) {
            reply.close();
        }
        self.copy_generation = self.copy_generation.wrapping_add(1);
        self.copy_in_progress = false;
    }

    /// Confirm selection: copy record to clipboard and hide.
    /// The clipboard listener will re-capture the copy event and the
    /// repository layer handles deduplication via content hash upsert.
    pub(crate) fn confirm_record(
        &mut self,
        window: &Window,
        cx: &mut Context<'_, Self>,
        index: usize,
    ) {
        self.confirm_record_with_format(window, cx, index, ConfirmFormat::Default);
    }

    pub(crate) fn confirm_record_as_plain_text(
        &mut self,
        window: &Window,
        cx: &mut Context<'_, Self>,
        index: usize,
    ) {
        self.confirm_record_with_format(window, cx, index, ConfirmFormat::PlainText);
    }

    fn finish_copy(&mut self, mode: ConfirmMode, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.batch = None;
        self.dismiss_preview(cx);
        // A simulated acknowledgement must never trigger a native paste.
        if crate::demo::active(cx) {
            return;
        }
        match mode {
            ConfirmMode::CopyToClipboard => self.hide_history(window, cx, self.pinned),
            ConfirmMode::PasteImmediately => {
                self.hide_history(window, cx, false);
                let executor = cx.background_executor().clone();
                cx.background_spawn(async move {
                    // Give the previous application a brief moment to regain focus after the popup hides.
                    executor.timer(paste::paste_delay()).await;
                    if let Err(error) = paste::trigger_paste() {
                        tracing::warn!(error = %error, "failed to trigger immediate paste");
                    }
                })
                .detach();
            }
        }
    }

    fn copy_source(&self, index: usize, cx: &Context<'_, Self>) -> Option<(u64, CopySource)> {
        if let Some(ids) = &self.batch {
            let &id = ids.first()?;
            let source = if ids.len() == 1 {
                CopySource::Single(self.record_source(id, cx)?)
            } else if self.history.stored() {
                CopySource::Stored(GlobalRepository::global(cx).cloned()?, ids.clone())
            } else {
                CopySource::Supplied(self.records.clone(), ids.clone())
            };
            return Some((id, source));
        }
        let id = self.filtered_record_id_at(index)?;
        Some((id, CopySource::Single(self.record_source(id, cx)?)))
    }

    fn confirm_record_with_format(
        &mut self,
        window: &Window,
        cx: &mut Context<'_, Self>,
        index: usize,
        confirm_format: ConfirmFormat,
    ) {
        if self.copy_in_progress {
            return;
        }
        let Some((id, source)) = self.copy_source(index, cx) else {
            return;
        };
        self.copy_in_progress = true;
        self.copy_generation = self.copy_generation.wrapping_add(1);
        let generation = self.copy_generation;
        let mode = self.confirm_mode;
        let copy_tx = self.copy_tx.clone();
        let (completion_tx, completion) = async_channel::bounded(1);
        self.pending_write = Some(completion.downgrade());
        let request =
            cx.background_spawn(async move { source.prepare(confirm_format, completion_tx) });
        cx.spawn_in(window, async move |this, cx| {
            let prepared = request.await;
            let Ok(true) = this.update_in(cx, |board, window, cx| {
                if board.copy_generation != generation {
                    return false;
                }
                if board.active_panel != super::ActivePanel::ClipboardList
                    || board.ui_state.any_overlay_visible()
                    || (board.batch.is_none() && board.filtered_index_for_record_id(id).is_none())
                {
                    board.invalidate_copy_confirmation();
                    cx.notify();
                    return false;
                }
                if let Err(error) = &prepared {
                    board.invalidate_copy_confirmation();
                    let message = match error {
                        PrepareError::TooLarge => t!("batch_too_large"),
                        PrepareError::Unavailable if board.batch.is_some() => {
                            board.batch = Some(Arc::default());
                            t!("batch_unavailable")
                        }
                        _ => t!("clipboard_write_unconfirmed"),
                    };
                    if !matches!(error, PrepareError::TooLarge) {
                        board.reload_history(cx);
                    }
                    let notification = Notification::error(message);
                    let notification = if board.batch.is_some() {
                        notification.id::<BatchConfirmNotification>()
                    } else {
                        notification
                    };
                    window.push_notification(notification, cx);
                    cx.notify();
                    return false;
                }
                true
            }) else {
                return;
            };
            let Ok(request) = prepared else {
                return;
            };
            let success = if copy_tx.try_send(request).is_err() {
                tracing::warn!("failed to send clipboard write request");
                false
            } else {
                wait_for_clipboard_write(&completion, cx.background_executor()).await
            };
            let _ = this.update_in(cx, |this, window, cx| {
                // A reopened board may already own a different copy request.
                if this.copy_generation != generation {
                    return;
                }
                this.copy_in_progress = false;
                this.pending_write = None;
                cx.notify();
                // A dismissed/reopened board must not hide or paste on a stale completion.
                if this.active_panel != super::ActivePanel::ClipboardList
                    || this.ui_state.any_overlay_visible()
                {
                    return;
                }
                if !success {
                    window.push_notification(
                        Notification::error(t!("clipboard_write_unconfirmed")),
                        cx,
                    );
                    return;
                }
                this.finish_copy(mode, window, cx);
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test fixtures must create repositories and channels before asserting behavior"
    )]

    use super::*;

    fn text_record(id: u64, content: &str, content_type: ContentType) -> ClipboardRecord {
        ClipboardRecord::new(id, content.into(), chrono::Local::now(), content_type)
    }

    #[test]
    fn test_batch_prepare_enforces_byte_limit_including_line_breaks() {
        let records = Arc::new(std::sync::RwLock::new(vec![
            text_record(1, "abc", ContentType::Text),
            text_record(2, "def", ContentType::RichText),
            text_record(3, "/tmp/a.png", ContentType::Image),
        ]));
        let (tx, _rx) = async_channel::bounded(1);
        let exact = CopySource::Supplied(records.clone(), Arc::new(vec![1, 2]))
            .prepare_with_limit(ConfirmFormat::Default, tx, 7)
            .unwrap();
        assert!(matches!(exact, CopyRequest::Text { text, .. } if text == "abc\ndef"));

        let (tx, _rx) = async_channel::bounded(1);
        let too_large = CopySource::Supplied(records.clone(), Arc::new(vec![1, 2]))
            .prepare_with_limit(ConfirmFormat::Default, tx, 6);
        assert!(matches!(too_large, Err(PrepareError::TooLarge)));

        let (tx, _rx) = async_channel::bounded(1);
        let non_text = CopySource::Supplied(records, Arc::new(vec![1, 3])).prepare_with_limit(
            ConfirmFormat::Default,
            tx,
            100,
        );
        assert!(matches!(non_text, Err(PrepareError::Unavailable)));
    }

    #[test]
    fn test_batch_prepare_stored_reads_chunks_even_after_unrelated_writes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Arc::new(
            ClipboardRepository::open(&dir.path().join("db.redb"), dir.path().join("images"))
                .unwrap(),
        );
        let ids: Vec<_> = (0..5)
            .map(|i| repo.save_text(format!("item {i}")).unwrap().id)
            .collect();
        let selected = Arc::new(vec![ids[4], ids[0], ids[2], ids[1], ids[3]]);
        // Mutating history_version with an unrelated write must not break batch copy.
        let extra = repo.save_text("unrelated".into()).unwrap().id;
        repo.toggle_pin(extra).unwrap();

        let (tx, _rx) = async_channel::bounded(1);
        let request = CopySource::Stored(repo.clone(), selected.clone())
            .prepare_with_limit(ConfirmFormat::Default, tx, clipkit::MAX_READ_BYTES)
            .unwrap();
        assert!(matches!(
            request,
            CopyRequest::Text { text, .. }
                if text == "item 4\nitem 0\nitem 2\nitem 1\nitem 3"
        ));

        repo.delete(ids[3]).unwrap();
        let (tx, _rx) = async_channel::bounded(1);
        let missing = CopySource::Stored(repo, selected).prepare_with_limit(
            ConfirmFormat::Default,
            tx,
            clipkit::MAX_READ_BYTES,
        );
        assert!(matches!(missing, Err(PrepareError::Unavailable)));
    }
}
