use gpui_kit::{
    AnyElement, Context, Render, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Sizable, alert::Alert, button::Button, h_flex, spinner::Spinner, v_flex,
    },
    prelude::{InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled},
};
use rust_i18n::t;

use super::{ActivePanel, RopyBoard, header::render_header, search::render_search_input};
use crate::{
    config::Settings,
    gui::{
        panel::{
            about::render_about_content, help::render_help_content,
            settings::render_settings_content,
        },
        repository::GlobalRepository,
        settings::GlobalSettings,
    },
};

impl Render for RopyBoard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let body = self.render_board(window, cx);
        if crate::demo::ready(cx) {
            return gpui_kit::div()
                .id("demo-ready")
                .test_support()
                .size_full()
                .child(body)
                .into_any_element();
        }
        body
    }
}

impl RopyBoard {
    fn render_board(&self, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let mut base = v_flex()
            .id("ropy-board")
            .track_focus(&self.focus_handle)
            .key_context(self.shortcut_context())
            .on_action(cx.listener(Self::on_hide_action))
            .on_action(cx.listener(Self::on_quit_action))
            .on_action(cx.listener(Self::on_active_action))
            .capture_key_up(cx.listener(Self::on_key_up))
            .size_full()
            .px_4()
            .pb_4()
            .bg(cx.theme().tokens.background);

        if !self.activated {
            return gpui_kit::div().size_full().child(base).into_any_element();
        }

        if GlobalSettings::read(cx, Settings::is_recovery_required) {
            let message = gpui_kit::SharedString::from(t!("settings_recovery_required"));
            base = base.child(
                gpui_kit::div()
                    .id("settings-recovery")
                    .test_support()
                    .aria_label(message.clone())
                    .py_2()
                    .child(Alert::error("settings-recovery-alert", message)),
            );
        }
        if GlobalRepository::read(cx, |repository| repository.is_none()) {
            let message = gpui_kit::SharedString::from(t!("repository_unavailable"));
            base = base.child(
                gpui_kit::div()
                    .id("repository-unavailable")
                    .test_support()
                    .aria_label(message.clone())
                    .py_2()
                    .child(Alert::error("repository-unavailable-alert", message)),
            );
        } else if cx.has_global::<super::CaptureUnavailable>() {
            let message = gpui_kit::SharedString::from(t!("capture_unavailable"));
            base = base.child(
                gpui_kit::div()
                    .id("capture-unavailable")
                    .test_support()
                    .aria_label(message.clone())
                    .py_2()
                    .child(Alert::error("capture-unavailable-alert", message)),
            );
        }

        base = base.children(self.render_history_feedback(cx));

        if self.active_panel != ActivePanel::Shortcuts
            && let Some(message) = super::actions::keybinding_error_message(cx)
        {
            base = base.child(
                gpui_kit::div()
                    .id("keybindings-error")
                    .test_support()
                    .aria_label(message.clone())
                    .py_2()
                    .child(Alert::error("keybindings-error-alert", message)),
            );
        }

        match self.active_panel {
            ActivePanel::Settings => base
                .on_key_down(cx.listener(Self::on_settings_key_down))
                .child(render_settings_content(self, cx))
                .into_any_element(),
            ActivePanel::Themes => base
                .child(crate::gui::panel::themes::render_themes(self, cx))
                .into_any_element(),
            ActivePanel::Shortcuts => base
                .child(crate::gui::panel::shortcuts::render_shortcuts(self, cx))
                .into_any_element(),
            ActivePanel::About => base
                .child(render_about_content(self, cx))
                .into_any_element(),
            ActivePanel::Help => base.child(render_help_content(self, cx)).into_any_element(),
            ActivePanel::ClipboardList => base
                .on_action(cx.listener(Self::on_select_left))
                .on_action(cx.listener(Self::on_select_right))
                .on_action(cx.listener(Self::on_select_prev))
                .on_action(cx.listener(Self::on_select_next))
                .on_action(cx.listener(Self::on_confirm_selection))
                .on_action(cx.listener(Self::on_confirm_selection_plain_text))
                .on_action(cx.listener(Self::on_delete_record))
                .on_action(cx.listener(Self::on_cycle_filter_next))
                .on_action(cx.listener(Self::on_cycle_filter_prev))
                .on_action(cx.listener(Self::on_toggle_favorites_filter))
                .on_action(cx.listener(Self::on_focus_search))
                .on_action(cx.listener(Self::on_focus_list))
                .on_action(cx.listener(Self::on_preview_selection))
                .on_action(cx.listener(Self::on_toggle_window_pin))
                .on_action(cx.listener(Self::on_toggle_favorite))
                .on_action(cx.listener(Self::on_confirm_record))
                .child(render_header(self, cx))
                .child(render_search_input(self, window, cx))
                .child(self.render_history_content(window, cx))
                .into_any_element(),
        }
    }

    fn render_history_content(&self, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let empty = self.filtered_record_len() == 0;
        let loading = self.history.show_loading(empty);
        let mut body = v_flex().relative().flex_1().min_h_0().w_full();
        if empty {
            body = body.justify_center();
        } else {
            body = body.child(self.render_records_list(window, cx));
            let board = cx.weak_entity();
            body = body.child(
                gpui_kit::canvas(
                    move |_, _, cx| {
                        cx.defer(move |cx| {
                            let _ = board.update(cx, Self::check_history_viewport);
                        });
                    },
                    |_, (), _, _| {},
                )
                .absolute(),
            );
        }
        let status = h_flex()
            .justify_center()
            .gap_2()
            .py_1()
            .w_full()
            .text_sm()
            .text_color(cx.theme().muted_foreground);
        if self.history.failed() {
            let message = gpui_kit::SharedString::from(t!("history_read_failed"));
            body = body.child(
                status
                    .key_context("RopyCommand")
                    .id("history-page-error")
                    .test_support()
                    .aria_label(message.clone())
                    .child(message)
                    .child(
                        Button::new("history-retry")
                            .small()
                            .label(t!("history_retry"))
                            .accessibility_label(t!("history_retry"))
                            .on_click(cx.listener(|board, _, window, cx| {
                                window.focus(&board.focus_handle, cx);
                                board.retry_history(cx);
                            })),
                    ),
            );
        } else if loading {
            let message = gpui_kit::SharedString::from(t!("history_loading"));
            // Keep the viewport stable while waiting at the tail.
            let status = if empty {
                status
            } else {
                status
                    .absolute()
                    .bottom_0()
                    .bg(cx.theme().tokens.background)
            };
            body = body.child(
                status
                    .id("history-loading")
                    .test_support()
                    .role(gpui_kit::Role::Status)
                    .aria_label(message.clone())
                    .child(Spinner::new().small())
                    .child(message),
            );
        }
        body.into_any_element()
    }

    fn render_history_feedback(&self, cx: &Context<'_, Self>) -> Option<AnyElement> {
        match self.history_mutation {
            super::record_ops::HistoryMutationState::Running => {
                let message = gpui_kit::SharedString::from(t!("history_operation_pending"));
                Some(
                    h_flex()
                        .id("history-operation-pending")
                        .test_support()
                        .role(gpui_kit::Role::Status)
                        .aria_label(message.clone())
                        .gap_2()
                        .py_2()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(Spinner::new())
                        .child(message)
                        .into_any_element(),
                )
            }
            super::record_ops::HistoryMutationState::Failed(operation) => {
                let message = operation.error_message();
                Some(
                    gpui_kit::div()
                        .id("history-operation-error")
                        .test_support()
                        .aria_label(message.clone())
                        .py_2()
                        .child(Alert::error("history-operation-alert", message))
                        .into_any_element(),
                )
            }
            super::record_ops::HistoryMutationState::Idle => None,
        }
    }
}
