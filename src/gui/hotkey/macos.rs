use std::rc::Rc;

use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};

pub(super) trait Manager: Sized {
    fn new() -> global_hotkey::Result<Self>;
    fn register(&self, hotkey: HotKey) -> global_hotkey::Result<()>;
    fn unregister(&self, hotkey: HotKey) -> global_hotkey::Result<()>;
}

impl Manager for GlobalHotKeyManager {
    fn new() -> global_hotkey::Result<Self> {
        Self::new()
    }

    fn register(&self, hotkey: HotKey) -> global_hotkey::Result<()> {
        self.register(hotkey)
    }

    fn unregister(&self, hotkey: HotKey) -> global_hotkey::Result<()> {
        self.unregister(hotkey)
    }
}

/// Owns one registered shortcut. Candidates share the current manager because
/// macOS only permits one installation of global-hotkey's Carbon event handler.
pub(super) struct Registration<M: Manager = GlobalHotKeyManager> {
    manager: Rc<M>,
    hotkey: HotKey,
}

impl<M: Manager> Registration<M> {
    pub(super) fn register(hotkey: &str, current: Option<&Self>) -> Option<Self> {
        let hotkey = hotkey.parse::<HotKey>().ok()?;
        let manager = if let Some(current) = current {
            Rc::clone(&current.manager)
        } else {
            Rc::new(
                M::new()
                    .map_err(|error| {
                        tracing::warn!(%error, "failed to create global hotkey manager");
                    })
                    .ok()?,
            )
        };
        if let Err(error) = manager.register(hotkey) {
            // The macOS backend adds media keys to its set before starting the
            // event tap. Roll back that entry if creating the tap fails.
            if matches!(error, global_hotkey::Error::FailedToWatchMediaKeyEvent) {
                let _ = manager.unregister(hotkey);
            }
            tracing::warn!(%error, "failed to register global hotkey");
            return None;
        }
        Some(Self { manager, hotkey })
    }
}

impl<M: Manager> Drop for Registration<M> {
    fn drop(&mut self) {
        if let Err(error) = self.manager.unregister(self.hotkey) {
            tracing::warn!(%error, "failed to unregister global hotkey");
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "fixture shortcuts must parse and register"
)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        collections::HashSet,
    };

    use super::*;
    use crate::gui::hotkey::{HotkeyListenerState, HotkeyUpdateError, update_hotkey};

    thread_local! {
        static MANAGER_LIVE: Cell<bool> = const { Cell::new(false) };
    }

    #[derive(Default)]
    struct SingleManager {
        registered: RefCell<HashSet<HotKey>>,
    }

    impl Manager for SingleManager {
        fn new() -> global_hotkey::Result<Self> {
            if MANAGER_LIVE.with(|live| live.replace(true)) {
                return Err(global_hotkey::Error::FailedToRegister(
                    "duplicate event handler".into(),
                ));
            }
            Ok(Self::default())
        }

        fn register(&self, hotkey: HotKey) -> global_hotkey::Result<()> {
            if self.registered.borrow_mut().insert(hotkey) {
                Ok(())
            } else {
                Err(global_hotkey::Error::AlreadyRegistered(hotkey))
            }
        }

        fn unregister(&self, hotkey: HotKey) -> global_hotkey::Result<()> {
            assert!(self.registered.borrow_mut().remove(&hotkey));
            Ok(())
        }
    }

    impl Drop for SingleManager {
        fn drop(&mut self) {
            assert!(self.registered.borrow().is_empty());
            MANAGER_LIVE.with(|live| live.set(false));
        }
    }

    #[test]
    fn test_macos_registration_replacement_keeps_existing_handler_until_commit() {
        let old = "ctrl+shift+d";
        let new = "cmd+shift+v";
        let old_key = old.parse::<HotKey>().expect("old shortcut");
        let new_key = new.parse::<HotKey>().expect("new shortcut");
        let mut state = HotkeyListenerState {
            current_hotkey: old.into(),
            manager: Registration::<SingleManager>::register(old, None),
        };

        let candidate = Registration::register(new, state.manager.as_ref()).expect("candidate");
        let mut candidate = Some(candidate);
        let result = update_hotkey(&mut state, new, &mut |_| candidate.take(), &mut |_| {
            Err(HotkeyUpdateError::Persistence("fixture failure".into()))
        });
        assert!(result.is_err());
        let current = state.manager.as_ref().expect("current shortcut");
        assert_eq!(
            *current.manager.registered.borrow(),
            HashSet::from([old_key])
        );

        let mut candidate = Registration::register(new, state.manager.as_ref());
        update_hotkey(&mut state, new, &mut |_| candidate.take(), &mut |_| Ok(()))
            .expect("replacement");
        let current = state.manager.as_ref().expect("replacement shortcut");
        assert_eq!(
            *current.manager.registered.borrow(),
            HashSet::from([new_key])
        );

        update_hotkey(&mut state, "", &mut |_| None, &mut |_| Ok(())).expect("clear shortcut");
        assert!(!MANAGER_LIVE.with(Cell::get));
        assert!(Registration::<SingleManager>::register(old, None).is_some());
    }
}
