//! Auto-update module – check for new releases and install updates.

/// Release channels ignore build metadata when choosing the newest version.
fn is_newer(release: &semver::Version, installed: &semver::Version) -> bool {
    release.cmp_precedence(installed).is_gt()
}

/// Release discovery and version comparison.
pub mod checker;
/// Update archive download and installation.
pub mod downloader;
/// Update-related error types.
pub mod errors;
/// HTTP and curl invocation helpers for updates.
pub mod http;
/// Installation ownership.
pub mod installation;
/// Release and update state models.
pub mod models;
/// Persistent check cadence.
pub mod schedule;
/// Staged replacement and restart recovery.
pub mod transaction;
