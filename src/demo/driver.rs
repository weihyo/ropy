//! The Kit driver sends a complete press for each `key` command. Split Space
//! into two events so scripts can inspect the preview before releasing it.

use gpui_kit::{App, test::TestEventExt};

#[cfg(test)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "The driver and its test harness share the smoke protocol without exporting it"
)]
pub(crate) mod smoke;

#[cfg(test)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "The driver and its test harness share the smoke protocol without exporting it"
)]
#[expect(clippy::expect_used, reason = "each smoke command requires a reply")]
pub(crate) fn verify(cx: &gpui_kit::TestAppContext, fixture: smoke::Fixture) {
    cx.update(install_preview_keys);
    let mut session = gpui_kit::driver::Session::new();
    smoke::run(fixture, false, |line| {
        cx.run_until_parked();
        // The native transport registers Kit windows itself. A test Session
        // has no transport and must be told about newly opened previews.
        for window in cx.windows() {
            session.add_window(window);
        }
        cx.update(|cx| session.execute(line, cx))
            .expect("driver reply")
    });
}

pub(super) fn install_preview_keys(cx: &mut App) {
    cx.intercept_keystrokes(|event, window, cx| {
        match event.keystroke.key.as_str() {
            "ropy_space_down" => window.defer(cx, |window, cx| window.key_down("space", false, cx)),
            "ropy_space_up" => window.defer(cx, |window, cx| window.key_up("space", cx)),
            _ => return,
        }
        cx.stop_propagation();
    })
    .detach();
}
