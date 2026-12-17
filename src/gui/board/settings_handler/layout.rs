//! Layout-mode selection handler.

use gpui_kit::{Context, Window};
use rust_i18n::t;

use super::RopyBoard;
use crate::{config::LayoutMode, gui::settings::GlobalSettings};

impl RopyBoard {
    pub(crate) fn save_selected_layout(
        &mut self,
        next_layout: LayoutMode,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_layout = GlobalSettings::read(cx, |s| s.layout.mode);
        if next_layout == previous_layout {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.layout.mode = next_layout;
        }) {
            self.sync_layout_select_items(window, cx);
            Self::notify_settings_save_failed(window, cx, &error_message);
            cx.notify();
            return;
        }

        self.layout_mode = next_layout;
        self.list_state.reset(self.filtered_record_len());
        self.history.reveal_after_layout = next_layout == LayoutMode::Grid;
        self.reveal_selected_record();
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }
}
