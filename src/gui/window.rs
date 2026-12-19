//! Popup lifetime and native visibility/focus control.
//!
//! One board outlives the native Wayland popup windows. Other platforms keep a
//! resident window; on X11 the native connection refreshes if the window reopens.
//! Win32 handles below are borrowed from a live GPUI window for each call.

use std::{cell::Cell, cfg_select, rc::Rc};

use super::app::OpenedPopup;

#[cfg(target_os = "linux")]
use super::x11::{X11, X11Error};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Context, Entity, Global, Window, WindowHandle,
    component::Root,
};
#[cfg(target_os = "linux")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SW_HIDE, SW_RESTORE, SetForegroundWindow, SetWindowPos, ShowWindow,
};

#[cfg(target_os = "linux")]
static X11_INSTANCE: std::sync::Mutex<Option<X11>> = std::sync::Mutex::new(None);

/// Errors returned when initializing native X11 popup control.
#[cfg(target_os = "linux")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum WindowInitError {
    /// Failed to obtain the native window handle from GPUI.
    #[error("native window handle unavailable: {0}")]
    Handle(#[from] raw_window_handle::HandleError),
    /// The Xlib window identifier could not fit in an X11 `u32` ID.
    #[error("X11 window ID out of range: {0}")]
    WindowId(#[from] std::num::TryFromIntError),
    /// Failed to connect to or configure the X11 window.
    #[error(transparent)]
    X11(#[from] X11Error),
}

/// On X11, query the server rather than trusting GPUI's cached active flag:
/// keyboard grabs can report deactivation, while pointer focus notifications
/// can report activation after the popup has already been hidden.
pub(crate) fn has_native_focus(window: &Window) -> bool {
    #[cfg(target_os = "linux")]
    {
        let focus = crate::utils::lock_or_recover(&X11_INSTANCE)
            .as_ref()
            .map(X11::has_input_focus);
        if let Some(result) = focus {
            return result.unwrap_or_else(|error| {
                tracing::warn!(%error, "failed to query X11 input focus");
                false
            });
        }
    }
    window.is_window_active()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PopupLifetime {
    Resident,
    Transient,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VisibilityPhase {
    Idle,
    Activating(u64),
    Hiding(u64),
}

#[derive(Clone, Debug)]
struct VisibilityTransition {
    phase: Rc<Cell<VisibilityPhase>>,
    next_generation: Rc<Cell<u64>>,
}

impl VisibilityTransition {
    fn new() -> Self {
        Self {
            phase: Rc::new(Cell::new(VisibilityPhase::Idle)),
            next_generation: Rc::new(Cell::new(0)),
        }
    }

    fn begin_activation(&self) -> VisibilityPhase {
        let generation = self.next_generation.get().wrapping_add(1);
        self.next_generation.set(generation);
        let phase = VisibilityPhase::Activating(generation);
        self.phase.set(phase);
        phase
    }

    fn begin_hide(&self) -> VisibilityPhase {
        let generation = self.next_generation.get().wrapping_add(1);
        self.next_generation.set(generation);
        let phase = VisibilityPhase::Hiding(generation);
        self.phase.set(phase);
        phase
    }

    #[cfg(target_os = "macos")]
    fn phase(&self) -> VisibilityPhase {
        self.phase.get()
    }

    #[cfg(target_os = "linux")]
    fn generation(&self) -> u64 {
        self.next_generation.get()
    }

    fn finish_if(&self, expected: VisibilityPhase) {
        if self.phase.get() == expected {
            self.phase.set(VisibilityPhase::Idle);
        }
    }

    fn should_handle_focus_change(&self, focused: bool) -> bool {
        match self.phase.get() {
            VisibilityPhase::Idle => true,
            VisibilityPhase::Activating(_) => focused,
            VisibilityPhase::Hiding(_) => false,
        }
    }

    fn is_hiding(&self) -> bool {
        matches!(self.phase.get(), VisibilityPhase::Hiding(_))
    }
}

/// Native activation options derived before the board mutates its active flag.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ActivationMode {
    pub(crate) newly_mapped: bool,
    pub(crate) reset_geometry: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenPolicy {
    Show,
    TrayPanel,
}

#[derive(Clone, Debug)]
struct OpenIntent {
    panel: super::board::ActivePanel,
    policy: OpenPolicy,
    token: Option<String>,
    trace: Option<super::activation_trace::ActivationSpan>,
}

impl OpenIntent {
    fn show(token: Option<&str>, trace: Option<super::activation_trace::ActivationSpan>) -> Self {
        Self {
            panel: super::board::ActivePanel::ClipboardList,
            policy: OpenPolicy::Show,
            token: token.map(str::to_owned),
            trace,
        }
    }

    const fn tray_panel(
        panel: super::board::ActivePanel,
        trace: Option<super::activation_trace::ActivationSpan>,
    ) -> Self {
        Self {
            panel,
            policy: OpenPolicy::TrayPanel,
            token: None,
            trace,
        }
    }

    fn coalesce(&mut self, next: Self) {
        self.panel = next.panel;
        self.policy = next.policy;
        if next.token.is_some() {
            self.token = next.token;
        }
        if let Some(span) = next.trace {
            span.milestone("coalesced_into_pending_open");
        }
    }
}

struct Popup {
    handle: Option<WindowHandle<Root>>,
    board: Entity<super::board::RopyBoard>,
    opening: Option<OpenIntent>,
    lifetime: PopupLifetime,
    visibility: VisibilityTransition,
    #[cfg(target_os = "macos")]
    platform: Option<Rc<dyn gpui_kit::Platform>>,
    #[cfg(target_os = "linux")]
    activation: Option<crate::linux::activation::Activation>,
    #[cfg(target_os = "linux")]
    hyprland_focus: Cell<Option<PendingHyprlandFocus>>,
}

impl Global for Popup {}

impl Popup {
    fn install(popup: OpenedPopup, lifetime: PopupLifetime, show_on_start: bool, cx: &mut App) {
        let OpenedPopup { handle, board } = popup;
        cx.set_global(Self {
            handle: Some(handle),
            board,
            opening: None,
            lifetime,
            visibility: VisibilityTransition::new(),
            #[cfg(target_os = "macos")]
            platform: None,
            #[cfg(target_os = "linux")]
            activation: None,
            #[cfg(target_os = "linux")]
            hyprland_focus: Cell::new(None),
        });
        if lifetime == PopupLifetime::Transient {
            cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
            // GPUI applies a one-shot startup token to the first surface. Keep
            // that surface when --show requested a visible first launch.
            if !show_on_start {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        }
    }
}

/// Cancel any pending Hyprland focus fallback once native focus arrives or
/// the popup is dismissed.
#[cfg(target_os = "linux")]
pub(crate) fn cancel_hyprland_focus_fallback(cx: &App) {
    if let Some(popup) = cx.try_global::<Popup>() {
        popup.hyprland_focus.set(None);
    }
}

#[cfg(target_os = "linux")]
struct PendingHyprlandFocus {
    _task: gpui_kit::Task<()>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(target_os = "linux")]
impl Drop for PendingHyprlandFocus {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(target_os = "linux")]
const HYPRLAND_FOCUS_FALLBACK_DELAY: std::time::Duration = std::time::Duration::from_millis(25);

#[cfg(target_os = "linux")]
fn schedule_hyprland_focus_fallback<T: 'static>(
    window: &Window,
    cx: &Context<'_, T>,
    newly_mapped: bool,
    trace: Option<super::activation_trace::ActivationSpan>,
) {
    let Some(popup) = cx.try_global::<Popup>() else {
        return;
    };
    popup.hyprland_focus.set(None);
    if !cx.has_global::<crate::linux::hyprland::PopupRules>() || window.is_window_active() {
        return;
    }
    let Some(expected_handle) = popup.handle else {
        return;
    };
    let expected_generation = popup.visibility.generation();
    let background = cx.background_executor().clone();
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task_cancelled = cancelled.clone();
    let task = cx.spawn(async move |_, cx| {
        if newly_mapped {
            background.timer(HYPRLAND_FOCUS_FALLBACK_DELAY).await;
            if task_cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            let should_focus = cx.update(|cx| {
                let Some(popup) = cx.try_global::<Popup>() else {
                    return false;
                };
                if popup.visibility.generation() != expected_generation
                    || popup.handle != Some(expected_handle)
                {
                    return false;
                }
                if !popup.board.read(cx).activated {
                    return false;
                }
                expected_handle
                    .update(cx, |_, window, _| !window.is_window_active())
                    .unwrap_or(false)
            });
            if !should_focus {
                return;
            }
        }
        let poll_bg = background.clone();
        background
            .spawn(crate::linux::hyprland::focus_popup(
                poll_bg,
                task_cancelled,
                trace,
            ))
            .await;
    });
    popup.hyprland_focus.set(Some(PendingHyprlandFocus {
        _task: task,
        cancelled,
    }));
}

/// Ignore stale asynchronous activation or deactivation callbacks while an
/// app-initiated show or hide transition is still settling.
pub(crate) fn should_handle_focus_change(focused: bool, cx: &App) -> bool {
    cx.try_global::<Popup>()
        .is_none_or(|popup| popup.visibility.should_handle_focus_change(focused))
}

/// Returns true while an app-initiated hide transition is still draining so
/// backends like X11 can skip synchronous focus queries for ignored events.
pub(crate) fn is_hiding(cx: &App) -> bool {
    cx.try_global::<Popup>()
        .is_some_and(|popup| popup.visibility.is_hiding())
}

/// Exercise the transient popup lifetime with a disposable Driver profile.
/// No global hotkey, tray, platform clipboard or resident-app hide is involved.
#[cfg(all(feature = "driver", debug_assertions))]
pub(crate) fn install_driver_reopen(popup: &OpenedPopup, cx: &mut App) {
    Popup::install(
        OpenedPopup {
            handle: popup.handle,
            board: popup.board.clone(),
        },
        PopupLifetime::Transient,
        true,
        cx,
    );
    let reopening = Rc::new(Cell::new(None));
    let requested = reopening.clone();
    cx.intercept_keystrokes(move |event, window, cx| {
        if event.keystroke.key != "ropy_reopen" || !crate::demo::active(cx) {
            return;
        }
        // Use the GPUI handle, not the platform's HasWindowHandle trait.
        let id = Window::window_handle(window).window_id();
        if cx
            .global::<Popup>()
            .handle
            .is_none_or(|handle| handle.window_id() != id)
        {
            return;
        }
        cx.stop_propagation();
        requested.set(Some(id));
        window.defer(cx, |window, cx| {
            if let Some(board) = board(cx) {
                board.update(cx, |b, _| b.suspend_history());
                window.remove_window();
            }
        });
    })
    .detach();
    cx.on_window_closed(move |cx, id| {
        if reopening.get() == Some(id) {
            reopening.set(None);
            cx.defer(|cx| show_with_token(None, cx));
        } else if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

/// Retain the board independently of a native window. GPUI's Wayland backend
/// does not hide/remap a surface, so dismissal closes that window instead.
pub(crate) fn install(
    popup: OpenedPopup,
    platform: &Rc<dyn gpui_kit::Platform>,
    show_on_start: bool,
    cx: &mut App,
) {
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = platform;
    #[cfg(target_os = "linux")]
    let activation = if crate::linux::is_wayland() {
        popup
            .handle
            .update(cx, |_, window, _| {
                crate::linux::activation::Activation::new(window, platform.clone())
            })
            .ok()
            .and_then(|result| {
                result
                    .map_err(|error| tracing::warn!(%error, "Wayland activation unavailable"))
                    .ok()
            })
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let presentation = if crate::linux::is_wayland() && super::activation_trace::enabled() {
        popup
            .handle
            .update(cx, |_, window, _| {
                crate::linux::presentation::PresentationTracker::new(window, platform.clone())
            })
            .ok()
            .and_then(|result| {
                result
                    .map_err(|error| {
                        tracing::warn!(%error, "Wayland wp_presentation unavailable");
                    })
                    .ok()
            })
    } else {
        None
    };
    let lifetime = cfg_select! {
        target_os = "linux" => {
            if crate::linux::is_wayland() {
                PopupLifetime::Transient
            } else {
                PopupLifetime::Resident
            }
        }
        _ => PopupLifetime::Resident,
    };
    Popup::install(popup, lifetime, show_on_start, cx);
    #[cfg(target_os = "macos")]
    {
        cx.global_mut::<Popup>().platform = Some(platform.clone());
    }
    #[cfg(target_os = "linux")]
    {
        cx.global_mut::<Popup>().activation = activation;
        if let Some(tracker) = presentation {
            cx.set_global(tracker);
            cx.on_app_quit(|cx| {
                if cx.has_global::<crate::linux::presentation::PresentationTracker>() {
                    drop(cx.remove_global::<crate::linux::presentation::PresentationTracker>());
                }
                async {}
            })
            .detach();
        }
    }
}

pub(crate) fn board(cx: &App) -> Option<Entity<super::board::RopyBoard>> {
    cx.try_global::<Popup>().map(|popup| popup.board.clone())
}

fn window_handle(cx: &App) -> Option<WindowHandle<Root>> {
    let handle = cx.try_global::<Popup>()?.handle?;
    handle.read(cx).is_ok().then_some(handle)
}

pub(in crate::gui) fn live_window_handle(cx: &App) -> Option<AnyWindowHandle> {
    window_handle(cx).map(Into::into)
}

#[cfg_attr(
    not(target_os = "linux"),
    expect(
        clippy::missing_const_for_fn,
        reason = "Only Linux applies Wayland activation tokens"
    )
)]
fn apply_wayland_token(token: Option<&str>, window: &Window, cx: &App) {
    #[cfg(not(target_os = "linux"))]
    let _ = (token, window, cx);
    #[cfg(target_os = "linux")]
    if let Some(token) = token
        && crate::linux::is_wayland()
        && let Some(activation) = cx.global::<Popup>().activation.as_ref()
        && let Err(error) = activation.activate(window, token)
    {
        tracing::warn!(%error, "failed to apply Wayland activation token");
    }
}

fn complete_reopen(result: gpui_kit::Result<OpenedPopup>, open_started: Option<u64>, cx: &mut App) {
    if !cx.has_global::<Popup>() {
        return;
    }
    let popup = cx.global_mut::<Popup>();
    let intent = popup.opening.take();
    let trace = intent.as_ref().and_then(|intent| intent.trace);
    if let (Some(span), Some(started)) = (trace, open_started) {
        let duration_us = super::activation_trace::monotonic_ns().saturating_sub(started) / 1_000;
        span.window_open(false, true, duration_us, result.is_ok());
    }
    match result {
        Ok(OpenedPopup { handle, .. }) => {
            popup.handle = Some(handle);
            #[cfg(target_os = "linux")]
            if let Ok(Err(error)) = handle.update(cx, |_, window, _| refresh_x11(window)) {
                tracing::warn!(%error, "failed to refresh X11 popup control");
            }
            if let Some(intent) = intent {
                let _ = cx.update_window(handle.into(), |_, window, cx| {
                    if let Some(board) = board(cx) {
                        board.update(cx, |board, cx| {
                            board.finish_transient_open(
                                intent.panel,
                                intent.policy == OpenPolicy::TrayPanel,
                                window,
                                cx,
                            );
                        });
                    }
                    apply_wayland_token(intent.token.as_deref(), window, cx);
                });
            }
        }
        Err(error) => {
            popup.handle = None;
            #[cfg(target_os = "linux")]
            popup.hyprland_focus.set(None);
            let board = popup.board.clone();
            board.update(cx, |board, _| {
                board.clear_activation_trace(Some("reopen_failed"));
                board.suspend_history();
            });
            tracing::error!(%error, "failed to reopen popup");
        }
    }
}

/// Reuse the existing popup or coalesce an open intent behind the one pending open.
fn open_with_intent(intent: OpenIntent, cx: &mut App) {
    if let Some(handle) = window_handle(cx) {
        if let Some(span) = intent.trace {
            let transient = cx
                .try_global::<Popup>()
                .is_some_and(|popup| popup.lifetime == PopupLifetime::Transient);
            span.window_open(true, transient, 0, true);
            if let Some(board) = board(cx) {
                board.update(cx, |board, _| {
                    board.begin_activation_trace(span, true);
                });
            }
        }
        let _ = cx.update_window(handle.into(), |_, window, cx| {
            if let Some(board) = board(cx) {
                board.update(cx, |board, cx| match intent.policy {
                    OpenPolicy::Show => {
                        board.on_active_action(&super::board::Active, window, cx);
                    }
                    OpenPolicy::TrayPanel => {
                        board.open_panel_from_tray(intent.panel, window, cx);
                    }
                });
            }
            apply_wayland_token(intent.token.as_deref(), window, cx);
        });
        return;
    }
    if !cx.has_global::<Popup>() {
        return;
    }
    let popup = cx.global_mut::<Popup>();
    if let Some(pending) = &mut popup.opening {
        pending.coalesce(intent);
        return;
    }
    let trace = intent.trace;
    let panel = intent.panel;
    let from_tray = intent.policy == OpenPolicy::TrayPanel;
    popup.opening = Some(intent);
    let board = popup.board.clone();
    board.update(cx, |board, cx| {
        board.prepare_for_transient_open(panel, from_tray, trace, cx);
    });
    let open_started = trace.map(|_| super::activation_trace::monotonic_ns());
    if let Some(span) = trace {
        span.milestone("window_open_start");
    }
    let opening = super::app::reopen_window_traced(cx, board, trace);
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| complete_reopen(result, open_started, cx));
    })
    .detach();
}

pub(crate) fn show(cx: &mut App) {
    show_with_token_traced(
        None,
        super::activation_trace::ActivationSpan::start("tray_show"),
        cx,
    );
}

#[cfg(all(feature = "driver", debug_assertions))]
pub(crate) fn show_with_token(token: Option<&str>, cx: &mut App) {
    show_with_token_traced(token, None, cx);
}

pub(crate) fn show_with_token_traced(
    token: Option<&str>,
    trace: Option<super::activation_trace::ActivationSpan>,
    cx: &mut App,
) {
    if let Some(span) = trace {
        span.milestone("show_dispatch");
    }
    open_with_intent(OpenIntent::show(token, trace), cx);
}

pub(crate) fn open_panel_from_tray(panel: super::board::ActivePanel, cx: &mut App) {
    let trace = super::activation_trace::ActivationSpan::start("tray_panel");
    open_with_intent(OpenIntent::tray_panel(panel, trace), cx);
}

#[cfg(target_os = "linux")]
fn connect_x11(window: &Window) -> Result<Option<X11>, WindowInitError> {
    let handle = HasWindowHandle::window_handle(window)?;
    let id = match handle.as_raw() {
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window)?,
        _ => return Ok(None),
    };
    Ok(Some(X11::new(id)?))
}

#[cfg(target_os = "linux")]
fn refresh_x11(window: &Window) -> Result<(), WindowInitError> {
    if let Some(x11) = connect_x11(window)? {
        *crate::utils::lock_or_recover(&X11_INSTANCE) = Some(x11);
    }
    Ok(())
}

/// Install native control before accepting activation requests.
///
/// # Errors
/// Returns an error when the native handle or X11 connection is unavailable.
#[cfg(target_os = "linux")]
pub(crate) fn initialize(window: &Window) -> Result<(), WindowInitError> {
    let Some(x11) = connect_x11(window)? else {
        return Ok(());
    };
    x11.hide_window()?;
    *crate::utils::lock_or_recover(&X11_INSTANCE) = Some(x11);
    Ok(())
}

/// Toggle only for the global shortcut; tray and OS activation remain show-only.
/// An unfocused pinned popup is brought forward instead of being dismissed.
#[cfg(test)]
pub(crate) fn activate_from_hotkey(cx: &AsyncApp, token: Option<&str>) {
    activate_from_hotkey_traced(cx, token, None);
}

pub(crate) fn activate_from_hotkey_traced(
    cx: &AsyncApp,
    token: Option<&str>,
    trace: Option<super::activation_trace::ActivationSpan>,
) {
    cx.update(|cx| {
        let trace = trace.or_else(|| super::activation_trace::ActivationSpan::start("hotkey"));
        if let Some(span) = trace {
            span.milestone("ui_dispatch");
        }
        // Check board activation before querying native focus so hidden X11
        // windows skip a synchronous `GetInputFocus` round-trip on every show.
        let activated = board(cx).is_some_and(|board| board.read(cx).activated);
        let handle = activated
            .then(|| cx.try_global::<Popup>().and_then(|popup| popup.handle))
            .flatten();
        let handled = handle.is_some_and(|handle| {
            cx.update_window(handle.into(), |_, window, cx| {
                let Some(board) = board(cx) else {
                    return false;
                };
                if !board.read(cx).activated || !has_native_focus(window) {
                    return false;
                }
                board.update(cx, |board, cx| {
                    board.dismiss_from_hotkey(window, cx);
                });
                true
            })
            .unwrap_or(false)
        });
        if handled {
            if let Some(span) = trace {
                span.cancelled("toggle_dismiss");
            }
        } else {
            show_with_token_traced(token, trace, cx);
        }
    });
}

fn finish_transition_after_drain(
    transition: Option<(VisibilityTransition, VisibilityPhase)>,
    cx: &App,
) {
    if let Some((visibility, phase)) = transition {
        cx.foreground_executor()
            .spawn(async move {
                visibility.finish_if(phase);
            })
            .detach();
    }
}

/// Defer `NSApplication` activation/hide off the active `App` borrow so
/// synchronous `AppKit` key-status/frame/move callbacks cannot collide with a
/// borrowed `AppCell`, and so queued `MacWindow` tasks (resize,
/// `makeKeyAndOrderFront`, preview window close) execute in strict FIFO order.
#[cfg(target_os = "macos")]
fn schedule_macos_transition(
    transition: Option<(VisibilityTransition, VisibilityPhase)>,
    cx: &App,
    action: impl FnOnce() + 'static,
) {
    let executor = cx.foreground_executor().clone();
    let follow_up = executor.clone();
    executor
        .spawn(async move {
            if let Some((visibility, phase)) = &transition
                && visibility.phase() != *phase
            {
                return;
            }
            action();
            if let Some((visibility, phase)) = transition {
                follow_up
                    .spawn(async move {
                        visibility.finish_if(phase);
                    })
                    .detach();
            }
        })
        .detach();
}

#[cfg(target_os = "macos")]
fn schedule_macos_hide(transition: Option<(VisibilityTransition, VisibilityPhase)>, cx: &App) {
    let Some(platform) = cx
        .try_global::<Popup>()
        .and_then(|popup| popup.platform.clone())
    else {
        // Headless TestPlatform leaves `Platform::hide` unimplemented;
        // production installs the native macOS platform in `Popup`.
        finish_transition_after_drain(transition, cx);
        return;
    };
    schedule_macos_transition(transition, cx, move || platform.hide());
}

#[cfg(target_os = "macos")]
fn schedule_macos_activate(transition: Option<(VisibilityTransition, VisibilityPhase)>, cx: &App) {
    let Some(platform) = cx
        .try_global::<Popup>()
        .and_then(|popup| popup.platform.clone())
    else {
        cx.activate(true);
        finish_transition_after_drain(transition, cx);
        return;
    };
    schedule_macos_transition(transition, cx, move || platform.activate(true));
}

/// Dismiss the active popup. Wayland destroys the native window; resident
/// backends hide it through their platform API.
pub(crate) fn hide_window<T>(window: &mut Window, cx: &Context<'_, T>, pinned: bool) {
    if pinned || crate::demo::active(cx) {
        return;
    }
    #[cfg(target_os = "linux")]
    cancel_hyprland_focus_fallback(cx);
    let transition = cx
        .try_global::<Popup>()
        .map(|popup| (popup.visibility.clone(), popup.visibility.begin_hide()));
    if cx
        .try_global::<Popup>()
        .is_some_and(|popup| popup.lifetime == PopupLifetime::Transient)
    {
        window.remove_window();
        finish_transition_after_drain(transition, cx);
        return;
    }
    cfg_select! {
        target_os = "macos" => {
            schedule_macos_hide(transition, cx);
        }
        target_os = "windows" => {
            if let Some(hwnd) = super::utils::win32_hwnd(window) {
                // SAFETY: see module-level note. `SW_HIDE` only toggles visibility.
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
            finish_transition_after_drain(transition, cx);
        }
        target_os = "linux" => {
            let result = crate::utils::lock_or_recover(&X11_INSTANCE)
                .as_ref()
                .map(X11::hide_window);
            if let Some(Err(e)) = result {
                tracing::warn!(error = %e, "failed to hide window");
            }
            finish_transition_after_drain(transition, cx);
        }
        _ => {
            finish_transition_after_drain(transition, cx);
        }
    }
}

/// Restore the window and pull it to the foreground, mirroring the user's
/// expectation that activating from the tray / hotkey gives focus.
///
/// `window.activate_window()` is called unconditionally so that a window
/// created hidden (`WindowOptions::show = false`) is also brought on-screen
/// the first time the user triggers the hotkey or the tray "Show" entry —
/// on macOS this maps to `[NSWindow makeKeyAndOrderFront]`, which both
/// orders the window front and gives it key status.
pub(crate) fn active_window_traced<T: 'static>(
    window: &mut Window,
    cx: &Context<'_, T>,
    mode: ActivationMode,
    trace: Option<super::activation_trace::ActivationSpan>,
) {
    let transition = cx.try_global::<Popup>().map(|popup| {
        (
            popup.visibility.clone(),
            popup.visibility.begin_activation(),
        )
    });
    if mode.reset_geometry {
        super::reset_window_geometry_for_activation(
            window,
            super::constants::default_window_size(),
        );
    }
    window.activate_window();

    cfg_select! {
        target_os = "macos" => {
            schedule_macos_activate(transition, cx);
        }
        target_os = "windows" => {
            if let Some(hwnd) = super::utils::win32_hwnd(window) {
                // SAFETY: see module-level note. Both calls only affect
                // visibility / focus.
                unsafe {
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                }
            }
            finish_transition_after_drain(transition, cx);
        }
        target_os = "linux" => {
            let result = crate::utils::lock_or_recover(&X11_INSTANCE)
                .as_ref()
                .map(X11::display_and_activate_window);
            if let Some(Err(e)) = result {
                tracing::warn!(error = %e, "failed to activate window");
            }
            finish_transition_after_drain(transition, cx);
        }
        _ => {
            finish_transition_after_drain(transition, cx);
        }
    }
    if let Some(span) = trace {
        span.milestone("native_show");
    }
    #[cfg(not(target_os = "linux"))]
    let _ = mode.newly_mapped;
    #[cfg(target_os = "linux")]
    schedule_hyprland_focus_fallback(window, cx, mode.newly_mapped, trace);
}

/// Toggle the always-on-top Z-order on platforms that expose it
/// (macOS uses the `AppKit` equivalent at the GPUI level instead).
#[cfg_attr(
    target_os = "linux",
    expect(
        unused_variables,
        reason = "X11 uses the registered connection instead of the GPUI window handle"
    )
)]
#[cfg(not(target_os = "macos"))]
pub fn set_always_on_top(window: &Window, pinned: bool) {
    #[cfg(target_os = "windows")]
    if let Some(hwnd) = super::utils::win32_hwnd(window) {
        // SAFETY: see module-level note. `SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE`
        // keeps geometry and focus untouched, so this only flips Z-order.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            };
            let hwnd_insert_after: *mut std::ffi::c_void =
                if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST };
            SetWindowPos(
                hwnd,
                hwnd_insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    #[cfg(target_os = "linux")]
    {
        let result = crate::utils::lock_or_recover(&X11_INSTANCE)
            .as_ref()
            .map(|x11| x11.set_always_on_top(pinned));
        if let Some(Err(e)) = result {
            tracing::warn!(error = %e, "failed to set always on top");
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "Window lifecycle assertions require live handles to the expected board and popup"
)]
mod tests {
    use std::{
        assert_matches,
        sync::{Arc, Mutex, RwLock},
    };

    use gpui_kit::{TestAppContext, component::WindowExt, test::TestWindowExt};

    use super::*;
    use crate::{
        clipboard::CopyTracker,
        config::Settings,
        gui::{
            board::{bind_application_keys, filtering::ClearConfirmAction},
            repository::GlobalRepository,
            settings::GlobalSettings,
        },
        repository::ClipboardRecord,
        updater::models::UpdateStatus,
    };

    fn install_hidden_test_popup(cx: &TestAppContext) {
        install_hidden_test_popup_with_records(cx, Vec::new());
    }

    fn install_hidden_test_popup_with_records(cx: &TestAppContext, records: Vec<ClipboardRecord>) {
        let (copy_tx, _copy_rx) = async_channel::unbounded();
        let popup = crate::gui::app::wait_for_test_window(cx, |cx| {
            gpui_kit::init(cx);
            cx.set_global(GlobalSettings::new(Settings::default()));
            cx.set_global(GlobalRepository::new(None));
            bind_application_keys(cx);
            crate::gui::create_window(
                cx,
                Arc::new(RwLock::new(records)),
                Arc::new(Mutex::new(CopyTracker::default())),
                copy_tx,
            )
        })
        .unwrap();
        cx.update(|cx| {
            Popup::install(popup, PopupLifetime::Transient, false, cx);
        });
    }

    #[gpui_kit::test]
    fn test_hotkey_toggles_focused_popup_and_tray_only_shows(cx: &mut TestAppContext) {
        install_hidden_test_popup(cx);
        for pinned in [false, true] {
            activate_from_hotkey(&cx.to_async(), None);
            cx.run_until_parked();
            let handle = cx.update(|cx| {
                assert_eq!(cx.windows().len(), 1);
                show(cx);
                show(cx);
                assert_eq!(cx.windows().len(), 1, "show must never toggle");
                window_handle(cx).unwrap()
            });
            cx.update_window(handle.into(), |_, window, cx| {
                assert!(window.is_window_active());
                board(cx).unwrap().update(cx, |board, _| {
                    board.set_window_pinned(window, pinned);
                    assert_eq!(board.pinned, pinned);
                });
                window.render_frame(cx);
                window.press("/", cx);
                window.input("search marker", cx);
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
            activate_from_hotkey(&cx.to_async(), None);
            cx.run_until_parked();
            cx.update(|cx| {
                assert!(
                    cx.windows().is_empty(),
                    "hotkey must dismiss even from search"
                );
                let board = board(cx).unwrap();
                assert!(!board.read(cx).pinned);
                assert!(board.read(cx).search_input.read(cx).value().is_empty());
            });
        }
    }

    #[gpui_kit::test]
    fn test_concurrent_popup_requests_share_one_reopened_window(cx: &TestAppContext) {
        install_hidden_test_popup(cx);
        cx.update(|cx| {
            assert_eq!(cx.windows().len(), 0);
            show(cx);
            show(cx);
            crate::gui::tray::send_open_settings(cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(cx.windows().len(), 1);
            let retained = board(cx).unwrap();
            assert_matches!(
                retained.read(cx).active_panel,
                crate::gui::board::ActivePanel::Settings
            );
        });
    }

    #[gpui_kit::test]
    fn test_popup_reactivation_preserves_dialog_focus_and_panel(cx: &mut TestAppContext) {
        install_hidden_test_popup(cx);
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        let handle = cx.update(|cx| window_handle(cx).unwrap());
        cx.update_window(handle.into(), |_, window, cx| {
            board(cx).unwrap().update(cx, |board, cx| {
                board.set_window_pinned(window, true);
                board.open_clear_confirm(ClearConfirmAction::AllHistory, window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        // The dialog defers focus to its first tab stop after its first frame.
        cx.run_until_parked();
        let dialog_focus = cx
            .update_window(handle.into(), |_, window, cx| {
                window.focused(cx).expect("clear dialog focus")
            })
            .unwrap();
        gpui_kit::VisualTestContext::from_window(handle.into(), cx).deactivate_window();
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update(crate::gui::tray::send_open_settings);
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(
                window.is_window_active(),
                "unfocused pinned popup must regain focus"
            );
            assert!(board(cx).unwrap().read(cx).pinned);
            assert!(window.has_active_dialog(cx));
            assert_eq!(window.focused(cx), Some(dialog_focus));
            assert!(board(cx).unwrap().read(cx).ui_state.clear_confirm_visible());
            assert_eq!(
                board(cx).unwrap().read(cx).active_panel,
                crate::gui::board::ActivePanel::ClipboardList
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn test_hotkey_preserves_recording_then_dismisses_settings(cx: &TestAppContext) {
        install_hidden_test_popup(cx);
        cx.update(crate::gui::tray::send_open_settings);
        cx.run_until_parked();
        cx.update(|cx| {
            board(cx).unwrap().update(cx, |board, _| {
                board.settings_editor.hotkey.recording = true;
            });
        });
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(
                cx.windows().len(),
                1,
                "recording must not dismiss the popup"
            );
            let board = board(cx).unwrap();
            assert!(board.read(cx).settings_editor.hotkey.recording);
            board.update(cx, |board, _| {
                board.settings_editor.hotkey.recording = false;
            });
        });
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(
                cx.windows().is_empty(),
                "hotkey dismisses the whole settings panel"
            );
        });
    }

    #[gpui_kit::test]
    fn test_transient_popup_reopens_with_fresh_inputs_and_retained_state(cx: &mut TestAppContext) {
        let records = ["first marker", "second marker"]
            .into_iter()
            .enumerate()
            .map(|(ix, text)| {
                ClipboardRecord::new(
                    ix as u64,
                    text.into(),
                    chrono::Local::now(),
                    crate::repository::ContentType::Text,
                )
            })
            .collect();
        install_hidden_test_popup_with_records(cx, records);
        cx.update(|cx| {
            assert!(cx.windows().is_empty(), "startup must remain hidden");
            board(cx).unwrap().update(cx, |board, _| {
                board.update_manager.status = UpdateStatus::Checking;
            });
        });

        let retained = cx.update(|cx| board(cx).unwrap());
        let mut previous_input = None;
        for query in ["first", "second"] {
            cx.update(show);
            cx.run_until_parked();
            let handle = cx.read(window_handle).expect("visible popup");
            cx.read(|cx| {
                assert_eq!(
                    handle.read(cx).unwrap().view().entity_id(),
                    retained.entity_id()
                );
            });
            cx.update_window(handle.into(), |_, window, cx| {
                assert_eq!(cx.windows().len(), 1, "only one popup may exist");
                assert_eq!(board(cx).unwrap().entity_id(), retained.entity_id());
                assert_matches!(
                    retained.read(cx).update_manager.status,
                    UpdateStatus::Checking
                );
                let input = retained.read(cx).search_input.entity_id();
                assert_ne!(
                    previous_input,
                    Some(input),
                    "input subscriptions belong to the new window"
                );
                previous_input = Some(input);
                window.render_frame(cx);
                window.press("/", cx);
                window.input(query, cx);
                window.render_frame(cx);
                assert_eq!(retained.read(cx).search_input.read(cx).value(), query);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle.into(), |_, window, cx| {
                assert_eq!(retained.read(cx).last_search_query, query);
                assert_eq!(retained.read(cx).filtered_record_len(), 1);
                // First Escape returns from search to the list, second dismisses.
                window.press("escape", cx);
                window.press("escape", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| assert_eq!(cx.windows().len(), 0));
        }
        cx.update(show);
        cx.run_until_parked();
        cx.update(|cx| {
            let handle = window_handle(cx).unwrap();
            let input = retained.read(cx).search_input.entity_id();
            Popup::install(
                OpenedPopup {
                    handle,
                    board: retained.clone(),
                },
                PopupLifetime::Transient,
                true,
                cx,
            );
            show(cx);
            assert_eq!(
                retained.read(cx).search_input.entity_id(),
                input,
                "visible startup must keep the surface that consumed the startup token"
            );
            crate::gui::tray::send_open_settings(cx);
            assert_eq!(cx.windows().len(), 1);
            assert_matches!(
                retained.read(cx).active_panel,
                crate::gui::board::ActivePanel::Settings
            );
            crate::gui::tray::send_open_about(cx);
            assert_eq!(cx.windows().len(), 1);
            assert_matches!(
                retained.read(cx).active_panel,
                crate::gui::board::ActivePanel::About
            );
        });
    }

    #[gpui_kit::test]
    fn test_tray_about_from_settings_resets_unsaved_preview_and_hotkey_draft(
        cx: &mut TestAppContext,
    ) {
        install_hidden_test_popup(cx);
        cx.update(crate::gui::tray::send_open_settings);
        cx.run_until_parked();
        let handle = cx.update(|cx| window_handle(cx).unwrap());
        let saved_opacity = cx.read(|cx| GlobalSettings::read(cx, |s| s.window.opacity_percent));
        let preview_opacity = if saved_opacity == 70 { 80 } else { 70 };
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(
                !board(cx)
                    .unwrap()
                    .read(cx)
                    .settings_editor
                    .panel_state
                    .window_opacity_slider_visible,
                "opening Settings from tray must defer opacity slider visibility until next frame"
            );
            window.render_frame(cx);
            assert!(window.simulate_next_frame(cx) > 0);
            window.render_frame(cx);
            board(cx).unwrap().update(cx, |board, cx| {
                assert!(
                    board
                        .settings_editor
                        .panel_state
                        .window_opacity_slider_visible,
                    "opening Settings from tray must reveal the opacity slider after the next frame"
                );
                board.preview_window_opacity(f32::from(preview_opacity), window, cx);
                board.settings_editor.pending_hotkey = "control+shift+x".to_string();
                assert_eq!(
                    board.settings_editor.window_opacity_percent,
                    preview_opacity
                );
            });
        })
        .unwrap();

        cx.update(crate::gui::tray::send_open_about);
        cx.run_until_parked();
        cx.read(|cx| {
            let board = board(cx).unwrap().read(cx);
            assert_eq!(board.active_panel, crate::gui::board::ActivePanel::About);
            assert_eq!(board.settings_editor.window_opacity_percent, saved_opacity);
            assert_eq!(
                board.settings_editor.pending_hotkey,
                GlobalSettings::read(cx, |s| s.hotkey.activation_key.clone())
            );
        });
    }

    fn install_resident_test_popup(cx: &TestAppContext) -> WindowHandle<Root> {
        let (copy_tx, _copy_rx) = async_channel::unbounded();
        let popup = crate::gui::app::wait_for_test_window(cx, |cx| {
            gpui_kit::init(cx);
            cx.set_global(GlobalSettings::new(Settings::default()));
            cx.set_global(GlobalRepository::new(None));
            bind_application_keys(cx);
            crate::gui::create_window(
                cx,
                Arc::new(RwLock::new(Vec::new())),
                Arc::new(Mutex::new(CopyTracker::default())),
                copy_tx,
            )
        })
        .unwrap();
        let handle = popup.handle;
        cx.update(|cx| {
            Popup::install(popup, PopupLifetime::Resident, false, cx);
        });
        handle
    }

    #[gpui_kit::test]
    fn test_resident_popup_native_activation_syncs_board_without_reissuing_activation(
        cx: &mut TestAppContext,
    ) {
        let handle = install_resident_test_popup(cx);
        let custom_size = gpui_kit::size(gpui_kit::px(520.), gpui_kit::px(640.));
        cx.simulate_window_resize(handle.into(), custom_size);
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(!board(cx).unwrap().read(cx).activated);
            window.activate_window();
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(board(cx).unwrap().read(cx).activated);
            assert!(window.is_window_active());
            assert_eq!(
                window.bounds().size,
                custom_size,
                "native activation observer must not re-run active_window geometry reset"
            );
            assert_eq!(
                cx.global::<Popup>().visibility.next_generation.get(),
                0,
                "native activation observer must not schedule a new native activation transition"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn test_resident_popup_hide_suppresses_queued_activation_and_hotkey_reshows(
        cx: &mut TestAppContext,
    ) {
        let handle = install_resident_test_popup(cx);
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            board(cx).unwrap().update(cx, |board, _| {
                board.set_window_pinned(window, false);
            });
        })
        .unwrap();

        // Simulate focus moving off the popup while keeping the board open
        // (for example, to a preview window), then a queued native activation
        // landing in the same turn that focus loss hides the board.
        cx.update_window(handle.into(), |_, window, cx| {
            board(cx).unwrap().update(cx, |board, _| {
                board.set_window_pinned(window, true);
            });
        })
        .unwrap();
        gpui_kit::VisualTestContext::from_window(handle.into(), cx).deactivate_window();
        cx.update_window(handle.into(), |_, window, cx| {
            board(cx).unwrap().update(cx, |board, cx| {
                board.set_window_pinned(window, false);
                window.activate_window();
                board.handle_focus_lost(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            assert!(
                !board(cx).unwrap().read(cx).activated,
                "queued activation during hide must not resurrect the hidden board"
            );
            assert!(
                window.is_window_active(),
                "test harness delivered the queued native activation callback"
            );
        })
        .unwrap();

        // Even if GPUI still caches the window as active while the board is
        // suspended, the global shortcut must show rather than dismiss it.
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(board(cx).unwrap().read(cx).activated);
            assert!(window.is_window_active());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn test_resident_popup_activation_suppresses_stale_deactivation_then_auto_hides(
        cx: &mut TestAppContext,
    ) {
        let handle = install_resident_test_popup(cx);
        let other = crate::gui::app::wait_for_test_window(cx, |cx| {
            cx.open_window(gpui_kit::WindowOptions::default(), |_, cx| {
                cx.new(|_| gpui_kit::Empty)
            })
        })
        .unwrap();
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            board(cx).unwrap().update(cx, |board, _| {
                board.set_window_pinned(window, false);
            });
        })
        .unwrap();

        // Queue a deactivation on the popup (by activating another window) and
        // immediately activate the Settings panel before that deactivation drains.
        // Without the Activating guard, the stale deactivation hides the board
        // and the follow-up activation resets active_panel back to ClipboardList.
        cx.update_window(other.into(), |_, window, cx| {
            window.activate_window();
            crate::gui::tray::send_open_settings(cx);
        })
        .unwrap();
        let generation_after_open =
            cx.read(|cx| cx.global::<Popup>().visibility.next_generation.get());
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            let board = board(cx).unwrap();
            let view = board.read(cx);
            assert!(
                view.activated,
                "stale queued deactivation must not auto-hide an activating popup"
            );
            assert_eq!(
                view.active_panel,
                crate::gui::board::ActivePanel::Settings,
                "stale queued deactivation must not hide and reset the panel being opened"
            );
            assert!(window.is_window_active());
            assert_eq!(
                cx.global::<Popup>().visibility.next_generation.get(),
                generation_after_open,
                "stale queued deactivation must not schedule an intermediate hide transition"
            );
        })
        .unwrap();

        // Once activation settles back to Idle, a real focus loss hides the popup.
        gpui_kit::VisualTestContext::from_window(handle.into(), cx).deactivate_window();
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(
                !board(cx).unwrap().read(cx).activated,
                "real deactivation after activation settles must auto-hide"
            );
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui_kit::test]
    fn test_macos_deferred_transition_avoids_app_borrow_and_cancels_stale_action(
        cx: &TestAppContext,
    ) {
        let handle = install_resident_test_popup(cx);
        let ran = Rc::new(std::cell::RefCell::new(Vec::<&'static str>::new()));
        let borrow_results = Rc::new(std::cell::RefCell::new(Vec::<bool>::new()));
        let async_app = cx.to_async();

        let visibility = cx.update(|cx| {
            let visibility = cx.global::<Popup>().visibility.clone();
            let activate_phase = visibility.begin_activation();
            schedule_macos_transition(Some((visibility.clone(), activate_phase)), cx, {
                let ran = ran.clone();
                let borrow_results = borrow_results.clone();
                let mut async_app = async_app.clone();
                move || {
                    ran.borrow_mut().push("activate");
                    borrow_results
                        .borrow_mut()
                        .push(async_app.update_window(handle.into(), |_, _, _| ()).is_ok());
                }
            });
            assert!(
                ran.borrow().is_empty(),
                "native macOS activation must not run synchronously while App is borrowed"
            );

            // A subsequent hide supersedes the pending activation before drain.
            let hide_phase = visibility.begin_hide();
            schedule_macos_transition(Some((visibility.clone(), hide_phase)), cx, {
                let ran = ran.clone();
                let borrow_results = borrow_results.clone();
                let mut async_app = async_app.clone();
                move || {
                    ran.borrow_mut().push("hide");
                    borrow_results
                        .borrow_mut()
                        .push(async_app.update_window(handle.into(), |_, _, _| ()).is_ok());
                }
            });
            assert!(
                ran.borrow().is_empty(),
                "native macOS hide must not run synchronously while App is borrowed"
            );
            visibility
        });

        cx.run_until_parked();
        assert_eq!(*ran.borrow(), vec!["hide"]);
        assert_eq!(
            *borrow_results.borrow(),
            vec![true],
            "deferred macOS action must run outside any App borrow"
        );
        assert_eq!(visibility.phase(), VisibilityPhase::Idle);
    }

    #[test]
    fn test_open_intent_coalescing_keeps_latest_panel_and_token() {
        let mut intent = OpenIntent::show(Some("token-1"), None);
        intent.coalesce(OpenIntent::show(None, None));
        assert_eq!(
            intent.panel,
            super::super::board::ActivePanel::ClipboardList
        );
        assert_eq!(intent.policy, OpenPolicy::Show);
        assert_eq!(intent.token.as_deref(), Some("token-1"));

        intent.coalesce(OpenIntent::tray_panel(
            super::super::board::ActivePanel::Settings,
            None,
        ));
        assert_eq!(intent.panel, super::super::board::ActivePanel::Settings);
        assert_eq!(intent.policy, OpenPolicy::TrayPanel);
        assert_eq!(intent.token.as_deref(), Some("token-1"));

        intent.coalesce(OpenIntent::show(Some("token-2"), None));
        assert_eq!(
            intent.panel,
            super::super::board::ActivePanel::ClipboardList
        );
        assert_eq!(intent.policy, OpenPolicy::Show);
        assert_eq!(intent.token.as_deref(), Some("token-2"));
    }

    #[gpui_kit::test]
    fn test_transient_reopen_failure_rolls_back_activated_and_allows_retry(cx: &TestAppContext) {
        install_hidden_test_popup(cx);
        cx.update(|cx| {
            let board = board(cx).unwrap();
            assert!(!board.read(cx).activated);
            cx.global_mut::<Popup>().opening = Some(OpenIntent::show(None, None));
            board.update(cx, |board, cx| {
                board.prepare_for_transient_open(
                    super::super::board::ActivePanel::ClipboardList,
                    false,
                    None,
                    cx,
                );
            });
            assert!(board.read(cx).activated);

            complete_reopen(
                Err(std::io::Error::other("simulated open failure").into()),
                None,
                cx,
            );
            assert!(
                !board.read(cx).activated,
                "failed reopen must roll back activated through suspend_history"
            );
            assert!(cx.global::<Popup>().opening.is_none());
            assert!(window_handle(cx).is_none());
        });

        cx.update(show);
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(cx.windows().len(), 1);
            assert!(board(cx).unwrap().read(cx).activated);
        });
    }

    #[gpui_kit::test]
    fn test_transient_reopen_with_repository_reuses_first_page_with_zero_reads(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Arc::new(
            crate::repository::ClipboardRepository::open(
                &dir.path().join("history.redb"),
                dir.path().join("images"),
            )
            .unwrap(),
        );
        let first = repo.save_text("first persisted item".into()).unwrap();
        let second = repo.save_text("second persisted item".into()).unwrap();

        install_hidden_test_popup(cx);
        cx.update(|cx| {
            cx.set_global(GlobalRepository::new(Some(repo.clone())));
        });

        // First open populates repository-backed first page.
        cx.update(show);
        cx.run_until_parked();
        cx.read(|cx| {
            let b = board(cx).unwrap().read(cx);
            assert_eq!(b.filtered_record_len(), 2);
            assert_eq!(b.filtered_record_id_at(0), Some(second.id));
            assert_eq!(b.filtered_record_id_at(1), Some(first.id));
        });
        let counts_after_first = repo.history_read_counts();
        assert_eq!(counts_after_first, (1, 2));

        // Dismiss (destroys transient window) and reopen: must hit cache with 0 reads!
        let handle = cx.read(window_handle).unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(cx.windows().len(), 0));

        cx.update(show);
        cx.run_until_parked();
        assert_eq!(
            repo.history_read_counts(),
            counts_after_first,
            "transient reopen with unchanged history must perform zero DB reads"
        );
        cx.read(|cx| {
            let b = board(cx).unwrap().read(cx);
            assert_eq!(b.filtered_record_len(), 2);
            assert_eq!(b.filtered_record_id_at(0), Some(second.id));
        });

        // Dismiss, capture a new record while hidden, reopen: must read once and show newest.
        let handle = cx.read(window_handle).unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();

        let third = repo.save_text("third hidden capture".into()).unwrap();
        cx.update(show);
        cx.run_until_parked();
        assert_eq!(
            repo.history_read_counts(),
            (counts_after_first.0 + 1, counts_after_first.1 + 3),
            "transient reopen after hidden capture must read exactly one first page"
        );
        cx.read(|cx| {
            let b = board(cx).unwrap().read(cx);
            assert_eq!(b.filtered_record_len(), 3);
            assert_eq!(b.filtered_record_id_at(0), Some(third.id));
        });
    }

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn test_cancel_hyprland_focus_fallback_drops_pending_task_and_signals_guard(
        cx: &TestAppContext,
    ) {
        install_hidden_test_popup(cx);
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        cx.update(|cx| {
            let (_tx, rx) = async_channel::bounded::<()>(1);
            let task = cx.spawn(async move |_| {
                let _ = rx.recv().await;
            });
            cx.global::<Popup>()
                .hyprland_focus
                .set(Some(PendingHyprlandFocus {
                    _task: task,
                    cancelled: cancelled.clone(),
                }));
            assert!(!cancelled.load(std::sync::atomic::Ordering::Acquire));

            cancel_hyprland_focus_fallback(cx);
            assert!(
                cancelled.load(std::sync::atomic::Ordering::Acquire),
                "cancelling focus fallback must drop its task and signal the background guard"
            );
        });
    }

    #[gpui_kit::test]
    fn test_refocusing_active_pinned_popup_preserves_window_geometry(cx: &mut TestAppContext) {
        let handle = install_resident_test_popup(cx);
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();

        let custom_size = gpui_kit::size(gpui_kit::px(520.), gpui_kit::px(640.));
        cx.simulate_window_resize(handle.into(), custom_size);
        cx.update_window(handle.into(), |_, window, cx| {
            board(cx).unwrap().update(cx, |board, _| {
                board.set_window_pinned(window, true);
            });
            assert_eq!(window.bounds().size, custom_size);
        })
        .unwrap();

        // Losing focus leaves the pinned popup active; refocusing it must not snap/recenter it.
        gpui_kit::VisualTestContext::from_window(handle.into(), cx).deactivate_window();
        cx.run_until_parked();
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(window.is_window_active());
            assert!(board(cx).unwrap().read(cx).pinned);
            assert_eq!(
                window.bounds().size,
                custom_size,
                "refocusing an active pinned popup must preserve its custom geometry"
            );
        })
        .unwrap();

        // Dismissing (unpins & hides) then reopening from hidden resets geometry to default.
        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.read(|cx| assert!(!board(cx).unwrap().read(cx).activated));

        activate_from_hotkey(&cx.to_async(), None);
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, _| {
            assert_eq!(
                window.bounds().size,
                crate::gui::constants::default_window_size(),
                "showing a hidden popup must restore default geometry"
            );
        })
        .unwrap();
    }

    #[test]
    fn test_visibility_transition_reports_hiding_phase() {
        let visibility = VisibilityTransition::new();
        assert!(!visibility.is_hiding());
        let hiding = visibility.begin_hide();
        assert!(visibility.is_hiding());
        assert!(!visibility.should_handle_focus_change(true));
        assert!(!visibility.should_handle_focus_change(false));
        visibility.finish_if(hiding);
        assert!(!visibility.is_hiding());
    }
}
