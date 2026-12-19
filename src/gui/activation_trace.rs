//! Opt-in monotonic activation latency tracing.
//!
//! Disabled unless `ROPY_TRACE_ACTIVATION` is set to a truthy value. Never logs
//! clipboard content, search queries, or activation tokens.

use std::{
    ffi::OsStr,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

const ENV_VAR: &str = "ROPY_TRACE_ACTIVATION";

static ENABLED: OnceLock<bool> = OnceLock::new();
static NEXT_ACTIVATION_ID: AtomicU64 = AtomicU64::new(1);

fn parse_enabled(value: Option<&OsStr>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let value = value.to_string_lossy();
    let trimmed = value.trim();
    !trimmed.is_empty()
        && !trimmed.eq_ignore_ascii_case("0")
        && !trimmed.eq_ignore_ascii_case("false")
        && !trimmed.eq_ignore_ascii_case("off")
}

/// Returns whether opt-in activation timing logs are enabled for this process.
pub(crate) fn enabled() -> bool {
    *ENABLED.get_or_init(|| parse_enabled(std::env::var_os(ENV_VAR).as_deref()))
}

/// Current host monotonic timestamp in nanoseconds (`CLOCK_MONOTONIC` on Unix,
/// `QueryPerformanceCounter` on Windows).
pub(crate) fn monotonic_ns() -> u64 {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `clock_gettime` writes into the valid local `timespec` pointer.
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut ts) };
        if rc == 0 {
            let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
            let nanos = u64::try_from(ts.tv_nsec).unwrap_or(0);
            return secs.saturating_mul(1_000_000_000).saturating_add(nanos);
        }
        0
    }

    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryPerformanceCounter(lp_performance_count: *mut i64) -> i32;
            fn QueryPerformanceFrequency(lp_frequency: *mut i64) -> i32;
        }

        static QPC_FREQ: OnceLock<u64> = OnceLock::new();
        let freq = *QPC_FREQ.get_or_init(|| {
            let mut value = 0_i64;
            // SAFETY: `QueryPerformanceFrequency` writes into the local `i64`.
            let ok = unsafe { QueryPerformanceFrequency(&raw mut value) };
            if ok != 0 {
                u64::try_from(value).unwrap_or(0)
            } else {
                0
            }
        });
        if freq == 0 {
            return 0;
        }
        let mut ticks = 0_i64;
        // SAFETY: `QueryPerformanceCounter` writes into the local `i64`.
        if unsafe { QueryPerformanceCounter(&raw mut ticks) } == 0 {
            return 0;
        }
        let ticks = u128::from(u64::try_from(ticks).unwrap_or(0));
        let nanos = ticks.saturating_mul(1_000_000_000) / u128::from(freq);
        u64::try_from(nanos).unwrap_or(u64::MAX)
    }

    #[cfg(not(any(unix, windows)))]
    {
        static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
        let elapsed = EPOCH.get_or_init(std::time::Instant::now).elapsed();
        u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
    }
}

/// Correlation token for one popup activation attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ActivationSpan {
    id: u64,
    started_ns: u64,
}

impl ActivationSpan {
    /// Start a new activation trace when opt-in tracing is enabled.
    pub(crate) fn start(source: &'static str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let id = NEXT_ACTIVATION_ID.fetch_add(1, Ordering::Relaxed);
        let started_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = id,
            milestone = "trigger",
            source,
            mono_ns = started_ns,
            offset_us = 0_u64,
            "activation trace"
        );
        Some(Self { id, started_ns })
    }

    pub(crate) const fn id(self) -> u64 {
        self.id
    }

    pub(crate) const fn offset_us(self, now_ns: u64) -> u64 {
        now_ns.saturating_sub(self.started_ns) / 1_000
    }

    pub(crate) fn milestone(self, milestone: &'static str) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn rule_prepare(self, cached: bool, duration_us: u64, ok: bool) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone = "rule_prepare",
            cached,
            duration_us,
            ok,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    pub(crate) fn window_open(self, reused: bool, transient: bool, duration_us: u64, ok: bool) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone = if reused {
                "window_reused"
            } else {
                "window_opened"
            },
            reused,
            transient,
            duration_us,
            ok,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    pub(crate) fn board_attached(self, duration_us: u64, settings_editor_us: u64) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone = "board_attached",
            duration_us,
            settings_editor_us,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    pub(crate) fn history_ready(self, cache_hit: bool, rows: usize, pending_write: bool) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone = "history_ready",
            cache_hit,
            rows,
            pending_write,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    pub(crate) fn draw(
        self,
        milestone: &'static str,
        rows: usize,
        empty: bool,
        loading: bool,
        panel: &'static str,
    ) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone,
            rows,
            empty,
            loading,
            panel,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn presented(
        self,
        presented_mono_ns: u64,
        clock_id: u32,
        refresh_ns: u32,
        discarded: bool,
    ) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone = if discarded {
                "frame_discarded"
            } else {
                "frame_presented"
            },
            presented_mono_ns,
            presented_offset_us = self.offset_us(presented_mono_ns),
            clock_id,
            refresh_ns,
            discarded,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    pub(crate) fn focus(self, milestone: &'static str, ok: bool) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone,
            ok,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    pub(crate) fn action(self, action: &'static str, selected_index: usize) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone = "board_action",
            action,
            selected_index,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }

    pub(crate) fn cancelled(self, reason: &'static str) {
        let now_ns = monotonic_ns();
        tracing::info!(
            target: "ropy::activation",
            activation_id = self.id,
            milestone = "cancelled",
            reason,
            mono_ns = now_ns,
            offset_us = self.offset_us(now_ns),
            "activation trace"
        );
    }
}

/// Per-activation milestone flags stored on the board while tracing is active.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ActiveTrace {
    pub(crate) span: ActivationSpan,
    flags: u8,
}

impl ActiveTrace {
    const CONFIGURED: u8 = 1 << 0;
    const DREW_SPINNER: u8 = 1 << 1;
    const DREW_CONTENT: u8 = 1 << 2;
    const PAINTED_CONTENT: u8 = 1 << 3;
    const FOCUSED: u8 = 1 << 4;
    const LOGGED_ACTION: u8 = 1 << 5;

    pub(crate) const fn new(span: ActivationSpan, configured: bool) -> Self {
        Self {
            span,
            flags: if configured { Self::CONFIGURED } else { 0 },
        }
    }

    pub(crate) const fn is_configured(self) -> bool {
        (self.flags & Self::CONFIGURED) != 0
    }

    pub(crate) const fn mark_configured(&mut self) {
        self.flags |= Self::CONFIGURED;
    }

    pub(crate) const fn drew_spinner(self) -> bool {
        (self.flags & Self::DREW_SPINNER) != 0
    }

    pub(crate) const fn mark_drew_spinner(&mut self) {
        self.flags |= Self::DREW_SPINNER;
    }

    pub(crate) const fn drew_content(self) -> bool {
        (self.flags & Self::DREW_CONTENT) != 0
    }

    pub(crate) const fn mark_drew_content(&mut self) {
        self.flags |= Self::DREW_CONTENT;
    }

    pub(crate) const fn painted_content(self) -> bool {
        (self.flags & Self::PAINTED_CONTENT) != 0
    }

    pub(crate) const fn mark_painted_content(&mut self) {
        self.flags |= Self::PAINTED_CONTENT;
    }

    pub(crate) const fn focused(self) -> bool {
        (self.flags & Self::FOCUSED) != 0
    }

    pub(crate) const fn mark_focused(&mut self) {
        self.flags |= Self::FOCUSED;
    }

    pub(crate) const fn logged_action(self) -> bool {
        (self.flags & Self::LOGGED_ACTION) != 0
    }

    pub(crate) const fn mark_logged_action(&mut self) {
        self.flags |= Self::LOGGED_ACTION;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_enabled_accepts_truthy_and_rejects_falsy_values() {
        assert!(!parse_enabled(None));
        assert!(!parse_enabled(Some(OsStr::new(""))));
        assert!(!parse_enabled(Some(OsStr::new("0"))));
        assert!(!parse_enabled(Some(OsStr::new("false"))));
        assert!(!parse_enabled(Some(OsStr::new("OFF"))));
        assert!(parse_enabled(Some(OsStr::new("1"))));
        assert!(parse_enabled(Some(OsStr::new("true"))));
    }

    #[test]
    fn test_monotonic_ns_is_non_decreasing() {
        let first = monotonic_ns();
        let second = monotonic_ns();
        assert!(second >= first);
    }
}
