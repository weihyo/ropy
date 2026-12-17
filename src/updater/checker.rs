//! Version checker – discovers GitHub releases and compares versions.

use semver::Version;

use super::{
    errors::UpdateError,
    models::{GitHubRelease, ReleaseInfo},
};

/// GitHub repository coordinates
const REPO_OWNER: &str = "weihyo";
const REPO_NAME: &str = "ropy";

/// Build target triple, injected by `build.rs`
const TARGET: &str = env!("TARGET");

/// Current crate version from `Cargo.toml`
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

fn release_manifest_url(include_prerelease: bool) -> String {
    let manifest = if include_prerelease {
        "prerelease.json"
    } else {
        "latest.json"
    };
    format!("https://{REPO_OWNER}.github.io/{REPO_NAME}/updates/{manifest}")
}

/// Return the expected asset filename for the given target triple.
fn expected_asset_name(target: &str) -> String {
    let ext = if target.contains("windows") {
        "zip"
    } else {
        "tar.xz"
    };
    format!("ropy-{target}.{ext}")
}

/// Check for a newer release on GitHub.
///
/// Returns `Ok(Some(ReleaseInfo))` when a newer version is found,
/// `Ok(None)` when we are up-to-date, or an `Err` on failure.
pub(crate) fn check_for_update(
    include_prerelease: bool,
) -> Result<Option<ReleaseInfo>, UpdateError> {
    let release = fetch_release(include_prerelease)?;
    let current_version =
        Version::parse(CURRENT_VERSION).map_err(|e| UpdateError::Parse(e.to_string()))?;

    let installation = super::installation::Installation::current()?;
    select_release(
        release,
        &current_version,
        TARGET,
        include_prerelease,
        installation.is_bundle(),
    )
}

fn resolve_release(
    release: GitHubRelease,
    current_version: &Version,
    target: &str,
) -> Result<Option<ReleaseInfo>, UpdateError> {
    let latest_version = parse_version(&release.tag_name)?;

    if latest_version <= *current_version {
        return Ok(None);
    }

    let asset_name = expected_asset_name(target);
    let checksum_name = format!("{asset_name}.sha256");

    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| UpdateError::NoCompatibleAsset(target.to_string()))?;

    let checksum_url = release
        .assets
        .iter()
        .find(|a| a.name == checksum_name)
        .map(|a| a.browser_download_url.clone())
        .ok_or(UpdateError::MissingChecksumAsset(checksum_name))?;

    Ok(Some(ReleaseInfo {
        version: latest_version.to_string(),
        release_notes: release.body.unwrap_or_default(),
        download_url: asset.browser_download_url.clone(),
        checksum_url,
        asset_size: asset.size,
    }))
}

fn select_release(
    release: GitHubRelease,
    current: &Version,
    target: &str,
    prerelease: bool,
    bundle: bool,
) -> Result<Option<ReleaseInfo>, UpdateError> {
    let version = parse_version(&release.tag_name)?;
    if release.draft || (!prerelease && (release.prerelease || !version.pre.is_empty())) {
        return Ok(None);
    }
    if version <= *current {
        return Ok(None);
    }
    let asset_target = if bundle {
        format!("{target}-app")
    } else {
        target.to_string()
    };
    resolve_release(release, current, &asset_target)
}

/// Fetch the static update manifest for the selected release channel.
fn fetch_release(include_prerelease: bool) -> Result<GitHubRelease, UpdateError> {
    let body = http_get(&release_manifest_url(include_prerelease))?;
    serde_json::from_str(&body).map_err(|e| UpdateError::Parse(e.to_string()))
}

/// Strip an optional `v` / `V` prefix and parse a semver version.
fn parse_version(tag: &str) -> Result<Version, UpdateError> {
    let cleaned = tag.trim_prefix(['v', 'V']);
    Version::parse(cleaned).map_err(|e| UpdateError::Parse(format!("invalid version '{tag}': {e}")))
}

/// Perform a simple HTTP GET for a static JSON update manifest.
///
/// Uses an external `curl` subprocess to avoid macOS firewall / code-signing
/// restrictions on raw sockets from unsigned `.app` bundles.
fn http_get(url: &str) -> Result<String, UpdateError> {
    super::http::CurlCommandBuilder::new(url)
        .header("Accept: application/json")
        .with_api_timeouts()
        .execute_to_string()
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[expect(
        clippy::unwrap_used,
        reason = "The release builder constructs a valid GitHub response"
    )]
    fn release(tag: &str, target: &str) -> GitHubRelease {
        serde_json::from_value(serde_json::json!({
            "tag_name": tag,
            "assets": [
                {"name": expected_asset_name(target), "size": 42, "browser_download_url": "https://example.com/archive"},
                {"name": format!("{}.sha256", expected_asset_name(target)), "size": 64, "browser_download_url": "https://example.com/checksum"}
            ]
        })).unwrap()
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The prerelease channel fixtures represent valid static channel manifests"
    )]
    fn test_select_release_prerelease_channel_accepts_newer_prerelease_and_stable() {
        let mut alpha = release("0.8.0-alpha", "linux");
        alpha.prerelease = true;
        assert_eq!(
            select_release(alpha, &Version::new(0, 7, 5), "linux", true, false)
                .unwrap()
                .unwrap()
                .version,
            "0.8.0-alpha"
        );

        assert_eq!(
            select_release(
                release("0.8.0", "linux"),
                &Version::parse("0.8.0-alpha").unwrap(),
                "linux",
                true,
                false
            )
            .unwrap()
            .unwrap()
            .version,
            "0.8.0"
        );
    }

    #[rstest::rstest]
    #[case(false)]
    #[case(true)]
    fn test_select_release_invalid_manifest_tag_reports_parse_failure(#[case] prerelease: bool) {
        assert!(matches!(
            select_release(
                release("nightly", "linux"),
                &Version::new(1, 0, 0),
                "linux",
                prerelease,
                false
            ),
            Err(UpdateError::Parse(_))
        ));
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The fixtures exercise draft, prerelease, and stable manifest selection"
    )]
    fn test_select_release_stable_channel_excludes_drafts_and_prereleases() {
        let mut draft = release("9.0.0", "linux");
        draft.draft = true;
        assert!(
            select_release(draft, &Version::new(1, 0, 0), "linux", false, false)
                .unwrap()
                .is_none()
        );

        let mut flagged_prerelease = release("2.0.0", "linux");
        flagged_prerelease.prerelease = true;
        assert!(
            select_release(
                flagged_prerelease,
                &Version::new(1, 0, 0),
                "linux",
                false,
                false
            )
            .unwrap()
            .is_none()
        );

        assert!(
            select_release(
                release("2.0.0-beta.1", "linux"),
                &Version::new(1, 0, 0),
                "linux",
                false,
                false
            )
            .unwrap()
            .is_none()
        );

        assert_eq!(
            select_release(
                release("1.1.0", "linux"),
                &Version::new(1, 0, 0),
                "linux",
                false,
                false
            )
            .unwrap()
            .unwrap()
            .version,
            "1.1.0"
        );
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The beta version and manifest are valid inputs to the downgrade check"
    )]
    fn test_select_release_channel_switch_never_downgrades() {
        assert!(
            select_release(
                release("1.0.0", "linux"),
                &Version::parse("2.0.0-beta.1").unwrap(),
                "linux",
                false,
                false
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "A missing bundle asset is a selection outcome, not a parsing error"
    )]
    fn test_select_release_bundle_requires_complete_app_asset() {
        assert_matches!(
            select_release(
                release("2.0.0", "aarch64-apple-darwin"),
                &Version::new(1, 0, 0),
                "aarch64-apple-darwin",
                false,
                true
            ),
            Err(UpdateError::NoCompatibleAsset(_))
        );
        assert!(
            select_release(
                release("2.0.0", "aarch64-apple-darwin-app"),
                &Version::new(1, 0, 0),
                "aarch64-apple-darwin",
                false,
                true
            )
            .unwrap()
            .is_some()
        );
    }

    #[test]
    fn test_expected_asset_name_macos() {
        let name = expected_asset_name("aarch64-apple-darwin");
        assert_eq!(name, "ropy-aarch64-apple-darwin.tar.xz");
    }

    #[test]
    fn test_expected_asset_name_windows() {
        let name = expected_asset_name("x86_64-pc-windows-msvc");
        assert_eq!(name, "ropy-x86_64-pc-windows-msvc.zip");
    }

    #[test]
    fn test_expected_asset_name_linux() {
        let name = expected_asset_name("x86_64-unknown-linux-gnu");
        assert_eq!(name, "ropy-x86_64-unknown-linux-gnu.tar.xz");
    }

    #[test]
    fn test_release_manifest_url_avoids_github_api_for_both_channels() {
        let stable_url = release_manifest_url(false);
        let prerelease_url = release_manifest_url(true);
        assert_eq!(
            stable_url,
            "https://weihyo.github.io/ropy/updates/latest.json"
        );
        assert_eq!(
            prerelease_url,
            "https://weihyo.github.io/ropy/updates/prerelease.json"
        );
        assert!(!stable_url.contains("api.github.com"));
        assert!(!prerelease_url.contains("api.github.com"));
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The matching release fixture must resolve to a complete manifest"
    )]
    fn test_resolve_release_manifest_for_matching_target_returns_download_info() {
        let release: GitHubRelease = serde_json::from_str(
            r#"{
                "tag_name": "0.6.0",
                "body": "Rate-limit resistant updates",
                "assets": [
                    {
                        "name": "ropy-aarch64-apple-darwin.tar.xz",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.6.0/ropy-aarch64-apple-darwin.tar.xz",
                        "size": 4096
                    },
                    {
                        "name": "ropy-aarch64-apple-darwin.tar.xz.sha256",
                        "browser_download_url": "https://github.com/weihyo/ropy/releases/download/0.6.0/ropy-aarch64-apple-darwin.tar.xz.sha256",
                        "size": 99
                    }
                ]
            }"#,
        )
        .unwrap();

        let info = resolve_release(release, &Version::new(0, 5, 4), "aarch64-apple-darwin")
            .unwrap()
            .unwrap();

        assert_eq!(info.version, "0.6.0");
        assert_eq!(info.release_notes, "Rate-limit resistant updates");
        assert_eq!(info.asset_size, 4096);
        assert!(info.download_url.ends_with(".tar.xz"));
        assert!(info.checksum_url.ends_with(".tar.xz.sha256"));
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The release must deserialize before checking its missing checksum"
    )]
    fn test_resolve_release_when_checksum_asset_missing_returns_error() {
        let release: GitHubRelease = serde_json::from_str(
            r#"{
                "tag_name": "0.6.0",
                "assets": [{
                    "name": "ropy-aarch64-apple-darwin.tar.xz",
                    "browser_download_url": "https://example.com/ropy.tar.xz",
                    "size": 4096
                }]
            }"#,
        )
        .unwrap();

        let result = resolve_release(release, &Version::new(0, 5, 4), "aarch64-apple-darwin");

        assert_matches!(result, Err(UpdateError::MissingChecksumAsset(_)));
    }

    #[rstest::rstest]
    #[case("")]
    #[case("   ")]
    #[case("not-a-version")]
    #[case("1")]
    #[case("1.2")]
    #[case("1.2.3.4.5")]
    #[case("-1.2.3")]
    #[case("@@@")]
    #[case("v")]
    #[case("V")]
    #[case("version")]
    #[case("1.2.3-rc.😀")]
    #[case("1.2.3+build🔧")]
    #[case("1.2.3-")]
    #[case("1.2.3+")]
    fn test_parse_version_invalid_tag_returns_parse_error(#[case] tag: &str) {
        assert_matches!(parse_version(tag), Err(UpdateError::Parse(_)));
    }

    #[rstest::rstest]
    #[case("1.2.3", "1.2.3")]
    #[case("v1.2.3", "1.2.3")]
    #[case("V1.2.3", "1.2.3")]
    #[case("v0.3.0-beta", "0.3.0-beta")]
    #[case("1.2.3+build123", "1.2.3+build123")]
    #[case("1.2.3+build.123", "1.2.3+build.123")]
    #[case("1.0.0-alpha.1+build.123", "1.0.0-alpha.1+build.123")]
    fn test_parse_version_valid_tag_preserves_version(
        #[case] tag: &str,
        #[case] expected: &str,
    ) -> Result<(), UpdateError> {
        assert_eq!(parse_version(tag)?.to_string(), expected);
        Ok(())
    }

    // ── expected_asset_name Edge Cases ────────────────────────────

    #[test]
    fn test_expected_asset_name_unknown_target() {
        // Unknown target should default to tar.xz
        let name = expected_asset_name("unknown-target-triple");
        assert_eq!(name, "ropy-unknown-target-triple.tar.xz");
    }

    #[test]
    fn test_expected_asset_name_empty_target() {
        let name = expected_asset_name("");
        assert_eq!(name, "ropy-.tar.xz");
    }

    #[test]
    fn test_expected_asset_name_case_sensitive_windows() {
        // The implementation uses contains("windows") which is case-sensitive
        // Lowercase "windows" should match and return .zip
        let name_lower = expected_asset_name("x86_64-pc-windows-msvc");
        assert_eq!(name_lower, "ropy-x86_64-pc-windows-msvc.zip");

        // Uppercase "WINDOWS" does NOT match contains("windows"), so returns .tar.xz
        let name_upper = expected_asset_name("x86_64-pc-WINDOWS-msvc");
        assert_eq!(name_upper, "ropy-x86_64-pc-WINDOWS-msvc.tar.xz");
    }
}
