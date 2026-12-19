//! Runtime shortcuts for Hyprland's Lua configuration (0.55 and newer).

use std::{
    io::{self, BufRead, BufReader},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use global_hotkey::{
    GlobalHotKeyEvent, HotKeyState,
    hotkey::{HotKey, Modifiers},
};
use serde::Deserialize;
use thiserror::Error;

use super::{ListenerMessage, keysym::keysym};
use crate::linux::hyprland::Connection;

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Error)]
enum Error {
    #[error("invalid or unsupported Hyprland shortcut")]
    Unsupported,
    #[error("shortcut is already bound in Hyprland")]
    Conflict,
    #[error("Hyprland IPC: {0}")]
    Io(#[from] io::Error),
    #[error("invalid Hyprland bindings response: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Ipc(#[from] crate::linux::hyprland::Error),
}

struct Chord {
    lua_keys: String,
    key: String,
    modmask: u32,
    id: u32,
}

impl Chord {
    fn parse(input: &str) -> Result<Self, Error> {
        let hotkey = input.parse::<HotKey>().map_err(|_| Error::Unsupported)?;
        let code = hotkey.key.to_string();
        let key = keysym(&code).ok_or(Error::Unsupported)?;
        let mut parts = Vec::new();
        let mut modmask = 0;
        for (modifier, name, mask) in [
            (Modifiers::CONTROL, "CTRL", 4),
            (Modifiers::SHIFT, "SHIFT", 1),
            (Modifiers::ALT, "ALT", 8),
            (Modifiers::META, "SUPER", 64),
        ] {
            if hotkey.mods.contains(modifier) {
                parts.push(name);
                modmask |= mask;
            }
        }
        parts.push(&key);
        Ok(Self {
            lua_keys: parts.join(" + "),
            key,
            modmask,
            id: hotkey.id,
        })
    }

    fn check_available(&self, json: &str) -> Result<(), Error> {
        self.check_available_except(json, "")
    }

    fn check_available_except(&self, json: &str, own_arg: &str) -> Result<(), Error> {
        let binds: Vec<Binding> = serde_json::from_str(json)?;
        // j/binds does not include the keymap needed to resolve numeric keycodes.
        // Reject confirmed symbol/catch-all conflicts; an unknown code alone is
        // not evidence that this chord is occupied.
        if binds.iter().any(|bind| {
            !bind.is_owned_lua_binding(own_arg)
                && bind.submap.is_empty()
                && (bind.modmask == self.modmask || bind.ignore_mods)
                && (bind.key.eq_ignore_ascii_case(&self.key) || bind.catch_all)
        }) {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Binding {
    modmask: u32,
    key: String,
    submap: String,
    #[serde(default, rename = "dispatcher")]
    handler: String,
    #[serde(default)]
    arg: String,
    #[serde(default)]
    catch_all: bool,
    #[serde(default)]
    ignore_mods: bool,
}

impl Binding {
    fn is_owned_lua_binding(&self, own_arg: &str) -> bool {
        // Hyprland 0.57 reports the Lua function instead of the "__lua" dispatcher.
        !own_arg.is_empty()
            && self.arg == own_arg
            && (self.handler == "__lua" || self.handler.starts_with("function: "))
    }
}

fn install(connection: &Connection, chord: &Chord, token: &str) -> Result<(), Error> {
    let slot = format!("_ropy_hotkeys[{}]", chord.id);
    let own_arg = connection.request(&format!(
        "/repl (_ropy_hotkeys and {slot} and {slot}.bind and {slot}.bind.arg) or ''"
    ))?;
    let binds = connection.request("j/binds")?;
    if own_arg.trim().is_empty() {
        chord.check_available(&binds)?;
    } else {
        chord.check_available_except(&binds, own_arg.trim())?;
    }
    // Only generated ASCII keysyms and numeric IDs enter this Lua program.
    // Keep the handle: unbind/remove also removes OTHER bindings on the same chord.
    connection.eval(&format!(
        "assert(hl.get_current_submap() == '', 'active submap'); _ropy_hotkeys = _ropy_hotkeys or {{}}; \
         local e = {slot}; if e and e.bind and e.bind:is_enabled() ~= nil then \
         e.token = '{token}'; e.bind:set_enabled(true); else \
         e = {{token = '{token}'}}; \
         e.bind = hl.bind('{}', function() hl.dispatch(hl.dsp.event(e.token)) end); \
         {slot} = e; end",
        chord.lua_keys
    ))?;
    Ok(())
}

fn disable(connection: &Connection, id: u32, token: &str) {
    if let Err(error) = connection.eval(&format!(
        "local e = _ropy_hotkeys and _ropy_hotkeys[{id}]; \
         if e and e.bind and e.token == '{token}' then e.bind:set_enabled(false) end"
    )) {
        tracing::warn!(%error, "failed to disable Hyprland shortcut");
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Activate,
    Reload,
}

fn event(mut line: &[u8], token: &[u8]) -> Option<Event> {
    while let Some((&last, rest)) = line.split_last()
        && matches!(last, b'\r' | b'\n')
    {
        line = rest;
    }
    if line.strip_prefix(b"custom>>") == Some(token) {
        Some(Event::Activate)
    } else if line == b"configreloaded>>" {
        Some(Event::Reload)
    } else {
        None
    }
}

pub(super) struct Registration {
    stop: Arc<AtomicBool>,
    socket: UnixStream,
}

impl Registration {
    pub(super) fn register(
        input: &str,
        sender: async_channel::Sender<ListenerMessage>,
    ) -> Option<Self> {
        Self::try_register(input, sender)
            .map_err(|error| {
                tracing::warn!(%error, "failed to register Hyprland shortcut");
            })
            .ok()
    }

    fn try_register(
        input: &str,
        sender: async_channel::Sender<ListenerMessage>,
    ) -> Result<Self, Error> {
        let chord = Chord::parse(input)?;
        let connection = Connection::current().ok_or(Error::Unsupported)?;
        // Subscribe before installing, so activation/reload cannot be lost between them.
        let socket = connection.events()?;
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        let shutdown_socket = socket.try_clone()?;
        let reload_watcher = crate::linux::hyprland::ReloadWatcherGuard::acquire();
        let token = format!(
            "ropy:{}:{}",
            std::process::id(),
            NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)
        );
        install(&connection, &chord, &token)?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let cleanup = connection.clone();
        let cleanup_token = token.clone();
        let id = chord.id;
        let worker = thread::Builder::new()
            .name("hyprland-hotkey".into())
            .spawn(move || {
                let _reload_watcher = reload_watcher;
                listen(socket, &chord, &token, &sender, &worker_stop, || {
                    crate::linux::hyprland::notify_config_reloaded();
                    tracing::debug!(id = chord.id, "restoring Hyprland shortcut after reload");
                    if let Err(error) = install(&connection, &chord, &token) {
                        tracing::warn!(%error, "failed to restore Hyprland shortcut after reload");
                    }
                });
                disable(&connection, chord.id, &token);
            });
        match worker {
            Ok(_) => Ok(Self {
                stop,
                socket: shutdown_socket,
            }),
            Err(error) => {
                disable(&cleanup, id, &cleanup_token);
                Err(error.into())
            }
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wake `read_until` immediately without blocking the UI thread on
        // worker teardown or IPC disable timeouts.
        let _ = self.socket.shutdown(Shutdown::Read);
    }
}

fn listen(
    socket: UnixStream,
    chord: &Chord,
    token: &str,
    sender: &async_channel::Sender<ListenerMessage>,
    stop: &AtomicBool,
    mut on_reload: impl FnMut(),
) {
    let mut reader = BufReader::new(socket);
    let mut line = Vec::new();
    while !stop.load(Ordering::Acquire) {
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {
                match event(&line, token.as_bytes()) {
                    Some(Event::Activate) => {
                        let trace =
                            crate::gui::activation_trace::ActivationSpan::start("hotkey_hyprland");
                        tracing::debug!(id = chord.id, "Hyprland shortcut activated");
                        if sender
                            .try_send(ListenerMessage::HotkeyEvent {
                                event: GlobalHotKeyEvent {
                                    id: chord.id,
                                    state: HotKeyState::Pressed,
                                },
                                trace,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(Event::Reload) => on_reload(),
                    None => {}
                }
                line.clear();
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) if stop.load(Ordering::Acquire) => break,
            Err(error) => {
                tracing::warn!(%error, "Hyprland shortcut event stream disconnected");
                break;
            }
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "Valid chord fixtures and the live Hyprland test session must accept the requested bindings"
)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn send_test_shortcut() {
        use enigo::{Direction, Enigo, Key, Keyboard, Settings};
        let mut input = Enigo::new(&Settings {
            x11_display: Some("disabled".into()),
            ..Settings::default()
        })
        .expect("Wayland virtual keyboard");
        input.key(Key::Control, Direction::Press).expect("control");
        input.key(Key::Shift, Direction::Press).expect("shift");
        input.key(Key::F12, Direction::Click).expect("F12");
        input
            .key(Key::Shift, Direction::Release)
            .expect("release shift");
        input
            .key(Key::Control, Direction::Release)
            .expect("release control");
    }

    #[test]
    #[ignore = "requires a live Hyprland Lua session; temporarily binds Ctrl+Shift+F12 and reloads config"]
    fn test_live_hyprland_activation_reload_and_cleanup() {
        let connection = Connection::current().expect("Hyprland session");
        let chord = Chord::parse("ctrl+shift+f12").expect("chord");
        let (sender, receiver) = async_channel::unbounded();
        let registration = Registration::try_register("ctrl+shift+f12", sender).expect("register");
        let token_request = format!("/repl _ropy_hotkeys[{}].token", chord.id);
        let token = connection.request(&token_request).expect("token");
        send_test_shortcut();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while receiver.is_empty() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            receiver.try_recv(),
            Ok(ListenerMessage::HotkeyEvent { .. })
        ));
        connection.request("/reload config-only").expect("reload");
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if connection
                .request(&token_request)
                .is_ok_and(|value| value.trim() == token.trim())
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "binding was not restored"
            );
            thread::sleep(Duration::from_millis(20));
        }
        send_test_shortcut();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while receiver.is_empty() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            receiver.try_recv(),
            Ok(ListenerMessage::HotkeyEvent { .. })
        ));
        drop(registration);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let enabled_request = format!("/repl _ropy_hotkeys[{}].bind:is_enabled()", chord.id);
        loop {
            if connection
                .request(&enabled_request)
                .is_ok_and(|value| value.trim() == "false")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "binding was not disabled on drop"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let (sender, _) = async_channel::unbounded();
        let registration = Registration::try_register("ctrl+shift+f12", sender)
            .expect("reuse disabled owned binding");
        drop(registration);
    }

    #[rstest]
    #[case("ctrl+shift+d", "CTRL + SHIFT + D", 5)]
    #[case("super+alt+space", "ALT + SUPER + space", 72)]
    #[case("ctrl+enter", "CTRL + Return", 4)]
    #[case("ctrl+1", "CTRL + 1", 4)]
    #[case("alt+f12", "ALT + F12", 8)]
    fn test_chord_supported_keys_translate(
        #[case] input: &str,
        #[case] expected: &str,
        #[case] mask: u32,
    ) {
        let chord = Chord::parse(input).expect("valid chord");
        assert_eq!(chord.lua_keys, expected);
        assert_eq!(chord.modmask, mask);
    }

    #[test]
    fn test_conflict_case_insensitive_key_rejected() {
        let chord = Chord::parse("ctrl+shift+d").expect("chord");
        let binds = r#"[{"modmask":5,"key":"d","keycode":0,"submap":""}]"#;
        assert!(chord.check_available(binds).is_err());
        assert!(chord.check_available("[]").is_ok());
        assert!(chord.check_available("invalid json").is_err());
    }

    #[rstest]
    #[case(r#"{"modmask":5,"key":"F1","keycode":67,"submap":""}"#, false)]
    #[case(r#"{"modmask":5,"key":"","keycode":67,"submap":""}"#, false)]
    #[case(r#"{"modmask":5,"key":"d","keycode":0,"submap":""}"#, true)]
    #[case(r#"{"modmask":4,"key":"d","keycode":0,"submap":""}"#, false)]
    #[case(r#"{"modmask":5,"key":"d","keycode":0,"submap":"other"}"#, false)]
    #[case(
        r#"{"modmask":5,"key":"","keycode":0,"submap":"","catch_all":true}"#,
        true
    )]
    #[case(
        r#"{"modmask":0,"key":"d","keycode":0,"submap":"","ignore_mods":true}"#,
        true
    )]
    fn test_conflict_requires_matching_chord(#[case] binding: &str, #[case] conflict: bool) {
        let chord = Chord::parse("ctrl+shift+d").expect("chord");
        assert_eq!(
            matches!(
                chord.check_available(&format!("[{binding}]")),
                Err(Error::Conflict)
            ),
            conflict,
        );
    }

    #[rstest]
    #[case("__lua")]
    #[case("function: 0x1234")]
    fn test_conflict_owned_handle_does_not_hide_other_binding(#[case] dispatcher: &str) {
        let chord = Chord::parse("ctrl+shift+d").expect("chord");
        let owned = serde_json::json!({
            "modmask": 5, "key": "D", "submap": "", "dispatcher": dispatcher, "arg": "12"
        });
        assert!(
            chord
                .check_available_except(&format!("[{owned}]"), "12")
                .is_ok()
        );

        for (handler, arg) in [(dispatcher, "13"), ("exec", "12")] {
            let mut other = owned.clone();
            other["dispatcher"] = handler.into();
            other["arg"] = arg.into();
            assert!(matches!(
                chord.check_available_except(&format!("[{owned},{other}]"), "12"),
                Err(Error::Conflict)
            ));
        }
    }

    #[test]
    fn test_event_only_exact_activation_token_matches() {
        assert_eq!(
            event(b"custom>>ropy:123:456\n", b"ropy:123:456"),
            Some(Event::Activate)
        );
        assert_eq!(event(b"custom>>ropy:123:4567\n", b"ropy:123:456"), None);
        assert_eq!(
            event(b"configreloaded>>\n", b"ropy:123:456"),
            Some(Event::Reload)
        );
        assert_eq!(event(b"activewindow>>anything\n", b"ropy:123:456"), None);
    }

    #[test]
    fn test_listen_ignores_non_utf8_events_and_activates_on_token() {
        use std::io::Write as _;

        let (mut writer, reader) = UnixStream::pair().expect("unix stream pair");
        writer
            .write_all(b"activewindow>>title\xff\xfewith-bad-utf8\ncustom>>ropy:123:456\r\n")
            .expect("write events");
        drop(writer);

        let chord = Chord::parse("ctrl+shift+d").expect("chord");
        let (sender, receiver) = async_channel::unbounded();
        let stop = AtomicBool::new(false);
        listen(reader, &chord, "ropy:123:456", &sender, &stop, || {});

        assert!(matches!(
            receiver.try_recv(),
            Ok(ListenerMessage::HotkeyEvent { event, .. })
                if event.id == chord.id && event.state == HotKeyState::Pressed
        ));
    }
}
