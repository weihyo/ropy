use std::str::FromStr;

use gpui_kit::{
    Context, Window,
    component::{WindowExt, notification::Notification},
    prelude::Styled,
    rems,
};
use rust_i18n::t;

use super::{RopyBoard, settings_editor};
use crate::{
    config::{ConfirmMode, Settings},
    gui::settings::GlobalSettings,
};

mod hotkey;
mod layout;
pub(super) mod storage;
mod theme;
mod update;
mod user_themes;

impl RopyBoard {
    fn push_settings_notification(
        window: &mut Window,
        notification: Notification,
        cx: &mut Context<'_, Self>,
    ) {
        window.push_notification(notification.w_auto().max_w(rems(17.5)), cx);
    }

    fn notify_settings_warning(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        message: impl Into<gpui_kit::SharedString>,
    ) {
        Self::push_settings_notification(window, Notification::warning(message.into()), cx);
    }

    fn notify_settings_success(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        message: impl Into<gpui_kit::SharedString>,
    ) {
        Self::push_settings_notification(window, Notification::success(message.into()), cx);
    }

    fn notify_settings_save_failed(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        error_message: &str,
    ) {
        let message = t!("settings_save_failed", error = error_message);
        Self::push_settings_notification(window, Notification::error(message), cx);
    }

    fn persist_settings_update(
        cx: &mut Context<'_, Self>,
        updater: impl FnOnce(&mut Settings),
    ) -> Result<(), String> {
        if GlobalSettings::read(cx, Settings::is_recovery_required) {
            return Err(t!("settings_recovery_required").into_owned());
        }
        GlobalSettings::persist(cx, updater).map_err(|error| {
            tracing::warn!(%error, "failed to save settings");
            error.to_string()
        })
    }

    fn set_language_selection(
        &mut self,
        language_idx: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.settings_editor.selected_language = language_idx;
        self.settings_editor
            .language_select
            .update(cx, |state, cx| {
                state.set_selected_index(
                    Some(gpui_kit::component::IndexPath::default().row(language_idx)),
                    window,
                    cx,
                );
            });
    }

    fn set_layout_selection(
        &mut self,
        layout_idx: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.settings_editor.selected_layout = layout_idx;
        self.sync_layout_select_items(window, cx);
    }

    pub(crate) fn sync_layout_select_items(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        settings_editor::sync_layout_select_items(
            &self.settings_editor.layout_select,
            self.settings_editor.selected_layout,
            window,
            cx,
        );
    }

    pub(crate) fn save_autostart_enabled(
        &mut self,
        next_value: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_value = GlobalSettings::read(cx, |s| s.autostart.enabled);
        if next_value == previous_value {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.autostart.enabled = next_value;
        }) {
            Self::notify_settings_save_failed(window, cx, &error_message);
            return;
        }

        if !crate::demo::active(cx)
            && let Err(error) = Self::sync_autostart_state_for(next_value)
        {
            tracing::warn!(error = ?error, "failed to sync auto-start state");
            if let Err(rollback_error) = Self::persist_settings_update(cx, |settings| {
                settings.autostart.enabled = previous_value;
            }) {
                Self::notify_settings_save_failed(window, cx, &rollback_error);
            }
            self.settings_editor.autostart.enabled =
                GlobalSettings::read(cx, |s| s.autostart.enabled);
            Self::notify_settings_warning(window, cx, t!("settings_autostart_failed"));
            cx.notify();
            return;
        }

        self.settings_editor.autostart.enabled = next_value;
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }

    pub(crate) fn save_confirm_mode(
        &mut self,
        confirm_mode: ConfirmMode,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_mode = GlobalSettings::read(cx, |s| s.confirm.mode);
        if confirm_mode == previous_mode {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.confirm.mode = confirm_mode;
        }) {
            Self::notify_settings_save_failed(window, cx, &error_message);
            return;
        }

        self.set_confirm_mode(confirm_mode, window);
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }

    pub(crate) fn save_hover_preview_enabled(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_value = GlobalSettings::read(cx, |s| s.preview.hover_preview_enabled);
        if enabled == previous_value {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.preview.hover_preview_enabled = enabled;
        }) {
            Self::notify_settings_save_failed(window, cx, &error_message);
            return;
        }

        self.settings_editor.panel_state.hover_preview_enabled = enabled;
        if !enabled {
            self.cancel_hover_preview(cx);
        }
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }

    pub(crate) fn save_space_preview_enabled(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_value = GlobalSettings::read(cx, |s| s.preview.space_preview_enabled);
        if enabled == previous_value {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.preview.space_preview_enabled = enabled;
        }) {
            Self::notify_settings_save_failed(window, cx, &error_message);
            return;
        }

        self.settings_editor.panel_state.space_preview_enabled = enabled;
        if !enabled && self.is_hold_preview_active() {
            self.close_preview(cx);
        }
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }

    pub(super) fn sync_autostart_state_for(
        enabled: bool,
    ) -> Result<(), crate::config::AutoStartError> {
        use crate::constants::APP_NAME;
        let manager = crate::config::AutoStartManager::new(APP_NAME)?;
        manager.sync_state(enabled)?;
        Ok(())
    }

    fn is_valid_hotkey_input(input: &str) -> bool {
        let trimmed = input.trim();
        !trimmed.is_empty() && global_hotkey::hotkey::HotKey::from_str(trimmed).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_valid_hotkey_input_empty_returns_false() {
        assert!(!RopyBoard::is_valid_hotkey_input(""));
    }

    #[test]
    fn test_is_valid_hotkey_input_invalid_format_returns_false() {
        assert!(!RopyBoard::is_valid_hotkey_input("not+a+valid+hotkey"));
    }

    #[test]
    fn test_is_valid_hotkey_input_valid_format_returns_true() {
        assert!(RopyBoard::is_valid_hotkey_input("control+shift+d"));
    }

    #[test]
    fn test_resolve_hotkey_candidate_input_empty_uses_current_when_no_pending_change() {
        let resolved = RopyBoard::resolve_hotkey_candidate_input("", "cmd+shift+c", "cmd+shift+c");

        assert_eq!(resolved, "cmd+shift+c");
    }

    #[test]
    fn test_resolve_hotkey_candidate_input_typed_value_takes_precedence() {
        let resolved =
            RopyBoard::resolve_hotkey_candidate_input("cmd+shift+v", "cmd+shift+c", "cmd+shift+c");

        assert_eq!(resolved, "cmd+shift+v");
    }

    #[test]
    fn test_resolve_hotkey_candidate_input_empty_keeps_pending_clear_candidate() {
        let resolved = RopyBoard::resolve_hotkey_candidate_input("", "", "cmd+shift+c");

        assert_eq!(resolved, "");
    }

    #[test]
    fn test_resolve_hotkey_candidate_input_empty_keeps_recorded_candidate() {
        let resolved = RopyBoard::resolve_hotkey_candidate_input("", "cmd+shift+v", "cmd+shift+c");

        assert_eq!(resolved, "cmd+shift+v");
    }
}
