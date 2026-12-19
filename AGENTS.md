## General Principles

- Reason from first principles — question assumptions before adopting patterns.
- Follow Clean Code, DRY, and KISS — favor clarity over cleverness.
- Don't over-abstract and keep it simple.

## Development

- Follow all the best practices outlined in the clippy lint.
- Define all error types with `thiserror` — avoid manual `impl Display/Error`.
- Build new UI components with the `component` module from `gpui-kit` (`gpui_kit::component`). Do not add a direct `gpui-component` dependency; follow the `ropy-gpui` adapter for API differences.
- Localize all user-facing strings — no hardcoded display text in source files.
- Follow the guidelines in [Testing](./docs/testing.md) for test design, naming and precheck usage.
- For native desktop GUI E2E, smoke, or clipboard/hotkey/tray/window regressions, follow [`cross-platform-gui-e2e-test`](./.agents/skills/cross-platform-gui-e2e-test/SKILL.md) in an isolated session (never launch Ropy against an everyday profile or clipboard).
- View daily rolling JSONL logs in `<config_dir>/ropy/logs` (see [logging.rs](./src/utils/logging.rs)) when troubleshooting problems.

## Contributions

Before starting any change intended for commit, read [contribution-flow](.agents/skills/contribution-flow/SKILL.md). This applies to humans and agents. Keep the [pinned copy](.agents/contribution-flow.lock.json) unchanged between upgrades. Put Ropy policy here and keep the [English](CONTRIBUTING.md) and [Chinese](CONTRIBUTING.zh-CN.md) guides aligned.

- Target `main` by default. Write Issues, commits and PRs in English. Open or reuse an Issue using the matching [form](.github/ISSUE_TEMPLATE/) before branching. Use `Refs #<issue>` in the commit and `Closes #<issue>` in the mandatory [PR template](.github/PULL_REQUEST_TEMPLATE.md). Skip the Issue only at the user's explicit request and record that exception in the PR.
- Follow [Precheck and CI](docs/testing.md#precheck-and-ci). Only changes limited to Markdown and agent instructions qualify for the light gate. Code, checks, templates, configuration and assets require the full precheck.
- Compare the desktop UI, shortcuts, tray, preview window, bundled themes, translations, CLI flags, configuration and storage migrations, and auto-updater behavior with the latest release tag. Record significant user-visible changes in [the changelog](CHANGELOG.md) in the same PR using the [changelog rules](.agents/skills/contribution-flow/references/changelog.md).
- Before rebase merge, require the latest PR head to be up to date with the target and pass [the required checks](docs/releasing.md#main-branch-protection): `Precheck (fmt + clippy + test + i18n/icons/themes)`, Release `plan` and any other required aggregate checks. A local light check does not waive CI.

## Project Documentation

For writing, reviewing or migrating Ropy documentation, read the project [project-doc](./.agents/skills/project-doc/SKILL.md) skill. It owns documentation structure, fact sources, translation scope and verification expectations. Use the [documentation index](./docs/README.md) to find the page responsible for a task; do not duplicate verification procedures or GPUI rules here.

## GPUI Skills

For Ropy UI development, review, testing and GPUI upgrades, use the official [`gpui-kit`](./.agents/skills/gpui-kit/SKILL.md) skill together with the project [`ropy-gpui`](./.agents/skills/ropy-gpui/SKILL.md) adapter. For visible UI work, also use the official [`gpui-kit-design-guides`](./.agents/skills/gpui-kit-design-guides/SKILL.md) skill.

Keep both official skill directories identical to the upstream revision recorded in `ropy-gpui`. Put every Ropy-specific addition, correction, version constraint and verification instruction in `ropy-gpui`; do not modify the official copies. Resolve API differences against the installed source and Cargo.lock, and apply repository conventions through the adapter.
