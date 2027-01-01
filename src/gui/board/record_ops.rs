use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui_kit::{AppContext, Context, ReadGlobal, Task};

use super::{
    RopyBoard,
    filtering::{
        ClearConfirmAction, FilteredRecordsUpdate, filter_and_sort_record_indices,
        plan_filtered_records_sync,
    },
    search::ContentFilter,
};

use crate::{
    clipboard::{
        CopyTracker, clear_tracked_history, clear_tracked_ordinary_history, delete_tracked_record,
    },
    gui::{repository::GlobalRepository, settings::GlobalSettings},
    repository::{ClipboardRepository, errors::RepositoryError},
    utils::{lock_or_recover, read_or_recover, write_or_recover},
};

const TOGGLE_PROGRESS_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryMutation {
    ClearAll,
    ClearOrdinary,
    Delete(u64),
    ToggleFavorite(u64),
    TogglePin(u64),
}

#[derive(Clone, Copy)]
enum CommittedChange {
    Removal,
    Favorite(u64, bool),
    Pin(u64, bool),
}

#[derive(Default)]
pub(super) enum HistoryMutationState {
    #[default]
    Idle,
    DelayingProgress {
        _delay: Task<()>,
    },
    ShowingProgress(HistoryMutation),
    Failed(HistoryMutation),
}

impl HistoryMutationState {
    pub(super) fn start(operation: HistoryMutation, cx: &Context<'_, RopyBoard>) -> Self {
        if !operation.is_toggle() {
            return Self::ShowingProgress(operation);
        }
        // Block duplicate writes immediately without dimming the list for quick toggles.
        // Completing the write replaces this state, cancelling the delay.
        let delay = cx.spawn(async move |board, cx| {
            cx.background_executor().timer(TOGGLE_PROGRESS_DELAY).await;
            let _ = board.update(cx, |board, cx| {
                board.history_mutation = Self::ShowingProgress(operation);
                cx.notify();
            });
        });
        Self::DelayingProgress { _delay: delay }
    }

    const fn is_running(&self) -> bool {
        matches!(
            self,
            Self::DelayingProgress { .. } | Self::ShowingProgress(_)
        )
    }

    pub(super) const fn progress(&self) -> Option<HistoryMutation> {
        match self {
            Self::ShowingProgress(operation) => Some(*operation),
            _ => None,
        }
    }
}

impl HistoryMutation {
    pub(super) const fn is_toggle(self) -> bool {
        matches!(self, Self::ToggleFavorite(_) | Self::TogglePin(_))
    }

    pub(super) fn error_message(self) -> gpui_kit::SharedString {
        match self {
            Self::ClearAll | Self::ClearOrdinary => rust_i18n::t!("history_clear_failed"),
            Self::Delete(_) => rust_i18n::t!("history_delete_failed"),
            Self::ToggleFavorite(_) => rust_i18n::t!("history_favorite_failed"),
            Self::TogglePin(_) => rust_i18n::t!("history_pin_failed"),
        }
        .into()
    }

    fn run(
        self,
        repo: &ClipboardRepository,
        tracker: &Mutex<CopyTracker>,
    ) -> Result<CommittedChange, RepositoryError> {
        match self {
            Self::ClearAll => {
                clear_tracked_history(repo, tracker)?;
            }
            Self::ClearOrdinary => {
                clear_tracked_ordinary_history(repo, tracker)?;
            }
            Self::Delete(id) => {
                delete_tracked_record(repo, id, tracker)?;
            }
            Self::ToggleFavorite(id) => {
                return Ok(CommittedChange::Favorite(id, repo.toggle_favorite(id)?));
            }
            Self::TogglePin(id) => {
                return Ok(CommittedChange::Pin(id, repo.toggle_pin_and_get(id)?));
            }
        }
        Ok(CommittedChange::Removal)
    }
}

/// Serialize cleanup/query work without holding request state during I/O.
#[derive(Debug, Default)]
pub(super) struct HistoryRefresh {
    request: Mutex<HistoryRequest>,
    operation: Mutex<()>,
}

#[derive(Debug, Default)]
struct HistoryRequest {
    revision: u64,
    trim_to_limit: bool,
}

impl HistoryRefresh {
    fn next_revision(&self) -> u64 {
        self.request(false)
    }

    fn request(&self, trim_to_limit: bool) -> u64 {
        // A coalesced notification must not downgrade a storage-settings trim.
        let mut request = lock_or_recover(&self.request);
        request.trim_to_limit |= trim_to_limit;
        request.revision = request.revision.wrapping_add(1);
        request.revision
    }

    fn is_current(&self, revision: u64) -> bool {
        lock_or_recover(&self.request).revision == revision
    }

    fn run<T>(&self, revision: u64, operation: impl FnOnce(bool) -> T) -> Option<T> {
        let _operation = lock_or_recover(&self.operation);
        let trim_to_limit = {
            let mut request = lock_or_recover(&self.request);
            if request.revision != revision {
                return None;
            }
            std::mem::take(&mut request.trim_to_limit)
        };
        Some(operation(trim_to_limit))
    }
}

impl RopyBoard {
    pub(crate) fn sync_filtered_records(&mut self, cx: &mut Context<'_, Self>) {
        self.sync_filtered_records_internal(cx, false);
    }

    pub(crate) fn sync_filtered_records_and_reveal(&mut self, cx: &mut Context<'_, Self>) {
        self.sync_filtered_records_internal(cx, true);
    }

    fn sync_filtered_records_internal(
        &mut self,
        cx: &mut Context<'_, Self>,
        reveal_selection: bool,
    ) {
        if let Some(ids) = &mut self.batch {
            *ids = Arc::default();
        }
        if GlobalRepository::global(cx).get().is_some() {
            self.change_history_query(cx);
            return;
        }
        // Injected, non-repository boards already contain their complete data set.
        if self.batch.is_some() {
            self.invalidate_copy_confirmation();
        }
        let query = self.search_input.read(cx).value().to_string();
        let next_indices = self.get_supplied_indices(&query);
        let plan = plan_filtered_records_sync(
            self.supplied_indices.as_ref(),
            next_indices,
            self.selected_index,
        );
        let next_len = plan.indices.len();

        self.supplied_indices = Arc::new(plan.indices);
        self.selected_index = plan.selected_index;

        match plan.list_update {
            FilteredRecordsUpdate::None => {}
            FilteredRecordsUpdate::Reset => {
                self.list_state.reset(next_len);
            }
        }

        if reveal_selection {
            self.reveal_selected_record();
        }
    }

    pub(crate) fn refresh_records_from_repository(&mut self, cx: &Context<'_, Self>) {
        self.refresh_history(cx, false);
    }

    pub(super) fn refresh_history(&mut self, cx: &Context<'_, Self>, trim_to_limit: bool) {
        let Some(repo) = GlobalRepository::global(cx).cloned() else {
            return;
        };
        self.history.invalidate();
        let revision = self.history_refresh.request(trim_to_limit);
        if self.is_history_mutation_running() {
            // Keep pending trims, but never apply a snapshot from before the mutation.
            return;
        }
        let history_refresh = self.history_refresh.clone();
        let (max_storage, recovery_required) = GlobalSettings::read(cx, |settings| {
            (
                settings.storage.max_storage_records,
                settings.is_recovery_required(),
            )
        });
        let query = cx.background_spawn(async move {
            history_refresh.run(revision, |trim_to_limit| {
                // Recovery defaults are not the user's retention policy.
                if !recovery_required {
                    let cleanup = if trim_to_limit {
                        repo.cleanup_old_records(max_storage)
                    } else {
                        repo.cleanup_old_records_if_needed(max_storage)
                    };
                    if let Err(error) = cleanup {
                        tracing::warn!(%error, "failed to cleanup old clipboard records");
                    }
                }
            })
        });
        self.history_refresh_task = Some(cx.spawn(async move |board, cx| {
            let Some(()) = query.await else {
                return;
            };
            let _ = board.update(cx, |board, cx| {
                if !board.history_refresh.is_current(revision) {
                    return;
                }
                board.history_refresh_task = None;
                if board.activated {
                    board.reload_history(cx);
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) const fn is_history_mutation_running(&self) -> bool {
        self.history_mutation.is_running()
    }

    fn mutate_history(&mut self, operation: HistoryMutation, cx: &mut Context<'_, Self>) {
        if self.is_history_mutation_running() {
            return;
        }
        let Some(repo) = GlobalRepository::global(cx).cloned() else {
            self.history_mutation = HistoryMutationState::Failed(operation);
            cx.notify();
            return;
        };
        self.history_mutation = HistoryMutationState::start(operation, cx);
        self.history.invalidate();
        self.invalidate_copy_confirmation();
        self.dismiss_preview(cx);
        self.history_refresh.next_revision();
        self.history_refresh_task = None;
        let tracker = self.last_copy.clone();
        let task = cx.background_spawn(async move { operation.run(&repo, &tracker) });
        // A submitted storage operation must finish even when its popup is closed.
        // Only its UI completion depends on the weak owner still being alive.
        cx.spawn(async move |board, cx| {
            let result = task.await;
            let _ = board.update(cx, |board, cx| {
                board.history_mutation = match result {
                    Ok(change) => {
                        board.apply_committed_change(change);
                        HistoryMutationState::Idle
                    }
                    Err(error) => {
                        tracing::warn!(%error, ?operation, "history operation failed");
                        HistoryMutationState::Failed(operation)
                    }
                };
                // Ordinary cleanup can commit some deletions before failing.
                // Refresh on both outcomes to reconcile the actual stored state.
                board.refresh_records_from_repository(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // Rows stay interactive during refresh and after a failed read. Publish
    // deletion protection before admitting the next keyboard or mouse action.
    fn apply_committed_change(&mut self, change: CommittedChange) {
        match change {
            CommittedChange::Removal => {}
            CommittedChange::Favorite(id, favorite) => {
                let favorites = Arc::make_mut(&mut self.favorite_ids);
                if favorite {
                    favorites.insert(id);
                } else {
                    favorites.remove(&id);
                }
            }
            CommittedChange::Pin(id, pinned) => {
                if let Some(row) = Arc::make_mut(&mut self.history.rows)
                    .iter_mut()
                    .find(|row| row.id == id)
                {
                    row.pinned = pinned;
                }
                if let Some(record) = write_or_recover(&self.records)
                    .iter_mut()
                    .find(|record| record.id == id)
                {
                    record.pinned = pinned;
                }
            }
        }
    }

    pub(crate) fn clear_history(&mut self, cx: &mut Context<'_, Self>) {
        self.mutate_history(HistoryMutation::ClearAll, cx);
    }

    pub(crate) fn clear_ordinary_history(&mut self, cx: &mut Context<'_, Self>) {
        self.mutate_history(HistoryMutation::ClearOrdinary, cx);
    }

    pub(in crate::gui) fn open_clear_confirm(
        &mut self,
        action: ClearConfirmAction,
        window: &mut gpui_kit::Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.is_history_mutation_running() {
            return;
        }
        self.dismiss_preview(cx);
        self.clear_confirm_action = action;
        let dialog_id = super::clear_confirm::open(action, window, cx);
        self.ui_state.clear_confirm = crate::gui::board::ClearConfirmState::Visible(dialog_id);
        cx.notify();
    }

    pub(crate) fn confirm_clear_action(&mut self, cx: &mut Context<'_, Self>) {
        match self.clear_confirm_action {
            ClearConfirmAction::AllHistory => self.clear_history(cx),
            ClearConfirmAction::OrdinaryRecords => self.clear_ordinary_history(cx),
        }
    }

    pub(crate) fn delete_record(&mut self, id: u64, cx: &mut Context<'_, Self>) {
        self.mutate_history(HistoryMutation::Delete(id), cx);
    }

    /// Returns true if the record is pinned or favorited (i.e. non-ordinary).
    fn is_record_special(&self, id: u64) -> bool {
        if self.favorite_ids.contains(&id) {
            return true;
        }
        if self.history.stored() {
            return self
                .history
                .rows
                .iter()
                .any(|row| row.id == id && row.pinned);
        }
        read_or_recover(&self.records)
            .iter()
            .any(|r| r.id == id && r.pinned)
    }

    /// Requests deletion of a record. If the record is non-ordinary (pinned or
    /// favorited), a confirmation dialog is shown first.
    /// Returns `true` when a confirmation dialog was shown (deletion deferred).
    pub(crate) fn request_delete_record(
        &mut self,
        id: u64,
        window: &mut gpui_kit::Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if self.is_history_mutation_running() {
            return false;
        }
        if self.is_record_special(id) {
            self.dismiss_preview(cx);
            self.pending_delete_id = Some(id);
            let dialog_id = super::delete_confirm::open(window, cx);
            self.ui_state.delete_confirm =
                crate::gui::board::DeleteConfirmState::Visible(dialog_id);
            cx.notify();
            true
        } else {
            self.delete_record(id, cx);
            false
        }
    }

    /// Confirms and executes the pending single-record deletion.
    pub(crate) fn confirm_pending_delete(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(id) = self.pending_delete_id.take() {
            self.delete_record(id, cx);
            self.reveal_selected_record();
        }
        self.ui_state.delete_confirm = crate::gui::board::DeleteConfirmState::Hidden;
        // Return focus before the dialog exit transition blurs: if opened from
        // the deleted row's button, that handle is about to leave the tree.
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Cancels the pending single-record delete confirmation.
    pub(crate) fn cancel_pending_delete(&mut self, cx: &mut Context<'_, Self>) {
        self.pending_delete_id = None;
        self.ui_state.delete_confirm = crate::gui::board::DeleteConfirmState::Hidden;
        cx.notify();
    }

    pub(crate) fn toggle_record_favorite(&mut self, id: u64, cx: &mut Context<'_, Self>) {
        self.mutate_history(HistoryMutation::ToggleFavorite(id), cx);
    }

    pub(crate) fn toggle_record_pin(&mut self, id: u64, cx: &mut Context<'_, Self>) {
        self.mutate_history(HistoryMutation::TogglePin(id), cx);
    }

    /// Click-to-toggle behavior: re-clicking the active filter clears it
    /// (back to `All`) so the same button serves as both apply and reset.
    pub(crate) fn toggle_content_filter(&mut self, target: ContentFilter) {
        if self.filter_state.content_filter == target {
            self.filter_state.content_filter = ContentFilter::All;
        } else {
            self.filter_state.content_filter = target;
        }
    }

    /// Favorites toggle is intentionally orthogonal to the content filter
    /// so users can scope to e.g. "favorited images only".
    pub(crate) const fn toggle_favorites_only(&mut self) {
        self.filter_state.favorites_only.toggle();
    }

    pub(crate) const fn toggle_case_sensitive_search(&mut self) {
        self.filter_state.search_options.case_sensitive.toggle();
    }

    pub(crate) const fn toggle_whole_word_search(&mut self) {
        self.filter_state.search_options.whole_word.toggle();
    }

    pub(super) fn get_supplied_indices(&self, query: &str) -> Vec<usize> {
        let records = read_or_recover(&self.records);
        filter_and_sort_record_indices(
            &records,
            query,
            self.filter_state.content_filter,
            self.filter_state.search_options,
            &self.favorite_ids,
            self.filter_state.favorites_only,
        )
    }

    pub(crate) fn filtered_record_len(&self) -> usize {
        if self.history.stored() {
            self.history.rows.len()
        } else {
            self.supplied_indices.len()
        }
    }

    pub(crate) fn filtered_record_id_at(&self, index: usize) -> Option<u64> {
        if self.history.stored() {
            return self.history.rows.get(index).map(|row| row.id);
        }
        let &ix = self.supplied_indices.get(index)?;
        read_or_recover(&self.records)
            .get(ix)
            .map(|record| record.id)
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::HistoryRefresh;

    #[test]
    fn test_history_refresh_request_during_io_keeps_new_trim_pending() {
        let refresh = HistoryRefresh::default();
        let old = refresh.request(true);
        let latest = refresh.run(old, |trim| {
            assert!(trim);
            refresh.request(true)
        });
        let latest = latest.unwrap_or_default();
        assert_eq!(refresh.run(latest, |trim| trim), Some(true));
        assert_eq!(
            refresh.run(refresh.request(false), |trim| trim),
            Some(false)
        );
    }

    #[test]
    fn test_history_refresh_superseded_cleanup_is_skipped_before_execution() {
        let refresh = HistoryRefresh::default();
        let old = refresh.next_revision();
        let latest = refresh.next_revision();
        let cleaned = std::cell::Cell::new(false);
        assert!(refresh.run(old, |_| cleaned.set(true)).is_none());
        assert!(!cleaned.get(), "obsolete limits must not delete history");
        assert!(refresh.run(latest, |_| cleaned.set(true)).is_some());
        assert!(cleaned.get());
    }
}
