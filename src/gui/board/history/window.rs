//! Logical positions outlive the summaries. Both layouts use the same range,
//! and only a newly exposed prefix or suffix is fetched on a normal scroll.

use std::{collections::HashMap, ops::Range, sync::Arc};

use super::{HISTORY_PAGE_SIZE, History, RopyBoard};
use crate::{
    config::LayoutMode,
    repository::{ClipboardRecord, ContentType, deserialize_file_paths, serialize_file_paths},
    utils::write_or_recover,
};

pub(super) const WINDOW: usize = 5 * HISTORY_PAGE_SIZE;
const MARGIN: usize = HISTORY_PAGE_SIZE / 2;

/// Enough information for navigation, layout and protected deletion even if
/// the row was evicted. File names and text belong only to the resident range.
#[derive(Clone, Copy)]
pub(in crate::gui::board) struct HistoryRow {
    pub(in crate::gui::board) id: u64,
    pub(in crate::gui::board) grid_height: f32,
    pub(in crate::gui::board) pinned: bool,
    pub(in crate::gui::board) is_text: bool,
}

pub(super) struct Summary {
    pub(super) record: ClipboardRecord,
    file_count: Option<usize>,
}

impl Summary {
    pub(super) fn new(mut record: ClipboardRecord) -> Self {
        let mut file_count = None;
        record.rich_text_meta = None;
        match record.content_type {
            ContentType::Text | ContentType::RichText => {
                record.content = record.content.trim_start().chars().take(128).collect();
            }
            ContentType::FilePath => {
                let mut paths = deserialize_file_paths(&record.content);
                file_count = Some(paths.len());
                paths.truncate(2);
                record.content = serialize_file_paths(&paths).unwrap_or_default();
            }
            ContentType::Image => {}
        }
        Self { record, file_count }
    }

    pub(super) fn row(&self) -> HistoryRow {
        HistoryRow {
            id: self.record.id,
            grid_height: super::super::records_list::estimated_grid_card_height(&self.record),
            pinned: self.record.pinned,
            is_text: super::super::multi_selection::is_text(&self.record),
        }
    }
}

pub(super) fn around(first: usize, count: usize) -> Range<usize> {
    let start = (first / HISTORY_PAGE_SIZE)
        .saturating_sub(2)
        .saturating_mul(HISTORY_PAGE_SIZE)
        .min(count.saturating_sub(WINDOW));
    start..(start + WINDOW).min(count)
}

impl History {
    pub(super) fn refill_target(&self, first: usize) -> Option<Range<usize>> {
        let count = self.rows.len();
        let near_start = self.cached.start > 0 && first < self.cached.start + MARGIN;
        let near_end = self.cached.end < count && first + MARGIN >= self.cached.end;
        (near_start || near_end).then(|| around(first, count))
    }

    pub(super) fn missing(&self, target: &Range<usize>) -> Range<usize> {
        if target.start < self.cached.start {
            target.start..target.end.min(self.cached.start)
        } else {
            target.start.max(self.cached.end)..target.end
        }
    }
}

impl RopyBoard {
    /// Reuse the overlapping rows without cloning their strings. There is only
    /// one missing interval: the cache moves left, right, or is replaced.
    pub(super) fn install_window(&mut self, target: Range<usize>, added: Vec<Summary>) {
        let old = &self.history.cached;
        let overlap = target.start.max(old.start)..target.end.min(old.end);
        debug_assert_eq!(overlap.len() + added.len(), target.len());
        let mut counts = HashMap::new();
        let mut records = Vec::with_capacity(target.len());
        let mut previous = write_or_recover(&self.records);
        let added = added.into_iter().map(|row| {
            if let Some(count) = row.file_count {
                counts.insert(row.record.id, count);
            }
            row.record
        });
        if overlap.is_empty() {
            records.extend(added);
        } else {
            let kept = previous.drain(overlap.start - old.start..overlap.end - old.start);
            if target.start < old.start {
                records.extend(added.chain(kept));
            } else {
                records.extend(kept.chain(added));
            }
            for record in &records {
                if let Some(&count) = self.history.file_counts.get(&record.id) {
                    counts.entry(record.id).or_insert(count);
                }
            }
        }
        *previous = records;
        drop(previous);
        self.history.file_counts = Arc::new(counts);
        self.history.cached = target;
    }

    pub(super) fn refill_window(&mut self, target: Range<usize>, added: Vec<Summary>) {
        if self.layout_mode == LayoutMode::List {
            let missing = self.history.missing(&target);
            // Placeholders are shorter than most real rows. Keep a jump to
            // the bottom anchored there when replacing them.
            let tail_visible = missing.end == self.history.rows.len()
                && self
                    .list_state
                    .bounds_for_item(missing.end - 1)
                    .is_some_and(|b| {
                        b.bottom() <= self.list_state.viewport_bounds().bottom() + gpui_kit::px(1.)
                    });
            self.list_state.remeasure_items(missing);
            if tail_visible {
                self.list_state.scroll_to_end();
            }
        }
        self.install_window(target, added);
    }
}
