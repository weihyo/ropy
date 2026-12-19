//! GUI-specific application resources: embedded assets, theme configuration,
//! and window creation.

use std::{
    borrow::Cow,
    sync::{Arc, Mutex},
};

use gpui_kit::{
    App, AppContext, AssetSource, Bounds, Entity, Task, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions,
    component::{Colorize, Root, ThemeMode as ComponentThemeMode, theme::Theme},
    rgb,
};

use crate::{
    clipboard::CopyTracker,
    gui::{
        SharedRecords,
        board::RopyBoard,
        constants::default_window_size,
        icons::{CUSTOM_ASSETS, ExtraLucideAssets},
        settings::GlobalSettings,
        surface_with_opacity,
        theme::{ThemeDefinition, ThemeId, ThemeMode},
    },
};

pub(crate) const MAIN_WINDOW_TITLE: &str = "Ropy";

#[cfg(target_os = "linux")]
impl gpui_kit::Global for crate::linux::hyprland::PopupRules {}

/// Application asset source combining explicit custom assets, selectively
/// bundled Lucide icons, and GPUI Kit's default component icon bundle.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Assets;

impl Assets {
    /// Return raw bytes for an explicit Ropy-specific embedded asset.
    pub(crate) fn get(path: &str) -> Option<&'static [u8]> {
        CUSTOM_ASSETS
            .iter()
            .find_map(|&(asset_path, data)| (asset_path == path).then_some(data))
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some(data) = Self::get(path) {
            return Ok(Some(Cow::Borrowed(data)));
        }
        if let Some(data) = ExtraLucideAssets.load(path)? {
            return Ok(Some(data));
        }
        Ok(gpui_kit::assets::Assets::get(path).map(|data| data.data))
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        let mut paths: Vec<_> = CUSTOM_ASSETS
            .iter()
            .map(|&(asset_path, _)| asset_path)
            .filter(|asset_path| asset_path.starts_with(path))
            .map(Into::into)
            .chain(ExtraLucideAssets.list(path)?)
            .chain(
                gpui_kit::assets::Assets::iter()
                    .filter_map(|p| p.starts_with(path).then(|| p.into())),
            )
            .collect();
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

pub(crate) struct OpenedPopup {
    pub(crate) handle: WindowHandle<Root>,
    pub(crate) board: Entity<RopyBoard>,
}

/// Normal startup keeps the popup hidden. The interactive demo has no tray.
pub(crate) fn create_window(
    cx: &mut App,
    shared_records: SharedRecords,
    last_copy: Arc<Mutex<CopyTracker>>,
    copy_tx: async_channel::Sender<crate::clipboard::CopyRequest>,
) -> Task<gpui_kit::Result<OpenedPopup>> {
    open_window(cx, None, move |window, cx| {
        cx.new(|cx| RopyBoard::new(shared_records, last_copy, copy_tx, window, cx))
    })
}

#[cfg(test)]
pub(crate) fn reopen_window(
    cx: &mut App,
    board: Entity<RopyBoard>,
) -> Task<gpui_kit::Result<OpenedPopup>> {
    reopen_window_traced(cx, board, None)
}

pub(crate) fn reopen_window_traced(
    cx: &mut App,
    board: Entity<RopyBoard>,
    trace: Option<super::activation_trace::ActivationSpan>,
) -> Task<gpui_kit::Result<OpenedPopup>> {
    open_window(cx, trace, move |window, cx| {
        board.update(cx, |board, cx| {
            board.attach_window_traced(window, trace, cx);
        });
        if let Some(span) = trace {
            let weak_board = board.downgrade();
            window.on_next_frame(move |_, cx| {
                span.milestone("first_frame_tick");
                let _ = weak_board.update(cx, |board, _| {
                    board.mark_activation_configured(span);
                });
            });
        }
        board
    })
}

#[derive(Debug, thiserror::Error)]
enum PopupError {
    #[error("expected a Kit popup root")]
    UnexpectedRoot,
    #[cfg(test)]
    #[error("test window did not open")]
    TestWindowPending,
}

fn open_window(
    cx: &mut App,
    trace: Option<super::activation_trace::ActivationSpan>,
    build_board: impl FnOnce(&mut Window, &mut App) -> Entity<RopyBoard> + 'static,
) -> Task<gpui_kit::Result<OpenedPopup>> {
    let bounds = Bounds::centered(None, default_window_size(), cx);
    #[cfg(not(target_os = "linux"))]
    let _ = trace;
    #[cfg(target_os = "linux")]
    if let Some(rules) = cx.try_global::<crate::linux::hyprland::PopupRules>() {
        let rule_start = trace.map(|_| super::activation_trace::monotonic_ns());
        let result = rules.prepare(bounds.size.width.into(), bounds.size.height.into());
        if let (Some(span), Some(started)) = (trace, rule_start) {
            let duration_us =
                super::activation_trace::monotonic_ns().saturating_sub(started) / 1_000;
            let cached = result.as_ref().copied().unwrap_or(false);
            span.rule_prepare(cached, duration_us, result.is_ok());
        }
        if let Err(error) = result {
            tracing::warn!(%error, "failed to prepare Hyprland floating popup");
        }
    }
    let window_opacity_percent = GlobalSettings::read(cx, |s| s.window.opacity_percent);
    let opening = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            kind: WindowKind::PopUp,
            app_id: Some("com.ropy.app".into()),
            titlebar: None,
            show: crate::demo::active(cx),
            window_background: background_appearance_for_opacity(window_opacity_percent),
            ..Default::default()
        },
        cx,
        move |window, cx| {
            window.set_window_title(MAIN_WINDOW_TITLE);
            apply_current_theme(window, cx, window_opacity_percent);
            apply_window_opacity(window, window_opacity_percent);

            build_board(window, cx)
        },
    );
    cx.spawn(async move |_| {
        let (handle, board) = opening.await?;
        let handle = handle
            .downcast::<Root>()
            .ok_or(PopupError::UnexpectedRoot)?;
        Ok(OpenedPopup { handle, board })
    })
}

#[cfg(test)]
pub(crate) fn wait_for_test_window<T: 'static>(
    cx: &gpui_kit::TestAppContext,
    open: impl FnOnce(&mut App) -> Task<gpui_kit::Result<T>>,
) -> gpui_kit::Result<T> {
    use std::{
        pin::pin,
        task::{Context, Poll, Waker},
    };

    let mut task = pin!(cx.update(open));
    cx.run_until_parked();
    match task.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => Err(PopupError::TestWindowPending.into()),
    }
}

#[cfg(test)]
pub(crate) fn full_window_solid_backgrounds(window: &Window) -> Vec<gpui_kit::Hsla> {
    let viewport = window.viewport_size();
    let scale = window.scale_factor();
    let target_w = f32::from(viewport.width) * scale;
    let target_h = f32::from(viewport.height) * scale;
    window
        .painted_quads()
        .into_iter()
        .filter(|quad| {
            (quad.bounds.size.width.as_f32() - target_w).abs() < 1.0
                && (quad.bounds.size.height.as_f32() - target_h).abs() < 1.0
        })
        .filter_map(|quad| quad.background.as_solid())
        .filter(|color| color.a > 0.0)
        .collect()
}

pub(crate) const fn background_appearance_for_opacity(
    opacity_percent: u8,
) -> WindowBackgroundAppearance {
    if opacity_percent < 100 {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

pub(crate) fn apply_window_opacity(window: &Window, opacity_percent: u8) {
    window.set_background_appearance(background_appearance_for_opacity(opacity_percent));
}

/// Apply the saved appearance strategy using this window's OS appearance.
pub(crate) fn apply_current_theme(window: &mut Window, cx: &mut App, opacity_percent: u8) {
    let mode = window.appearance().into();
    let id = GlobalSettings::read(cx, |settings| {
        super::theme::ThemeCatalog::global(cx).resolve(settings, mode)
    });
    set_app_theme(window, cx, &id, opacity_percent);
}

/// Set the application theme from a catalog or bundled theme definition.
/// Surface tokens include window opacity; consumers must use them unchanged.
pub(crate) fn set_app_theme(
    window: &mut Window,
    cx: &mut App,
    theme_id: &ThemeId,
    opacity_percent: u8,
) {
    let app_theme = super::theme::ThemeCatalog::global(cx)
        .get(theme_id)
        .cloned()
        .unwrap_or_else(|| ThemeDefinition::load_or_default(theme_id));
    let component_mode = match app_theme.mode() {
        ThemeMode::Light => ComponentThemeMode::Light,
        ThemeMode::Dark => ComponentThemeMode::Dark,
    };
    let palette = app_theme.palette();

    Theme::change(component_mode, Some(window), cx);

    let surface = |color| surface_with_opacity(color, opacity_percent);

    Theme::update(cx, |theme| {
        theme.background = surface(rgb(palette.background).into());
        theme.foreground = rgb(palette.foreground).into();
        theme.secondary = surface(rgb(palette.secondary).into());
        theme.secondary_foreground = rgb(palette.secondary_foreground).into();
        theme.border = surface(rgb(palette.border).into());
        theme.accent = surface(rgb(palette.accent).into());
        theme.accent_foreground = rgb(palette.accent_foreground).into();
        theme.muted = surface(rgb(palette.muted).into());
        theme.muted_foreground = rgb(palette.muted_foreground).into();
        theme.input = surface(rgb(palette.input).into());
        theme.primary = surface(rgb(palette.primary).into());
        theme.primary_foreground = rgb(palette.primary_foreground).into();
        theme.primary_hover = surface(rgb(palette.primary_hover).into());
        theme.primary_active = surface(rgb(palette.primary_active).into());
        // Danger is read directly as error text and icon foreground by Alert,
        // Notification, and action icons; filled danger buttons use button_danger.
        theme.danger = rgb(palette.danger).into();
        theme.danger_foreground = rgb(palette.danger_foreground).into();
        theme.popover = surface(rgb(palette.popover).into());
        theme.popover_foreground = rgb(palette.popover_foreground).into();
        theme.selection = surface(rgb(palette.selection).into());
        theme.ring = surface(rgb(palette.ring).into());
        theme.list_hover = surface(rgb(palette.list_hover).into());
        theme.list_active = surface(rgb(palette.list_active).into());
        theme.scrollbar_thumb = surface(rgb(palette.scrollbar_thumb).into());

        // Theme::update reconciles same-name colors/tokens, but does not rerun
        // schema fallbacks. Project our compact palette onto the tokens read by
        // the components Ropy uses, rather than leaving the framework palette.
        theme.secondary_hover = theme.list_hover;
        theme.secondary_active = theme.list_active;
        theme.button = theme.secondary;
        theme.button_foreground = theme.secondary_foreground;
        theme.button_hover = theme.list_hover;
        theme.button_active = theme.list_active;
        theme.button_primary = theme.primary;
        theme.button_primary_foreground = theme.primary_foreground;
        theme.button_primary_hover = theme.primary_hover;
        theme.button_primary_active = theme.primary_active;
        theme.button_secondary = theme.secondary;
        theme.button_secondary_foreground = theme.secondary_foreground;
        theme.button_secondary_hover = theme.secondary_hover;
        theme.button_secondary_active = theme.secondary_active;
        let button_danger = surface(rgb(palette.danger).into());
        theme.danger_hover = button_danger.darken(0.05);
        theme.danger_active = button_danger.darken(0.1);
        theme.button_danger = button_danger;
        theme.button_danger_foreground = theme.danger_foreground;
        theme.button_danger_hover = theme.danger_hover;
        theme.button_danger_active = theme.danger_active;
        theme.switch = theme.secondary_active;
        theme.switch_thumb = theme.background;
        theme.slider_bar = theme.primary;
        theme.slider_thumb = surface(rgb(palette.primary_foreground).into());
        theme.colors.list = theme.background;
        // Highlighted match text is foreground, not a translucent window surface.
        theme.colors.list_highlight_foreground = rgb(palette.primary).into();
        // Scrollbar tracks overlay scrolled content, so keep them transparent to
        // avoid stacking an extra backdrop strip over translucent windows or cards.
        theme.scrollbar = gpui_kit::transparent_black();
        theme.scrollbar_thumb_hover = theme.scrollbar_thumb;
        theme.status_bar = theme.secondary;
        theme.status_bar_border = theme.border;
        theme.window_border = theme.border;
        theme.drag_border = theme.ring;
        // A caret is foreground, not a translucent window surface.
        theme.caret = rgb(palette.primary).into();
        theme.notification.placement = gpui_kit::Anchor::BottomRight;
        theme.notification.margins.right = gpui_kit::px(12.);
    });
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use gpui_kit::{Anchor, AssetSource, TestAppContext, rgb, solid_background};
    use rstest::rstest;

    use super::{Assets, set_app_theme};
    use crate::gui::{theme::ThemeDefinition, utils::surface_with_opacity};

    #[gpui_kit::test]
    #[expect(
        clippy::unwrap_used,
        reason = "test window setup and update must succeed"
    )]
    fn test_board_surfaces_apply_window_opacity_once(cx: &mut TestAppContext) {
        use std::sync::{Arc, Mutex, RwLock};

        use gpui_kit::{AppContext, component::ActiveTheme, test::TestWindowExt};

        use crate::{
            clipboard::CopyTracker,
            config::Settings,
            gui::{board::RopyBoard, repository::GlobalRepository, settings::GlobalSettings},
            repository::{ClipboardRecord, ContentType},
        };

        cx.update(|cx| {
            gpui_kit::init(cx);
            let mut settings = Settings::default();
            settings.window.opacity_percent = 50;
            cx.set_global(GlobalSettings::new(settings));
            cx.set_global(GlobalRepository::new(None));
        });
        let (handle, _) = super::wait_for_test_window(cx, |cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                set_app_theme(window, cx, &crate::gui::theme::ThemeId::default(), 50);
                let (tx, _) = async_channel::bounded(1);
                cx.new(|cx| {
                    let records = [1, 2]
                        .into_iter()
                        .map(|id| {
                            ClipboardRecord::new(
                                id,
                                format!("opacity regression {id}"),
                                chrono::Local::now(),
                                ContentType::Text,
                            )
                        })
                        .collect();
                    let mut board = RopyBoard::new(
                        Arc::new(RwLock::new(records)),
                        Arc::new(Mutex::new(CopyTracker::default())),
                        tx,
                        window,
                        cx,
                    );
                    board.activated = true;
                    board.pinned = true;
                    board.filter_state.search_options.case_sensitive = true;
                    board
                })
            })
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.hover("search-case-sensitive-btn", cx);
            let full_window_backgrounds = super::full_window_solid_backgrounds(window);
            assert_eq!(
                full_window_backgrounds,
                vec![cx.theme().background],
                "main window background must be painted once"
            );
            let quads = window.painted_quads();
            for (expected, minimum_surfaces) in [
                (cx.theme().background, 1),
                (cx.theme().secondary, 4),
                (cx.theme().accent, 1),
            ] {
                let colors: Vec<_> = quads
                    .iter()
                    .filter_map(|quad| quad.background.as_solid())
                    .filter(|color| color.alpha(1.) == expected.alpha(1.))
                    .collect();
                assert!(
                    colors.len() >= minimum_surfaces,
                    "expected at least {minimum_surfaces} surfaces for {expected:?}, found {}",
                    colors.len()
                );
                for color in colors {
                    assert!(
                        (color.a - 0.5).abs() < 0.001,
                        "50% surface became {}",
                        color.a
                    );
                }
            }
            window.hover(("delete-btn", 1_u64), cx);
            let danger_hover_quads: Vec<_> = window
                .painted_quads()
                .into_iter()
                .filter_map(|quad| quad.background.as_solid())
                .filter(|color| {
                    color.alpha(1.) == cx.theme().danger.alpha(1.) && (color.a - 0.12).abs() < 0.01
                })
                .collect();
            assert!(
                !danger_hover_quads.is_empty(),
                "delete button hover must not multiply danger opacity twice"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    #[expect(
        clippy::unwrap_used,
        reason = "test window setup and update must succeed"
    )]
    fn test_settings_scrollbar_track_is_transparent_at_reduced_opacity(cx: &mut TestAppContext) {
        use std::sync::{Arc, Mutex, RwLock};

        use gpui_kit::{
            AppContext,
            component::{ActiveTheme, scroll::ScrollbarMode, theme::Theme},
            px, size,
            test::TestWindowExt,
        };

        use crate::{
            clipboard::CopyTracker,
            config::Settings,
            gui::{board::RopyBoard, repository::GlobalRepository, settings::GlobalSettings},
        };

        cx.update(|cx| {
            gpui_kit::init(cx);
            let mut settings = Settings::default();
            settings.window.opacity_percent = 50;
            cx.set_global(GlobalSettings::new(settings));
            cx.set_global(GlobalRepository::new(None));
        });
        let (handle, _) = super::wait_for_test_window(cx, |cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                set_app_theme(window, cx, &crate::gui::theme::ThemeId::default(), 50);
                Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
                let (tx, _) = async_channel::bounded(1);
                cx.new(|cx| {
                    let mut board = RopyBoard::new(
                        Arc::new(RwLock::new(Vec::new())),
                        Arc::new(Mutex::new(CopyTracker::default())),
                        tx,
                        window,
                        cx,
                    );
                    board.activated = true;
                    board.pinned = true;
                    board
                })
            })
        })
        .unwrap();
        cx.simulate_window_resize(handle, size(px(400.), px(400.)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("settings-button", cx);
            window.render_frame(cx);

            let body = window.find("settings-content").bounds();
            let scale = window.scale_factor();
            let track_width = f32::from(gpui_kit::component::scroll::Scrollbar::width()) * scale;
            let track_right = f32::from(body.right()) * scale;
            let track_left = track_right - track_width;
            let body_height = f32::from(body.size.height) * scale;
            let expected_thumb = cx.theme().scrollbar_thumb;

            let quads = window.painted_quads();
            assert!(
                quads.iter().any(|quad| {
                    quad.bounds.left().as_f32() >= track_left - 1.0
                        && quad.bounds.right().as_f32() <= track_right + 1.0
                        && quad.background.as_solid() == Some(expected_thumb)
                }),
                "expected visible scrollbar thumb in settings viewport"
            );

            let track_quads: Vec<_> = quads
                .iter()
                .filter(|quad| {
                    (quad.bounds.left().as_f32() - track_left).abs() < 1.5
                        && (quad.bounds.size.width.as_f32() - track_width).abs() < 1.5
                        && (quad.bounds.size.height.as_f32() - body_height).abs() < 1.5
                })
                .collect();
            assert!(
                track_quads.is_empty(),
                "scrollbar track must stay transparent, found {track_quads:?}"
            );
        })
        .unwrap();
    }

    #[rstest]
    #[case("icons/chevron-down.svg")]
    #[case("icons/sun.svg")]
    #[case("icons/moon.svg")]
    #[case("icons/circle-check.svg")]
    #[case("icons/circle-x.svg")]
    #[case("icons/triangle-alert.svg")]
    fn test_settings_icons_load_from_application_assets(#[case] path: &str) {
        assert_matches!(Assets.load(path), Ok(Some(_)), "missing {path}");
        assert!(
            Assets
                .list("icons/")
                .is_ok_and(|paths| paths.iter().any(|p| p == path))
        );
    }

    #[test]
    fn test_extra_and_custom_icons_load_without_shadowing_or_orphans() {
        use std::{collections::BTreeSet, path::Path};

        use gpui_kit::component::IconNamed;

        use crate::gui::icons::{
            BRAND_LOGO_PATH, CUSTOM_ASSETS, ExtraIcon, ExtraLucideAssets, render_svg_rgba,
        };

        let listed: BTreeSet<String> = Assets
            .list("icons/")
            .map_or_default(|paths| paths.into_iter().map(String::from).collect());

        for icon in ExtraIcon::ALL {
            let path = icon.path();
            assert_matches!(Assets.load(path.as_ref()), Ok(Some(_)), "missing {path}");
            assert!(
                listed.contains(path.as_ref()),
                "extra icon {path} missing from list"
            );
        }

        for &(path, bytes) in CUSTOM_ASSETS {
            assert_matches!(Assets.load(path), Ok(Some(_)), "missing custom {path}");
            assert!(
                gpui_kit::assets::Assets::get(path).is_none(),
                "custom asset {path} must not shadow gpui_kit::assets::Assets"
            );
            assert_matches!(
                ExtraLucideAssets.load(path),
                Ok(None),
                "custom asset {path} must not shadow ExtraLucideAssets"
            );
            if Path::new(path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
            {
                let rendered = render_svg_rgba(bytes, 32);
                assert!(rendered.is_ok(), "{path} failed to rasterize: {rendered:?}");
            }
        }

        assert!(Assets::get(BRAND_LOGO_PATH).is_some());

        // Guard against stale or unreferenced graphic files left in `assets/`.
        let assets_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let graphic_exts = ["svg", "png", "ico", "icns", "jpg", "jpeg", "webp"];
        let mut on_disk = BTreeSet::new();
        let mut stack = vec![assets_root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().and_then(|n| n.to_str()) != Some("locales") {
                        stack.push(path);
                    }
                    continue;
                }
                let is_graphic = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| graphic_exts.contains(&ext.to_ascii_lowercase().as_str()));
                if is_graphic && let Ok(rel) = path.strip_prefix(&assets_root) {
                    on_disk.insert(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let expected: BTreeSet<String> = CUSTOM_ASSETS
            .iter()
            .map(|&(path, _)| path.to_owned())
            .collect();
        assert_eq!(
            on_disk, expected,
            "graphic assets on disk must match CUSTOM_ASSETS exactly"
        );
    }

    #[rstest]
    #[case(16)]
    #[case(32)]
    #[case(64)]
    #[case(128)]
    #[case(256)]
    fn test_brand_logo_rasterizes_without_interior_alpha_seam(
        #[case] size: u32,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::gui::icons::{BRAND_LOGO_PATH, render_svg_rgba};

        let bytes = Assets::get(BRAND_LOGO_PATH)
            .ok_or_else(|| format!("embedded {BRAND_LOGO_PATH} should exist"))?;
        let (rgba, width, height) = render_svg_rgba(bytes, size)?;
        assert_eq!((width, height), (size, size));

        // Sample the vertical teal margins on both sides of the badge where
        // adjacent background shapes previously met on a fractional row.
        let inset_x = (size * 8 / 100).max(1);
        for x in [inset_x, size - 1 - inset_x] {
            for y in (size / 4)..(size * 3 / 4) {
                let alpha = rgba[((y * width + x) * 4 + 3) as usize];
                assert_eq!(
                    alpha, 255,
                    "{BRAND_LOGO_PATH} at {size}x{size} has semi-transparent seam pixel at ({x}, {y}) (alpha={alpha})"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn test_bundled_themes_actual_text_pairs_have_readable_contrast() {
        fn luminance(color: gpui_kit::Hsla) -> f64 {
            let color = gpui_kit::Rgba::from(color);
            [color.r, color.g, color.b]
                .into_iter()
                .zip([0.2126, 0.7152, 0.0722])
                .map(|(channel, weight)| {
                    let channel = f64::from(channel);
                    let linear = if channel <= 0.04045 {
                        channel / 12.92
                    } else {
                        ((channel + 0.055) / 1.055).powf(2.4)
                    };
                    linear * weight
                })
                .sum()
        }
        let mut failures = Vec::new();
        let mut cx = TestAppContext::single();
        cx.update(gpui_kit::init);
        let cx = cx.add_empty_window();
        // Check opaque bundled themes through their production projection, not
        // user themes or translucent surfaces with an unknown desktop backdrop.
        for id in crate::gui::theme::available_themes() {
            cx.update(|window, cx| {
                set_app_theme(window, cx, &id, 100);
                let p = gpui_kit::component::Theme::global(cx);
                let mut pairs = vec![
                    (p.foreground, p.background),
                    (p.secondary_foreground, p.secondary),
                    (p.accent_foreground, p.accent),
                    (p.popover_foreground, p.popover),
                    (p.foreground, p.selection),
                    (p.primary, p.background),
                    (p.primary, p.secondary),
                    (p.primary, p.list_active),
                    (p.danger, p.secondary),
                    (p.button_primary_foreground, p.button_primary),
                    (p.button_primary_foreground, p.button_primary_hover),
                    (p.button_primary_foreground, p.button_primary_active),
                    (p.button_danger_foreground, p.button_danger),
                    (p.button_danger_foreground, p.button_danger_hover),
                    (p.button_danger_foreground, p.button_danger_active),
                ];
                // Rows, popup metadata and selection surfaces keep secondary
                // text readable, including the selected row's accent surface.
                pairs.extend(
                    [
                        p.background,
                        p.secondary,
                        p.accent,
                        p.muted,
                        p.popover,
                        p.status_bar,
                        p.list_hover,
                        p.list_active,
                        p.selection,
                    ]
                    .map(|surface| (p.muted_foreground, surface)),
                );
                for (text, surface) in pairs {
                    let (a, b) = (luminance(text), luminance(surface));
                    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    if ratio < 4.5 {
                        failures.push(format!(
                            "{}: {text:?} on {surface:?} = {ratio:.2}",
                            id.code()
                        ));
                    }
                }
            });
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[rstest]
    #[case(0)]
    #[case(50)]
    #[case(100)]
    fn test_app_theme_switch_updates_component_tokens_and_base(
        #[case] opacity: u8,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut cx = TestAppContext::single();
        cx.update(gpui_kit::init);
        // Use a user palette with every color distinct from the framework
        // defaults, so mode changes cannot accidentally satisfy the assertions.
        let custom_id = crate::gui::theme::ThemeId::new("user:projection-test");
        let mut source: toml::Value =
            toml::from_str(include_str!("../../assets/themes/ropy-light.toml"))?;
        for (index, (key, value)) in source
            .as_table_mut()
            .ok_or("theme table")?
            .iter_mut()
            .enumerate()
        {
            if key != "mode" && key != "theme_name" {
                *value = toml::Value::String(format!("#{:06x}", 0x0012_3456 + index * 0x0004_0302));
            }
        }
        let source = toml::to_string(&source)?;
        let custom = ThemeDefinition::parse(&custom_id, &source)?;
        cx.update(|cx| {
            let mut catalog = crate::gui::theme::ThemeCatalog::default();
            catalog.insert(custom, source);
            cx.set_global(catalog);
        });
        let cx = cx.add_empty_window();
        let theme_ids = crate::gui::theme::available_themes();
        // Apply the custom palette on both sides of bundled mode switches.
        for theme_id in std::iter::once(custom_id.clone())
            .chain(theme_ids)
            .chain(std::iter::once(custom_id))
        {
            cx.update(|window, cx| -> Result<(), Box<dyn std::error::Error>> {
                set_app_theme(window, cx, &theme_id, opacity);
                let definition = crate::gui::theme::ThemeCatalog::global(cx)
                    .get(&theme_id)
                    .ok_or("registered theme")?;
                let palette = definition.palette();
                let expected = surface_with_opacity(rgb(palette.background).into(), opacity);
                let component = gpui_kit::component::Theme::global(cx);
                assert_eq!(component.background, expected);
                assert_eq!(
                    component.tokens.background.background,
                    solid_background(expected)
                );
                assert_eq!(
                    gpui_kit::base::Theme::global(cx).tokens.colors.background,
                    expected
                );
                // These are the production tokens read by Button (including
                // hover/press), Switch, Slider, popup lists and Base scrollbars.
                for (token, color) in [
                    (component.tokens.button, palette.secondary),
                    (component.tokens.button_hover, palette.list_hover),
                    (component.tokens.button_active, palette.list_active),
                    (component.tokens.button_primary, palette.primary),
                    (component.tokens.button_primary_hover, palette.primary_hover),
                    (
                        component.tokens.button_primary_active,
                        palette.primary_active,
                    ),
                    (component.tokens.button_secondary, palette.secondary),
                    (component.tokens.button_secondary_hover, palette.list_hover),
                    (
                        component.tokens.button_secondary_active,
                        palette.list_active,
                    ),
                    (component.tokens.button_danger, palette.danger),
                    (component.tokens.switch, palette.list_active),
                    (component.tokens.switch_thumb, palette.background),
                    (component.tokens.slider_bar, palette.primary),
                    (component.tokens.slider_thumb, palette.primary_foreground),
                    (component.tokens.list, palette.background),
                    (
                        component.tokens.scrollbar_thumb_hover,
                        palette.scrollbar_thumb,
                    ),
                    (component.tokens.status_bar, palette.secondary),
                ] {
                    assert_eq!(
                        token.background,
                        solid_background(surface_with_opacity(rgb(color).into(), opacity)),
                        "{theme_id:?} at {opacity}%"
                    );
                }
                assert_eq!(
                    component.scrollbar,
                    gpui_kit::transparent_black(),
                    "{theme_id:?} at {opacity}%"
                );
                assert_eq!(
                    component.tokens.scrollbar.background,
                    solid_background(gpui_kit::transparent_black()),
                    "{theme_id:?} at {opacity}%"
                );
                assert_eq!(
                    component.status_bar_border,
                    surface_with_opacity(rgb(palette.border).into(), opacity),
                    "{theme_id:?} at {opacity}%"
                );
                assert_eq!(
                    component.window_border,
                    surface_with_opacity(rgb(palette.border).into(), opacity),
                    "{theme_id:?} at {opacity}%"
                );
                for (actual, color) in [
                    (component.secondary_foreground, palette.secondary_foreground),
                    (component.accent_foreground, palette.accent_foreground),
                    (component.muted_foreground, palette.muted_foreground),
                    (component.danger, palette.danger),
                    (component.danger_foreground, palette.danger_foreground),
                    (component.popover_foreground, palette.popover_foreground),
                    (component.button_foreground, palette.secondary_foreground),
                    (
                        component.button_primary_foreground,
                        palette.primary_foreground,
                    ),
                    (
                        component.button_secondary_foreground,
                        palette.secondary_foreground,
                    ),
                    (
                        component.button_danger_foreground,
                        palette.danger_foreground,
                    ),
                    (component.colors.list_highlight_foreground, palette.primary),
                ] {
                    assert_eq!(actual, rgb(color).into(), "text must remain opaque");
                }
                let base = gpui_kit::base::Theme::global(cx);
                assert_eq!(base.tokens.colors.primary, component.primary);
                assert_eq!(
                    base.tokens.colors.muted_foreground,
                    component.muted_foreground
                );
                assert_eq!(base.resizable.handle, Some(component.border));
                assert_eq!(component.notification.placement, Anchor::BottomRight);
                Ok(())
            })?;
        }
        Ok(())
    }
}
