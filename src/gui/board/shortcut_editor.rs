use gpui_kit::{
    App, Context, FocusHandle, OperatingSystem, ScrollHandle, SharedString, Subscription, Window,
    component::{WindowExt, button::ButtonVariant, dialog::DialogButtonProps},
};
use rust_i18n::t;

use super::{
    ActivePanel, RopyBoard,
    actions::shortcuts::{
        HistoryShortcut, KeybindingError, compile_history_bindings, compile_history_draft,
        replace_history_bindings,
    },
};
use crate::{config::KeybindingSettings, gui::settings::GlobalSettings};

pub(crate) struct Recording {
    pub(crate) action: String,
    previous: Option<String>,
}

pub(crate) struct ShortcutEditor {
    pub(crate) scroll: ScrollHandle,
    pub(crate) row_focus: std::collections::HashMap<String, FocusHandle>,
    baseline: KeybindingSettings,
    pub(crate) draft: KeybindingSettings,
    pub(crate) error: Option<KeybindingError>,
    pub(crate) save_error: Option<SharedString>,
    pub(crate) recording: Option<Recording>,
    return_panel: ActivePanel,
}

fn normalize_key(key: &str, os: OperatingSystem) -> String {
    gpui_kit::Keystroke::parse_with_os(key.trim(), os)
        .map_or_else(|_| key.to_owned(), |stroke| stroke.unparse(os))
}

fn normalized_key_set(keys: &[String], os: OperatingSystem) -> std::collections::HashSet<String> {
    keys.iter().map(|key| normalize_key(key, os)).collect()
}

impl ShortcutEditor {
    fn new(settings: KeybindingSettings, return_panel: ActivePanel, cx: &App) -> Self {
        let error = compile_history_bindings(&settings, cx).err();
        let scroll = ScrollHandle::new();
        let row_focus = super::actions::shortcuts::history_shortcuts()
            .into_iter()
            .map(|shortcut| (shortcut.id, cx.focus_handle()))
            .collect();
        Self {
            scroll,
            row_focus,
            baseline: settings.clone(),
            draft: settings,
            error,
            save_error: None,
            recording: None,
            return_panel,
        }
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.draft != self.baseline
    }

    fn default_keys(&self, shortcut: &HistoryShortcut, cx: &App) -> Vec<String> {
        if shortcut.inherits_batch_conflict(&self.draft, &self.baseline, cx) {
            Vec::new()
        } else {
            shortcut.default_keys(cx.platform_info().os)
        }
    }

    pub(crate) fn keys(&self, shortcut: &HistoryShortcut, cx: &App) -> Vec<String> {
        let mut keys = self
            .draft
            .history
            .get(&shortcut.id)
            .cloned()
            .unwrap_or_else(|| self.default_keys(shortcut, cx));
        // A manually edited file may repeat a key; show one removable control.
        let mut seen = std::collections::HashSet::new();
        keys.retain(|key| seen.insert(key.clone()));
        keys
    }

    pub(crate) fn is_modified(&self, shortcut: &HistoryShortcut, cx: &App) -> bool {
        let os = cx.platform_info().os;
        self.draft.history.contains_key(&shortcut.id)
            && normalized_key_set(&self.keys(shortcut, cx), os)
                != normalized_key_set(&shortcut.default_keys(os), os)
    }

    pub(crate) fn edit(&mut self, edit: impl FnOnce(&mut KeybindingSettings), cx: &App) {
        self.recording = None;
        self.save_error = None;
        edit(&mut self.draft);
        self.error = compile_history_draft(&self.draft, &self.baseline, cx).err();
    }

    pub(crate) fn set_action_keys(&mut self, action: &str, mut keys: Vec<String>, cx: &App) {
        let Some(shortcut) = super::actions::shortcuts::history_shortcuts()
            .into_iter()
            .find(|s| s.id == action)
        else {
            return;
        };
        let os = cx.platform_info().os;
        let mut seen = std::collections::HashSet::new();
        keys.retain(|k| seen.insert(normalize_key(k, os)));
        let matches_defaults = seen == normalized_key_set(&self.default_keys(&shortcut, cx), os);
        self.edit(
            |draft| {
                if matches_defaults {
                    draft.history.remove(action);
                } else {
                    draft.history.insert(action.to_owned(), keys);
                }
            },
            cx,
        );
    }

    pub(crate) fn revert(&mut self, cx: &App) {
        let baseline = self.baseline.clone();
        self.edit(|draft| *draft = baseline, cx);
    }
}

impl RopyBoard {
    pub(crate) fn open_shortcuts(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let settings = GlobalSettings::read(cx, |s| s.keybindings.clone());
        if let Some(editor) = &mut self.shortcut_editor
            && editor.is_dirty()
        {
            // A tray navigation may temporarily show another panel. Keep its draft.
            editor.return_panel = self.active_panel;
            editor.recording = None;
        } else {
            self.shortcut_editor = Some(ShortcutEditor::new(settings, self.active_panel, cx));
        }
        self.set_active_panel(ActivePanel::Shortcuts, window, cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn edit_shortcuts(
        &mut self,
        edit: impl FnOnce(&mut ShortcutEditor, &App),
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(editor) = &mut self.shortcut_editor {
            edit(editor, cx);
            cx.notify();
        }
    }

    pub(crate) fn record_shortcut(
        &mut self,
        action: String,
        previous: Option<String>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(editor) = &mut self.shortcut_editor {
            editor.recording = Some(Recording { action, previous });
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(crate) fn cancel_shortcut_recording(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(editor) = &mut self.shortcut_editor
            && editor.recording.take().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn observe_shortcut_recording(cx: &mut Context<'_, Self>) -> Subscription {
        let owner = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            let _ = owner.update(cx, |board, cx| {
                if board.active_panel != ActivePanel::Shortcuts
                    || !board.focus_handle.contains_focused(window, cx)
                {
                    return;
                }
                let Some(editor) = &mut board.shortcut_editor else {
                    return;
                };
                let Some(recording) = editor.recording.take() else {
                    return;
                };
                // Tab continues normal focus traversal. Escape only cancels recording.
                if event.keystroke.key != "tab" {
                    cx.stop_propagation();
                }
                if !matches!(event.keystroke.key.as_str(), "escape" | "tab") {
                    let shortcut = super::actions::shortcuts::history_shortcuts()
                        .into_iter()
                        .find(|s| s.id == recording.action);
                    if let Some(shortcut) = shortcut {
                        let os = cx.platform_info().os;
                        let mut keys = editor.keys(&shortcut, cx);
                        let key = event.keystroke.unparse(os);
                        if let Some(index) = recording
                            .previous
                            .as_ref()
                            .and_then(|old| keys.iter().position(|k| k == old))
                        {
                            keys[index] = key;
                        } else {
                            keys.push(key);
                        }
                        editor.set_action_keys(&recording.action, keys, cx);
                    }
                }
                cx.notify();
            });
        })
    }

    pub(crate) fn apply_shortcuts(&mut self, cx: &mut Context<'_, Self>) {
        let Some(editor) = &mut self.shortcut_editor else {
            return;
        };
        if editor.recording.is_some() || !editor.is_dirty() {
            return;
        }
        let bindings = match compile_history_draft(&editor.draft, &editor.baseline, cx) {
            Ok(bindings) => bindings,
            Err(error) => {
                editor.error = Some(error);
                cx.notify();
                return;
            }
        };
        match GlobalSettings::persist(cx, |s| s.keybindings = editor.draft.clone()) {
            Ok(()) => {
                replace_history_bindings(bindings, cx);
                editor.baseline = editor.draft.clone();
                editor.error = None;
                editor.save_error = None;
            }
            Err(error) => {
                tracing::warn!(%error, "failed to save history shortcuts");
                editor.save_error = Some(t!("settings_save_failed", error = error).into());
            }
        }
        cx.notify();
    }

    fn close_shortcuts(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(editor) = self.shortcut_editor.take() {
            self.active_panel = editor.return_panel;
            if self.active_panel == ActivePanel::Settings {
                self.open_settings_panel(window, cx);
            } else {
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn leave_shortcuts(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.cancel_shortcut_recording(cx);
        if !self
            .shortcut_editor
            .as_ref()
            .is_some_and(ShortcutEditor::is_dirty)
        {
            self.close_shortcuts(window, cx);
            return;
        }
        let owner = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let owner = owner.clone();
            dialog
                .confirm()
                .title(t!("shortcuts_discard_title"))
                .description(t!("shortcuts_discard_description"))
                .button_props(
                    DialogButtonProps::default()
                        .ok_variant(ButtonVariant::Danger)
                        .ok_text(t!("shortcuts_discard"))
                        .cancel_text(t!("shortcuts_continue")),
                )
                .on_ok(move |_, window, cx: &mut App| {
                    let _ = owner.update(cx, |board, cx| board.close_shortcuts(window, cx));
                    true
                })
        });
    }
}
