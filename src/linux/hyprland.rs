//! Hyprland session detection, IPC transport and popup activation.

use std::{
    cell::Cell,
    ffi::OsStr,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde::Deserialize;
use thiserror::Error;

const TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Error)]
pub(crate) enum Error {
    #[error("Hyprland IPC: {0}")]
    Io(#[from] io::Error),
    #[error("invalid Hyprland response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Hyprland rejected request: {0}")]
    Rejected(String),
}

#[derive(Clone)]
pub(crate) struct Connection {
    directory: PathBuf,
}

impl Connection {
    pub(crate) fn current() -> Option<Self> {
        Self::from_env(
            std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").as_deref(),
            std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        )
    }

    #[cfg(test)]
    pub(crate) fn for_test(directory: &Path) -> Self {
        Self {
            directory: directory.to_owned(),
        }
    }

    fn from_env(signature: Option<&OsStr>, runtime_dir: Option<&OsStr>) -> Option<Self> {
        let signature = signature.filter(|value| !value.is_empty())?;
        let runtime_dir = runtime_dir
            .map(Path::new)
            .filter(|path| path.is_absolute())?;
        Some(Self {
            directory: runtime_dir.join("hypr").join(signature),
        })
    }

    pub(crate) fn events(&self) -> io::Result<UnixStream> {
        UnixStream::connect(self.directory.join(".socket2.sock"))
    }

    pub(crate) fn request(&self, request: &str) -> Result<String, Error> {
        let mut socket = UnixStream::connect(self.directory.join(".socket.sock"))?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        socket.write_all(request.as_bytes())?;
        let mut response = String::new();
        socket.take(1024 * 1024).read_to_string(&mut response)?;
        Ok(response)
    }

    pub(crate) fn eval(&self, lua: &str) -> Result<(), Error> {
        let response = self.request(&format!("/eval {lua}"))?;
        if response.trim() == "ok" {
            Ok(())
        } else {
            Err(Error::Rejected(response))
        }
    }
}

struct ReloadTracker {
    watchers: AtomicUsize,
    generation: AtomicU64,
}

impl ReloadTracker {
    const fn new() -> Self {
        Self {
            watchers: AtomicUsize::new(0),
            generation: AtomicU64::new(0),
        }
    }

    fn has_watcher(&self) -> bool {
        self.watchers.load(Ordering::Acquire) > 0
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn notify_reloaded(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn acquire(&self) {
        self.watchers.fetch_add(1, Ordering::AcqRel);
        // A reload could have occurred while no watcher was connected.
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn release(&self) {
        self.watchers.fetch_sub(1, Ordering::AcqRel);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

static RELOAD_TRACKER: ReloadTracker = ReloadTracker::new();

/// Keeps `PopupRules` caching active while a `.socket2.sock` listener is
/// observing `configreloaded>>` events.
pub(crate) struct ReloadWatcherGuard(());

impl ReloadWatcherGuard {
    pub(crate) fn acquire() -> Self {
        RELOAD_TRACKER.acquire();
        Self(())
    }
}

impl Drop for ReloadWatcherGuard {
    fn drop(&mut self) {
        RELOAD_TRACKER.release();
    }
}

/// Invalidate cached Hyprland popup rules when `configreloaded>>` arrives.
pub(crate) fn notify_config_reloaded() {
    RELOAD_TRACKER.notify_reloaded();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreparedRule {
    reload_generation: u64,
    width_bits: u32,
    height_bits: u32,
}

#[derive(Default)]
struct PopupRuleCache(Cell<Option<PreparedRule>>);

impl PopupRuleCache {
    fn prepare_with<E>(
        &self,
        tracker: &ReloadTracker,
        width: f32,
        height: f32,
        install: impl FnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        let key = PreparedRule {
            reload_generation: tracker.generation(),
            width_bits: width.to_bits(),
            height_bits: height.to_bits(),
        };
        if tracker.has_watcher() && self.0.get() == Some(key) {
            return Ok(true);
        }
        install()?;
        if tracker.has_watcher() && tracker.generation() == key.reload_generation {
            self.0.set(Some(key));
        } else {
            self.0.set(None);
        }
        Ok(false)
    }
}

/// Own the native popup's runtime rule for the application lifetime. Reuse the
/// Lua handle across reconstructions; a configuration reload invalidates it.
pub(crate) struct PopupRules {
    connection: Connection,
    cache: PopupRuleCache,
}

impl PopupRules {
    pub(crate) fn current() -> Option<Self> {
        is_session()
            .then(Connection::current)
            .flatten()
            .map(|connection| Self {
                connection,
                cache: PopupRuleCache::default(),
            })
    }

    /// Ensure the Hyprland floating/centering rule is enabled for `(width, height)`.
    /// Returns `Ok(true)` when satisfied from the reload-tracked cache without IPC.
    pub(crate) fn prepare(&self, width: f32, height: f32) -> Result<bool, Error> {
        // Install before GPUI creates the surface: floating after map would
        // briefly rearrange the user's tiled windows. Match only our native
        // app ID, leaving XWayland and other applications alone.
        self.cache.prepare_with(&RELOAD_TRACKER, width, height, || {
            self.connection.eval(&format!(
                "if _ropy_popup_rule and _ropy_popup_rule:is_enabled() ~= nil then \
                 _ropy_popup_rule:set_enabled(true); else \
                 _ropy_popup_rule = hl.window_rule({{ \
                 match = {{class = '^com[.]ropy[.]app$', xwayland = false}}, \
                 float = true, center = true, size = {{{width}, {height}}} }}); end"
            ))
        })
    }
}

impl Drop for PopupRules {
    fn drop(&mut self) {
        if let Err(error) = self.connection.eval(
            "if _ropy_popup_rule and _ropy_popup_rule:is_enabled() ~= nil then \
             _ropy_popup_rule:set_enabled(false); end",
        ) {
            tracing::warn!(%error, "failed to disable Hyprland popup rule");
        }
    }
}

/// Map requests are asynchronous. Wait briefly for our mapped window, then
/// focus only this process in response to an explicit user activation. This
/// also restores focus to a pinned window activated through the CLI or tray.
pub(crate) async fn focus_popup(
    executor: gpui_kit::BackgroundExecutor,
    cancelled: Arc<AtomicBool>,
    trace: Option<crate::gui::activation_trace::ActivationSpan>,
) {
    if cancelled.load(Ordering::Acquire) {
        return;
    }
    let Some(connection) = Connection::current() else {
        return;
    };
    let pid = std::process::id();
    for attempt in 0..10 {
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        match connection
            .request("j/clients")
            .and_then(|json| has_mapped_popup(&json, pid))
        {
            Ok(true) => {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                let result = connection.eval(&format!(
                    "hl.dispatch(hl.dsp.focus({{window = 'pid:{pid}'}}))"
                ));
                if let Some(span) = trace {
                    span.focus("hyprland_focus_ipc", result.is_ok());
                }
                if let Err(error) = result {
                    tracing::warn!(%error, "failed to focus Hyprland popup");
                }
                return;
            }
            Ok(false) => {
                if attempt == 0
                    && let Some(span) = trace
                {
                    span.focus("hyprland_focus_poll_miss", false);
                }
                executor.timer(Duration::from_millis(20)).await;
            }
            Err(error) => {
                if let Some(span) = trace {
                    span.focus("hyprland_focus_ipc_error", false);
                }
                tracing::warn!(%error, "failed to locate Hyprland popup");
                return;
            }
        }
    }
    if let Some(span) = trace {
        span.focus("hyprland_focus_timeout", false);
    }
}

fn has_mapped_popup(json: &str, pid: u32) -> Result<bool, Error> {
    #[derive(Deserialize)]
    struct Client {
        pid: i64,
        mapped: bool,
    }
    let clients: Vec<Client> = serde_json::from_str(json)?;
    Ok(clients
        .iter()
        .any(|client| client.pid == i64::from(pid) && client.mapped))
}

pub(crate) fn is_session() -> bool {
    crate::linux::is_wayland()
        && std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "The session must accept popup rules and return parseable client state"
)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated Hyprland Lua session; installs popup rules and reloads config"]
    fn test_live_hyprland_popup_rule_reuse_reload_and_cleanup() {
        let connection = Connection::current().expect("Hyprland session");
        let rules = PopupRules {
            connection: connection.clone(),
            cache: PopupRuleCache::default(),
        };
        rules.prepare(400.0, 550.0).expect("install rule");
        connection
            .eval("assert(_ropy_popup_rule:is_enabled()); _ropy_previous_rule = _ropy_popup_rule")
            .expect("enabled rule");
        rules.prepare(400.0, 550.0).expect("reuse rule");
        connection
            .eval("assert(_ropy_previous_rule == _ropy_popup_rule)")
            .expect("no duplicate rule");
        drop(rules);
        connection
            .eval("assert(_ropy_popup_rule:is_enabled() == false)")
            .expect("disabled on exit");
        let rules = PopupRules {
            connection: connection.clone(),
            cache: PopupRuleCache::default(),
        };
        rules.prepare(400.0, 550.0).expect("restart");
        connection
            .eval(
                "assert(_ropy_previous_rule == _ropy_popup_rule and _ropy_popup_rule:is_enabled())",
            )
            .expect("restart reuses disabled rule");
        connection.request("/reload config-only").expect("reload");
        rules.prepare(400.0, 550.0).expect("restore after reload");
        connection
            .eval("assert(_ropy_popup_rule:is_enabled())")
            .expect("restored rule");
    }

    #[test]
    fn test_popup_rule_cache_requires_watcher_and_invalidates_on_reload_or_resize() {
        let tracker = ReloadTracker::new();
        let cache = PopupRuleCache::default();
        let calls = Cell::new(0_usize);
        let install = || -> Result<(), ()> {
            calls.set(calls.get() + 1);
            Ok(())
        };

        // Without an active reload watcher, prepare always runs IPC.
        assert_eq!(
            cache.prepare_with(&tracker, 400.0, 550.0, install),
            Ok(false)
        );
        assert_eq!(
            cache.prepare_with(&tracker, 400.0, 550.0, install),
            Ok(false)
        );
        assert_eq!(calls.get(), 2);

        // With an active watcher, matching geometry reuses the cached rule.
        tracker.acquire();
        assert_eq!(
            cache.prepare_with(&tracker, 400.0, 550.0, install),
            Ok(false)
        );
        assert_eq!(
            cache.prepare_with(&tracker, 400.0, 550.0, install),
            Ok(true)
        );
        assert_eq!(calls.get(), 3);

        // Size change invalidates the cache.
        assert_eq!(
            cache.prepare_with(&tracker, 420.0, 550.0, install),
            Ok(false)
        );
        assert_eq!(
            cache.prepare_with(&tracker, 420.0, 550.0, install),
            Ok(true)
        );
        assert_eq!(calls.get(), 4);

        // Config reload invalidates the cache.
        tracker.notify_reloaded();
        assert_eq!(
            cache.prepare_with(&tracker, 420.0, 550.0, install),
            Ok(false)
        );
        assert_eq!(
            cache.prepare_with(&tracker, 420.0, 550.0, install),
            Ok(true)
        );
        assert_eq!(calls.get(), 5);

        // Reload racing during eval prevents caching the pre-reload state.
        tracker.notify_reloaded();
        let racing = || -> Result<(), ()> {
            calls.set(calls.get() + 1);
            tracker.notify_reloaded();
            Ok(())
        };
        assert_eq!(
            cache.prepare_with(&tracker, 420.0, 550.0, racing),
            Ok(false)
        );
        assert_eq!(
            cache.prepare_with(&tracker, 420.0, 550.0, install),
            Ok(false)
        );
        assert_eq!(calls.get(), 7);

        // Releasing the watcher invalidates the cache across any gap.
        tracker.release();
        tracker.acquire();
        assert_eq!(
            cache.prepare_with(&tracker, 420.0, 550.0, install),
            Ok(false)
        );
        assert_eq!(calls.get(), 8);
        tracker.release();
    }

    #[test]
    fn test_focus_only_targets_mapped_window_of_current_process() {
        let clients = r#"[{"pid":10,"mapped":false},{"pid":20,"mapped":true}]"#;
        assert!(!has_mapped_popup(clients, 10).expect("clients"));
        assert!(has_mapped_popup(clients, 20).expect("clients"));
        assert!(!has_mapped_popup(clients, 30).expect("clients"));
        assert!(has_mapped_popup("bad response", 20).is_err());
    }

    #[test]
    fn test_connection_rejects_empty_or_relative_runtime_dir() {
        let signature = Some(OsStr::new("instance-1"));
        assert!(Connection::from_env(signature, None).is_none());
        assert!(Connection::from_env(signature, Some(OsStr::new(""))).is_none());
        assert!(Connection::from_env(signature, Some(OsStr::new("relative/run"))).is_none());
        assert!(
            Connection::from_env(Some(OsStr::new("")), Some(OsStr::new("/run/user/1000")))
                .is_none()
        );
        let connection = Connection::from_env(signature, Some(OsStr::new("/run/user/1000")))
            .expect("valid Hyprland runtime dir");
        assert_eq!(
            connection.directory,
            PathBuf::from("/run/user/1000/hypr/instance-1")
        );
    }
}
