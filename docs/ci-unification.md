# Unifying Ropy CI with shared `weihyo/workflows`

**Status: implemented in this checkout.** The [Ropy caller](../.github/workflows/ci.yml) requires the inputs added in [`weihyo/workflows#4`](https://github.com/weihyo/workflows/pull/4) at [`ad6b78d`](https://github.com/weihyo/workflows/blob/ad6b78de60250c4184356a3aa7def01cf6f95497/.github/workflows/rust-ci.yml). The previous `v1` revision (`2ee7bca`) lacks both inputs. GitHub rejects the call before any Ropy job starts if the tag points to an incompatible revision.

**Design: share the desktop matrix and keep Ropy's merge gate (Option B).** Compared with [Ropy at `5be5b22`](https://github.com/weihyo/ropy/blob/5be5b22064b34bec77d301d30e0488259f4c325e/.github/workflows/ci.yml), the shared workflow takes over checkout, Windows long paths, toolchain setup, caching and scheduling for the three desktop builds. Ropy still owns the checks, their dependencies and the required status name. See [Precheck and CI](testing.md#precheck-and-ci) for commands.

## Why keep the Ropy jobs?

A single reusable workflow call (Option A) would start all three desktop builds before the inexpensive checks pass. It would also drop the independent `ropy-core` build and require new branch protection checks. Scanning dependencies and testing the whole workspace with desktop libraries installed cannot show that the core builds on its own.

Running `light-check` first avoids starting expensive builds on a formatting or script failure. It adds a short delay on successful runs. In [PR run 50757219460](https://github.com/weihyo/ropy/actions/runs/50757219460), `light-check` took 21 seconds. The 31-second core job ran alongside desktop jobs that took 144–277 seconds. Removing core would not have shortened that run.

## Boundaries

- The shared workflow accepts optional `linux-apt-packages` and `timeout-minutes` inputs. Existing callers still skip apt and get a 30-minute timeout. Ropy requests the Linux libraries and a 45-minute limit. It calls the matrix once, so it needs no cache key override.
- Only Ropy sees the results of `light-check`, `core` and `desktop` together. The caller keeps the [required aggregate check](releasing.md#main-branch-protection). This avoids changing branch protection when runner names change.
- [Local precheck](../scripts/precheck.sh) still formats files and runs during [release preparation](../scripts/release_prepare.sh). It shares individual checks with [`scripts/ci.sh`](../scripts/ci.sh). Keep Python test discovery out of individual targets such as `make fmt-check` and `make test`: [the Makefile tests](../scripts/tests/test_makefile.py) invoke those targets themselves.
- Linux CI uses Ubuntu 24.04 for Python with `tomllib`. The [release runners](../release-targets.toml) still use Ubuntu 22.04 for the glibc 2.35 baseline. Packaging and publishing do not move to the shared Rust CI workflow.

## Migration and acceptance

1. **Verify the shared workflow.** Run the lint checks and fixtures in `weihyo/workflows/.github/workflows/test.yml`. Exercise the unchanged defaults and a caller with both new inputs. Verify installation on Linux only, rejection of invalid package names and the effective job timeout before advancing `@v1`.
2. **Verify the scripts.** Run `bash -n scripts/ci.sh`, `hk check --all` and the [full local precheck](testing.md#precheck-and-ci). The [script tests](../scripts/tests/test_precheck.py) cover platform selection, failure propagation, the local phases and the missing-script case. They cannot validate a hosted runner.
3. **Verify the caller on a PR.** Record the resolved SHA of the moving `@v1` tag. Inspect all three OSes for both Clippy passes, both all-target builds and the Linux checks. Confirm each ignored test actually ran. In separate temporary revisions, fail one platform and fail `light-check` so downstream builds skip. Both runs must fail the aggregate. Remove the injected failures and require both protected checks on the final PR head.
4. **Verify release eligibility after merge.** Set `MERGED_SHA` to the resulting commit on `main`. Once its push run completes, run `python3 scripts/check/check_release_ci.py weihyo/ropy "$MERGED_SHA"`. The [release check](../scripts/check/check_release_ci.py) requires the latest `ci.yml` push run for that exact commit to succeed. A passing PR run does not qualify.

Update the `project-manage` template in `wei-tools` only after the new workflow passes on `main`.

If the shared call loses coverage or reports the wrong result, restore the previous desktop jobs and aggregate dependencies together through a PR. Keep branch protection in place and block release until the corrected commit passes main CI.
