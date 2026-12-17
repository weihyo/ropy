//! Hotkey-related settings handlers for [`RopyBoard`].
//!
//! Owns the "activation key" recording/validation flow and the
//! `save_hotkey` path. Shared notification and persistence helpers live
//! in the parent module.

use std::str::FromStr;

use gpui_kit::{AppContext, Context, Window};
use rust_i18n::t;

use super::RopyBoard;
use crate::{
    config::Settings,
    gui::{
        hotkey::{HotkeyUpdateError, request_hotkey_update},
        settings::GlobalSettings,
    },
};

impl RopyBoard {
    fn is_valid_hotkey_input(input: &str) -> bool {
        let trimmed = input.trim();
        !trimmed.is_empty() && global_hotkey::hotkey::HotKey::from_str(trimmed).is_ok()
    }

    pub(crate) fn hotkey_placeholder_text(hotkey: &str) -> gpui_kit::SharedString {
        if hotkey.trim().is_empty() {
            t!("settings_hotkey_empty").into()
        } else {
            hotkey.trim().to_owned().into()
        }
    }

    fn resolve_hotkey_candidate_input(
        input: &str,
        pending_hotkey: &str,
        current_hotkey: &str,
    ) -> String {
        let trimmed_input = input.trim();
        if !trimmed_input.is_empty() {
            return trimmed_input.to_string();
        }

        if pending_hotkey.trim() != current_hotkey.trim() {
            return pending_hotkey.trim().to_string();
        }

        current_hotkey.trim().to_string()
    }

    pub(crate) fn refresh_activation_key_placeholder(
        &self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let current_hotkey = GlobalSettings::read(cx, |s| s.hotkey.activation_key.clone());
        let placeholder = Self::hotkey_placeholder_text(&current_hotkey);

        self.settings_editor
            .settings_activation_key_input
            .update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx);
            });
    }

    pub(crate) fn sync_activation_key_input(
        &self,
        value: &str,
        placeholder_hotkey: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let next_value = value.to_string();
        let placeholder = Self::hotkey_placeholder_text(placeholder_hotkey);

        self.settings_editor
            .settings_activation_key_input
            .update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx);
                input.set_value(next_value, window, cx);
            });
    }

    pub(crate) fn sync_activation_key_input_from_candidate(
        &self,
        candidate: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let current_hotkey = GlobalSettings::read(cx, |s| s.hotkey.activation_key.clone());
        let value = if candidate.trim() == current_hotkey.trim() {
            ""
        } else {
            candidate.trim()
        };

        self.sync_activation_key_input(value, candidate, window, cx);
    }

    pub(crate) fn resolve_activation_key_input(&self, cx: &Context<'_, Self>) -> String {
        let current_hotkey = GlobalSettings::read(cx, |s| s.hotkey.activation_key.clone());
        let input_value = self
            .settings_editor
            .settings_activation_key_input
            .read(cx)
            .value()
            .to_string();

        Self::resolve_hotkey_candidate_input(
            &input_value,
            &self.settings_editor.pending_hotkey,
            &current_hotkey,
        )
    }

    pub(crate) fn has_pending_hotkey(&self, cx: &Context<'_, Self>) -> bool {
        let current_hotkey = GlobalSettings::read(cx, |s| s.hotkey.activation_key.clone());
        let candidate_hotkey = self.resolve_activation_key_input(cx);

        candidate_hotkey != current_hotkey
    }

    fn reconcile_saved_hotkey(
        &mut self,
        activation_key: &str,
        previous_hotkey: &str,
        cx: &Context<'_, Self>,
    ) -> bool {
        // Persistence already published the new live hotkey. Resolve
        // against the old value to detect edits made while waiting.
        let input = self
            .settings_editor
            .settings_activation_key_input
            .read(cx)
            .value();
        let candidate = Self::resolve_hotkey_candidate_input(
            &input,
            &self.settings_editor.pending_hotkey,
            previous_hotkey,
        );
        let clear_input = !self.settings_editor.hotkey.recording && candidate == activation_key;
        if clear_input {
            activation_key.clone_into(&mut self.settings_editor.pending_hotkey);
            activation_key.clone_into(&mut self.settings_editor.hotkey_before_recording);
        } else if self.settings_editor.pending_hotkey == previous_hotkey {
            activation_key.clone_into(&mut self.settings_editor.pending_hotkey);
            if !self.settings_editor.hotkey.recording
                && self.settings_editor.hotkey_before_recording == previous_hotkey
            {
                activation_key.clone_into(&mut self.settings_editor.hotkey_before_recording);
            }
        }
        clear_input
    }

    fn finish_hotkey_save_ui(
        &self,
        succeeded: bool,
        activation_key: &str,
        clear_input: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if succeeded {
            if clear_input {
                self.sync_activation_key_input("", activation_key, window, cx);
            } else {
                self.refresh_activation_key_placeholder(window, cx);
            }
            Self::notify_settings_success(window, cx, t!("settings_save_success"));
        } else {
            Self::notify_settings_warning(window, cx, t!("settings_hotkey_update_failed"));
        }
        cx.notify();
    }

    pub(crate) fn save_hotkey(&mut self, cx: &mut Context<'_, Self>, window: &mut Window) {
        if GlobalSettings::read(cx, Settings::is_recovery_required) {
            Self::notify_settings_warning(window, cx, t!("settings_recovery_required"));
            return;
        }
        let activation_key = self.resolve_activation_key_input(cx);

        if !activation_key.is_empty() && !Self::is_valid_hotkey_input(&activation_key) {
            Self::notify_settings_warning(window, cx, t!("settings_hotkey_invalid_warning"));
            return;
        }

        if self.settings_editor.hotkey.saving {
            return;
        }
        let response = self
            .hotkey_tx
            .as_ref()
            .ok_or(HotkeyUpdateError::Disconnected)
            .and_then(|tx| request_hotkey_update(tx, activation_key.clone()));
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                Self::notify_hotkey_update_failed(&error, window, cx);
                return;
            }
        };
        let origin_window = window.window_handle();
        let previous_hotkey =
            GlobalSettings::read(cx, |settings| settings.hotkey.activation_key.clone());
        self.settings_editor.hotkey.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = response
                .recv()
                .await
                .unwrap_or(Err(HotkeyUpdateError::Disconnected));
            if let Err(error) = &result {
                tracing::warn!(%error, "hotkey update failed");
            }
            let succeeded = result.is_ok();
            // The board outlives its native popup; release the guard and
            // reconcile draft state even if no popup window is currently open.
            let clear_input = this
                .update(cx, |board, cx| {
                    board.settings_editor.hotkey.saving = false;
                    let clear_input = succeeded
                        && board.reconcile_saved_hotkey(&activation_key, &previous_hotkey, cx);
                    cx.notify();
                    clear_input
                })
                .ok();
            let Some(clear_input) = clear_input else {
                return;
            };
            let target_window = cx.update(|cx| {
                crate::gui::window::live_window_handle(cx)
                    .or_else(|| cx.windows().into_iter().find(|&w| w == origin_window))
            });
            if let Some(handle) = target_window {
                let _ = cx.update_window(handle, |_, window, cx| {
                    let _ = this.update(cx, |board, cx| {
                        board.finish_hotkey_save_ui(
                            succeeded,
                            &activation_key,
                            clear_input,
                            window,
                            cx,
                        );
                    });
                });
            }
        })
        .detach();
    }

    fn notify_hotkey_update_failed(
        error: &HotkeyUpdateError,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        tracing::warn!(%error, "hotkey update failed");
        Self::notify_settings_warning(window, cx, t!("settings_hotkey_update_failed"));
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
