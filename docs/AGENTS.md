# Ropy Documentation

Follow the repository [AGENTS.md](../AGENTS.md) and [contribute](../.agents/skills/contribute/SKILL.md). This file owns Ropy's documentation map, bilingual boundaries, generated artifacts and verification expectations.

## Entry points and ownership

- End users enter through [README.md](../README.md) or [README.zh-CN.md](../README.zh-CN.md); contributors enter through the [documentation index](README.md). Keep existing page languages instead of batch-translating, and keep both README files and both [CONTRIBUTING.md](../CONTRIBUTING.md) / [CONTRIBUTING.zh-CN.md](../CONTRIBUTING.zh-CN.md) files aligned on features, limits and instructions.
- Keep one owner per topic and link instead of copying:
  - `README` covers platform fit, installation and quick start; development setup and commands belong in [development.md](development.md), PR/branch workflow in [contribute](../.agents/skills/contribute/SKILL.md), release steps in [releasing.md](releasing.md) and AUR packaging in [packaging/aur/README.md](../packaging/aur/README.md).
  - Config paths and load-error recovery belong in [configuration.md](configuration.md); [keybindings.md](keybindings.md) and [themes.md](themes.md) cover only their own overrides, errors and fallbacks.
  - Cross-module responsibilities and consistency boundaries belong in [architecture.md](architecture.md); test selection and CI reproduction belong in [testing.md](testing.md).
- Use lowercase `kebab-case.md` for ordinary guides without single-page subdirectories; preserve root entry names (`README.md`, `README.zh-CN.md`, `CONTRIBUTING.md`, `CONTRIBUTING.zh-CN.md`, `AGENTS.md`, `CHANGELOG.md`). Add new guides to [docs/README.md](README.md), and update all inbound links, assets and script references on rename or move.
- Preserve key contract sections when editing or reorganizing: storage/capture/task ownership in [architecture.md](architecture.md), [configuration recovery](configuration.md#recovery-after-a-load-error), [shortcut errors](keybindings.md#configuration-errors), [theme fallback](themes.md#reload-and-recovery), [updater recovery](releasing.md#update-behavior-and-recovery) and [Wayland limits](wayland.md#capabilities-and-limits).

## Generated files and frozen copies

- Maintain `## Unreleased` in [CHANGELOG.md](../CHANGELOG.md) using the [changelog rules](../.agents/skills/contribute/references/changelog.md); `python3 scripts/release.py prepare --version <version>` converts it at release time.
- `docs/benchmarks/` holds dated measurements recorded by `mise run bench:record`, and `docs/data/` holds legacy size records. Never hand-edit measured values, commits or environments, and never present historical runs as validation of the current checkout.
- Do not modify or reformat the vendored upstream GPUI skill snapshots (`.agents/skills/gpui-kit/` and `.agents/skills/gpui-kit-design-guides/`); keep Ropy additions in [ropy-gpui](../.agents/skills/ropy-gpui/SKILL.md).

## Fact sources and verification

- Verify claims against the owning source instead of copying full field, key or version tables: `crates/ropy-core/src/` and tests for core behavior; `src/`, `tests/` and `assets/` for desktop integration; `mise.toml`, `scripts/precheck.sh`, `hk.pkl` and `.github/workflows/ci.yml` for checks; `release-targets.toml`, `Cargo.toml` and `scripts/` for releases.
- From the repository root, run `mise run precheck --check --light` (select full precheck per [Precheck and CI](testing.md#precheck-and-ci) when non-doc files also change) and `git diff --check`. Inspect untracked files, prose, code fences and external URLs manually; `scripts/check/check_markdown.py` verifies only relative links and heading anchors (skipping the two vendored GPUI snapshots), and `scripts/check/check_agent_skills.py` verifies snapshot digests against [official-snapshots.json](../.agents/official-snapshots.json).
- Never run normal Ropy against a user profile or clipboard to verify documentation. GUI acceptance requires isolated artifacts and follows [release-acceptance.md](release-acceptance.md).
