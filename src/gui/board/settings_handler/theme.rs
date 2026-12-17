//! Visual / locale settings handlers: theme, language, and window opacity.

use gpui_kit::{Context, Window};
use rust_i18n::t;

use super::RopyBoard;
use crate::gui::settings::GlobalSettings;

impl RopyBoard {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "opacity is rounded and clamped to MIN_OPACITY_PERCENT..=MAX_OPACITY_PERCENT"
    )]
    pub(crate) fn preview_window_opacity(
        &mut self,
        value: f32,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let opacity_percent = value.round().clamp(
            f32::from(crate::config::WindowSettings::MIN_OPACITY_PERCENT),
            f32::from(crate::config::WindowSettings::MAX_OPACITY_PERCENT),
        ) as u8;
        if self.settings_editor.window_opacity_percent == opacity_percent {
            return;
        }
        self.settings_editor.window_opacity_percent = opacity_percent;
        crate::gui::app::apply_current_theme(window, cx, opacity_percent);
        crate::gui::app::apply_window_opacity(window, opacity_percent);
        cx.notify();
    }

    pub(in crate::gui) fn save_selected_theme(
        &self,
        target: super::settings_editor::theme::ThemeTarget,
        id: &crate::gui::theme::ThemeId,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if GlobalSettings::read(cx, |settings| target.get(settings) == id) {
            return;
        }
        let previous = GlobalSettings::read(cx, |settings| {
            crate::gui::theme::ThemeCatalog::global(cx)
                .resolve(settings, window.appearance().into())
        });
        let id = id.clone();
        if let Err(message) = Self::persist_settings_update(cx, |settings| target.set(settings, id))
        {
            self.settings_editor.theme.sync(window, cx);
            Self::notify_settings_save_failed(window, cx, &message);
            cx.notify();
            return;
        }
        let next = GlobalSettings::read(cx, |settings| {
            crate::gui::theme::ThemeCatalog::global(cx)
                .resolve(settings, window.appearance().into())
        });
        if next != previous {
            crate::gui::app::apply_current_theme(
                window,
                cx,
                self.settings_editor.window_opacity_percent,
            );
        }
        cx.notify();
    }

    pub(crate) fn save_follow_system(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if GlobalSettings::read(cx, |settings| settings.appearance.follow_system) == enabled {
            return;
        }
        let mode = window.appearance().into();
        let catalog = crate::gui::theme::ThemeCatalog::global(cx).clone();
        if let Err(message) = Self::persist_settings_update(cx, |settings| {
            catalog.set_follow_system(settings, enabled, mode);
        }) {
            Self::notify_settings_save_failed(window, cx, &message);
            cx.notify();
            return;
        }
        self.settings_editor.theme.update_system_mode(mode);
        self.settings_editor.theme.sync(window, cx);
        crate::gui::app::apply_current_theme(
            window,
            cx,
            self.settings_editor.window_opacity_percent,
        );
        cx.notify();
    }

    pub(crate) fn refresh_system_appearance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self
            .settings_editor
            .theme
            .update_system_mode(window.appearance().into())
        {
            return;
        }
        if GlobalSettings::read(cx, |settings| settings.appearance.follow_system) {
            crate::gui::app::apply_current_theme(
                window,
                cx,
                self.settings_editor.window_opacity_percent,
            );
        }
        cx.notify();
    }

    pub(crate) fn save_selected_language(
        &self,
        next_language: &crate::config::language_id::Language,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_language = GlobalSettings::read(cx, |s| s.language.clone());
        if *next_language == previous_language {
            return;
        }

        let language_to_save = next_language.clone();
        if let Err(error_message) = Self::persist_settings_update(cx, move |settings| {
            settings.language = language_to_save;
        }) {
            self.set_language_selection(&previous_language, window, cx);
            Self::notify_settings_save_failed(window, cx, &error_message);
            cx.notify();
            return;
        }

        rust_i18n::set_locale(next_language.code());
        Self::update_tray_menu(cx);
        self.refresh_activation_key_placeholder(window, cx);
        self.sync_layout_select_items(window, cx);
        self.settings_editor.theme.sync(window, cx);
        cx.notify();
    }

    pub(crate) fn save_window_opacity(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let previous_opacity = GlobalSettings::read(cx, |s| s.window.opacity_percent);
        let next_opacity = self.settings_editor.window_opacity_percent;

        if next_opacity == previous_opacity {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.window.opacity_percent = next_opacity;
            settings.window.normalize_opacity();
        }) {
            self.settings_editor.window_opacity_percent = previous_opacity;
            self.sync_window_opacity_slider(previous_opacity, window, cx);
            crate::gui::app::apply_current_theme(window, cx, previous_opacity);
            crate::gui::app::apply_window_opacity(window, previous_opacity);
            Self::notify_settings_save_failed(window, cx, &error_message);
            cx.notify();
            return;
        }

        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }
}
