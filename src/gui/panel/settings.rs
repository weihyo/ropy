use gpui_kit::{
    Anchor, Context, StatefulInteractiveElement,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, StyledExt,
        button::{Button, ButtonVariants, Toggle, ToggleGroup},
        form::field,
        h_flex,
        input::{Input, InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton},
        popover::Popover,
        select::Select,
        separator::Separator,
        slider::Slider,
        switch::Switch,
        v_flex,
    },
    div,
    prelude::{FluentBuilder, InteractiveElement, IntoElement, ParentElement, Styled},
    rems,
};
use rust_i18n::t;

use crate::config::CaptureFormat;
use crate::gui::{
    board::{LimitEdit, RopyBoard, filtering::ClearConfirmAction},
    icons::ExtraIcon,
    panel::common::{panel_back_button, panel_header_with_back, tracked_panel_scroll},
    settings::GlobalSettings,
};

mod theme;

fn settings_row<C: IntoElement>(
    label: impl IntoElement,
    control: C,
    cx: &Context<'_, RopyBoard>,
) -> impl IntoElement {
    h_flex()
        .justify_between()
        .w_full()
        .gap_3()
        .py_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(cx.theme().foreground)
                .child(label),
        )
        .child(control)
}

fn settings_control(control: impl IntoElement) -> gpui_kit::Div {
    div().w(rems(11.)).flex_shrink_0().child(control)
}

fn settings_section_header(
    label: impl Into<gpui_kit::SharedString>,
    cx: &Context<'_, RopyBoard>,
) -> impl IntoElement {
    div()
        .w_full()
        .pt_3()
        .pb_1()
        .text_xs()
        .font_medium()
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

fn settings_card(cx: &Context<'_, RopyBoard>) -> gpui_kit::Div {
    v_flex()
        .w_full()
        .min_w_0()
        .mt_3()
        .px_4()
        .rounded_xl()
        .bg(cx.theme().tokens.secondary)
}

fn section_card(
    title: impl Into<gpui_kit::SharedString>,
    rows: Vec<gpui_kit::AnyElement>,
    cx: &Context<'_, RopyBoard>,
) -> impl IntoElement {
    let mut card = settings_card(cx).child(settings_section_header(title, cx));
    let last_index = rows.len().saturating_sub(1);
    for (index, row) in rows.into_iter().enumerate() {
        card = card.child(row);
        if index < last_index {
            card = card.child(Separator::horizontal());
        }
    }
    card
}

pub(crate) fn render_settings_content(
    board: &RopyBoard,
    cx: &Context<'_, RopyBoard>,
) -> impl IntoElement {
    let header = render_settings_header(cx);

    let appearance_card = section_card(
        t!("settings_section_appearance"),
        vec![
            theme::render_theme_settings(board, cx).into_any_element(),
            render_language_row(board, cx).into_any_element(),
            render_layout_row(board, cx).into_any_element(),
            render_window_opacity_row(board, cx).into_any_element(),
        ],
        cx,
    );

    let behavior_card = section_card(
        t!("settings_section_behavior"),
        vec![
            render_activation_key_row(board, cx).into_any_element(),
            settings_row(
                t!("shortcuts_title"),
                Button::new("settings-shortcuts")
                    .small()
                    .label(t!("shortcuts_customize"))
                    .on_click(cx.listener(|board, _, window, cx| board.open_shortcuts(window, cx))),
                cx,
            )
            .into_any_element(),
            render_confirm_mode_row(board, cx).into_any_element(),
            render_multi_selection_row(cx).into_any_element(),
            render_hover_preview_row(cx).into_any_element(),
            render_space_preview_row(cx).into_any_element(),
            render_autostart_row(cx).into_any_element(),
        ],
        cx,
    );

    let storage_card = section_card(
        t!("settings_section_storage"),
        vec![
            render_capture_formats(cx).into_any_element(),
            render_limit_row(board, cx).into_any_element(),
            render_clear_history_row(board, cx).into_any_element(),
        ],
        cx,
    );

    let about_card = section_card(
        t!("settings_section_about"),
        vec![
            render_auto_check_row(cx).into_any_element(),
            render_include_prerelease_row(cx).into_any_element(),
            render_open_dirs_row(cx).into_any_element(),
        ],
        cx,
    );

    v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .child(header)
        .child(tracked_panel_scroll(
            "settings-content",
            v_flex()
                .px_2()
                .pb_4()
                .child(appearance_card)
                .child(behavior_card)
                .child(storage_card)
                .child(about_card),
            &board.settings_editor.scroll,
        ))
}

fn render_settings_header(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    panel_header_with_back(
        t!("settings_title"),
        panel_back_button("cancel-button").on_click(cx.listener(
            |board, _click_event, window, cx| {
                reset_settings_dialog(board, window, cx);
            },
        )),
        cx,
    )
}

fn render_language_row(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    settings_row(
        t!("settings_language"),
        settings_control(
            Select::new(&board.settings_editor.language_select)
                .id("language-select")
                .accessibility_label(t!("settings_language")),
        ),
        cx,
    )
}

fn render_layout_row(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    settings_row(
        t!("settings_layout"),
        settings_control(
            Select::new(&board.settings_editor.layout_select)
                .id("layout-select")
                .accessibility_label(t!("settings_layout")),
        ),
        cx,
    )
}

fn render_activation_key_row(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    settings_row(
        t!("settings_activation_key"),
        render_hotkey_controls(board, cx),
        cx,
    )
}

fn render_window_opacity_row(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    settings_row(
        t!("settings_window_opacity"),
        h_flex()
            .w(rems(11.))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .child(
                Slider::new(&board.settings_editor.settings_window_opacity_slider)
                    .accessibility_label(t!("settings_window_opacity"))
                    .flex_1()
                    .opacity(
                        if board
                            .settings_editor
                            .panel_state
                            .window_opacity_slider_visible
                        {
                            1.0_f32
                        } else {
                            0.0_f32
                        },
                    ),
            )
            .child(
                div()
                    .min_w_12()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_right()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{}%", board.settings_editor.window_opacity_percent)),
            ),
        cx,
    )
}

fn render_hotkey_controls(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let is_dirty = board.has_pending_hotkey(cx);

    let hotkey = &board.settings_editor.hotkey;
    let border_color = if hotkey.recording {
        cx.theme().ring
    } else {
        cx.theme().input
    };

    let record_tooltip = if hotkey.recording {
        t!("settings_hotkey_record_hint")
    } else {
        t!("settings_hotkey_record")
    };

    let record_button = Button::new("hotkey-record-button")
        .ghost()
        .when(hotkey.recording, ButtonVariants::primary)
        .toggled(hotkey.recording);
    let save_button = Button::new("hotkey-save-button")
        .ghost()
        .when(is_dirty, ButtonVariants::primary);

    let actions = h_flex()
        .gap_1()
        .child(
            record_button
                .disabled(crate::demo::active(cx))
                .xsmall()
                .compact()
                .icon(ExtraIcon::HotkeyRecord)
                .accessibility_label(record_tooltip.clone())
                .tooltip(record_tooltip)
                .on_click(cx.listener(|board, _, window, cx| {
                    if board.settings_editor.hotkey.recording {
                        board.cancel_hotkey_recording(window, cx);
                    } else {
                        board.start_hotkey_recording(window, cx);
                    }
                }))
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                }),
        )
        .child(
            save_button
                .xsmall()
                .compact()
                .icon(IconName::Check)
                .disabled(crate::demo::active(cx) || hotkey.saving || hotkey.recording || !is_dirty)
                .loading(hotkey.saving)
                .accessibility_label(t!("settings_hotkey_save"))
                .tooltip(t!("settings_hotkey_save"))
                .on_click(cx.listener(|board, _, window, cx| {
                    board.save_hotkey(cx, window);
                }))
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                }),
        );
    settings_control(
        Input::new(&board.settings_editor.settings_activation_key_input)
            .id("activation-key-input")
            .disabled(crate::demo::active(cx))
            .aria_label(t!("settings_activation_key"))
            .border_color(border_color)
            .suffix(actions),
    )
}

fn render_capture_formats(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let (label, toggles, text_only, disabled) = GlobalSettings::read(cx, |s| {
        let formats = &s.capture.formats;
        let label = if formats.is_empty() {
            t!("settings_capture_formats_paused")
        } else {
            t!("settings_capture_formats")
        };
        let toggles = CaptureFormat::all()
            .map(|format| capture_toggle(format, formats.contains(&format), cx));
        let text_only = formats.len() == 1 && formats.contains(&CaptureFormat::Text);
        (label, toggles, text_only, s.is_recovery_required())
    });
    let shortcut_enabled = !disabled && !text_only;
    let shortcut = Button::new("capture-text-only")
        .ghost()
        .xsmall()
        .label(t!("settings_capture_text_only"))
        .when(shortcut_enabled, |button| {
            button.text_color(cx.theme().primary)
        })
        .disabled(!shortcut_enabled)
        .on_click(cx.listener(|board, _, window, cx| {
            board.save_capture_formats([CaptureFormat::Text].into(), window, cx);
        }));
    let group = ToggleGroup::new("capture-formats")
        .accessibility_label(label.clone())
        .items_stretch()
        .flex_wrap()
        .gap_2()
        .disabled(disabled)
        .when(disabled, |group| group.opacity(0.5))
        .children(toggles)
        .on_click(cx.listener(|board, checked: &Vec<bool>, window, cx| {
            let formats = CaptureFormat::all()
                .into_iter()
                .zip(checked)
                .filter_map(|(format, enabled)| enabled.then_some(format))
                .collect();
            board.save_capture_formats(formats, window, cx);
        }));

    v_flex()
        .w_full()
        .pb_3()
        .child(settings_row(label, shortcut, cx))
        .child(group)
}

fn capture_toggle(format: CaptureFormat, checked: bool, cx: &Context<'_, RopyBoard>) -> Toggle {
    let (toggle, label, icon) = match format {
        CaptureFormat::Text => (
            Toggle::new("capture-text-toggle"),
            t!("settings_capture_text"),
            Icon::new(ExtraIcon::FilterText),
        ),
        CaptureFormat::RichText => (
            Toggle::new("capture-rich-text-toggle").tooltip(t!("settings_capture_rich_text_info")),
            t!("settings_capture_rich_text"),
            Icon::new(IconName::FileText),
        ),
        CaptureFormat::Image => (
            Toggle::new("capture-image-toggle"),
            t!("settings_capture_image"),
            Icon::new(ExtraIcon::FilterImage),
        ),
        CaptureFormat::Files => (
            Toggle::new("capture-files-toggle").tooltip(t!("settings_capture_files_info")),
            t!("settings_capture_files"),
            Icon::new(ExtraIcon::FilterFiles),
        ),
    };
    let primary = cx.theme().primary;
    toggle
        .checked(checked)
        .relative()
        .flex_1()
        .min_w_16()
        .flex_col()
        .justify_start()
        .h_auto()
        .py_2p5()
        .px_2()
        .gap_1()
        .rounded_lg()
        .bg(cx.theme().tokens.background)
        .text_color(cx.theme().muted_foreground)
        .text_xs()
        .text_center()
        .icon(icon.size_5().when(checked, |icon| icon.text_color(primary)))
        .label(label)
        .when(checked, |toggle| {
            toggle
                .bg(primary.opacity(0.12))
                .text_color(cx.theme().foreground)
                .child(
                    Icon::new(IconName::Check)
                        .absolute()
                        .top_1()
                        .right_1()
                        .size_3()
                        .text_color(primary),
                )
        })
}

fn render_limit_row(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let label = t!("settings_max_storage");
    let info_label = t!("settings_max_storage_info");
    let save_label = t!("settings_max_storage_save");
    let edit = board.storage_edit(cx);
    let can_save = matches!(edit, LimitEdit::Changed { .. });
    let error = match edit {
        LimitEdit::Invalid { min, max } => Some(t!("settings_limit_range", min = min, max = max)),
        LimitEdit::Unchanged | LimitEdit::Changed { .. } => None,
    };
    let trim_warning = matches!(
        edit,
        LimitEdit::Changed {
            lowers_limit: true,
            ..
        }
    )
    .then(|| t!("settings_storage_trim_warning"));
    let save = InputGroupButton::new("max-storage-save-button")
        .icon(IconName::Check)
        .accessibility_label(save_label.clone())
        .tooltip(save_label)
        .ghost()
        .when(can_save, ButtonVariants::primary)
        .disabled(!can_save)
        .on_click(cx.listener(move |board, _, window, cx| {
            board.save_storage_limit(window, cx);
        }));
    let input = &board.settings_editor.settings_max_storage_input;
    let info = Popover::new(("max-storage-info-popover", input.entity_id()))
        .anchor(Anchor::BottomCenter)
        .trigger(
            Button::new("max-storage-info-button")
                .xsmall()
                .ghost()
                .icon(IconName::Info)
                .text_color(cx.theme().muted_foreground)
                .accessibility_label(info_label),
        )
        .content(|_, _, cx| {
            let help = t!("settings_storage_help");
            div()
                .id("max-storage-info-content")
                .test_support()
                .aria_label(help.clone())
                .w(rems(16.))
                .text_xs()
                .text_color(cx.theme().popover_foreground)
                .child(help)
        });
    let label_row = h_flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .child(div().min_w_0().child(label.clone()))
        .child(div().flex_shrink_0().child(info));
    let control = InputGroup::new(("limit", input.entity_id()))
        .w_32()
        .small()
        .invalid(error.is_some())
        .when_some(error.clone(), InputGroup::aria_label)
        .input(Input::new(input).id("max-storage-input").aria_label(label))
        .addon(
            InputGroupAddon::new("actions")
                .align(InputGroupAddonAlignment::InlineEnd)
                .child(save),
        );

    let row = field()
        .label_indent(false)
        .child(settings_row(label_row, control, cx))
        .when_some(error, |field, message| field.pb_2().error(message))
        .when_some(trim_warning, |field, message| {
            field.pb_2().description_fn(move |_, cx| {
                h_flex()
                    .id("max-storage-trim-warning")
                    .test_support()
                    .aria_label(message.clone())
                    .items_start()
                    .min_w_0()
                    .gap_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .xsmall()
                            .mt_0p5()
                            .flex_shrink_0(),
                    )
                    .child(div().min_w_0().child(message.clone()))
            })
        });
    div()
        .id(("field", input.entity_id()))
        .anchor_scroll(Some(board.settings_editor.storage_limit_anchor.clone()))
        .child(row)
}

fn render_autostart_row(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let toggle = Switch::new("autostart-toggle")
        .accessibility_label(t!("settings_autostart"))
        .checked(GlobalSettings::read(cx, |s| s.autostart.enabled))
        .on_change(cx.listener(|board, enabled, window, cx| {
            board.save_autostart_enabled(*enabled, window, cx);
        }));
    settings_row(t!("settings_autostart"), toggle, cx)
}

fn render_confirm_mode_row(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let toggle = Switch::new("confirm-mode-toggle")
        .accessibility_label(t!("settings_paste_immediately"))
        .checked(matches!(
            board.confirm_mode,
            crate::config::ConfirmMode::PasteImmediately
        ))
        .on_change(cx.listener(|board, enabled, window, cx| {
            let mode = if *enabled {
                crate::config::ConfirmMode::PasteImmediately
            } else {
                crate::config::ConfirmMode::CopyToClipboard
            };
            board.save_confirm_mode(mode, window, cx);
        }));
    settings_row(t!("settings_paste_immediately"), toggle, cx)
}

fn render_multi_selection_row(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let toggle = Switch::new("multi-selection-toggle")
        .accessibility_label(t!("batch_select"))
        .checked(GlobalSettings::multi_selection_enabled(cx))
        .on_change(cx.listener(|board, enabled, window, cx| {
            board.save_multi_selection_enabled(*enabled, window, cx);
        }));
    settings_row(t!("batch_select"), toggle, cx)
}

fn render_hover_preview_row(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let toggle = Switch::new("hover-preview-toggle")
        .accessibility_label(t!("settings_hover_preview"))
        .checked(GlobalSettings::read(cx, |s| {
            s.preview.hover_preview_enabled
        }))
        .on_change(cx.listener(|board, enabled, window, cx| {
            board.save_hover_preview_enabled(*enabled, window, cx);
        }));
    settings_row(t!("settings_hover_preview"), toggle, cx)
}

fn render_space_preview_row(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let toggle = Switch::new("space-preview-toggle")
        .accessibility_label(t!("settings_space_preview"))
        .checked(GlobalSettings::read(cx, |s| {
            s.preview.space_preview_enabled
        }))
        .on_change(cx.listener(|board, enabled, window, cx| {
            board.save_space_preview_enabled(*enabled, window, cx);
        }));
    settings_row(t!("settings_space_preview"), toggle, cx)
}

fn render_clear_history_row(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    settings_row(
        t!("settings_clear_history"),
        h_flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("clear-ordinary-history-button")
                    .disabled(board.is_history_mutation_running())
                    .small()
                    .ghost()
                    .border_1()
                    .border_color(cx.theme().border)
                    .label(t!("clear_ordinary"))
                    .tooltip(t!("clear_ordinary_tooltip"))
                    .on_click(cx.listener(|board, _, window, cx| {
                        board.open_clear_confirm(ClearConfirmAction::OrdinaryRecords, window, cx);
                    })),
            )
            .child(
                Button::new("clear-history-button")
                    .disabled(board.is_history_mutation_running())
                    .small()
                    .danger()
                    .label(t!("clear_all"))
                    .tooltip(t!("clear_all_tooltip"))
                    .on_click(cx.listener(|board, _, window, cx| {
                        board.open_clear_confirm(ClearConfirmAction::AllHistory, window, cx);
                    })),
            ),
        cx,
    )
}

fn render_open_dirs_row(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let log_button = Button::new("open-log-button")
        .disabled(crate::demo::active(cx))
        .small()
        .compact()
        .ghost()
        .border_1()
        .border_color(cx.theme().border)
        .label(t!("settings_open_log"))
        .on_click(cx.listener(|_, _, _, cx| {
            if crate::demo::active(cx) {
                return;
            }
            let log_dir = crate::utils::logging::log_dir();
            crate::utils::open_in_file_manager(&log_dir);
        }));

    let config_button = Button::new("open-config-button")
        .disabled(crate::demo::active(cx))
        .small()
        .compact()
        .ghost()
        .border_1()
        .border_color(cx.theme().border)
        .label(t!("settings_open_config"))
        .on_click(cx.listener(|_, _, _, cx| {
            if crate::demo::active(cx) {
                return;
            }
            if let Ok(config_dir) = crate::config::Settings::config_dir() {
                crate::utils::open_in_file_manager(&config_dir);
            }
        }));

    h_flex()
        .justify_end()
        .flex_wrap()
        .w_full()
        .min_w_0()
        .py_3()
        .gap_1()
        .child(log_button)
        .child(config_button)
}

fn render_auto_check_row(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let toggle = Switch::new("auto-check-toggle")
        .accessibility_label(t!("update_auto_check"))
        .checked(GlobalSettings::read(cx, |s| s.update.auto_check))
        .on_change(cx.listener(|_, enabled, window, cx| {
            RopyBoard::save_auto_check_enabled(*enabled, window, cx);
        }));
    settings_row(t!("update_auto_check"), toggle, cx)
}

fn render_include_prerelease_row(cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let toggle = Switch::new("include-prerelease-toggle")
        .accessibility_label(t!("update_include_prerelease"))
        .checked(GlobalSettings::read(cx, |s| s.update.include_prerelease))
        .on_change(cx.listener(|board, enabled, window, cx| {
            board.save_include_prerelease_enabled(*enabled, window, cx);
        }));
    settings_row(t!("update_include_prerelease"), toggle, cx)
}

pub(crate) fn reset_settings_dialog(
    board: &mut RopyBoard,
    window: &mut gpui_kit::Window,
    cx: &mut Context<'_, RopyBoard>,
) {
    // Reset selections to persisted values from GPUI Global
    let settings = GlobalSettings::read(cx, Clone::clone);
    board.confirm_mode = settings.confirm.mode;
    board.layout_mode = settings.layout.mode;
    board.settings_editor.window_opacity_percent = settings.window.opacity_percent;
    board.settings_editor.hotkey.recording = false;

    // Reset the select dropdowns
    board.set_language_selection(&settings.language, window, cx);
    board.settings_editor.theme.sync(window, cx);
    board.sync_layout_select_items(window, cx);

    // Clear input fields
    board
        .settings_editor
        .settings_max_storage_input
        .update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
    board
        .settings_editor
        .panel_state
        .window_opacity_slider_visible = false;
    board.sync_window_opacity_slider(settings.window.opacity_percent, window, cx);
    crate::gui::app::apply_current_theme(window, cx, settings.window.opacity_percent);
    crate::gui::app::apply_window_opacity(window, settings.window.opacity_percent);
    if !board.settings_editor.hotkey.saving {
        board
            .settings_editor
            .pending_hotkey
            .clone_from(&settings.hotkey.activation_key);
        board.settings_editor.hotkey_before_recording = settings.hotkey.activation_key;
        let current_hotkey = board.settings_editor.pending_hotkey.clone();
        board.sync_activation_key_input("", &current_hotkey, window, cx);
    }

    board.active_panel = crate::gui::board::ActivePanel::ClipboardList;
    window.focus(&board.focus_handle, cx);
    cx.notify();
}
