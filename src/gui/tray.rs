use std::sync::Arc;

use gpui_kit::{
    App, AppContext, BorrowAppContext, DevicePixels, Global, ReadGlobal, SvgRenderer, SvgSize, size,
};
use rust_i18n::t;
use thiserror::Error;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::constants::APP_NAME;

/// Stable tray icon identity across restarts and platform panels.
const TRAY_ICON_ID: &str = "com.ropy.app";
/// Fixed menu IDs so event handlers remain valid after menu rebuilds.
const TRAY_SHOW_ID: &str = "tray_show";
const TRAY_SETTINGS_ID: &str = "tray_settings";
const TRAY_ABOUT_ID: &str = "tray_about";
const TRAY_QUIT_ID: &str = "tray_quit";
/// Bounded capacity for forwarding OS tray callbacks to the GPUI event loop.
const TRAY_EVENT_CHANNEL_CAPACITY: usize = 64;
#[cfg(target_os = "macos")]
const TRAY_AUTOSAVE_NAME: &str = "com.ropy.app.tray";
#[cfg(target_os = "macos")]
const TRAY_ICON_SIZE: u32 = 44;
#[cfg(target_os = "macos")]
const TRAY_ICON_SCALE: f64 = 2.0;
#[cfg(target_os = "windows")]
const TRAY_ICON_GUID: u128 = 0x6874_d8f5_2b7e_4182_8b4b_19e6_824a_3a4d;
#[cfg(any(test, target_os = "windows"))]
const DEFAULT_WINDOWS_TRAY_ICON_SIZE: u32 = 32;
#[cfg(any(test, target_os = "windows"))]
const MIN_WINDOWS_TRAY_ICON_SIZE: u32 = 16;
#[cfg(any(test, target_os = "windows"))]
const MAX_WINDOWS_TRAY_ICON_SIZE: u32 = 64;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const TRAY_ICON_SIZE: u32 = 64;

#[derive(Debug, Error)]
enum TrayError {
    #[error("embedded tray icon asset {0} is missing")]
    MissingIconAsset(&'static str),
    #[error("failed to render tray icon SVG: {0}")]
    RenderIcon(String),
    #[error("failed to create tray icon: {0}")]
    InvalidIcon(#[from] tray_icon::BadIcon),
    #[error("failed to build tray menu: {0}")]
    Menu(#[from] tray_icon::menu::Error),
    #[error("failed to build tray icon: {0}")]
    Tray(#[from] tray_icon::Error),
}

#[derive(Default)]
pub(crate) struct TrayState {
    tray_icon: Option<TrayIcon>,
}

impl Global for TrayState {}

impl TrayState {
    pub(crate) fn register(cx: &mut App) {
        cx.set_global(Self::default());
    }

    fn replace(&mut self, tray_icon: Option<TrayIcon>) {
        self.tray_icon = tray_icon;
    }

    fn rebuild_menu(&self) -> Result<bool, TrayError> {
        let Some(tray) = self.tray_icon.as_ref() else {
            return Ok(false);
        };

        let menu = build_tray_menu()?;
        tray.set_menu(Some(Box::new(menu)));
        Ok(true)
    }

    /// Install the platform tray handle into the global state.
    pub(crate) fn install(cx: &mut App, tray_icon: Option<TrayIcon>) {
        cx.update_global::<Self, _>(|state: &mut Self, _cx| {
            state.replace(tray_icon);
        });
    }

    pub(crate) fn refresh_menu(cx: &App) {
        Self::global(cx).refresh();
    }

    /// Release the platform tray icon and clear menu callbacks during shutdown.
    pub(crate) fn shutdown(cx: &mut App) {
        let _ = MenuEvent::set_event_handler(None);
        if cx.has_global::<Self>() {
            drop(cx.remove_global::<Self>());
        }
    }

    fn refresh(&self) {
        if let Err(error) = self.rebuild_menu() {
            tracing::warn!(%error, "failed to rebuild tray menu");
        }
    }
}

fn build_tray_menu() -> Result<Menu, TrayError> {
    let show_item = MenuItem::with_id(TRAY_SHOW_ID, t!("tray_show"), true, None);
    let settings_item = MenuItem::with_id(TRAY_SETTINGS_ID, t!("tray_settings"), true, None);
    let about_item = MenuItem::with_id(TRAY_ABOUT_ID, t!("tray_about"), true, None);
    let separator = PredefinedMenuItem::separator();
    let quit_item = MenuItem::with_id(TRAY_QUIT_ID, t!("tray_quit"), true, None);

    let tray_menu = Menu::new();
    tray_menu.append(&show_item)?;
    tray_menu.append(&settings_item)?;
    tray_menu.append(&about_item)?;
    tray_menu.append(&separator)?;
    tray_menu.append(&quit_item)?;
    Ok(tray_menu)
}

fn init_tray() -> Result<TrayIcon, TrayError> {
    let tray_menu = build_tray_menu()?;
    let icon = create_icon()?;

    let builder = TrayIconBuilder::new()
        .with_id(TRAY_ICON_ID)
        .with_menu(Box::new(tray_menu))
        .with_tooltip(APP_NAME)
        .with_menu_on_left_click(false);

    #[cfg(target_os = "macos")]
    let builder = builder
        .with_icon_templated(icon)
        .with_autosave_name(TRAY_AUTOSAVE_NAME);
    #[cfg(target_os = "windows")]
    let builder = builder.with_icon(icon).with_guid(TRAY_ICON_GUID);
    #[cfg(target_os = "linux")]
    let builder = builder.with_icon(icon).with_title(APP_NAME);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let builder = builder.with_icon(icon);

    let tray = builder.build()?;

    Ok(tray)
}

fn create_icon() -> Result<Icon, TrayError> {
    #[cfg(target_os = "macos")]
    {
        let asset = super::app::Assets::get("icons/tray-mono.svg")
            .ok_or(TrayError::MissingIconAsset("icons/tray-mono.svg"))?;
        let (rgba, width, height) = render_tray_icon_rgba(&asset.data, TRAY_ICON_SIZE)?;
        Ok(Icon::from_rgba_with_scale(
            rgba,
            width,
            height,
            TRAY_ICON_SCALE,
        )?)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let asset = super::app::Assets::get("icons/tray-color.svg")
            .ok_or(TrayError::MissingIconAsset("icons/tray-color.svg"))?;
        #[cfg(target_os = "windows")]
        let target_size = windows_tray_icon_size();
        #[cfg(not(target_os = "windows"))]
        let target_size = TRAY_ICON_SIZE;
        let (rgba, width, height) = render_tray_icon_rgba(&asset.data, target_size)?;
        Ok(Icon::from_rgba(rgba, width, height)?)
    }
}

#[cfg(target_os = "windows")]
fn windows_tray_icon_size() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON, SM_CYSMICON};

    // SAFETY: `GetSystemMetrics` is a read-only Win32 query taking integer metric constants.
    let (cx, cy) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)) };
    resolve_windows_tray_icon_size(cx, cy)
}

#[cfg(any(test, target_os = "windows"))]
const fn resolve_windows_tray_icon_size(cx: i32, cy: i32) -> u32 {
    if cx <= 0 || cy <= 0 {
        return DEFAULT_WINDOWS_TRAY_ICON_SIZE;
    }
    let size = if cx >= cy { cx } else { cy }.unsigned_abs();
    if size < MIN_WINDOWS_TRAY_ICON_SIZE {
        MIN_WINDOWS_TRAY_ICON_SIZE
    } else if size > MAX_WINDOWS_TRAY_ICON_SIZE {
        MAX_WINDOWS_TRAY_ICON_SIZE
    } else {
        size
    }
}

fn render_tray_icon_rgba(bytes: &[u8], target_size: u32) -> Result<(Vec<u8>, u32, u32), TrayError> {
    if target_size == 0 {
        return Err(TrayError::RenderIcon("icon size must be positive".into()));
    }
    let target_px = i32::try_from(target_size)
        .map_err(|_| TrayError::RenderIcon(format!("icon size out of range: {target_size}")))?;
    let renderer = SvgRenderer::new(Arc::new(()));
    let parsed = renderer
        .parse_svg(bytes)
        .map_err(|error| TrayError::RenderIcon(error.to_string()))?;
    let image = renderer
        .render_parsed(
            &parsed,
            SvgSize::ExactSize(size(DevicePixels(target_px), DevicePixels(target_px))),
        )
        .map_err(|error| TrayError::RenderIcon(error.to_string()))?;
    let rendered_size = image.size(0);
    let width = u32::try_from(rendered_size.width.0)
        .map_err(|_| TrayError::RenderIcon("rendered icon width was negative".into()))?;
    let height = u32::try_from(rendered_size.height.0)
        .map_err(|_| TrayError::RenderIcon("rendered icon height was negative".into()))?;
    let bgra = image
        .as_bytes(0)
        .ok_or_else(|| TrayError::RenderIcon("rendered icon contained no frame".into()))?;
    // `SvgRenderer::render_parsed` outputs unpremultiplied BGRA8; swap back to RGBA8 for `tray_icon`.
    let mut rgba = bgra.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    Ok((rgba, width, height))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayEvent {
    Show,
    Settings,
    About,
    Quit,
}

pub(crate) fn start_tray_handler(cx: &App) -> Option<TrayIcon> {
    let (tx, rx) = async_channel::bounded(TRAY_EVENT_CHANNEL_CAPACITY);
    let tray = start_tray_handler_inner(tx);
    spawn_tray_event_loop(cx, rx);
    tray
}

fn spawn_tray_event_loop(cx: &App, rx: async_channel::Receiver<TrayEvent>) {
    cx.spawn(async move |async_app| {
        while let Ok(event) = rx.recv().await {
            match event {
                TrayEvent::Show => {
                    async_app.update(super::window::show);
                }
                TrayEvent::Settings => {
                    async_app.update(send_open_settings);
                }
                TrayEvent::About => {
                    async_app.update(send_open_about);
                }
                TrayEvent::Quit => {
                    async_app.update(|cx| cx.quit());
                }
            }
        }
    })
    .detach();
}

fn start_tray_handler_inner(tx: async_channel::Sender<TrayEvent>) -> Option<TrayIcon> {
    match init_tray() {
        Ok(tray) => {
            tracing::info!("tray icon initialized successfully");
            install_tray_event_handlers(tx);
            Some(tray)
        }
        Err(e) => {
            tracing::error!(error = %e, "failed to initialize tray icon");
            None
        }
    }
}

pub(crate) fn send_open_settings(cx: &mut App) {
    open_panel(super::board::ActivePanel::Settings, cx);
}

pub(crate) fn send_open_about(cx: &mut App) {
    open_panel(super::board::ActivePanel::About, cx);
}

fn open_panel(panel: super::board::ActivePanel, cx: &mut App) {
    super::window::with_window(cx, move |window_handle, cx| {
        let _ = cx.update_window(window_handle.into(), |_, window, cx| {
            if let Some(board) = super::window::board(cx) {
                board.update(cx, |board, cx| {
                    board.open_panel_from_tray(panel, window, cx);
                });
            }
        });
    });
}

fn install_tray_event_handlers(tx: async_channel::Sender<TrayEvent>) {
    let icon_tx = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        forward_tray_event(&icon_tx, tray_event_from_icon_event(&event));
    }));
    let _ = MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        forward_tray_event(&tx, tray_event_from_menu_event(&event));
    })));
}

fn forward_tray_event(tx: &async_channel::Sender<TrayEvent>, event: Option<TrayEvent>) {
    let Some(event) = event else {
        return;
    };
    if let Err(async_channel::TrySendError::Full(_)) = tx.try_send(event) {
        tracing::warn!(?event, "tray event channel full; dropping event");
    }
}

fn tray_event_from_menu_event(event: &MenuEvent) -> Option<TrayEvent> {
    match event.id.as_ref() {
        TRAY_SHOW_ID => Some(TrayEvent::Show),
        TRAY_SETTINGS_ID => Some(TrayEvent::Settings),
        TRAY_ABOUT_ID => Some(TrayEvent::About),
        TRAY_QUIT_ID => Some(TrayEvent::Quit),
        _ => None,
    }
}

const fn tray_event_from_icon_event(event: &TrayIconEvent) -> Option<TrayEvent> {
    if let TrayIconEvent::Click {
        button: tray_icon::MouseButton::Left,
        button_state: tray_icon::MouseButtonState::Up,
        ..
    } = event
    {
        Some(TrayEvent::Show)
    } else {
        None
    }
}

#[cfg(test)]
#[expect(
    clippy::panic,
    reason = "Missing embedded assets or tray initialization failures invalidate the menu fixture"
)]
mod tests {
    use rstest::rstest;
    use tray_icon::menu::MenuId;

    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires a private session bus; run with dbus-run-session"]
    fn test_tray_without_gtk_initializes_refreshes_and_drops() {
        let tray = init_tray().unwrap_or_else(|error| panic!("tray init: {error}"));
        let mut state = TrayState::default();
        state.replace(Some(tray));

        futures_lite::future::block_on(assert_dbus_tray_menu());
        assert_eq!(state.rebuild_menu().ok(), Some(true));
        futures_lite::future::block_on(assert_dbus_tray_menu());
        state.replace(None);
        assert_eq!(state.rebuild_menu().ok(), Some(false));
    }

    #[cfg(target_os = "linux")]
    async fn assert_dbus_tray_menu() {
        verify_dbus_tray_menu()
            .await
            .unwrap_or_else(|error| panic!("D-Bus tray menu: {error}"));
    }

    #[cfg(target_os = "linux")]
    async fn verify_dbus_tray_menu() -> Result<(), Box<dyn std::error::Error>> {
        use std::{collections::HashMap, time::Duration};

        use ashpd::zbus::{
            self,
            wire::{OwnedObjectPath, OwnedVariant, Variant},
        };

        let connection = zbus::Connection::session().await?;
        let bus = zbus::fdo::DBusProxy::new(&connection).await?;
        let prefix = format!("org.kde.StatusNotifierItem-{}-", std::process::id());
        let service = bus
            .list_names()
            .await?
            .into_iter()
            .find(|name| name.starts_with(&prefix))
            .ok_or("tray service was not registered")?;
        let tray = zbus::Proxy::new(
            &connection,
            service.to_string(),
            "/StatusNotifierItem",
            "org.kde.StatusNotifierItem",
        )
        .await?;
        assert_eq!(tray.get_property::<String>("Id").await?, TRAY_ICON_ID);
        assert_eq!(tray.get_property::<String>("Title").await?, APP_NAME);
        assert_eq!(tray.get_property::<String>("Status").await?, "Active");
        let icons: Vec<(i32, i32, Vec<u8>)> = tray.get_property("IconPixmap").await?;
        assert_eq!((icons[0].0, icons[0].1), (64, 64));
        let path: OwnedObjectPath = tray.get_property("Menu").await?;
        let menu = zbus::Proxy::new(
            &connection,
            service.to_string(),
            path,
            "com.canonical.dbusmenu",
        )
        .await?;
        let items: Vec<(i32, HashMap<String, OwnedVariant>)> = menu
            .call(
                "GetGroupProperties",
                &(Vec::<i32>::new(), vec!["label", "type"]),
            )
            .await?;
        let items: Vec<_> = items.iter().filter(|(id, _)| *id != 0).collect();
        assert_eq!(items.len(), 5);
        assert_eq!(<&str>::try_from(&items[3].1["type"])?, "separator");
        let action_items = [items[0], items[1], items[2], items[4]];
        let receiver = MenuEvent::receiver();
        for ((id, properties), (label, expected_id)) in action_items.into_iter().zip([
            (t!("tray_show"), TRAY_SHOW_ID),
            (t!("tray_settings"), TRAY_SETTINGS_ID),
            (t!("tray_about"), TRAY_ABOUT_ID),
            (t!("tray_quit"), TRAY_QUIT_ID),
        ]) {
            assert_eq!(<&str>::try_from(&properties["label"])?, label.as_ref());
            menu.call::<_, _, ()>("Event", &(*id, "clicked", Variant::from(0_i32), 0_u32))
                .await?;
            assert_eq!(
                receiver.recv_timeout(Duration::from_secs(2))?.id,
                MenuId::new(expected_id)
            );
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_tray_menu_without_gtk_preserves_action_ids() {
        use tray_icon::menu::MenuItemKind;

        let menu = build_tray_menu().unwrap_or_else(|error| panic!("tray menu: {error}"));
        let items = menu.items();
        assert_eq!(items.len(), 5);
        assert!(matches!(items[3], MenuItemKind::Predefined(_)));
        let ids: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                MenuItemKind::MenuItem(item) => Some(item.id().clone()),
                _ => None,
            })
            .collect();

        assert_eq!(
            ids,
            [TRAY_SHOW_ID, TRAY_SETTINGS_ID, TRAY_ABOUT_ID, TRAY_QUIT_ID].map(MenuId::new)
        );
    }

    #[test]
    fn test_tray_state_rebuild_menu_without_icon_is_noop() {
        let tray_state = TrayState::default();

        let result = tray_state.rebuild_menu();

        assert!(result.is_ok());
        assert_eq!(result.ok(), Some(false));
    }

    #[rstest]
    #[case("icons/tray-mono.svg", 44, true)]
    #[case("icons/tray-color.svg", 64, false)]
    #[case("icons/tray-color.svg", 32, false)]
    #[case("icons/tray-color.svg", 24, false)]
    #[case("icons/tray-color.svg", 16, false)]
    fn test_render_tray_icon_rgba_rasterizes_embedded_svgs(
        #[case] asset_path: &str,
        #[case] expected_size: u32,
        #[case] expect_monochrome_black: bool,
    ) {
        let Some(asset) = crate::gui::app::Assets::get(asset_path) else {
            panic!("embedded {asset_path} should exist");
        };

        let result = render_tray_icon_rgba(&asset.data, expected_size);

        assert!(result.is_ok());

        let Ok((rgba, width, height)) = result else {
            unreachable!();
        };

        assert_eq!((width, height), (expected_size, expected_size));
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let (pixels, []) = rgba.as_chunks::<4>() else {
            panic!("RGBA payload length must be a multiple of 4");
        };
        assert!(
            pixels.iter().any(|pixel| pixel[3] > 0),
            "{asset_path} should contain visible pixels"
        );
        assert!(
            pixels.iter().any(|pixel| pixel[3] == 0),
            "{asset_path} should keep a transparent background"
        );
        if expect_monochrome_black {
            assert!(
                pixels
                    .iter()
                    .filter(|pixel| pixel[3] > 0)
                    .all(|pixel| pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0),
                "{asset_path} must remain monochrome black with alpha for macOS template rendering"
            );
            assert!(
                pixels.iter().any(|pixel| pixel[3] > 0 && pixel[3] < 255),
                "{asset_path} should preserve translucent hierarchy for the frame and fold"
            );
        }
    }

    #[test]
    fn test_render_tray_icon_rgba_rejects_invalid_svg_or_zero_size() {
        assert!(render_tray_icon_rgba(b"not valid svg", 32).is_err());
        let Some(asset) = crate::gui::app::Assets::get("icons/tray-color.svg") else {
            panic!("embedded icons/tray-color.svg should exist");
        };
        assert!(render_tray_icon_rgba(&asset.data, 0).is_err());
    }

    #[rstest]
    #[case(16, 16, 16)]
    #[case(20, 20, 20)]
    #[case(24, 24, 24)]
    #[case(32, 32, 32)]
    #[case(48, 48, 48)]
    #[case(96, 96, 64)]
    #[case(8, 8, 16)]
    #[case(0, 16, 32)]
    #[case(-1, -1, 32)]
    fn test_resolve_windows_tray_icon_size_clamps_and_falls_back(
        #[case] cx: i32,
        #[case] cy: i32,
        #[case] expected: u32,
    ) {
        assert_eq!(resolve_windows_tray_icon_size(cx, cy), expected);
    }

    #[test]
    fn test_icon_creation() {
        let icon = create_icon();
        assert!(icon.is_ok());
    }

    #[rstest]
    #[case(TRAY_SHOW_ID, Some(TrayEvent::Show))]
    #[case(TRAY_SETTINGS_ID, Some(TrayEvent::Settings))]
    #[case(TRAY_ABOUT_ID, Some(TrayEvent::About))]
    #[case(TRAY_QUIT_ID, Some(TrayEvent::Quit))]
    #[case("other", None)]
    fn test_tray_event_from_menu_event_matches_menu_id(
        #[case] event_id: &str,
        #[case] expected: Option<TrayEvent>,
    ) {
        let event = MenuEvent {
            id: MenuId::new(event_id),
        };

        let result = tray_event_from_menu_event(&event);

        assert_eq!(result, expected);
    }

    #[rstest]
    #[case(
        TrayIconEvent::Click {
            id: tray_icon::TrayIconId::new("tray"),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Up,
        },
        Some(TrayEvent::Show)
    )]
    #[case(
        TrayIconEvent::Click {
            id: tray_icon::TrayIconId::new("tray"),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Down,
        },
        None
    )]
    #[case(
        TrayIconEvent::Click {
            id: tray_icon::TrayIconId::new("tray"),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: tray_icon::MouseButton::Right,
            button_state: tray_icon::MouseButtonState::Up,
        },
        None
    )]
    #[case(
        TrayIconEvent::Enter {
            id: tray_icon::TrayIconId::new("tray"),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
        },
        None
    )]
    fn test_tray_event_from_icon_event_filters_supported_actions(
        #[case] event: TrayIconEvent,
        #[case] expected: Option<TrayEvent>,
    ) {
        let result = tray_event_from_icon_event(&event);

        assert_eq!(result, expected);
    }
}
