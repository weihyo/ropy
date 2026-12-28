# Release workflow maintenance

Use this guide to maintain packaging and update delivery, or prepare an authorized release. Commands run from the repository root. Install development tools using [Development](development.md); publication additionally requires repository permissions and the relevant credentials. Do not run publishing or installation steps merely to check documentation.

For a release, start with the [protected release sequence](#protected-release-sequence), then complete [package acceptance](release-acceptance.md). The sections below own the detailed pipeline and recovery contracts.

## Release pipeline

[release-targets.toml](../release-targets.toml) is the source of truth for the four release targets, native GitHub runners, archive layout rules (nested `ropy-<target>/` `.tar.xz` on Unix, flat `.zip` on Windows) and Linux build dependencies. [scripts/release.py](../scripts/release.py) owns planning (`plan`), version preparation (`prepare`), per-target packaging and verification (`package`), 16-asset release assembly (`assemble`) and draft publication (`publish`).

After changing `release-targets.toml`, `scripts/release.py` or release workflows, validate the configuration and matrix locally:

```sh
python3 scripts/release.py plan --mode pr
```

The PR release workflow runs `plan` (keeping the literal check context `plan` for branch protection) and validates the target table, root and macOS bundle version sync, and expected filenames without publishing. Tag pushes run the full pipeline:

1. `plan` requires the tag to match `v` followed by the root `ropy` package version (including any prerelease suffix), dereferences `refs/tags/<tag>^{commit}` to `github.sha`, and verifies the matching `CHANGELOG.md` section is non-empty. `verify-ci` then runs `weihyo/workflows/.github/workflows/release-verify.yml@v2` to verify full 3-OS CI coverage for the exact Git tree before starting native builds.
2. The shared read-only `.github/workflows/build-release-artifacts.yml` workflow builds `ropy` once per target with `--locked --release` (applying per-target `rustflags` from `release-targets.toml`, including `-C target-feature=+crt-static` on Windows MSVC so `ropy.exe` does not depend on `VCRUNTIME140.dll`), resolves the executable from Cargo's JSON build output, checks its binary architecture header, static MSVC CRT linkage and dynamic linkage, packs and verifies the standalone archive and `.sha256` sidecar, and stages each target separately with a target manifest. On macOS, it passes that exact prebuilt executable to `scripts/build_macos_dmg.sh --binary-path` (avoiding cargo-bundle's internal unlocked build and eliminating duplicate compilation), builds the DMG and complete `ropy-<target>-app.tar.xz` payload plus its `.sha256` sidecar, verifies matching executable digests across all three macOS outputs, and runs `hdiutil verify`.
3. `assemble` downloads each target into its own staging directory, verifies revisions, file inventories, archive layouts and recomputed hashes, creates `source.tar.gz` (via `git archive` from the resolved commit) and its sidecar, writes `sha256.sum` (covering the four standalone archives and `source.tar.gz`), generates per-release `latest.json` (with explicit `draft` and `prerelease` flags) from the matching changelog section, and records release package sizes in `bench-sizes.json`. Any missing, extra or tampered file fails assembly.
4. `reverify-ci` runs `release-verify.yml@v2` again right before publication. `publish` is the only job granted `contents: write` and never runs packaged binaries; it inspects existing releases via paginated REST API, creates a draft with `gh release create --verify-tag --target <sha> --draft` (or resumes a single matching draft by numeric `release_id`), uploads missing verified assets, confirms all 16 remote asset names, sizes, `uploaded` states and SHA-256 digests, and publishes by `release_id`.

For an interrupted upload before publication, use **Re-run failed jobs** so `publish` reuses the completed build artifacts with matching digests and uploads only missing files. Re-running all jobs produces new non-reproducible digests and intentionally stops on mismatch against a partial draft; confirm the draft was never published, delete it manually, and run a clean build.

Installed macOS bundles update via `-app.tar.xz`, which updates resources and `Info.plist` together with the executable. Standalone archives keep the four binary-only packages, and the Apple Silicon DMG remains a manual download. A successful lockfile check does not prove that distributed packages passed native acceptance; follow [Release acceptance](release-acceptance.md) for the actual artifact bytes.

Run packaging regression tests without compiling or publishing:

```sh
python3 -m unittest discover -s scripts/tests -v
```

These tests cover architecture verification, archive layout and compression checks, staging cleanup, failure propagation, assembly, mocked draft publish/resume refusals, and the updater manifest contract. They replace cargo-bundle, hdiutil and `gh` with fixtures; an actual macOS package build and isolated desktop acceptance are still needed to validate distributed packages. `scripts/precheck.sh` also runs these tests.

## Update behavior and recovery

Automatic checks run at startup when due, then every 24 hours while Ropy is running. The board samples the schedule every minute, including after resume. Check timing and the selected channel are stored in `update-check.json` beside `config.toml`. Failures retry after 15 minutes, doubling up to 24 hours; success resets the backoff. Manual checks bypass timing. Disabling automatic checks is respected by the next timer tick. A channel change invalidates a stale result.

Both update channels read static JSON manifests from GitHub Pages without calling the GitHub API: stable checks read `https://weihyo.github.io/ropy/updates/latest.json`, and opting into prereleases reads `https://weihyo.github.io/ropy/updates/prerelease.json`. Stable checks still ignore draft or prerelease manifests, and turning prereleases off never downgrades an installed version. Both channels use SemVer precedence: a change only to build metadata (for example, `+build.2`) is not an upgrade.

Ropy detects standard Scoop, Homebrew prefix, Nix, Snap, Flatpak and system binary paths as externally managed. On macOS, it also checks whether a link under `Caskroom/ropy` or `Caskroom/ropy@prerelease` points to the running `.app` bundle. It checks `/opt/homebrew`, `/usr/local` and `$HOMEBREW_PREFIX` when set. These installations can check for releases but cannot self-replace. Detection is conservative and path-based, not a universal package receipt lookup. Publishers using another prefix can place `.ropy-managed` next to the executable, or at `Ropy.app/Contents/.ropy-managed` for an app bundle. They must preserve that marker in subsequent packages.

Downloads require HTTPS, their declared size and a valid SHA-256 sidecar. The checksum verifies integrity, not publisher identity; release signatures are not part of this update protocol. Archive entries and expanded size are bounded, and symbolic links are rejected. The macOS payload must contain a complete `Ropy.app`, including `Contents/Info.plist` and `Contents/MacOS/ropy`.

A verified payload is staged beside the installation in `.<filename>-update` (for example `/Applications/.Ropy.app-update`). Ropy copies each download into the inactive staging slot, then atomically replaces the metadata that selects the slot. If this fails, the previous download and its metadata stay together. The metadata also records the installed version, downloaded version and original executable SHA-256. A normal launch offers only a payload staged by the current version for a newer release. Restart handoff and replacement also verify the original executable fingerprint, rejecting a payload left behind by a manual installation. Rejected payloads must be downloaded again. Legacy metadata can still restore a backup from an interrupted transaction, but cannot install a staged payload without provenance. No installed file is changed until the user chooses to restart. The directory must be writable without privilege escalation. A helper copied outside the target confirms readiness; only then does the old application quit. The helper waits for the parent's actual process exit, including release of the Windows single-instance mutex.

The helper moves the old installation to `backup`, installs the staged payload on the same filesystem, and launches the new version. After its window and repository initialize and the UI event loop runs for two seconds, the new version acknowledges startup. The helper retains the backup until that acknowledgment. Once acknowledged, a normal process exit before the helper's next poll does not roll the update back. If launch fails or no acknowledgment arrives within 45 seconds, it stops the new process, restores the backup and launches the old version. A rollback notice remains in About until the next manual check. A normal launch also resumes an interrupted transaction when a backup exists and no helper holds the transaction lock. An acknowledged healthy installation is never rolled back merely because backup cleanup failed.

This recovers application files only. Future database format changes must remain backward compatible with the prior version; the updater does not roll back clipboard data. Unexpected helper errors are written to `helper.log` in the transaction directory. If filesystem permissions prevent recovery, the `backup` remains available for manual restoration. A power interruption between the two renames can leave the installation path absent; restore the backup manually in that case. The transaction directory and small metadata files are retained for reuse; the old executable/bundle is removed after successful startup.

Old Ropy clients still use the binary-only archive contract. The first release containing this updater installs through that existing path; subsequent updates from a macOS bundle use full app payloads. Manual DMG installation also installs the complete new bundle immediately.

## Updater verification

`cargo test --test update_handoff` runs the real updater helper against isolated fixture processes. It checks that the parent is still usable before handoff, that replacement waits for process exit, and that a failed startup restores and launches the old executable. The fixture is compiled with the host `rustc` and these tests run on macOS, Windows and Linux without accessing clipboard history. Unit tests cover scheduling, selection, download bounds, staging and rollback; GUI integration tests cover retry and managed-installation controls. The full `scripts/precheck.sh` gate includes these tests.

Before publishing, smoke-test packaged upgrades on each platform, including a read-only installation, a failed download, a successful restart and a failing new executable. The process fixtures do not replace signed/notarized macOS bundle validation or testing an actual Windows installation under antivirus.

## Workspace package selection

The root `ropy` package remains the sole release artifact. `ropy-core` is an internal path dependency with `publish = false`; its version is independent of the application. `release-targets.toml`, `scripts/release.py prepare` and macOS bundling explicitly select `ropy`. Root application metadata, updater version lookup, resource paths and archive names remain unchanged.

Windows resource generation requires a Windows host. The build script rejects cross-OS combinations where only the host or only the target is Windows, rather than silently omitting resources or invoking the Windows resource compiler for another OS. Use a native Windows runner for Windows packages. This guard does not reject same-OS cross-architecture builds, which still require the matching target toolchain and system dependencies.

## Static update channel manifests

GitHub Pages publishes static update manifests at `https://weihyo.github.io/ropy/updates/latest.json` and `https://weihyo.github.io/ropy/updates/prerelease.json`. Enable GitHub Pages in repository settings with **Source** set to **GitHub Actions** (the default `github-pages` environment restricts deployments to `main`).

`.github/workflows/update-manifests.yml` runs on `main` after the tag Release workflow succeeds (`workflow_run`), or manually via `workflow_dispatch`. It fetches all GitHub Releases with `GITHUB_TOKEN`, runs `scripts/generate_channel_manifests.py`, and deploys the generated `updates/` directory through `actions/deploy-pages`.

The generator derives required update archives and `.sha256` sidecars from `release-targets.toml`, including the complete Apple Silicon macOS `-app.tar.xz` bundle. It skips drafts, invalid SemVer tags, and releases missing any required HTTPS archive or non-empty checksum asset. `updates/latest.json` selects the highest SemVer complete stable release; `updates/prerelease.json` selects the highest SemVer complete non-draft release across both stable and prerelease releases so prerelease subscribers upgrade when a newer stable release ships. If no complete stable release exists, generation fails closed without writing output.

The Release workflow keeps attaching `latest.json` to each GitHub Release for installed older clients. Publishing failure does not undo a published Release; trigger `.github/workflows/update-manifests.yml` via `workflow_dispatch` to retry or to reconcile manifests after editing release notes, promoting a prerelease, or deleting a release on GitHub.

## Self-hosted Homebrew Cask

After a successful tag Release, `.github/workflows/homebrew.yml` runs on `main` and regenerates the [channel manifests](#static-update-channel-manifests) from GitHub Releases without waiting for Pages. It uses `workflow_run` because releases created with `GITHUB_TOKEN` do not trigger another release-event workflow. The workflow passes each Cask as `project` and its selected tag as `ropy-tag` to `weihyo/homebrew-tap/.github/workflows/homebrew-publish.yml@v1`: `ropy` follows `latest.json`, and `ropy@prerelease` follows `prerelease.json`, including newer stable releases. The jobs run one at a time because they push to the same branch. If one fails, the other still runs. Retry the failed Cask with `workflow_dispatch` on `main` (default: `ropy`) without republishing the release.

`weihyo/homebrew-tap` owns both Casks, the renderer (`scripts/sync.py`) and its tests (`scripts/tests/test_sync.py`). The tap reads the Apple Silicon (`arm64`) DMG digest from the selected GitHub Release, rejects downgrades and same-version digest changes, runs `ruby -c` and pushes the updated Cask. Its scheduled sync reads the published manifests. Store the tap's write-enabled SSH deploy key in the Ropy repository secret `HOMEBREW_TAP_DEPLOY_KEY`. Use `GITHUB_TOKEN` only for reads, not a personal access token for cross-repository writes.

The Casks conflict because both install `Ropy.app`. Ropy checks [Caskroom links](#update-behavior-and-recovery) even with a custom `--appdir`. Only the `ropy@prerelease` Cask for `0.8.0-rc.1` needs a `Contents/.ropy-managed` marker because that build recognizes only the stable Caskroom directory. Do not declare `auto_updates true`; Homebrew manages upgrades. Neither Cask provides `zap`. Ordinary uninstall preserves clipboard history and configuration.

The current DMGs are unsigned. At the user's request, the self-hosted Cask runs `/usr/bin/xattr -r -d com.apple.quarantine` against only the installed Ropy.app. The install-time `{{appdir}}` token respects a custom application directory. No sudo is used and other attributes are preserved. Recursive deletion tolerates an absent quarantine attribute. Other command errors stop installation and print the error. This does not sign or notarize the app and is specific to this self-hosted tap; it is not suitable for an official Homebrew Cask submission. Remove `postflight_steps` once signed and notarized bundles ship.

Validate syntax, style, download, unpacking and the ARM64 DMG hash for each Cask in `weihyo/homebrew-tap`. On an isolated machine without an existing Ropy installation, smoke-test installation, launch, managed update behavior, upgrade, channel conflicts, switching and uninstall before publishing packaging changes. Never overwrite an existing app or clipboard data for tests.

## AUR packages

After a successful tag release, `.github/workflows/aur.yml` updates two x86_64 packages independently. It regenerates the [channel manifests](#static-update-channel-manifests) from GitHub Releases rather than waiting for Pages. `ropy-bin` follows `latest.json`; `ropy-prerelease-bin` follows `prerelease.json`, including newer stable releases. A manual dispatch on main targets one package (default: `ropy-bin`) with an optional `pkgrel` override.

The generator uses the published Linux archive digest, the tag's SVG icon (PNG on older releases) and the shared desktop entry. It increments `pkgrel` for packaging changes to the same version. The Arch container verifies sources, generates `.SRCINFO` and rejects downgrades with `vercmp`. The workflow pushes changed recipes to the corresponding AUR repository using `AUR_SSH_PRIVATE_KEY` and a pinned host key. If one channel fails, retry that package without republishing the GitHub Release. See [AUR packaging](../packaging/aur/README.md).

To regenerate `PKGBUILD` locally:

```sh
gh release download 0.7.1 --repo weihyo/ropy --pattern 'ropy-x86_64-unknown-linux-gnu.tar.xz' --dir /tmp/ropy-linux
python3 scripts/generate_aur_pkgbuild.py 0.7.1 /tmp/ropy-linux/ropy-x86_64-unknown-linux-gnu.tar.xz /tmp/PKGBUILD
```

For packaging-only changes (such as `depends` or `ropy.desktop`), update `scripts/generate_aur_pkgbuild.py` or `packaging/aur/ropy-bin/ropy.desktop` through a PR, then trigger `.github/workflows/aur.yml` manually. See [AUR packaging](../packaging/aur/README.md) for local build and validation details.

## Main branch protection

`main` is protected by two active repository Rulesets targeting `~DEFAULT_BRANCH` with no bypass actors (so rules also apply to administrators), replacing legacy classic branch protection:

- `Protect main` requires pull requests (zero approving reviews, rebase merge only), enforces linear history and disallows force pushes and branch deletion.
- `Require CI` requires PR branches to be up to date with `main` (`strict_required_status_checks_policy: true`) and requires both the [`CI` aggregate check](testing.md#reproduce-a-ci-job) and the Release `plan` check from GitHub Actions (`integration_id: 15368`).

Do not require individual matrix jobs: the selected plan determines which runners start. Changing the workflow does not update GitHub Rulesets. Administrators can create or update the `Require CI` Ruleset from the [reviewed payload](../.github/main-branch-protection.json) with:

```sh
# Create the Require CI Ruleset:
gh api --method POST repos/weihyo/ropy/rulesets \
    --input .github/main-branch-protection.json
# Update an existing Require CI Ruleset by ID:
gh api --method PUT "repos/weihyo/ropy/rulesets/<ruleset-id>" \
    --input .github/main-branch-protection.json
```

Read `gh api repos/weihyo/ropy/rulesets` and each ruleset ID back to confirm both `Protect main` and `Require CI` are active and no legacy classic branch protection remains enabled. The manual desktop packaging plan has a distinct check name so it cannot satisfy the Release `plan` requirement.

## Protected release sequence

Prepare the version and changelog on a branch and merge them through a PR before pushing a version tag. Review `## Unreleased` in [CHANGELOG.md](../CHANGELOG.md) against the previous release tag so all user-visible changes are present and follow [the changelog rules](../.agents/skills/contribute/references/changelog.md). Prepare the release files and run verification:

```sh
python3 scripts/release.py prepare --version <version>
./scripts/precheck.sh
python3 scripts/release.py plan --mode pr
```

Pass an explicit bare SemVer version, including prereleases such as `0.6.0-beta`. `scripts/release.py prepare` updates `[package].version` and `[package.metadata.bundle.bin.ropy].version` in `Cargo.toml`, refreshes `Cargo.lock` offline for `ropy`, and promotes `## Unreleased` into `## [<version>] - <date>` (keeping `## Unreleased` at the top) without committing, tagging or pushing. Review `git diff`, commit with `Release v<version>`, and follow [contribute](../.agents/skills/contribute/SKILL.md) for the PR and explicit merge authorization.

After the preparation PR merges, wait for main CI to succeed. Tag the merged commit (not the pre-rebase branch commit) with `v<version>`, for example `v1.2.3` or `v1.2.3-rc.1`. Keep the full tag in update manifests and download URLs. Use the bare version in Cargo, the macOS bundle and the changelog. `verify-ci` runs `weihyo/workflows/.github/workflows/release-verify.yml@v2` before starting the four native builds, and `reverify-ci` re-verifies it before creating or publishing the draft release. The gate confirms the commit is an ancestor of `origin/main`, the latest completed `main` CI run did not fail, and a successful `ci.yml` run proved full 3-OS coverage for that exact Git tree (either on `main` or on the rebase-merged PR head). Missing, running, cancelled, skipped, fast-only or failed runs block publication; API errors also fail closed. Once full CI succeeds, retry the failed Release jobs; do not move an existing published tag.

Complete [Release acceptance](release-acceptance.md) against packaged artifacts. The human GUI acceptance procedure is separate from the automated CI gate; there is currently no GitHub environment approval enforcing that manual step.
