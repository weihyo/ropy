# Ropy CI and shared workflows

The [CI caller](../.github/workflows/ci.yml) chooses triggers, permissions and job dependencies. It pins the same revision of `weihyo/workflows` as the [release caller](../.github/workflows/release.yml). Ropy defines its commands in [mise.toml](../mise.toml). See [Testing](testing.md#reproduce-a-ci-job) for the local equivalents.

## Why keep the Ropy jobs?

The lightweight checks catch formatting, resource and script failures before any desktop build. The core job tests `ropy-core` on a separate runner without installing desktop libraries. This enforces the [dependency boundaries](architecture.md) even when the desktop build could satisfy a missing dependency.

## Boundaries

- The shared workflow selects fast or full coverage, installs mise, runs the requested project tasks and checks the results. Ropy declares which lockfiles and toolchain changes require full coverage.
- The project selects Rust through [rust-toolchain.toml](../rust-toolchain.toml). Its tasks install Linux dependencies on hosted runners, control Cargo features and run platform-specific clipboard and tray checks.
- The caller combines the light, core and desktop outcomes in the [required CI check](releasing.md#main-branch-protection). Every planned job must succeed.
- [Local precheck](../scripts/precheck.sh) shares tasks with hosted CI. Use `mise run precheck --check` to keep tracked files unchanged. Keep script test discovery in `check:light` because the [task tests](../scripts/tests/test_mise.py) invoke individual tasks.
- The [release pipeline](releasing.md#release-pipeline) uses project-owned packaging on the [release runners](../release-targets.toml). The separate [desktop test workflow](testing.md#packaged-desktop-test-builds) can build selected targets at a different revision.

## Migration and acceptance

1. Check the pinned provider's fixture runs and compare the old and new job plans. Change CI and release pins together.
2. Run the [local checks](testing.md#precheck-and-ci), `hk check --all` and the [precheck tests](../scripts/tests/test_precheck.py). Verify that a missing task or failing command stops its job.
3. On the PR, check the required `CI` and `plan` statuses. Inspect both Clippy runs, all scheduled builds and the ignored regressions selected explicitly on Linux. Confirm any read-only release rehearsal has assembled the expected assets.
4. Before publication, require a successful main run and full three-platform coverage of the exact tree through `release-verify.yml@v2`. Keep branch protection in place if a job loses coverage.
