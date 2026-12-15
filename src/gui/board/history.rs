//! The board owns a single result stream for both layouts. Retention and mutations
//! may outlive a read; changing the query never cancels those writes.

mod window;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    sync::{Arc, Weak},
};

use gpui_kit::{AppContext, Context, ListOffset, ReadGlobal, Task, Window, px};

pub(super) use window::HistoryRow;
use window::Summary;

use super::{ActivePanel, RopyBoard};
use crate::{
    config::LayoutMode,
    gui::repository::GlobalRepository,
    repository::{
        ClipboardRecord, ClipboardRepository, HISTORY_PAGE_SIZE, HistoryCursor, HistoryQuery,
        errors::RepositoryError,
    },
    utils::{read_or_recover, write_or_recover},
};

#[derive(Default)]
enum Load {
    #[default]
    Idle,
    WaitingForWrite,
    Reading {
        _task: Task<()>,
        refill: Option<Range<usize>>,
    },
    RefillFailed(Range<usize>),
}

#[derive(Default)]
pub(super) struct History {
    generation: Arc<()>,
    version: Option<u64>,
    pub(super) rows: Arc<Vec<HistoryRow>>,
    pub(super) cached: Range<usize>,
    next: Option<HistoryCursor>,
    load: Load,
    // A failed stream stays paused while already known IDs can still be read.
    page_failed: bool,
    preferred: Option<u64>,
    advance_from: Option<u64>,
    at_end: bool,
    pub(super) reveal_after_layout: bool,
    pub(super) file_counts: Arc<HashMap<u64, usize>>,
}

impl History {
    pub(super) const fn stored(&self) -> bool {
        self.version.is_some()
    }

    pub(super) fn invalidate(&mut self) {
        self.generation = Arc::default();
        self.next = None;
        self.load = Load::WaitingForWrite;
        self.page_failed = false;
        self.advance_from = None;
        self.at_end = false;
    }

    pub(super) const fn failed(&self) -> bool {
        self.page_failed || matches!(self.load, Load::RefillFailed(_))
    }

    pub(super) const fn show_loading(&self, empty: bool) -> bool {
        (empty || self.at_end) && matches!(self.load, Load::Reading { .. } | Load::WaitingForWrite)
    }

    pub(super) const fn cancel_advance(&mut self) {
        self.advance_from = None;
    }
}

#[derive(Default)]
struct Results {
    rows: Vec<HistoryRow>,
    summaries: Vec<Summary>,
    favorites: HashSet<u64>,
    next: Option<HistoryCursor>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Anchors {
    selected: Option<u64>,
    top: Option<u64>,
    first: usize,
    visible: usize,
    deepest: usize,
}

impl Anchors {
    fn observe(&mut self, rows: &[HistoryRow]) {
        for row in rows {
            if self.selected == Some(row.id) {
                self.selected = None;
            }
            if self.top == Some(row.id) {
                self.top = None;
            }
            // A reset with only the top row loaded would clamp the viewport
            // upward if it straddles a page boundary.
            if self.top.is_none() {
                self.visible = self.visible.saturating_sub(1);
            }
        }
    }

    const fn missing(self) -> bool {
        self.selected.is_some() || self.top.is_some() || self.visible > 0
    }
}

struct Page {
    anchors: Anchors,
    through: usize,
    previous: Option<(u64, Arc<Vec<HistoryRow>>)>,
}

enum Request {
    Page(Page),
    Refill { target: Range<usize>, ids: Vec<u64> },
}

struct Read {
    query: HistoryQuery,
    cursor: Option<HistoryCursor>,
    version: u64,
    generation: Weak<()>,
    request: Request,
}

impl Read {
    fn run(&self, repo: &ClipboardRepository) -> Result<Option<Results>, RepositoryError> {
        let cancelled =
            || self.generation.strong_count() == 0 || repo.history_version() != self.version;
        match &self.request {
            Request::Refill { ids, .. } => Ok(repo
                .history_rows_by_id(self.version, ids, cancelled, Summary::new)?
                .map(|summaries| Results {
                    summaries,
                    ..Results::default()
                })),
            Request::Page(page) => page.run(repo, &self.query, self.cursor.clone(), cancelled),
        }
    }
}

impl Page {
    fn run(
        &self,
        repo: &ClipboardRepository,
        query: &HistoryQuery,
        cursor: Option<HistoryCursor>,
        cancelled: impl Fn() -> bool + Copy,
    ) -> Result<Option<Results>, RepositoryError> {
        let mut results = Results {
            next: cursor,
            ..Results::default()
        };
        let mut pending = self.anchors;
        let mut checked_missing = false;
        let mut known = None;
        // A trim may move the tail above the old viewport. Keep the most
        // recent window up to the requested end, not a fixed starting offset.
        let mut summaries = VecDeque::with_capacity(self.through.min(window::WINDOW));
        loop {
            if cancelled() {
                return Ok(None);
            }
            let offset = results.rows.len();
            let cached = if let Some((version, previous)) = &self.previous
                && let Some(cursor) = results.next.as_ref()
                && (offset >= self.through
                    || offset + HISTORY_PAGE_SIZE + window::WINDOW <= self.anchors.first)
            {
                let index = known.get_or_insert_with(|| {
                    previous
                        .iter()
                        .map(|row| (row.id, *row))
                        .collect::<HashMap<_, _>>()
                });
                repo.history_cached_page(*version, cursor, |id| index.get(&id).copied())?
            } else {
                None
            };
            let page = if let Some(page) = cached {
                if offset < self.through {
                    summaries.clear();
                }
                page
            } else {
                let mut ix = offset;
                let page =
                    repo.history_page_with(query, results.next.as_ref(), cancelled, |record| {
                        let summary = Summary::new(record);
                        let row = summary.row();
                        if ix < self.through {
                            if summaries.len() == window::WINDOW {
                                summaries.pop_front();
                            }
                            summaries.push_back(summary);
                        }
                        ix += 1;
                        row
                    })?;
                let Some(page) = page else {
                    return Ok(None);
                };
                page
            };
            pending.observe(&page.records);
            results.favorites.extend(page.favorite_ids);
            results.rows.extend(page.records);
            results.next = page.next;
            // Only live anchors determine the read depth, never the old length.
            // An unpinned row can move much farther than a page. Check unresolved
            // IDs once before scanning further, so deletion doesn't scan the DB.
            if results.next.is_some()
                && pending.missing()
                && !checked_missing
                && results.rows.len() > self.anchors.deepest + HISTORY_PAGE_SIZE
            {
                checked_missing = true;
                for id in [&mut pending.selected, &mut pending.top] {
                    if let Some(value) = *id
                        && !repo.history_matches_id(query, value)?
                    {
                        *id = None;
                    }
                }
            }
            if results.next.is_none() || !pending.missing() {
                break;
            }
        }
        results.summaries = summaries.into();
        Ok(Some(results))
    }
}

/// Only explicitly supplied fixtures (e.g. promotional captures) have full
/// records in memory. A repository projection must never become a copy source.
pub(super) enum RecordSource {
    Stored(Arc<ClipboardRepository>, u64),
    Supplied(ClipboardRecord),
}

impl RecordSource {
    pub(super) fn load(self) -> Result<Option<ClipboardRecord>, RepositoryError> {
        match self {
            Self::Stored(repo, id) => repo.get_by_id(id),
            Self::Supplied(record) => Ok(Some(record)),
        }
    }
}

impl RopyBoard {
    pub(super) fn record_source(&self, id: u64, cx: &Context<'_, Self>) -> Option<RecordSource> {
        if self.history.version.is_some() {
            Some(RecordSource::Stored(
                GlobalRepository::global(cx).cloned()?,
                id,
            ))
        } else {
            read_or_recover(&self.records)
                .iter()
                .find(|r| r.id == id)
                .cloned()
                .map(RecordSource::Supplied)
        }
    }

    fn history_query(&self, cx: &Context<'_, Self>) -> HistoryQuery {
        let filter = self.filter_state;
        HistoryQuery::new(
            self.search_input.read(cx).value().to_string(),
            filter.content_filter,
            filter.search_options,
            filter.favorites_only,
        )
    }

    pub(super) fn change_history_query(&mut self, cx: &mut Context<'_, Self>) {
        self.history.preferred = self
            .filtered_record_id_at(self.selected_index)
            .or(self.history.preferred);
        self.invalidate_copy_confirmation();
        self.dismiss_preview(cx);
        self.history.invalidate();
        self.clear_history_rows();
        self.reload_history(cx);
    }

    fn clear_history_rows(&mut self) {
        self.selected_index = 0;
        self.supplied_indices = Arc::default();
        self.favorite_ids = Arc::default();
        self.history.file_counts = Arc::default();
        self.history.rows = Arc::default();
        self.history.cached = 0..0;
        *write_or_recover(&self.records) = Vec::new();
        self.list_state.reset(0);
        self.grid_scroll_handle
            .set_offset(gpui_kit::Point::default());
        self.grid_layout.clear();
    }

    pub(super) fn resume_history(&mut self, cx: &Context<'_, Self>) {
        self.activated = true;
        self.history.preferred = None;
        // A capture or trim while hidden can change the first row. Never
        // expose or confirm that stale row while validating the new page.
        if let Some(version) = self.history.version
            && GlobalRepository::global(cx)
                .get()
                .is_some_and(|repo| repo.history_version() != version)
        {
            self.clear_history_rows();
        }
        self.reload_history(cx);
    }

    pub(super) fn reload_history(&mut self, cx: &Context<'_, Self>) {
        if !self.activated
            || GlobalRepository::global(cx).get().is_none()
            || self.is_history_mutation_running()
            || self.history_refresh_task.is_some()
        {
            return;
        }
        self.history.invalidate();
        self.read_history(None, cx);
    }

    pub(super) fn retry_history(&mut self, cx: &mut Context<'_, Self>) {
        let refill = match &self.history.load {
            Load::RefillFailed(target) => Some(target.clone()),
            Load::Idle if self.history.page_failed => {
                self.history.page_failed = false;
                None
            }
            _ => return,
        };
        self.read_history(refill, cx);
        cx.notify();
    }

    fn refresh_anchors(&self) -> Anchors {
        let len = self.filtered_record_len();
        if len == 0 || self.history.next.is_some() {
            return Anchors::default();
        }
        let anchor = self.history_anchor();
        let first = anchor.item_ix.min(len - 1);
        Anchors {
            selected: self.filtered_record_id_at(self.selected_index),
            top: if first == 0 && anchor.offset_in_item == px(0.) {
                None
            } else {
                self.filtered_record_id_at(first)
            },
            first,
            visible: match self.layout_mode {
                LayoutMode::List => self.visible_list_rows(first),
                LayoutMode::Grid => {
                    let bottom = self.grid_scroll_handle.bounds().size.height
                        - self.grid_scroll_handle.offset().y;
                    self.grid_item_layout()
                        .bounds
                        .partition_point(|b| b.top() < bottom)
                        .saturating_sub(first)
                }
            },
            deepest: first.max(self.selected_index),
        }
    }

    fn page_request(&self) -> Request {
        let anchors = self.refresh_anchors();
        let through = window::around(anchors.first, anchors.deepest + 1 + HISTORY_PAGE_SIZE).end;
        let previous = self
            .history
            .version
            .filter(|_| anchors.deepest >= window::WINDOW)
            .map(|version| (version, self.history.rows.clone()));
        Request::Page(Page {
            anchors,
            through,
            previous,
        })
    }

    fn read_history(&mut self, mut refill: Option<Range<usize>>, cx: &Context<'_, Self>) {
        let Some(repo) = GlobalRepository::global(cx).cloned() else {
            return;
        };
        let version = repo.history_version();
        if (refill.is_some() || self.history.next.is_some())
            && self.history.version != Some(version)
        {
            self.history.invalidate();
            refill = None;
        }
        let request = Read {
            query: self.history_query(cx),
            cursor: self.history.next.clone(),
            generation: Arc::downgrade(&self.history.generation),
            version,
            request: match &refill {
                Some(target) => Request::Refill {
                    target: target.clone(),
                    ids: self.history.rows[self.history.missing(target)]
                        .iter()
                        .map(|row| row.id)
                        .collect(),
                },
                None => self.page_request(),
            },
        };
        let read = cx.background_spawn(async move {
            let result = request.run(&repo);
            (request, result, repo)
        });
        let task = cx.spawn(async move |board, cx| {
            let (request, result, repo) = read.await;
            let _ = board.update(cx, |board, cx| {
                if request.generation.strong_count() == 0
                    || request.cursor != board.history.next
                    || request.query != board.history_query(cx)
                {
                    return;
                }
                if repo.history_version() != request.version {
                    board.reload_history(cx);
                    return;
                }
                match result {
                    Ok(Some(results)) => match request.request {
                        Request::Refill { target, .. } => {
                            board.history.load = Load::Idle;
                            board.refill_window(target, results.summaries);
                        }
                        Request::Page(page) => {
                            let mut live = board.refresh_anchors();
                            if live != page.anchors && results.next.is_some() {
                                live.observe(&results.rows);
                                if live.missing() {
                                    // Navigation overtook the read. Keep the old snapshot
                                    // until the new one covers the actual selection.
                                    board.read_history(None, cx);
                                    return;
                                }
                            }
                            board.apply_history(results, request.version, page.through);
                        }
                    },
                    Ok(None) => board.reload_history(cx),
                    Err(error) => {
                        tracing::warn!(%error, "failed to read clipboard history");
                        board.history.load = match request.request {
                            Request::Refill { target, .. } => Load::RefillFailed(target),
                            Request::Page(_) => {
                                board.history.page_failed = true;
                                Load::Idle
                            }
                        };
                    }
                }
                cx.notify();
            });
        });
        self.history.load = Load::Reading {
            _task: task,
            refill,
        };
    }

    fn apply_history(&mut self, results: Results, version: u64, through: usize) {
        let old_len = self.filtered_record_len();
        let append = self.history.next.is_some();
        self.history.load = Load::Idle;
        self.history.next = results.next;
        self.history.at_end = false;
        let extra = results.rows.len();
        if append {
            Arc::make_mut(&mut self.history.rows).extend(results.rows);
            Arc::make_mut(&mut self.favorite_ids).extend(results.favorites);
            if self.history.cached.end == old_len && extra != 0 {
                let end = old_len + extra;
                let start = self
                    .history
                    .cached
                    .start
                    .max(end.saturating_sub(window::WINDOW));
                self.install_window(start..end, results.summaries);
            }
            if self.layout_mode == LayoutMode::List {
                self.list_state.splice(old_len..old_len, extra);
            }
            if let Some(id) = self.history.advance_from.take()
                && self.filtered_record_id_at(self.selected_index) == Some(id)
                && extra > 0
            {
                self.selected_index += 1;
                self.reveal_selected_record();
            }
            return;
        }
        let mut anchor = self.history_anchor();
        let positions: HashMap<_, _> = results
            .rows
            .iter()
            .enumerate()
            .map(|(ix, r)| (r.id, ix))
            .collect();
        // Resolve against the selection and viewport at completion, not at dispatch.
        let restore = |ix: usize| {
            (ix..old_len)
                .chain((0..ix.min(old_len)).rev())
                .find_map(|i| {
                    self.filtered_record_id_at(i)
                        .and_then(|id| positions.get(&id).copied())
                })
                .unwrap_or_default()
        };
        let selected = self
            .history
            .preferred
            .and_then(|id| positions.get(&id).copied())
            .unwrap_or_else(|| restore(self.selected_index));
        if anchor.item_ix > 0 || anchor.offset_in_item > px(0.) {
            anchor.item_ix = restore(anchor.item_ix);
        }
        self.selected_index = selected;
        self.history.preferred = None;
        self.history.version = Some(version);
        self.history.rows = Arc::new(results.rows);
        self.history.cached = 0..0;
        let end = through.min(extra);
        self.install_window(end - results.summaries.len()..end, results.summaries);
        self.favorite_ids = Arc::new(results.favorites);
        self.supplied_indices = Arc::default();
        self.grid_layout.clear();
        self.ui_state.deletion = super::DeletionState::Idle;
        self.list_state.reset(self.visible_list_len(extra));
        if old_len == 0 {
            self.reveal_selected_record();
        } else {
            self.restore_history_anchor(anchor);
        }
    }

    fn history_anchor(&self) -> ListOffset {
        if self.layout_mode == LayoutMode::List {
            return self.list_state.logical_scroll_top();
        }
        let layout = self.grid_item_layout();
        let y = -self.grid_scroll_handle.offset().y;
        let item_ix = layout.first_visible(y);
        let offset_in_item = layout.bounds.get(item_ix).map_or_default(|b| y - b.top());
        ListOffset {
            item_ix,
            offset_in_item,
        }
    }

    fn restore_history_anchor(&self, anchor: ListOffset) {
        if self.layout_mode == LayoutMode::List {
            self.list_state.scroll_to(anchor);
        } else {
            let layout = self.grid_item_layout();
            if let Some(bounds) = layout.bounds.get(anchor.item_ix) {
                self.grid_scroll_handle.set_offset(gpui_kit::point(
                    px(0.),
                    -(bounds.top() + anchor.offset_in_item),
                ));
            }
        }
    }

    pub(super) fn advance_history(&mut self, cx: &mut Context<'_, Self>) {
        if self.history.next.is_some() && !self.history.failed() {
            self.history.advance_from = self.filtered_record_id_at(self.selected_index);
            self.prefetch_history(self.selected_index, true, true, cx);
        }
    }

    pub(super) fn prefetch_history(
        &mut self,
        first: usize,
        near: bool,
        end: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.activated
            || self.active_panel != ActivePanel::ClipboardList
            || !self.history.stored()
        {
            return;
        }
        let was_loading = self.history.show_loading(false);
        if let Load::Reading {
            refill: Some(range),
            ..
        } = &self.history.load
            && !range.contains(&first)
        {
            // A scrollbar jump supersedes the pending refill, not the search cursor.
            self.history.generation = Arc::default();
            self.history.load = Load::Idle;
        }
        let missing = !self.history.cached.contains(&first);
        self.history.at_end = missing || (end && self.history.next.is_some());
        if matches!(self.history.load, Load::Idle) {
            if let Some(target) = self.history.refill_target(first)
                && (!self.history.page_failed || self.history.next.is_some())
            {
                self.read_history(Some(target), cx);
            } else if !self.history.page_failed
                && (near || self.history.advance_from.is_some())
                && self.history.next.is_some()
            {
                self.read_history(None, cx);
            }
        }
        if was_loading != self.history.show_loading(false) {
            cx.notify();
        }
    }

    pub(super) fn hide_history(
        &mut self,
        window: &mut Window,
        cx: &Context<'_, Self>,
        pinned: bool,
    ) {
        if pinned || crate::demo::active(cx) {
            return;
        }
        self.suspend_history();
        crate::gui::hide_window(window, cx, false);
    }

    pub(in crate::gui) fn suspend_history(&mut self) {
        self.activated = false;
        self.history.invalidate();
        self.history.preferred = None;
        self.history.reveal_after_layout = false;
        self.grid_scroll_handle
            .set_offset(gpui_kit::Point::default());
        self.grid_layout.clear();
        if self.history.version.is_some() {
            if self.history.cached.start != 0 {
                self.clear_history_rows();
                return;
            }
            let len = self.history.rows.len().min(HISTORY_PAGE_SIZE);
            self.history.rows = Arc::new(self.history.rows[..len].to_vec());
            self.install_window(0..len, Vec::new());
            self.favorite_ids = Arc::new(
                self.history
                    .rows
                    .iter()
                    .map(|row| row.id)
                    .filter(|id| self.favorite_ids.contains(id))
                    .collect(),
            );
            self.list_state.reset(self.visible_list_len(len));
            self.selected_index = 0;
        }
    }
}
