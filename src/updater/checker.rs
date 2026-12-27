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
    version: &Version,
    target: &str,
) -> Result<ReleaseInfo, UpdateError> {
    let asset_name = expected_asset_name(target);
    let checksum_name = format!("{asset_name}.sha256");

    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| UpdateError::NoCompatibleAsset(target.to_string()))?;
    if asset.size == 0 {
        return Err(UpdateError::Parse(format!(
            "release asset '{asset_name}' has zero size"
        )));
    }
    super::http::validate_https_url(&asset.browser_download_url)?;

    let checksum_url = release
        .assets
        .iter()
        .find(|a| a.name == checksum_name)
        .map(|a| a.browser_download_url.clone())
        .ok_or(UpdateError::MissingChecksumAsset(checksum_name))?;
    super::http::validate_https_url(&checksum_url)?;

    Ok(ReleaseInfo {
        version: version.to_string(),
        release_notes: release.body.unwrap_or_default(),
        download_url: asset.browser_download_url.clone(),
        checksum_url,
        asset_size: asset.size,
    })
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
    if !super::is_newer(&version, current) {
        return Ok(None);
    }
    let asset_target = if bundle {
        format!("{target}-app")
    } else {
        target.to_string()
    };
    resolve_release(release, &version, &asset_target).map(Some)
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
    super::http::validate_https_url(url)?;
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

    #[test]
    fn test_select_release_ignores_build_metadata_only_changes() -> Result<(), UpdateError> {
        let current = Version::new(1, 0, 0);
        let candidate = release("v1.0.0+build.2", "linux");
        assert!(select_release(candidate, &current, "linux", false, false)?.is_none());
        Ok(())
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "Draft releases must be filtered cleanly without returning an error"
    )]
    fn test_select_release_prerelease_channel_excludes_drafts() {
        let mut draft = release("9.0.0-alpha.1", "linux");
        draft.draft = true;
        draft.prerelease = true;

        assert!(
            select_release(draft, &Version::new(1, 0, 0), "linux", true, false)
                .unwrap()
                .is_none()
        );
    }

    #[rstest::rstest]
    #[case(false)]
    #[case(true)]
    fn test_select_release_invalid_manifest_tag_reports_parse_failure(#[case] prerelease: bool) {
        assert_matches!(
            select_release(
                release("nightly", "linux"),
                &Version::new(1, 0, 0),
                "linux",
                prerelease,
                false
            ),
            Err(UpdateError::Parse(_))
        );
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

    #[rstest::rstest]
    #[case("http://example.com/archive", "https://example.com/checksum")]
    #[case("-o/tmp/pwn", "https://example.com/checksum")]
    #[case("https://example.com/archive", "http://example.com/checksum")]
    #[case("https://example.com/archive", "--config=/tmp/curlrc")]
    fn test_select_release_invalid_asset_url_returns_parse_error(
        #[case] download_url: &str,
        #[case] checksum_url: &str,
    ) {
        let mut fixture = release("2.0.0", "x86_64-unknown-linux-gnu");
        fixture.assets[0].browser_download_url = download_url.to_string();
        fixture.assets[1].browser_download_url = checksum_url.to_string();

        assert_matches!(
            select_release(
                fixture,
                &Version::new(1, 0, 0),
                "x86_64-unknown-linux-gnu",
                false,
                false
            ),
            Err(UpdateError::Parse(_))
        );
    }

    #[test]
    fn test_select_release_zero_size_asset_returns_parse_error() {
        let mut fixture = release("2.0.0", "x86_64-unknown-linux-gnu");
        fixture.assets[0].size = 0;

        assert_matches!(
            select_release(
                fixture,
                &Version::new(1, 0, 0),
                "x86_64-unknown-linux-gnu",
                false,
                false
            ),
            Err(UpdateError::Parse(_))
        );
    }

    #[rstest::rstest]
    #[case("aarch64-apple-darwin", "ropy-aarch64-apple-darwin.tar.xz")]
    #[case("x86_64-apple-darwin", "ropy-x86_64-apple-darwin.tar.xz")]
    #[case("aarch64-apple-darwin-app", "ropy-aarch64-apple-darwin-app.tar.xz")]
    #[case("x86_64-pc-windows-msvc", "ropy-x86_64-pc-windows-msvc.zip")]
    #[case("aarch64-pc-windows-msvc", "ropy-aarch64-pc-windows-msvc.zip")]
    #[case("x86_64-unknown-linux-gnu", "ropy-x86_64-unknown-linux-gnu.tar.xz")]
    #[case("aarch64-unknown-linux-gnu", "ropy-aarch64-unknown-linux-gnu.tar.xz")]
    fn test_expected_asset_name_for_supported_targets_matches_release_format(
        #[case] target: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(expected_asset_name(target), expected);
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

        let info = select_release(
            release,
            &Version::new(0, 5, 4),
            "aarch64-apple-darwin",
            false,
            false,
        )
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

        let result = select_release(
            release,
            &Version::new(0, 5, 4),
            "aarch64-apple-darwin",
            false,
            false,
        );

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
}
