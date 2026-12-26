use gpui_kit::{
    AppContext, Context, Entity, ScrollAnchor, ScrollHandle, SharedString, Subscription, Window,
    component::{
        IndexPath,
        input::{InputEvent, InputState},
        select::{SelectEvent, SelectItem, SelectState},
        slider::{SliderEvent, SliderState},
    },
};

use super::RopyBoard;
use crate::config::{LayoutMode, language_id::Language};

pub(in crate::gui) mod theme;

#[derive(Debug, Clone, Copy, Default)]
pub(in crate::gui) struct HotkeyEditorState {
    pub(in crate::gui) recording: bool,
    pub(in crate::gui) saving: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub(in crate::gui) struct SettingsPanelState {
    pub(in crate::gui) window_opacity_slider_visible: bool,
}

#[derive(Debug, Clone)]
pub(in crate::gui) struct SelectOption<T> {
    value: T,
    title: SharedString,
}

impl<T: Clone + PartialEq> SelectItem for SelectOption<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &T {
        &self.value
    }
}

pub(in crate::gui) struct SettingsEditor {
    pub(in crate::gui) hotkey: HotkeyEditorState,
    pub(in crate::gui) pending_hotkey: String,
    pub(in crate::gui) hotkey_before_recording: String,
    pub(in crate::gui) settings_activation_key_input: Entity<InputState>,
    pub(in crate::gui) settings_max_storage_input: Entity<InputState>,
    _subscriptions: [Subscription; 5],
    pub(in crate::gui) scroll: ScrollHandle,
    pub(in crate::gui) storage_limit_anchor: ScrollAnchor,
    pub(in crate::gui) settings_window_opacity_slider: Entity<SliderState>,
    pub(in crate::gui) panel_state: SettingsPanelState,
    pub(in crate::gui) theme: theme::ThemeEditor,
    pub(in crate::gui) layout_select: Entity<SelectState<Vec<SelectOption<LayoutMode>>>>,
    pub(in crate::gui) window_opacity_percent: u8,
    pub(in crate::gui) language_select: Entity<SelectState<Vec<SelectOption<Language>>>>,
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

fn layout_mode_items() -> Vec<SelectOption<LayoutMode>> {
    LayoutMode::all()
        .into_iter()
        .map(|mode| SelectOption {
            value: mode,
            title: crate::gui::settings::layout_label(mode),
        })
        .collect()
}

pub(super) fn sync_layout_select_items(
    layout_select: &Entity<SelectState<Vec<SelectOption<LayoutMode>>>>,
    selected_layout: LayoutMode,
    window: &mut Window,
    cx: &mut Context<'_, RopyBoard>,
) {
    let items = layout_mode_items();
    layout_select.update(cx, |state, cx| {
        state.set_items(items, window, cx);
        state.set_selected_value(&selected_layout, window, cx);
    });
}

fn build_layout_select(
    selected_layout: LayoutMode,
    window: &mut Window,
    cx: &mut Context<'_, RopyBoard>,
) -> (
    Entity<SelectState<Vec<SelectOption<LayoutMode>>>>,
    Subscription,
) {
    let items = layout_mode_items();
    let index = items
        .iter()
        .position(|item| item.value == selected_layout)
        .map(|ix| IndexPath::default().row(ix));
    let layout_select = cx.new(|cx| SelectState::new(items, index, window, cx));
    let subscription = cx.subscribe_in(
        &layout_select,
        window,
        |this, _entity, event: &SelectEvent<Vec<SelectOption<LayoutMode>>>, window, cx| {
            if let SelectEvent::Confirm(Some(mode)) = event {
                this.save_selected_layout(*mode, window, cx);
            }
        },
    );
    (layout_select, subscription)
}

fn build_language_select(
    selected_language: &Language,
    window: &mut Window,
    cx: &mut Context<'_, RopyBoard>,
) -> (
    Entity<SelectState<Vec<SelectOption<Language>>>>,
    Subscription,
) {
    let items: Vec<SelectOption<Language>> = crate::gui::settings::available_languages()
        .into_iter()
        .map(|language| {
            let title = crate::gui::settings::language_display_name(&language);
            SelectOption {
                value: language,
                title,
            }
        })
        .collect();
    let index = items
        .iter()
        .position(|item| item.value == *selected_language)
        .or_else(|| (!items.is_empty()).then_some(0))
        .map(|ix| IndexPath::default().row(ix));
    let language_select = cx.new(|cx| SelectState::new(items, index, window, cx));
    let subscription = cx.subscribe_in(
        &language_select,
        window,
        |this, _entity, event: &SelectEvent<Vec<SelectOption<Language>>>, window, cx| {
            if let SelectEvent::Confirm(Some(language)) = event {
                this.save_selected_language(language, window, cx);
            }
        },
    );
    (language_select, subscription)
}

impl SettingsEditor {
    pub(super) fn new(window: &mut Window, cx: &mut Context<'_, RopyBoard>) -> Self {
        let settings = crate::gui::settings::GlobalSettings::read(cx, Clone::clone);
        let activation_key = &settings.hotkey.activation_key;
        let activation_key_placeholder = RopyBoard::hotkey_placeholder_text(activation_key);
        let settings_activation_key_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(activation_key_placeholder));
        let hotkey_subscription = cx.subscribe(
            &settings_activation_key_input,
            |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let settings_max_storage_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(settings.storage.max_storage_records.to_string())
        });
        let storage_subscription = cx.subscribe_in(
            &settings_max_storage_input,
            window,
            |board, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change | InputEvent::Focus => {
                    // The Storage card can be taller than the viewport. Reveal the field and its feedback.
                    if board.storage_edit(cx).shows_feedback() {
                        board
                            .settings_editor
                            .storage_limit_anchor
                            .scroll_to(window, cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => board.save_storage_limit(window, cx),
                InputEvent::Blur => {}
            },
        );
        let (settings_window_opacity_slider, opacity_subscription) =
            build_window_opacity_slider(settings.window.opacity_percent, window, cx);

        let scroll = ScrollHandle::new();
        let theme = theme::ThemeEditor::new(window, cx);
        let (layout_select, layout_subscription) =
            build_layout_select(settings.layout.mode, window, cx);
        let (language_select, language_subscription) =
            build_language_select(&settings.language, window, cx);

        Self {
            hotkey: HotkeyEditorState::default(),
            pending_hotkey: activation_key.clone(),
            hotkey_before_recording: activation_key.clone(),
            settings_activation_key_input,
            settings_max_storage_input,
            _subscriptions: [
                hotkey_subscription,
                storage_subscription,
                opacity_subscription,
                layout_subscription,
                language_subscription,
            ],
            storage_limit_anchor: ScrollAnchor::for_handle(scroll.clone()),
            scroll,
            settings_window_opacity_slider,
            theme,
            layout_select,
            window_opacity_percent: settings.window.opacity_percent,
            language_select,
            panel_state: SettingsPanelState::default(),
        }
    }
}
