use gpui_kit::{
    Context, Div, InteractiveElement, Keystroke, ScrollHandle, SharedString,
    StatefulInteractiveElement,
    base::{InteractiveElementExt, TestSupportExt},
    component::{
        ActiveTheme, IconName, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        kbd::Kbd,
        scroll::ScrollableElement,
    },
    div,
    prelude::{IntoElement, ParentElement, Styled},
};

/// Direction keys read as arrows on every platform, not only macOS.
/// On macOS, forward delete uses `⌦` so it stays distinct from backspace (`⌫`).
fn display_key_glyph(key: &str) -> Option<&'static str> {
    match key {
        "up" => Some("\u{2191}"),
        "down" => Some("\u{2193}"),
        "left" => Some("\u{2190}"),
        "right" => Some("\u{2192}"),
        #[cfg(target_os = "macos")]
        "delete" => Some("\u{2326}"),
        _ => None,
    }
}

/// Copy of a keystroke with platform-consistent display glyphs.
pub(super) fn display_keystroke(key: &Keystroke) -> Keystroke {
    let Some(glyph) = display_key_glyph(&key.key) else {
        return key.clone();
    };
    let mut display = key.clone();
    glyph.clone_into(&mut display.key);
    display
}

/// Key label built from the display keystroke.
pub(super) fn keystroke_label(key: &Keystroke) -> String {
    Kbd::format(&display_keystroke(key))
}

/// Keep the viewport addressable separately from Kit's variable-height content.
pub(super) fn panel_scroll(id: &'static str, content: Div) -> impl IntoElement {
    div().id(id).test_support().flex_1().min_h_0().child(
        content
            .overflow_y_scrollbar()
            .id((gpui_kit::ElementId::from(id), "scroll")),
    )
}

/// Settings and shortcuts must also reveal invalid fields outside the viewport.
pub(super) fn tracked_panel_scroll(
    id: &'static str,
    content: Div,
    scroll: &ScrollHandle,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .relative()
        .flex_1()
        .min_h_0()
        .child(
            content
                .id("scroll-area")
                .size_full()
                .overflow_y_scroll()
                .lock_scroll_axis()
                .track_scroll(scroll),
        )
        .vertical_scrollbar(scroll)
}

/// Balanced side slots keep the title centered whatever the leading and
/// trailing controls measure.
fn panel_header<T, L, R>(
    title: impl Into<SharedString>,
    leading: L,
    trailing: R,
    cx: &Context<'_, T>,
) -> impl IntoElement
where
    L: IntoElement,
    R: IntoElement,
{
    let header = h_flex()
        .flex_shrink_0()
        .gap_2()
        .mb_4()
        .pt_4()
        .child(div().flex_1().flex().items_center().child(leading))
        .child(
            div()
                .min_w_0()
                .text_center()
                .text_lg()
                .text_color(cx.theme().foreground)
                .font_weight(gpui_kit::FontWeight::BOLD)
                .child(title.into()),
        )
        .child(div().flex_1().flex().justify_end().child(trailing));

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let header = header.on_mouse_down(gpui_kit::MouseButton::Left, |_, window, _cx| {
        crate::gui::utils::start_window_drag(window);
    });

    header
}

pub(super) fn panel_back_button(id: &'static str) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .icon(IconName::ArrowLeft)
        .accessibility_label(rust_i18n::t!("back"))
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
}

pub(super) fn panel_header_with_back<T, B>(
    title: impl Into<SharedString>,
    back_button: B,
    cx: &Context<'_, T>,
) -> impl IntoElement
where
    B: IntoElement,
{
    panel_header(title, back_button, div(), cx)
}

/// Panel header with a back control on the left and an action on the right.
pub(super) fn panel_header_with_back_and_action<T, B, A>(
    title: impl Into<SharedString>,
    back_button: B,
    action: A,
    cx: &Context<'_, T>,
) -> impl IntoElement
where
    B: IntoElement,
    A: IntoElement,
{
    panel_header(title, back_button, action, cx)
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "The static fixture keystrokes must parse before formatting"
    )]

    use gpui_kit::Keystroke;
    use rstest::rstest;

    use super::keystroke_label;

    #[rstest]
    #[case("backspace", "\u{232b}", "Backspace")]
    #[case("delete", "\u{2326}", "Delete")]
    #[case("shift-delete", "\u{21e7}\u{2326}", "Shift+Delete")]
    #[case("up", "\u{2191}", "\u{2191}")]
    fn test_keystroke_label_distinguishes_backspace_and_forward_delete(
        #[case] input: &'static str,
        #[case] expected_macos: &str,
        #[case] expected_other: &str,
    ) {
        let keystroke = Keystroke::parse(input).unwrap();
        let expected = if cfg!(target_os = "macos") {
            expected_macos
        } else {
            expected_other
        };
        assert_eq!(keystroke_label(&keystroke), expected);
    }
}
