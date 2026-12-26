//! Application lifecycle management and subsystem orchestration.
//!
//! This module is the top-level coordinator that wires together the clipboard
//! monitor, repository, GUI, hotkey listener, tray icon, and auto-start
//! subsystems. The GUI owns presentation and native window control; this
//! module composes those services without exposing platform resources.

use std::{
    cell::RefCell,
    io::Write as _,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui_kit::{App, AppContext, ReadGlobal};

use crate::{
    clipboard::{ClipboardBackend, ClipboardCapture, CopyTracker},
    config::{AutoStartManager, Settings},
    constants::APP_NAME,
    gui::{
        board::{CaptureUnavailable, RopyBoard, bind_application_keys},
        repository::GlobalRepository,
        settings::GlobalSettings,
    },
    repository::ClipboardRepository,
    utils::LoggingGuard,
};

/// Capacity for the clipboard event channel between the OS clipboard listener
/// and the persistence task. Large enough to absorb bursts from apps that copy
/// several times per second, while preventing unbounded memory growth if the
/// consumer falls behind. When full, new events are dropped and logged.
const CLIPBOARD_EVENT_CHANNEL_CAPACITY: usize = 256;

/// Capacity for the UI refresh notification channel. Notifications carry no
/// payload — the foreground task coalesces all pending notifications into a
/// single repository read + UI refresh, so a small bounded capacity is
/// sufficient. When full, additional notifications are no-ops because a
/// refresh is already pending.
const UI_NOTIFY_CHANNEL_CAPACITY: usize = 256;

/// Consume clipboard events from the monitor, persist them to the repository,
/// update the in-memory record list, and notify the GUI to refresh.
///
/// This coordinates across three subsystems (clipboard, repository, GUI)
/// and does not belong to the clipboard I/O layer alone.
///
/// The notification channel is bounded and notifications are coalesced: the
/// foreground task drains all pending `()` notifications before doing a single
/// repository read + UI refresh. This avoids redundant full-list refreshes
/// when many records arrive in rapid succession.
fn start_clipboard_event_handler(
    bg_repository: Arc<ClipboardRepository>,
    clipboard_rx: async_channel::Receiver<ClipboardCapture>,
    cx: &App,
) {
    let (notify_tx, notify_rx) = async_channel::bounded::<()>(UI_NOTIFY_CHANNEL_CAPACITY);

    cx.background_spawn(async move {
        while let Ok(event) = clipboard_rx.recv().await {
            let result = event.persist(&bg_repository);

            match result {
                Ok(Some(_record)) => {
                    // Use try_send: if the channel is already full a refresh
                    // is already pending, so dropping this notification is
                    // equivalent to coalescing it with the queued one.
                    match notify_tx.try_send(()) {
                        Ok(()) => {}
                        Err(async_channel::TrySendError::Full(())) => {
                            tracing::debug!("ui refresh notification coalesced (channel full)");
                        }
                        Err(async_channel::TrySendError::Closed(())) => {
                            tracing::warn!(
                                "ui refresh notification channel closed; foreground task gone"
                            );
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "failed to save clipboard record");
                }
            }
        }
    })
    .detach();

    // Process saved records on the foreground thread where GPUI globals are accessible.
    cx.spawn(async move |async_app| {
        while notify_rx.recv().await.is_ok() {
            // Coalesce: drain all additional pending notifications so a burst
            // of saves results in a single repository read + UI refresh.
            drain_pending_notifications(&notify_rx);

            async_app.update(|cx| {
                if let Some(board) = crate::gui::window::board(cx) {
                    board.update(cx, |board, cx| {
                        board.refresh_records_from_repository(cx);
                        if board.activated {
                            cx.notify();
                        }
                    });
                }
            });
        }
        // When the monitor fails to start or stops, the capture producers,
        // then the persistence worker, drop their senders after draining.
        async_app.update(|cx| {
            cx.set_global(CaptureUnavailable);
            cx.refresh_windows();
        });
    })
    .detach();
}

fn initialize_repository() -> Option<Arc<ClipboardRepository>> {
    match ClipboardRepository::new() {
        Ok(repo) => {
            tracing::info!("clipboard history repository initialized");
            Some(Arc::new(repo))
        }
        Err(e) => {
            tracing::error!(error = %e, "clipboard repository initialization failed");
            None
        }
    }
}

/// Synchronize auto-start state with system on application launch
fn sync_autostart_on_launch(autostart_enabled: bool) {
    match AutoStartManager::new(APP_NAME) {
        Ok(manager) => {
            if let Err(e) = manager.sync_state(autostart_enabled) {
                tracing::warn!(error = %e, "failed to sync auto-start state on launch");
            } else {
                tracing::info!(autostart_enabled, "auto-start state synced");
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "failed to initialize auto-start manager");
        }
    }
}

fn start_clipboard_monitor(
    cx: &mut App,
    images_dir: PathBuf,
    backend: ClipboardBackend,
    last_copy: Arc<Mutex<CopyTracker>>,
) -> async_channel::Receiver<ClipboardCapture> {
    let (clipboard_tx, clipboard_rx) =
        async_channel::bounded::<ClipboardCapture>(CLIPBOARD_EVENT_CHANNEL_CAPACITY);
    let (encode, watch) = crate::clipboard::listener::prepare_clipboard_monitor(
        images_dir,
        clipboard_tx,
        last_copy,
        backend,
        GlobalSettings::watch_capture(cx),
    );
    cx.background_spawn(encode).detach();
    if let Err(error) = std::thread::Builder::new()
        .name("clipboard-watcher".into())
        .spawn(watch)
    {
        tracing::error!(%error, "failed to start clipboard watcher thread");
    }
    clipboard_rx
}

/// Drain all currently-pending `()` notifications from the channel without
/// blocking. Used for notification coalescing: after one notification has been
/// received, any further notifications already in the queue can be discarded
/// because a single subsequent refresh will reflect all of them.
fn drain_pending_notifications(notify_rx: &async_channel::Receiver<()>) -> usize {
    let mut drained = 0usize;
    while notify_rx.try_recv().is_ok() {
        drained += 1;
    }
    drained
}

fn setup_hotkey_listener(
    hotkey_str: String,
    cx: &App,
) -> async_channel::Sender<crate::gui::hotkey::HotkeyUpdate> {
    crate::gui::hotkey::start_hotkey_listener(hotkey_str, cx, move |async_app, token, trace| {
        crate::gui::window::activate_from_hotkey_traced(async_app, token, trace);
    })
}

fn load_settings() -> Settings {
    match Settings::load() {
        Ok(mut settings) => {
            crate::gui::settings::validate_hotkey(&mut settings);
            tracing::info!("settings loaded successfully");
            settings
        }
        Err(e) => {
            tracing::warn!(error = %e, "failed to load settings; using defaults");
            Settings::recovery_defaults()
        }
    }
}

/// Entry point: initialize all subsystems and launch the application.
pub(crate) fn launch(
    logging_guard: Option<LoggingGuard>,
    #[cfg(target_os = "linux")] instance: crate::linux::Instance,
) {
    let platform = gpui_kit::platform::current_platform(false);
    #[cfg(target_os = "macos")]
    crate::gui::set_activation_policy_accessory(platform.as_ref());
    let settings = load_settings();
    // Activate the persisted locale before loading themes or constructing UI.
    rust_i18n::set_locale(settings.language.code());
    let catalog = crate::gui::theme::ThemeCatalog::default();
    let catalog = match Settings::config_dir() {
        Ok(directory) => catalog.reload(&directory.join("themes")),
        Err(error) => {
            tracing::warn!(%error, "cannot locate user themes");
            catalog
        }
    };
    let application = gpui_kit::Application::with_platform(platform.clone());
    application.with_assets(crate::gui::Assets).run(move |cx| {
        gpui_kit::init(cx);

        let logging_guard = Rc::new(RefCell::new(logging_guard));
        let quit_logging_guard = Rc::clone(&logging_guard);
        cx.on_app_quit(move |_| {
            let guard = quit_logging_guard.borrow_mut().take();
            async move {
                drop(guard);
            }
        })
        .detach();

        #[cfg(target_os = "linux")]
        if let Some(rules) = crate::linux::hyprland::PopupRules::current() {
            cx.set_global(rules);
            cx.on_app_quit(|cx| {
                drop(cx.remove_global::<crate::linux::hyprland::PopupRules>());
                async {}
            })
            .detach();
        }

        cx.set_global(GlobalSettings::new(settings.clone()));
        bind_application_keys(cx);
        cx.set_global(catalog);
        crate::gui::tray::TrayState::register(cx);
        cx.on_app_quit(|cx| {
            crate::gui::tray::TrayState::shutdown(cx);
            async {}
        })
        .detach();

        if !settings.is_recovery_required() {
            let autostart_enabled = settings.autostart.enabled;
            cx.background_spawn(async move {
                sync_autostart_on_launch(autostart_enabled);
            })
            .detach();
        }

        let repository = initialize_repository();
        cx.set_global(GlobalRepository::new(repository));

        let shared_records = Arc::new(std::sync::RwLock::new(Vec::new()));
        let last_copy = Arc::new(Mutex::new(CopyTracker::default()));
        let (copy_tx, copy_rx) = async_channel::bounded(1);
        let backend = ClipboardBackend::default();
        cx.background_spawn(crate::clipboard::writer::write_clipboard(
            copy_rx,
            backend.clone(),
        ))
        .detach();

        let opening = crate::gui::create_window(cx, shared_records, last_copy.clone(), copy_tx);
        cx.spawn(async move |cx| {
            let popup = opening.await.unwrap_or_else(|error| {
                tracing::error!(%error, "fatal: failed to create window");
                let guard = logging_guard.borrow_mut().take();
                drop(guard);
                let _ = writeln!(std::io::stderr(), "ropy: failed to create window: {error}");
                std::process::exit(1);
            });
            cx.update(|cx| {
                finish_startup(
                    cx,
                    popup,
                    last_copy,
                    settings.hotkey.activation_key,
                    &platform,
                    backend,
                    #[cfg(target_os = "linux")]
                    instance,
                );
            });
        })
        .detach();
    });
}

fn finish_startup(
    cx: &mut App,
    popup: crate::gui::app::OpenedPopup,
    last_copy: Arc<Mutex<CopyTracker>>,
    activation_key: String,
    platform: &Rc<dyn gpui_kit::Platform>,
    backend: ClipboardBackend,
    #[cfg(target_os = "linux")] instance: crate::linux::Instance,
) {
    let repository = GlobalRepository::global(cx).cloned();
    let repository_ready = repository.is_some();
    if let Some(repo) = repository {
        let clipboard_rx =
            start_clipboard_monitor(cx, repo.images_dir().to_path_buf(), backend, last_copy);
        start_clipboard_event_handler(repo, clipboard_rx, cx);
    }
    let hotkey_tx = setup_hotkey_listener(activation_key, cx);
    // Tray initialization needs the active locale; the resulting
    // handle is stashed in the global so menu refreshes after a
    // language change can reach it.
    let tray = crate::gui::start_tray_handler(cx);
    crate::gui::tray::TrayState::install(cx, tray);

    let board = &popup.board;
    board.update(cx, |board, _| {
        board.set_hotkey_tx(hotkey_tx);
    });

    board.update(cx, |board, cx| board.refresh_records_from_repository(cx));
    board.update(cx, RopyBoard::start_update_checks);
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_secs(2))
            .await;
        if repository_ready && let Err(error) = crate::updater::transaction::confirm_startup() {
            tracing::error!(%error, "failed to confirm updated application startup");
        }
    })
    .detach();

    #[cfg(target_os = "linux")]
    {
        let _ = popup
            .handle
            .update(cx, |_, window, _| crate::gui::window::initialize(window))
            .map(|result| {
                if let Err(error) = result {
                    tracing::error!(%error, "failed to initialize X11 popup control");
                }
            });
    }
    #[cfg(target_os = "linux")]
    let show_on_start = instance.show_on_start();
    #[cfg(not(target_os = "linux"))]
    let show_on_start = false;
    crate::gui::window::install(popup, platform, show_on_start, cx);
    #[cfg(target_os = "linux")]
    instance.install(cx);
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "The application fixture needs a temporary repository and a working notification channel"
)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn test_closed_capture_stream_marks_monitor_unavailable(cx: &gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let repository =
            ClipboardRepository::open(&dir.path().join("db.redb"), dir.path().join("images"))
                .unwrap();
        let (tx, rx) = async_channel::bounded(1);
        cx.update(|app| start_clipboard_event_handler(Arc::new(repository), rx, app));
        cx.run_until_parked();
        cx.update(|app| assert!(!app.has_global::<CaptureUnavailable>()));
        drop(tx);
        cx.run_until_parked();
        cx.update(|app| assert!(app.has_global::<CaptureUnavailable>()));
    }

    #[test]
    fn test_drain_pending_notifications_when_channel_has_queued_items_drains_all() {
        let (tx, rx) = async_channel::bounded::<()>(UI_NOTIFY_CHANNEL_CAPACITY);

        for _ in 0..5 {
            tx.try_send(()).expect("Failed to enqueue notification");
        }

        let drained = drain_pending_notifications(&rx);

        assert_eq!(drained, 5);
        assert!(rx.is_empty());
    }

    #[test]
    fn test_drain_pending_notifications_when_channel_is_empty_returns_zero() {
        let (_tx, rx) = async_channel::bounded::<()>(UI_NOTIFY_CHANNEL_CAPACITY);

        let drained = drain_pending_notifications(&rx);

        assert_eq!(drained, 0);
    }
}
