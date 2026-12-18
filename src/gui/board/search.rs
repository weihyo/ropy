use gpui_kit::{
    Context, Focusable, Window,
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
use crate::gui::icons::ExtraIcon;
pub(crate) use ropy_core::search::{ContentFilter, SearchOptions, filter_records_by_query};

/// Cycle to the adjacent `ContentFilter` in display order.
///
/// Order matches the filter buttons in the search bar header: `All → Text →
/// Image → Files → All`. `forward = true` advances; `false` walks backward.
pub(crate) const fn next_content_filter(current: ContentFilter, forward: bool) -> ContentFilter {
    const CYCLE: [ContentFilter; 4] = [
        ContentFilter::All,
        ContentFilter::Text,
        ContentFilter::Image,
        ContentFilter::Files,
    ];
    let len = CYCLE.len();
    let index = match current {
        ContentFilter::All => 0,
        ContentFilter::Text => 1,
        ContentFilter::Image => 2,
        ContentFilter::Files => 3,
    };
    let next = if forward {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    };
    CYCLE[next]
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

fn search_capsule(cx: &gpui_kit::App) -> gpui_kit::Div {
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
    cx: &gpui_kit::App,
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

fn render_filter_buttons(board: &RopyBoard, cx: &Context<'_, RopyBoard>) -> impl IntoElement {
    let content_filter = |filter, id, icon, label| {
        filter_button(
            id,
            icon,
            board.filter_state.content_filter == filter,
            label,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_content_filter(filter);
            this.sync_filtered_records_and_reveal(cx);
            cx.notify();
        }))
    };
    search_capsule(cx)
        .key_context("RopyCommand")
        .child(content_filter(
            ContentFilter::Text,
            "filter-text-btn",
            Icon::new(ExtraIcon::FilterText),
            t!("filter_text"),
        ))
        .child(content_filter(
            ContentFilter::Image,
            "filter-image-btn",
            Icon::new(ExtraIcon::FilterImage),
            t!("filter_image"),
        ))
        .child(content_filter(
            ContentFilter::Files,
            "filter-files-btn",
            Icon::new(ExtraIcon::FilterFiles),
            t!("filter_files"),
        ))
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
        .child(render_filter_buttons(board, cx))
        .child(render_favorites_button(board, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_content_filter_cycles_forward() {
        assert_eq!(
            next_content_filter(ContentFilter::All, true),
            ContentFilter::Text
        );
        assert_eq!(
            next_content_filter(ContentFilter::Text, true),
            ContentFilter::Image
        );
        assert_eq!(
            next_content_filter(ContentFilter::Image, true),
            ContentFilter::Files
        );
        assert_eq!(
            next_content_filter(ContentFilter::Files, true),
            ContentFilter::All
        );
    }

    #[test]
    fn next_content_filter_cycles_backward() {
        assert_eq!(
            next_content_filter(ContentFilter::All, false),
            ContentFilter::Files
        );
        assert_eq!(
            next_content_filter(ContentFilter::Files, false),
            ContentFilter::Image
        );
        assert_eq!(
            next_content_filter(ContentFilter::Image, false),
            ContentFilter::Text
        );
        assert_eq!(
            next_content_filter(ContentFilter::Text, false),
            ContentFilter::All
        );
    }
}
