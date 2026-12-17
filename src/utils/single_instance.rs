use std::{ffi::OsStr, os::windows::ffi::OsStrExt};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
    UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow},
};

use crate::gui::app::MAIN_WINDOW_TITLE;

/// Encode `value` as a null-terminated UTF-16 string for Win32 `*W` APIs.
fn encode_wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Return `true` only if this process created the single-instance mutex.
/// If it already existed, try to bring the running instance to the foreground.
///
/// When this function returns `true`, the mutex handle is intentionally kept
/// open for the lifetime of the process so the OS releases it automatically on
/// exit.
#[must_use]
pub(crate) fn ensure_single_instance() -> bool {
    let wide_name = encode_wide("RopySingleInstanceMutex");

    // SAFETY: `wide_name` is a valid null-terminated UTF-16 string; passing a
    // null security attributes pointer uses the default descriptor. `GetLastError`
    // reads the calling thread's last-error value immediately after `CreateMutexW`.
    let (mutex, last_error) = unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, wide_name.as_ptr());
        (mutex, GetLastError())
    };

    if mutex.is_null() {
        tracing::error!(error = last_error, "failed to create single-instance mutex");
        return false;
    }

    if last_error == ERROR_ALREADY_EXISTS {
        // SAFETY: `mutex` is a non-null handle returned by `CreateMutexW` that
        // is not used again after closing.
        unsafe {
            CloseHandle(mutex);
        }

        // GPUI's class name is shared by every GPUI application. Match
        // Ropy's native window title as well so another GPUI process is
        // never activated by mistake.
        let class_name = encode_wide("Zed::Window");
        let window_title = encode_wide(MAIN_WINDOW_TITLE);

        // SAFETY: `class_name` and `window_title` are valid null-terminated
        // UTF-16 strings. If `FindWindowW` returns a non-null `HWND`, Win32
        // validates it internally in `ShowWindow` and `SetForegroundWindow`,
        // returning a benign failure if the target window closed concurrently.
        unsafe {
            let hwnd = FindWindowW(class_name.as_ptr(), window_title.as_ptr());
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
        }
        return false;
    }

    // Intentionally keep `mutex` open without calling `CloseHandle`: the OS
    // owns the handle table entry and releases the named mutex automatically
    // when this process exits.
    true
}
