use gpui_kit::{
    App, Context, Focusable, Window,
    component::{
        ActiveTheme, Icon, IconName, Sizable, ThemeStyled,
        button::{Button, ButtonVariants},
        h_flex,
        input::Input,
    },
    div,
    prelude::{FluentBuilder, InteractiveElement, IntoElement, ParentElement, Styled},
};
use rust_i18n::t;

use super::RopyBoard;
use crate::{
    config::{CaptureFormat, CaptureSettings},
    gui::{icons::ExtraIcon, settings::GlobalSettings},
};
pub(crate) use ropy_core::search::{ContentFilter, SearchOptions, filter_records_by_query};

/// All always includes old records, even for formats no longer captured.
/// Plain and rich text share a button. A single category needs no selector.
fn filter_cycle(capture: &CaptureSettings) -> &'static [ContentFilter] {
    use ContentFilter::{All, Files, Image, Text};

    let formats = &capture.formats;
    let text = formats.contains(&CaptureFormat::Text) || formats.contains(&CaptureFormat::RichText);
    let image = formats.contains(&CaptureFormat::Image);
    let files = formats.contains(&CaptureFormat::Files);
    match (text, image, files) {
        (true, true, true) => &[All, Text, Image, Files],
        (true, true, false) => &[All, Text, Image],
        (true, false, true) => &[All, Text, Files],
        (false, true, true) => &[All, Image, Files],
        _ => &[All],
    }
}

pub(super) fn content_filter_cycle(cx: &App) -> &'static [ContentFilter] {
    GlobalSettings::read(cx, |settings| filter_cycle(&settings.capture))
}

fn next_content_filter(
    cycle: &[ContentFilter],
    current: ContentFilter,
    forward: bool,
) -> ContentFilter {
    let Some(index) = cycle.iter().position(|&item| item == current) else {
        return ContentFilter::All;
    };
    let step = if forward { 1 } else { cycle.len() - 1 };
    cycle[(index + step) % cycle.len()]
}

impl RopyBoard {
    pub(super) fn cycle_content_filter(&mut self, forward: bool, cx: &mut Context<'_, Self>) {
        let current = self.filter_state.content_filter;
        let next = next_content_filter(content_filter_cycle(cx), current, forward);
        if next != current {
            self.filter_state.content_filter = next;
            self.sync_filtered_records_and_reveal(cx);
            cx.notify();
        }
    }
}

fn create_case_sensitive_button(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> Button {
    filter_button(
        "search-case-sensitive-btn",
        Icon::new(IconName::CaseSensitive),
        board.filter_state.search_options.case_sensitive,
        t!("search_case_sensitive"),
        cx,
    )
    .small()
    .on_click(cx.listener(|this, _, _, cx| {
        this.toggle_case_sensitive_search();
        this.sync_filtered_records_and_reveal(cx);
        cx.notify();
    }))
}

fn create_whole_word_button(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> Button {
    filter_button(
        "search-whole-word-btn",
        Icon::new(IconName::WholeWord),
        board.filter_state.search_options.whole_word,
        t!("search_match_whole_word"),
        cx,
    )
    .small()
    .on_click(cx.listener(|this, _, _, cx| {
        this.toggle_whole_word_search();
        this.sync_filtered_records_and_reveal(cx);
        cx.notify();
    }))
}

/// Render the search input field with search options
fn render_search_field(
    board: &RopyBoard,
    window: &Window,
    cx: &Context<'_, RopyBoard>,
) -> impl IntoElement {
    search_capsule(cx)
        .flex_1()
        .min_w_0()
        .when(
            board.search_input.focus_handle(cx).is_focused(window),
            |field| field.focus_ring_style(window, cx),
        )
        .child(
            Input::new(&board.search_input)
                .id("history-search")
                .aria_label(t!("search_records"))
                .appearance(false)
                .flex_1()
                .min_w_0()
                .px_1()
                .py_1()
                .prefix(Icon::new(IconName::Search).size_4())
                .suffix(
                    h_flex()
                        .key_context("RopyCommand")
                        .gap_0p5()
                        .child(div().w_px().h_3().bg(cx.theme().border).opacity(0.45))
                        .child(create_case_sensitive_button(board, cx))
                        .child(create_whole_word_button(board, cx)),
                ),
        )
}

fn search_capsule(cx: &App) -> gpui_kit::Div {
    h_flex()
        .bg(cx.theme().tokens.secondary)
        .border_1()
        .border_color(cx.theme().border)
        .rounded_full_style(cx)
        .p_0p5()
        .gap_0p5()
}

fn filter_button(
    id: &'static str,
    icon: Icon,
    selected: bool,
    label: impl Into<gpui_kit::SharedString>,
    cx: &App,
) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .when(selected, ButtonVariants::primary)
        .toggled(selected)
        .icon(icon)
        .accessibility_label(label.clone())
        .tooltip(label)
        .rounded_full_style(cx)
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
}

fn render_filter_buttons(
    board: &RopyBoard,
    cx: &Context<'_, RopyBoard>,
) -> Option<impl IntoElement> {
    let cycle = content_filter_cycle(cx);
    if cycle.len() == 1 {
        return None;
    }
    let buttons = cycle.iter().filter_map(|&filter| {
        let (id, icon, label) = match filter {
            ContentFilter::All => return None,
            ContentFilter::Text => ("filter-text-btn", ExtraIcon::FilterText, t!("filter_text")),
            ContentFilter::Image => (
                "filter-image-btn",
                ExtraIcon::FilterImage,
                t!("filter_image"),
            ),
            ContentFilter::Files => (
                "filter-files-btn",
                ExtraIcon::FilterFiles,
                t!("filter_files"),
            ),
        };
        let selected = board.filter_state.content_filter == filter;
        Some(
            filter_button(id, Icon::new(icon), selected, label, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.toggle_content_filter(filter);
                    this.sync_filtered_records_and_reveal(cx);
                    cx.notify();
                },
            )),
        )
    });
    Some(
        search_capsule(cx)
            .key_context("RopyCommand")
            .children(buttons),
    )
}

fn render_favorites_button(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let favorites_only = board.filter_state.favorites_only;
    search_capsule(cx).key_context("RopyCommand").child(
        filter_button(
            "filter-favorites-btn",
            Icon::new(if favorites_only {
                IconName::StarFill
            } else {
                IconName::Star
            }),
            favorites_only,
            t!("filter_favorites"),
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_favorites_only();
            this.sync_filtered_records_and_reveal(cx);
            cx.notify();
        })),
    )
}

/// Render the search input section with content type filter buttons
pub(super) fn render_search_input(
    board: &RopyBoard,
    window: &Window,
    cx: &Context<'_, RopyBoard>,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .mb_4()
        .gap_2()
        .child(render_search_field(board, window, cx))
        .children(render_filter_buttons(board, cx))
        .child(render_favorites_button(board, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_filters_follow_capture_categories_in_both_directions() {
        use ContentFilter::{All, Files, Image, Text};

        let mut capture = CaptureSettings::default();
        let all = filter_cycle(&capture);
        assert_eq!(all, [All, Text, Image, Files]);
        for (current, next) in [(All, Text), (Text, Image), (Image, Files), (Files, All)] {
            assert_eq!(next_content_filter(all, current, true), next);
            assert_eq!(next_content_filter(all, next, false), current);
        }

        capture.formats.remove(&CaptureFormat::Text);
        assert_eq!(filter_cycle(&capture), all);
        capture.formats.remove(&CaptureFormat::RichText);
        assert_eq!(filter_cycle(&capture), [All, Image, Files]);
        capture.formats = [CaptureFormat::Text, CaptureFormat::RichText].into();
        assert_eq!(filter_cycle(&capture), [All]);
        capture.formats.clear();
        assert_eq!(filter_cycle(&capture), [All]);
    }
}
