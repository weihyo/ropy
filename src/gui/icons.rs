//! Application icon catalog, selective Lucide asset bundle, and SVG rasterization.

use std::sync::Arc;

use gpui_kit::{
    DevicePixels, SharedString, SvgRenderer, SvgSize,
    assets::{IconName as LucideIcon, icon_assets},
    component::IconNamed,
    size,
};
use thiserror::Error;

// Embed only the extra Lucide icons Ropy uses beyond `gpui_kit::assets::Assets`.
icon_assets!(
    pub(crate) ExtraLucideAssets,
    [
        ArrowUpToLine,
        CircleDot,
        CircleQuestionMark,
        Files,
        Image,
        ListChecks,
        Pin,
        TextAlignStart,
        Trash,
    ]
);

/// Asset path for the embedded vector brand logo.
pub(crate) const BRAND_LOGO_PATH: &str = "logo.svg";
/// Asset path for the macOS monochrome template tray icon.
pub(crate) const TRAY_MONO_PATH: &str = "icons/tray-mono.svg";
/// Asset path for the Windows and Linux color tray icon.
pub(crate) const TRAY_COLOR_PATH: &str = "icons/tray-color.svg";
/// Asset path for the Xiaohongshu social icon.
pub(crate) const XIAOHONGSHU_PATH: &str = "icons/xiaohongshu.svg";

/// Explicit table of Ropy-specific graphic assets embedded in the binary.
pub(crate) const CUSTOM_ASSETS: &[(&str, &[u8])] = &[
    (BRAND_LOGO_PATH, include_bytes!("../../assets/logo.svg")),
    (
        TRAY_MONO_PATH,
        include_bytes!("../../assets/icons/tray-mono.svg"),
    ),
    (
        TRAY_COLOR_PATH,
        include_bytes!("../../assets/icons/tray-color.svg"),
    ),
    (
        XIAOHONGSHU_PATH,
        include_bytes!("../../assets/icons/xiaohongshu.svg"),
    ),
];

/// Custom Ropy UI icons outside the GPUI Kit Lucide catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CustomIcon {
    Xiaohongshu,
}

impl IconNamed for CustomIcon {
    fn path(self) -> SharedString {
        match self {
            Self::Xiaohongshu => XIAOHONGSHU_PATH.into(),
        }
    }
}

/// Extra Lucide icons statically bundled via [`ExtraLucideAssets`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExtraIcon {
    SelectMultiple,
    WindowPin,
    Help,
    FilterText,
    FilterImage,
    FilterFiles,
    RecordPin,
    RecordDelete,
    HotkeyRecord,
}

impl ExtraIcon {
    #[cfg(test)]
    pub(crate) const ALL: &'static [Self] = &[
        Self::SelectMultiple,
        Self::WindowPin,
        Self::Help,
        Self::FilterText,
        Self::FilterImage,
        Self::FilterFiles,
        Self::RecordPin,
        Self::RecordDelete,
        Self::HotkeyRecord,
    ];

    const fn lucide(self) -> LucideIcon {
        match self {
            Self::SelectMultiple => LucideIcon::ListChecks,
            Self::WindowPin => LucideIcon::ArrowUpToLine,
            Self::Help => LucideIcon::CircleQuestionMark,
            Self::FilterText => LucideIcon::TextAlignStart,
            Self::FilterImage => LucideIcon::Image,
            Self::FilterFiles => LucideIcon::Files,
            Self::RecordPin => LucideIcon::Pin,
            Self::RecordDelete => LucideIcon::Trash,
            Self::HotkeyRecord => LucideIcon::CircleDot,
        }
    }
}

impl IconNamed for ExtraIcon {
    fn path(self) -> SharedString {
        self.lucide().path()
    }
}

/// Failure rasterizing an embedded SVG asset to RGBA8 pixels.
#[derive(Debug, Error)]
pub(crate) enum SvgRenderError {
    /// Target raster size was zero or exceeded `i32`.
    #[error("invalid SVG render size: {0}")]
    InvalidSize(u32),
    /// GPUI's SVG parser or rasterizer failed.
    #[error("failed to render SVG: {0}")]
    Render(String),
}

/// Rasterize an SVG document to square unpremultiplied RGBA8 pixels.
pub(crate) fn render_svg_rgba(
    bytes: &[u8],
    target_size: u32,
) -> Result<(Vec<u8>, u32, u32), SvgRenderError> {
    if target_size == 0 {
        return Err(SvgRenderError::InvalidSize(target_size));
    }
    let target_px =
        i32::try_from(target_size).map_err(|_| SvgRenderError::InvalidSize(target_size))?;
    let renderer = SvgRenderer::new(Arc::new(()));
    let parsed = renderer
        .parse_svg(bytes)
        .map_err(|error| SvgRenderError::Render(error.to_string()))?;
    let image = renderer
        .render_parsed(
            &parsed,
            SvgSize::ExactSize(size(DevicePixels(target_px), DevicePixels(target_px))),
        )
        .map_err(|error| SvgRenderError::Render(error.to_string()))?;
    let rendered_size = image.size(0);
    let width = u32::try_from(rendered_size.width.0)
        .map_err(|_| SvgRenderError::Render("rendered width was negative".into()))?;
    let height = u32::try_from(rendered_size.height.0)
        .map_err(|_| SvgRenderError::Render("rendered height was negative".into()))?;
    let bgra = image
        .as_bytes(0)
        .ok_or_else(|| SvgRenderError::Render("rendered image contained no frame".into()))?;
    // `SvgRenderer::render_parsed` outputs unpremultiplied BGRA8; swap to RGBA8.
    let mut rgba = bgra.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    Ok((rgba, width, height))
}
