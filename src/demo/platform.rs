//! GPUI inputs and selectable text bypass Ropy's copy channel. Keep the native
//! renderer and event loop, but never forward clipboard or file operations.

use std::{
    cell::{LazyCell, RefCell},
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use futures_channel::oneshot;
use gpui_kit::{
    Action, ActivityGuard, AnyWindowHandle, BackgroundExecutor, ClipboardItem, CursorStyle,
    ForegroundExecutor, Keymap, Menu, MenuItem, PathPromptOptions, Platform, PlatformDisplay,
    PlatformInfo, PlatformKeyboardLayout, PlatformKeyboardMapper, PlatformTextSystem,
    PlatformWindow, Result, Task, ThermalState, WindowAppearance, WindowParams,
};

pub(super) struct DemoPlatform {
    native: LazyCell<Rc<dyn Platform>>,
    clipboard: RefCell<Option<ClipboardItem>>,
}

impl DemoPlatform {
    pub(super) const fn new() -> Self {
        Self {
            native: LazyCell::new(|| gpui_kit::platform::current_platform(false)),
            clipboard: RefCell::new(None),
        }
    }
}

// Keep the allowed native calls together. All other optional capabilities
// retain GPUI's defaults rather than inheriting new OS integrations.
macro_rules! delegate {
    ($($name:ident($($arg:ident: $ty:ty),*) $(-> $result:ty)?;)*) => {
        $(fn $name(&self, $($arg: $ty),*) $(-> $result)? {
            self.native.$name($($arg),*)
        })*
    };
}

impl Platform for DemoPlatform {
    delegate! {
        platform_info() -> PlatformInfo;
        background_executor() -> BackgroundExecutor;
        foreground_executor() -> ForegroundExecutor;
        text_system() -> Arc<dyn PlatformTextSystem>;
        run(launched: Box<dyn FnOnce()>);
        quit();
        activate(ignoring_other_apps: bool);
        displays() -> Vec<Rc<dyn PlatformDisplay>>;
        primary_display() -> Option<Rc<dyn PlatformDisplay>>;
        on_displays_changed(callback: Box<dyn FnMut()>);
        active_window() -> Option<AnyWindowHandle>;
        window_stack() -> Option<Vec<AnyWindowHandle>>;
        open_window(handle: AnyWindowHandle, options: WindowParams) -> Result<Box<dyn PlatformWindow>>;
        window_appearance() -> WindowAppearance;
        text_scale_factor() -> f32;
        on_text_scale_factor_change(callback: Box<dyn FnMut()>);
        on_quit(callback: Box<dyn FnMut() -> bool>);
        on_reopen(callback: Box<dyn FnMut()>);
        on_system_sleep(callback: Box<dyn FnMut()>);
        on_system_wake(callback: Box<dyn FnMut()>);
        thermal_state() -> ThermalState;
        on_thermal_state_change(callback: Box<dyn FnMut()>);
        compositor_name() -> &'static str;
        app_path() -> Result<PathBuf>;
        set_cursor_style(style: CursorStyle);
        hide_cursor_until_mouse_moves();
        is_cursor_visible() -> bool;
        should_auto_hide_scrollbars() -> bool;
        keyboard_layout() -> Box<dyn PlatformKeyboardLayout>;
        keyboard_mapper() -> Rc<dyn PlatformKeyboardMapper>;
        on_keyboard_layout_change(callback: Box<dyn FnMut()>);
    }

    // Platform's default async reader calls this same synchronous reader.
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.clipboard.borrow().clone()
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        self.clipboard.replace(Some(item));
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn read_from_primary(&self) -> Option<ClipboardItem> {
        None
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn write_to_primary(&self, _: ClipboardItem) {}
    #[cfg(target_os = "macos")]
    fn read_from_find_pasteboard(&self) -> Option<ClipboardItem> {
        None
    }
    #[cfg(target_os = "macos")]
    fn write_to_find_pasteboard(&self, _: ClipboardItem) {}

    fn hide(&self) {}
    fn hide_other_apps(&self) {}
    fn unhide_other_apps(&self) {}
    fn restart(&self, _: Option<PathBuf>, _: Vec<OsString>) {}
    fn open_url(&self, _: &str) {}
    fn on_open_urls(&self, _: Box<dyn FnMut(Vec<String>)>) {}
    fn register_url_scheme(&self, _: &str) -> Task<Result<()>> {
        unavailable()
    }
    fn prompt_for_paths(
        &self,
        _: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        cancelled()
    }
    fn prompt_for_new_path(
        &self,
        _: &Path,
        _: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        cancelled()
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }
    fn reveal_path(&self, _: &Path) {}
    fn open_with_system(&self, _: &Path) {}
    fn set_menus(&self, _: Vec<Menu>, _: &Keymap) {}
    fn set_dock_menu(&self, _: Vec<MenuItem>, _: &Keymap) {}
    fn on_app_menu_action(&self, _: Box<dyn FnMut(&dyn Action)>) {}
    fn on_will_open_app_menu(&self, _: Box<dyn FnMut()>) {}
    fn on_validate_app_menu_command(&self, _: Box<dyn FnMut(&dyn Action) -> bool>) {}
    fn prevent_idle_sleep(&self, _: &str) -> Task<Result<ActivityGuard>> {
        unavailable()
    }
    fn path_for_auxiliary_executable(&self, _: &str) -> Result<PathBuf> {
        Err(DemoUnavailable.into())
    }
    fn write_credentials(&self, _: &str, _: &str, _: &[u8]) -> Task<Result<()>> {
        unavailable()
    }
    fn read_credentials(&self, _: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        unavailable()
    }
    fn delete_credentials(&self, _: &str) -> Task<Result<()>> {
        unavailable()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("not available in demo")]
struct DemoUnavailable;

fn unavailable<T>() -> Task<Result<T>> {
    Task::ready(Err(DemoUnavailable.into()))
}

fn cancelled<T>() -> oneshot::Receiver<Result<Option<T>>> {
    let (tx, rx) = oneshot::channel();
    let _ = tx.send(Ok(None));
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn test_component_clipboard_never_reaches_native_platform(cx: &gpui_kit::TestAppContext) {
        let platform = DemoPlatform {
            native: LazyCell::new(|| unreachable!("unexpected native clipboard access")),
            ..DemoPlatform::new()
        };
        assert_eq!(platform.read_from_clipboard(), None);
        let item = ClipboardItem::new_string("private".into());
        platform.write_to_clipboard(item.clone());
        assert_eq!(platform.read_from_clipboard(), Some(item.clone()));
        assert_eq!(
            cx.foreground_executor()
                .block_test(platform.read_from_clipboard_async())
                .ok(),
            Some(Some(item.clone()))
        );
        #[cfg(target_os = "macos")]
        {
            platform.write_to_find_pasteboard(item.clone());
            assert_eq!(platform.read_from_find_pasteboard(), None);
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            platform.write_to_primary(item.clone());
            assert_eq!(platform.read_from_primary(), None);
        }
        assert_eq!(platform.read_from_clipboard(), Some(item));
    }
}
