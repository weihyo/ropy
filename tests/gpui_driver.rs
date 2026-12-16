//! Manual native smoke. Requires a disposable graphical session, not the user's desktop.
#![cfg(all(feature = "driver", debug_assertions))]
#![expect(
    clippy::expect_used,
    reason = "The driver harness requires its output directory and a live child process"
)]

use std::{
    fs,
    io::{BufRead as _, BufReader, Write as _},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[path = "../src/demo/driver/smoke.rs"]
mod smoke;

use smoke::Fixture;

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires an isolated desktop and ROPY_DRIVER_OUTPUT"]
fn test_driver_native_fixtures_preview_selected_record() {
    let output =
        PathBuf::from(std::env::var_os("ROPY_DRIVER_OUTPUT").expect("set ROPY_DRIVER_OUTPUT"));
    fs::create_dir_all(&output).expect("create output directory");
    let run = tempfile::Builder::new()
        .prefix("driver-")
        .tempdir_in(output)
        .expect("run directory")
        .keep();
    for (name, fixture) in [
        ("promo", Fixture::Promo),
        ("demo", Fixture::Demo),
        ("history-list", Fixture::PagingList),
        ("history-grid", Fixture::PagingGrid),
    ] {
        let directory = run.join(name);
        fs::create_dir(&directory).expect("fixture directory");
        let temp = tempfile::tempdir().expect("temporary readiness directory");
        let mut command = Command::new(env!("CARGO_BIN_EXE_ropy"));
        match fixture {
            Fixture::Promo => {
                command
                    .args(["--promo-preview", "ropy-light", "en"])
                    .arg(temp.path().join("ready"));
            }
            Fixture::Demo | Fixture::PagingList | Fixture::PagingGrid => {
                command.args([
                    "--demo",
                    "--theme",
                    "ropy-light",
                    "--locale",
                    "en",
                    "--layout",
                    if matches!(fixture, Fixture::PagingGrid) {
                        "grid"
                    } else {
                        "list"
                    },
                    "--reduce-motion",
                ]);
                if !matches!(fixture, Fixture::Demo) {
                    command.arg("--demo-paging");
                }
            }
        }
        let mut child = ChildGuard(
            command
                .current_dir(&directory)
                .env("GPUI_KIT_DRIVER", "stdin")
                .env_remove("GPUI_KIT_DRIVER_FOREGROUND")
                .env_remove("GPUI_KIT_DRIVER_SIZE")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("launch isolated Ropy"),
        );
        let mut stdin = child.0.stdin.take().expect("driver stdin");
        let stdout = child.0.stdout.take().expect("driver stdout");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for reply in BufReader::new(stdout).lines() {
                if tx.send(reply).is_err() {
                    break;
                }
            }
        });
        let mut log = fs::File::create(directory.join("session.jsonl")).expect("transcript");
        let deadline = Instant::now() + Duration::from_secs(30);
        // Of the locked native backends only macOS implements render_to_image.
        smoke::run(fixture, cfg!(target_os = "macos"), |line| {
            writeln!(stdin, "{line}").expect("send command");
            let raw = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("driver timed out or exited")
                .expect("read reply");
            let command = serde_json::to_string(line).expect("command");
            writeln!(log, r#"{{"command":{command},"reply":{raw}}}"#).expect("write transcript");
            raw
        });
        // EOF requests a normal Kit shutdown, including Ropy's profile cleanup.
        drop(stdin);
        loop {
            if let Some(status) = child.0.try_wait().expect("driver status") {
                assert!(status.success(), "{name}: {status}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{name}: driver did not exit on EOF"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}
