use std::{collections::BTreeSet, time::Duration};

use gpui_kit::{
    Context, Window,
    component::{WindowExt, notification::Notification},
    prelude::Styled,
    rems,
};
use rust_i18n::t;

use super::{
    ContentFilter, RopyBoard, actions::shortcuts::refresh_history_bindings,
    search::content_filter_cycle, settings_editor,
};
use crate::{
    config::{CaptureFormat, ConfirmMode, Settings, language_id::Language},
    gui::settings::GlobalSettings,
};

mod hotkey;
mod layout;
pub(super) mod storage;
mod theme;
mod update;
mod user_themes;

struct SettingsSavedNotification;

const SETTINGS_SAVED_NOTIFICATION_TIMEOUT: Duration = Duration::from_secs(2);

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
        Self::push_settings_notification(
            window,
            Notification::success(message.into())
                .id::<SettingsSavedNotification>()
                .timeout(Some(SETTINGS_SAVED_NOTIFICATION_TIMEOUT)),
            cx,
        );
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

    pub(crate) fn set_language_selection(
        &self,
        language: &Language,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.settings_editor
            .language_select
            .update(cx, |state, cx| {
                state.set_selected_value(language, window, cx);
            });
    }

    pub(crate) fn sync_layout_select_items(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let selected_layout = GlobalSettings::read(cx, |s| s.layout.mode);
        settings_editor::sync_layout_select_items(
            &self.settings_editor.layout_select,
            selected_layout,
            window,
            cx,
        );
    }

    #[expect(
        clippy::unused_self,
        reason = "Keep method syntax consistent with sibling settings handlers and demo tests"
    )]
    pub(crate) fn save_autostart_enabled(
        &self,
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
            && let Err(error) = GlobalSettings::autostart(cx).set_enabled(next_value)
        {
            tracing::warn!(error = ?error, "failed to sync auto-start state");
            if let Err(rollback_error) = Self::persist_settings_update(cx, |settings| {
                settings.autostart.enabled = previous_value;
            }) {
                Self::notify_settings_save_failed(window, cx, &rollback_error);
            }
            Self::notify_settings_warning(window, cx, t!("settings_autostart_failed"));
            cx.notify();
            return;
        }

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

    pub(crate) fn save_multi_selection_enabled(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if enabled == GlobalSettings::multi_selection_enabled(cx) {
            return;
        }

        if let Err(message) = Self::persist_settings_update(cx, |settings| {
            settings.multi_selection.enabled = enabled;
        }) {
            Self::notify_settings_save_failed(window, cx, &message);
            return;
        }

        if !enabled && self.batch.take().is_some() {
            self.invalidate_copy_confirmation();
        }
        refresh_history_bindings(cx);
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }

    pub(crate) fn save_capture_formats(
        &mut self,
        formats: BTreeSet<CaptureFormat>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if let Err(message) = Self::persist_settings_update(cx, |settings| {
            settings.capture.formats = formats;
        }) {
            Self::notify_settings_save_failed(window, cx, &message);
            return;
        }
        if !content_filter_cycle(cx).contains(&self.filter_state.content_filter) {
            self.filter_state.content_filter = ContentFilter::All;
            self.sync_filtered_records(cx);
        }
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

        if !enabled && self.is_hold_preview_active() {
            self.close_preview(cx);
        }
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }
}
