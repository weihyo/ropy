//! Keep the restart helper behind the old process's actual exit, not a delay.

use super::UpdateError;

#[cfg(unix)]
pub(super) struct ParentProcess {
    pid: libc::pid_t,
}

#[cfg(unix)]
impl ParentProcess {
    pub(super) fn open(expected_pid: u32) -> Result<Self, UpdateError> {
        // SAFETY: getppid has no arguments or memory preconditions.
        let pid = unsafe { libc::getppid() };
        if pid <= 1 || u32::try_from(pid).ok() != Some(expected_pid) {
            return Err(UpdateError::Restart("update parent already exited".into()));
        }
        Ok(Self { pid })
    }

    pub(super) fn wait(&self) -> Result<(), UpdateError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        // SAFETY: getppid only reads process identity. Reparenting proves that
        // the original parent exited and avoids PID reuse races with kill(0).
        while unsafe { libc::getppid() } == self.pid {
            if std::time::Instant::now() >= deadline {
                return Err(UpdateError::Restart("parent did not exit".into()));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(super) struct ParentProcess(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl ParentProcess {
    pub(super) fn open(pid: u32) -> Result<Self, UpdateError> {
        use std::{
            io::{self, ErrorKind},
            os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
        };

        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        };
        // SAFETY: request synchronization and limited-query rights for the
        // supplied parent PID. A non-null handle is immediately owned and
        // closed by `OwnedHandle`.
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: `OpenProcess` returned a unique owned process handle.
        let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
        // SAFETY: `owned` is a live process handle opened with
        // `PROCESS_QUERY_LIMITED_INFORMATION`, and `GetCurrentProcess` returns
        // the current-process pseudo-handle.
        let (parent_creation, self_creation) = unsafe {
            (
                process_creation_time(owned.as_raw_handle()),
                process_creation_time(GetCurrentProcess()),
            )
        };
        if parent_creation
            .zip(self_creation)
            .is_none_or(|(parent_time, self_time)| parent_time > self_time)
        {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "parent process identity mismatch",
            )
            .into());
        }
        Ok(Self(owned))
    }

    pub(super) fn wait(&self) -> Result<(), UpdateError> {
        use std::os::windows::io::AsRawHandle as _;

        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject,
        };
        // SAFETY: this struct keeps the process handle alive for the wait.
        if unsafe { WaitForSingleObject(self.0.as_raw_handle(), 60_000) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err(UpdateError::Restart("parent did not exit".into()))
        }
    }
}

#[cfg(windows)]
unsafe fn process_creation_time(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};

    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: caller guarantees `handle` is a valid process handle with query
    // rights (or the current-process pseudo-handle), and all four `FILETIME`
    // pointers refer to valid writable stack locals.
    let ok = unsafe {
        GetProcessTimes(
            handle,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    Some((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}
