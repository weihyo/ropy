use gpui_kit::{px, size};

const DEFAULT_WINDOW_WIDTH_PX: f32 = 400.0;
const DEFAULT_WINDOW_HEIGHT_PX: f32 = 550.0;

pub(crate) const fn default_window_size() -> gpui_kit::Size<gpui_kit::Pixels> {
    size(px(DEFAULT_WINDOW_WIDTH_PX), px(DEFAULT_WINDOW_HEIGHT_PX))
}
