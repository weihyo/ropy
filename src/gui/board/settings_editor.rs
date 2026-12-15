use gpui_kit::{
    AppContext, Context, Entity, ScrollHandle, SharedString, Subscription, Window,
    component::{
        IndexPath,
        input::{InputEvent, InputState},
        select::{SelectEvent, SelectState},
        slider::{SliderEvent, SliderState},
    },
};

use super::{LimitEdit, RopyBoard, StorageLimit};
use crate::config::LayoutMode;

#[expect(clippy::redundant_pub_crate)]
pub(crate) mod theme;

#[derive(Debug, Clone, Copy, Default)]
#[expect(clippy::redundant_pub_crate)]
pub(crate) struct HotkeyEditorState {
    pub(crate) recording: bool,
    pub(crate) saving: bool,
}

#[derive(Debug, Clone, Copy, Default)]
#[expect(clippy::redundant_pub_crate)]
pub(crate) struct SettingsPanelState {
    pub(crate) window_opacity_slider_visible: bool,
    pub(crate) hover_preview_enabled: bool,
    pub(crate) space_preview_enabled: bool,
}

#[derive(Debug, Clone, Copy, Default)]
#[expect(clippy::redundant_pub_crate)]
pub(crate) struct AutostartSettingsState {
    pub(crate) enabled: bool,
}

#[derive(Debug, Clone, Copy, Default)]
#[expect(clippy::redundant_pub_crate)]
pub(crate) struct UpdateSettingsState {
    pub(crate) auto_check_enabled: bool,
    pub(crate) include_prerelease_enabled: bool,
}

#[expect(clippy::redundant_pub_crate)]
pub(crate) struct SettingsEditor {
    pub(crate) hotkey: HotkeyEditorState,
    pub(crate) pending_hotkey: String,
    pub(crate) hotkey_before_recording: String,
    pub(crate) settings_activation_key_input: Entity<InputState>,
    pub(crate) settings_max_history_input: Entity<InputState>,
    pub(crate) settings_max_storage_input: Entity<InputState>,
    _subscriptions: [Subscription; 6],
    pub(crate) scroll: ScrollHandle,
    pub(crate) settings_window_opacity_slider: Entity<SliderState>,
    pub(crate) panel_state: SettingsPanelState,
    pub(crate) theme: theme::ThemeEditor,
    pub(crate) selected_layout: usize,
    pub(crate) layout_select: Entity<SelectState<Vec<SharedString>>>,
    pub(crate) window_opacity_percent: u8,
    pub(crate) autostart: AutostartSettingsState,
    pub(crate) selected_language: usize,
    pub(crate) language_select: Entity<SelectState<Vec<SharedString>>>,
    pub(crate) update_settings: UpdateSettingsState,
}

fn build_window_opacity_slider(
    opacity_percent: u8,
    window: &Window,
    cx: &mut Context<'_, RopyBoard>,
) -> (Entity<SliderState>, Subscription) {
    let slider = cx.new(|_| {
        SliderState::new()
            .min(f32::from(
                crate::config::WindowSettings::MIN_OPACITY_PERCENT,
            ))
            .max(f32::from(
                crate::config::WindowSettings::MAX_OPACITY_PERCENT,
            ))
            .step(1.0)
            .default_value(f32::from(opacity_percent))
    });

    let subscription = cx.subscribe_in(
        &slider,
        window,
        |this, _, event: &SliderEvent, window, cx| match event {
            SliderEvent::Change(value) => this.preview_window_opacity(value.end(), window, cx),
            SliderEvent::Release(_) => this.save_window_opacity(window, cx),
        },
    );
    (slider, subscription)
}

fn layout_mode_items() -> Vec<SharedString> {
    LayoutMode::all()
        .iter()
        .map(|mode| crate::gui::settings::layout_label(*mode))
        .collect()
}

pub(super) fn sync_layout_select_items(
    layout_select: &Entity<SelectState<Vec<SharedString>>>,
    selected_layout: usize,
    window: &mut Window,
    cx: &mut Context<'_, RopyBoard>,
) {
    let items = layout_mode_items();
    layout_select.update(cx, |state, cx| {
        state.set_items(items, window, cx);
        state.set_selected_index(Some(IndexPath::default().row(selected_layout)), window, cx);
    });
}

fn build_layout_select(
    selected_layout: usize,
    window: &mut Window,
    cx: &mut Context<'_, RopyBoard>,
) -> (Entity<SelectState<Vec<SharedString>>>, Subscription) {
    let layout_select = cx.new(|cx| {
        SelectState::new(
            layout_mode_items(),
            Some(IndexPath::default().row(selected_layout)),
            window,
            cx,
        )
    });
    let subscription = cx.subscribe_in(
        &layout_select,
        window,
        |this, _entity, event: &SelectEvent<Vec<SharedString>>, window, cx| {
            let SelectEvent::Confirm(Some(val)) = event else {
                return;
            };
            let options = layout_mode_items();
            if let Some(idx) = options
                .iter()
                .position(|item| item.as_ref() == val.as_ref())
            {
                this.settings_editor.selected_layout = idx;
                this.save_selected_layout(window, cx);
            }
        },
    );
    (layout_select, subscription)
}

fn build_language_select(
    selected_language: usize,
    window: &mut Window,
    cx: &mut Context<'_, RopyBoard>,
) -> (Entity<SelectState<Vec<SharedString>>>, Subscription) {
    let language_items: Vec<SharedString> = crate::gui::settings::available_languages()
        .iter()
        .map(crate::gui::settings::language_display_name)
        .collect();
    let language_select = cx.new(|cx| {
        SelectState::new(
            language_items,
            Some(IndexPath::default().row(selected_language)),
            window,
            cx,
        )
    });
    let subscription = cx.subscribe_in(
        &language_select,
        window,
        |this, _entity, event: &SelectEvent<Vec<SharedString>>, window, cx| {
            let SelectEvent::Confirm(Some(val)) = event else {
                return;
            };
            let langs = crate::gui::settings::available_languages();
            if let Some(idx) = langs
                .iter()
                .position(|l| crate::gui::settings::language_display_name(l) == val.as_ref())
            {
                this.settings_editor.selected_language = idx;
                this.save_selected_language(window, cx);
            }
        },
    );
    (language_select, subscription)
}

impl SettingsEditor {
    pub(super) fn new(window: &mut Window, cx: &mut Context<'_, RopyBoard>) -> Self {
        let settings = crate::gui::settings::GlobalSettings::read(cx, Clone::clone);
        let activation_key = &settings.hotkey.activation_key;
        let layout_mode = settings.layout.mode;
        let activation_key_placeholder = RopyBoard::hotkey_placeholder_text(activation_key);
        let settings_activation_key_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(activation_key_placeholder.clone()));
        let hotkey_subscription = cx.subscribe(
            &settings_activation_key_input,
            |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let settings_max_history_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(settings.storage.max_history_records.to_string())
        });
        let settings_max_storage_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(settings.storage.max_storage_records.to_string())
        });
        let [history_subscription, storage_subscription] = [
            (&settings_max_history_input, StorageLimit::History),
            (&settings_max_storage_input, StorageLimit::Storage),
        ]
        .map(|(input, limit)| {
            cx.subscribe_in(
                input,
                window,
                move |board, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change | InputEvent::Focus => {
                        // Tab reveals the input, but not the error below it.
                        if matches!(limit.edit(board, cx), LimitEdit::Invalid { .. }) {
                            board
                                .settings_editor
                                .scroll
                                .scroll_to_item(crate::gui::panel::settings::STORAGE_SECTION);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => board.save_storage_limit(limit, window, cx),
                    InputEvent::Blur => {}
                },
            )
        });
        let (settings_window_opacity_slider, opacity_subscription) =
            build_window_opacity_slider(settings.window.opacity_percent, window, cx);

        let theme = theme::ThemeEditor::new(window, cx);

        let selected_layout = LayoutMode::all()
            .iter()
            .position(|mode| mode == &layout_mode)
            .unwrap_or_default();
        let (layout_select, layout_subscription) = build_layout_select(selected_layout, window, cx);

        let selected_language = crate::gui::settings::available_languages()
            .iter()
            .position(|lang| lang == &settings.language)
            .unwrap_or(0);
        let (language_select, language_subscription) =
            build_language_select(selected_language, window, cx);

        Self {
            hotkey: HotkeyEditorState::default(),
            pending_hotkey: activation_key.clone(),
            hotkey_before_recording: activation_key.clone(),
            settings_activation_key_input,
            settings_max_history_input,
            settings_max_storage_input,
            _subscriptions: [
                hotkey_subscription,
                history_subscription,
                storage_subscription,
                opacity_subscription,
                layout_subscription,
                language_subscription,
            ],
            scroll: ScrollHandle::new(),
            settings_window_opacity_slider,
            theme,
            selected_layout,
            layout_select,
            window_opacity_percent: settings.window.opacity_percent,
            selected_language,
            language_select,
            autostart: AutostartSettingsState {
                enabled: settings.autostart.enabled,
            },
            update_settings: UpdateSettingsState {
                auto_check_enabled: settings.update.auto_check,
                include_prerelease_enabled: settings.update.include_prerelease,
            },
            panel_state: SettingsPanelState {
                window_opacity_slider_visible: false,
                hover_preview_enabled: settings.preview.hover_preview_enabled,
                space_preview_enabled: settings.preview.space_preview_enabled,
            },
        }
    }
}
