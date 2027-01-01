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
    #[error("history changed during preparation")]
    Stale,
    #[error(transparent)]
    Read(#[from] RepositoryError),
}

fn append_text(
    text: &mut String,
    record: &ClipboardRecord,
    first: bool,
) -> Result<(), PrepareError> {
    if !is_text(record) {
        return Err(PrepareError::Unavailable);
    }
    if text.len() + usize::from(!first) + record.content.len() > clipkit::MAX_READ_BYTES {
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
        let mut text = String::new();
        match self {
            Self::Single(source) => {
                let record = source.load()?.ok_or(PrepareError::Unavailable)?;
                return build_copy_request_for_record(&record, format, completion)
                    .ok_or(PrepareError::Unavailable);
            }
            Self::Stored(repo, ids) => {
                let version = repo.history_version();
                // Bound temporary storage even when many large records are selected.
                for chunk in ids.chunks(4) {
                    let rows = repo
                        .history_rows_by_id(
                            version,
                            chunk,
                            || completion.is_closed(),
                            std::convert::identity,
                        )?
                        .ok_or_else(|| {
                            if repo.history_version() == version {
                                PrepareError::Unavailable
                            } else {
                                PrepareError::Stale
                            }
                        })?;
                    for record in rows {
                        append_text(&mut text, &record, record.id == ids[0])?;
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
                    append_text(&mut text, record, id == ids[0])?;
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
                    window.push_notification(Notification::error(message), cx);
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
