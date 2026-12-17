//! The demo is opt-in at build time and at launch. Always recognize a demo
//! request, even in distribution builds: falling through would open real data.

use std::ffi::{OsStr, OsString};

use gpui_kit::{App, Global};
use thiserror::Error;

use crate::promo::{CaptureMode, PromoCommand};

#[cfg(all(feature = "driver", debug_assertions))]
pub(crate) mod driver;

#[cfg(all(feature = "demo", debug_assertions))]
mod platform;
#[cfg(all(feature = "demo", debug_assertions))]
mod runtime;

#[derive(Default)]
struct Session {
    ready: bool,
    #[cfg(all(feature = "demo", debug_assertions))]
    timeout: Option<gpui_kit::Task<()>>,
    #[cfg(all(feature = "demo", debug_assertions))]
    failure: Option<String>,
}

impl Global for Session {}

pub(crate) fn active(cx: &App) -> bool {
    cfg!(all(feature = "demo", debug_assertions)) && cx.has_global::<Session>()
}

pub(crate) fn ready(cx: &App) -> bool {
    active(cx) && cx.global::<Session>().ready
}

#[cfg(all(feature = "demo", debug_assertions))]
fn fail(cx: &mut App, error: impl std::fmt::Display) {
    let session = cx.global_mut::<Session>();
    if session.failure.is_none() {
        session.failure = Some(error.to_string());
        cx.quit();
    }
}

#[derive(Debug, Error)]
enum LaunchError {
    #[error("GPUI_KIT_DRIVER requires a debug build with --features driver")]
    DriverUnavailable,
    #[error("GPUI_KIT_DRIVER accepts only stdin with --demo (without --smoke) or --promo-preview")]
    DriverRequest,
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

enum Launch {
    Other,
    Demo,
    PromoPreview(PromoCommand),
}

// Kit reads the transport itself on the first open_window. Never let a driver
// request fall through to normal startup, even when fixture parsing fails.
fn launch(
    args: &[OsString],
    transport: Option<&OsStr>,
) -> Result<Launch, Box<dyn std::error::Error>> {
    let Some(transport) = transport else {
        return Ok(if requested(args) {
            Launch::Demo
        } else {
            Launch::Other
        });
    };
    if !cfg!(all(feature = "driver", debug_assertions)) {
        return Err(LaunchError::DriverUnavailable.into());
    }
    if transport == "stdin" {
        if args.first().is_some_and(|arg| arg == "--demo")
            && !args.iter().any(|arg| arg == "--smoke")
        {
            return Ok(Launch::Demo);
        }
        if let Some(
            command @ PromoCommand::Capture {
                mode: CaptureMode::Preview,
                ..
            },
        ) = PromoCommand::parse(args)?
        {
            return Ok(Launch::PromoPreview(command));
        }
    }
    Err(LaunchError::DriverRequest.into())
}

fn run_with_transport(
    args: &[OsString],
    transport: Option<&OsStr>,
) -> Result<bool, Box<dyn std::error::Error>> {
    match launch(args, transport)? {
        Launch::Other => return Ok(false),
        Launch::PromoPreview(command) => {
            command.run()?;
            return Ok(true);
        }
        Launch::Demo => {}
    }

    #[cfg(all(feature = "demo", debug_assertions))]
    {
        runtime::run(args)?;
        Ok(true)
    }
    #[cfg(not(all(feature = "demo", debug_assertions)))]
    Err(LaunchError::DemoUnavailable.into())
}

pub(crate) fn try_run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let transport = std::env::var_os("GPUI_KIT_DRIVER");
    run_with_transport(args, transport.as_deref())
}

pub(crate) fn init_fixture(cx: &mut App) {
    gpui_kit::init(cx);
    #[cfg(all(feature = "driver", debug_assertions))]
    if std::env::var_os("GPUI_KIT_DRIVER").is_some() {
        driver::install_preview_keys(cx);
    }
}

pub(crate) fn promo_platform() -> std::rc::Rc<dyn gpui_kit::Platform> {
    #[cfg(all(feature = "driver", debug_assertions))]
    if std::env::var_os("GPUI_KIT_DRIVER").is_some() {
        return std::rc::Rc::new(platform::DemoPlatform::new());
    }
    gpui_kit::platform::current_platform(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_driver_requests_cannot_reach_normal_startup_or_open_sockets() {
        for args in [
            &[][..],
            &["--show"],
            &["--bench-memory", "ready"],
            &["--promo", "ropy-light", "en", "ready"],
            &["--promo", "--screenshot", "ropy-light", "en", "board.png"],
            &[
                "--promo",
                "--screenshot",
                "--grid",
                "ropy-dark",
                "en",
                "grid.png",
            ],
            &["--promo-preview", "invalid", "en", "ready"],
            &["--compose-promo", "--hero", "out", "list", "grid"],
            &["--compose-promo", "out", "a", "b", "c", "d"],
            &["--demo", "--smoke"],
        ] {
            let args = args.iter().map(OsString::from).collect::<Vec<_>>();
            assert!(
                launch(&args, Some(OsStr::new("stdin"))).is_err(),
                "{args:?}"
            );
        }
        let demo = [OsString::from("--demo")];
        let preview = ["--promo-preview", "ropy-light", "en", "ready"].map(OsString::from);
        for transport in ["", "socket:/tmp/ropy", " stdin ", "unknown"] {
            for args in [demo.as_slice(), preview.as_slice()] {
                assert!(launch(args, Some(OsStr::new(transport))).is_err());
            }
        }
        let stdin = Some(OsStr::new("stdin"));
        if cfg!(all(feature = "driver", debug_assertions)) {
            assert!(matches!(launch(&demo, stdin), Ok(Launch::Demo)));
            assert!(matches!(
                launch(&preview, stdin),
                Ok(Launch::PromoPreview(_))
            ));
        } else {
            assert!(launch(&demo, stdin).is_err());
            assert!(launch(&preview, stdin).is_err());
        }
        assert!(matches!(launch(&[], None), Ok(Launch::Other)));
        assert!(matches!(launch(&preview, None), Ok(Launch::Other)));
    }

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
            assert!(matches!(launch(&args, None), Ok(Launch::Demo)), "{args:?}");
            assert!(run_with_transport(&args, None).is_err(), "{args:?}");
        }
        #[cfg(not(all(feature = "demo", debug_assertions)))]
        {
            let demo = [OsString::from("--demo")];
            assert!(matches!(launch(&demo, None), Ok(Launch::Demo)));
            assert!(run_with_transport(&demo, None).is_err());
        }
    }
}
