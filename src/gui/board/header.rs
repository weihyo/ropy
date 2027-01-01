use gpui_kit::{
    Context,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, IconName, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        spinner::Spinner,
    },
    prelude::{
        FluentBuilder, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
        Styled,
    },
};
use rust_i18n::t;

use super::{ActivePanel, RopyBoard};
use crate::{
    config::ConfirmMode,
    constants::APP_NAME,
    gui::{icons::ExtraIcon, settings::GlobalSettings},
};

fn batch_actions(board: &RopyBoard, count: usize, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let action = match (board.confirm_mode, count > 1) {
        (ConfirmMode::CopyToClipboard, false) => t!("batch_copy"),
        (ConfirmMode::CopyToClipboard, true) => t!("batch_copy_text"),
        (ConfirmMode::PasteImmediately, false) => t!("batch_paste"),
        (ConfirmMode::PasteImmediately, true) => t!("batch_paste_text"),
    };
    h_flex()
        .key_context("RopyCommand")
        .flex_shrink_0()
        .gap_2()
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            Button::new("batch-cancel")
                .small()
                .ghost()
                .label(t!("batch_cancel"))
                .on_click(cx.listener(|board, _, window, cx| board.cancel_batch(window, cx))),
        )
        .child(
            Button::new("batch-confirm")
                .small()
                .primary()
                .label(action)
                .loading(board.copy_in_progress)
                .disabled(count == 0 || board.copy_in_progress)
                .on_click(cx.listener(|board, _, window, cx| {
                    board.confirm_record(window, cx, board.selected_index);
                })),
        )
}

fn batch_select_button(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> Button {
    Button::new("batch-select")
        .ghost()
        .icon(ExtraIcon::SelectMultiple)
        .disabled(board.copy_in_progress)
        .accessibility_label(t!("batch_select"))
        .tooltip(t!("batch_select"))
        .on_click(cx.listener(|board, _, window, cx| board.start_batch(window, cx)))
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
}

fn pin_button(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> Button {
    let is_pinned = board.pinned;
    let can_toggle_window_pin = board.can_toggle_window_pin();
    let pin_tooltip = if !can_toggle_window_pin {
        t!("pin_unavailable")
    } else if is_pinned {
        t!("unpin")
    } else {
        t!("pin")
    };
    if is_pinned {
        Button::new("pin-button").primary()
    } else {
        Button::new("pin-button").ghost()
    }
    .toggled(is_pinned)
    .disabled(!can_toggle_window_pin)
    .icon(ExtraIcon::WindowPin)
    .accessibility_label(pin_tooltip.clone())
    .tooltip(pin_tooltip)
    .on_click(cx.listener(|this, _event, window, cx| {
        this.toggle_window_pin(window);
        cx.notify();
    }))
    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
        cx.stop_propagation();
    })
}

pub(super) fn render_header(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let header = h_flex()
        .justify_between()
        .items_center()
        .gap_2()
        .min_h_8()
        .mb_4()
        .pt_4();

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let header = header.on_mouse_down(gpui_kit::MouseButton::Left, |_, window, _cx| {
        crate::gui::utils::start_window_drag(window);
    });

    if let Some(ids) = &board.batch {
        let count = ids.len();
        let status = t!("batch_selected", count = count);
        return header
            .child(
                gpui_kit::div()
                    .id("batch-count")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .role(gpui_kit::Role::Status)
                    .aria_label(status.clone())
                    .child(status),
            )
            .child(batch_actions(board, count, cx));
    }

    header
        .child(
            h_flex().items_center().gap_2().child(
                gpui_kit::div()
                    .text_lg()
                    .text_color(cx.theme().foreground)
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .child(APP_NAME),
            ),
        )
        .child(
            h_flex()
                .key_context("RopyCommand")
                .gap_2()
                .items_center()
                .when(board.copy_in_progress, |this| {
                    this.child(Spinner::new().small())
                })
                .when(GlobalSettings::multi_selection_enabled(cx), |this| {
                    this.child(batch_select_button(board, cx))
                })
                .child(pin_button(board, cx))
                .child(
                    Button::new("help-button")
                        .ghost()
                        .icon(ExtraIcon::Help)
                        .accessibility_label(t!("help_title"))
                        .tooltip(t!("help_title"))
                        .on_click(cx.listener(|this, _click_event, window, cx| {
                            this.set_active_panel(ActivePanel::Help, window, cx);
                            cx.notify();
                        }))
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        }),
                )
                .child(
                    Button::new("about-button")
                        .ghost()
                        .icon(IconName::Info)
                        .accessibility_label(t!("about_title"))
                        .tooltip(t!("about_title"))
                        .on_click(cx.listener(|this, _click_event, window, cx| {
                            this.set_active_panel(ActivePanel::About, window, cx);
                            cx.notify();
                        }))
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        }),
                )
                .child(
                    Button::new("settings-button")
                        .ghost()
                        .icon(IconName::Settings)
                        .accessibility_label(t!("settings_button"))
                        .tooltip(t!("settings_button"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings_panel(window, cx);
                            cx.notify();
                        }))
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        }),
                ),
        )
}
