//! The demo is opt-in at build time and at launch. Always recognize a demo
//! request, even in distribution builds: falling through would open real data.

use std::ffi::OsString;

use gpui_kit::{App, Global};
use thiserror::Error;

#[cfg(all(feature = "demo", debug_assertions))]
mod platform;
#[cfg(all(feature = "demo", debug_assertions))]
mod runtime;

#[derive(Default)]
struct Session {
    ready: bool,
    #[cfg(all(feature = "demo", debug_assertions))]
    timeout: Option<gpui_kit::Task<()>>,
    failure: Option<String>,
}

impl Global for Session {}

pub(crate) fn active(cx: &App) -> bool {
    cfg!(all(feature = "demo", debug_assertions)) && cx.has_global::<Session>()
}

pub(crate) fn ready(cx: &App) -> bool {
    active(cx) && cx.global::<Session>().ready
}

pub(crate) fn fail(cx: &mut App, error: impl std::fmt::Display) {
    let session = cx.global_mut::<Session>();
    if session.failure.is_none() {
        session.failure = Some(error.to_string());
        cx.quit();
    }
}

#[derive(Debug, Error)]
enum LaunchError {
    #[error("GPUI_KIT_DRIVER is not supported by this build")]
    DriverUnavailable,
    #[cfg(not(all(feature = "demo", debug_assertions)))]
    #[error("--demo requires a debug build with --features demo")]
    DemoUnavailable,
}

fn requested(args: &[OsString]) -> bool {
    args.iter().any(|arg| {
        arg.as_encoded_bytes().starts_with(b"--demo")
            || matches!(
                arg.to_str(),
                Some(
                    "--smoke"
                        | "--fail-copy"
                        | "--reduce-motion"
                        | "--layout"
                        | "--theme"
                        | "--locale"
                )
            )
    })
}

pub(crate) fn try_run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    if std::env::var_os("GPUI_KIT_DRIVER").is_some() {
        return Err(LaunchError::DriverUnavailable.into());
    }
    if !requested(args) {
        return Ok(false);
    }

    #[cfg(all(feature = "demo", debug_assertions))]
    {
        runtime::run(args)?;
        Ok(true)
    }
    #[cfg(not(all(feature = "demo", debug_assertions)))]
    Err(LaunchError::DemoUnavailable.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_invalid_demo_requests_never_select_normal_startup() {
        for args in [
            vec!["--demo=invalid".into()],
            vec!["--smoke".into()],
            vec!["--demo".into(), "--locale".into(), "invalid".into()],
            vec!["--demo".into(), "--theme".into(), "user:custom".into()],
            vec!["--demo".into(), "--layout".into()],
            vec!["--demo".into(), "--smoke".into(), "--smoke".into()],
            vec!["--show".into(), "--demo".into()],
            vec!["--demo".into(), "--bench-memory".into()],
        ] {
            assert!(try_run(&args).is_err());
        }
        #[cfg(not(all(feature = "demo", debug_assertions)))]
        assert!(try_run(&["--demo".into()]).is_err());
    }
}
