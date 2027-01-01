use std::sync::Arc;

use gpui_kit::{
    Context, Window,
    component::{WindowExt, notification::Notification},
};
use rust_i18n::t;

use super::RopyBoard;
use crate::{
    gui::settings::GlobalSettings,
    repository::{ClipboardRecord, ContentType},
    utils::read_or_recover,
};

struct BatchTextOnlyNotification;

pub(super) const fn is_text(record: &ClipboardRecord) -> bool {
    matches!(
        record.content_type,
        ContentType::Text | ContentType::RichText
    )
}

impl RopyBoard {
    pub(super) fn start_batch(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.copy_in_progress || !GlobalSettings::multi_selection_enabled(cx) {
            return;
        }
        self.batch = Some(Arc::default());
        self.dismiss_preview(cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn cancel_batch(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.invalidate_copy_confirmation();
        self.batch = None;
        self.dismiss_preview(cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn toggle_batch_record(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.copy_in_progress || !GlobalSettings::multi_selection_enabled(cx) {
            return;
        }
        let Some(id) = self.filtered_record_id_at(index) else {
            return;
        };
        let eligible = if self.history.stored() {
            self.history.rows.get(index).is_some_and(|row| row.is_text)
        } else {
            self.supplied_indices.get(index).is_some_and(|&record_ix| {
                read_or_recover(&self.records)
                    .get(record_ix)
                    .is_some_and(is_text)
            })
        };
        if !eligible {
            window.push_notification(
                Notification::info(t!("batch_text_only")).id::<BatchTextOnlyNotification>(),
                cx,
            );
            return;
        }
        self.history.cancel_advance();
        self.selected_index = index;
        self.dismiss_preview(cx);
        let ids = Arc::make_mut(self.batch.get_or_insert_default());
        if let Some(position) = ids.iter().position(|&selected| selected == id) {
            ids.remove(position);
        } else {
            ids.push(id);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }
}
