---
name: ropy-gpui
description: Ropy-specific integration for the official gpui-kit and gpui-kit-design-guides skills. Use alongside them when developing, reviewing or testing Ropy UI, or upgrading GPUI Kit. Covers the locked backend, verified upstream doc corrections, localization and repository verification commands.
---

# Ropy GPUI adapter

Use this adapter with the official [GPUI Kit skill](../gpui-kit/SKILL.md) (and [Design Guides](../gpui-kit-design-guides/SKILL.md) for visible UI work). The installed crate source and `Cargo.lock` determine actual API signatures; repository rules determine Ropy conventions.

## Official snapshots

Both official skill directories are unmodified copies of [GPUI Kit v1.2.0](https://github.com/longbridge/gpui-kit/tree/v1.2.0/skills), commit `418ca9386eed10fc33e1d2bf778fb987180366b5` (`gpui-kit` `1.2.0`, engine `gpui` `0.3.0`). Do not edit or add files inside either official directory; resolve their site-relative links against `https://gpui-kit.com`.

`python3 scripts/check/check_agent_skills.py` verifies both snapshot digests against [official-snapshots.json](../../official-snapshots.json) and checks that this file records the manifest commit, declared `gpui-kit` version and locked `gpui` version. When upgrading: replace both official directories from one upstream revision, update `commit` and `tag` in both manifest entries, update this file, run `python3 scripts/check/check_agent_skills.py --update`, and confirm `diff -qr <upstream>/skills/<name> .agents/skills/<name>` reports no differences for both skills.

## Ropy contracts

- **Dependencies**: Keep `default-features = false` with explicit `gpui-pre` and `x11` in both `[dependencies]` and `[dev-dependencies]` of [Cargo.toml](../../../Cargo.toml) (`gpui` `0.3.0`; optional `gpui-fast*` packages in `Cargo.lock` are inactive).
- **Derive macros**: Import derives from the Kit root (`gpui_kit::IntoElement`), not `gpui_kit::prelude::*` (which expands to `::gpui`).
- **Single window Root**: `gpui_kit::open_window` in [app.rs](../../../src/gui/app.rs) installs the sole `Root`; [window.rs](../../../src/gui/window.rs) manages visibility, dismissal and recreation. Never add a second `Root` or duplicate overlay layers.
- **Localization**: Localize all visible strings and accessible names, overriding the Design Guides' English-only accessibility-label exception.
- **Public structs**: Record-like config, theme token, geometry and serialized types may expose `pub` fields with `#[non_exhaustive]` per the full Coding Guides; do not hide unrelated fields based on the entrypoint's abbreviated "No pub fields" note.
- **IME & Wayland**: Keep the `is_composing()` guard and explicit `unmark_text` when leaving history (GPUI omits previous focus paths for inactive windows, so blur may not fire). `gpui_platform_linux` `0.3.0` still unwraps Wayland keymap state ([#397](https://github.com/weihyo/ropy/issues/397)).
- **Destructive dialogs**: Confirm `AlertDialog`s for destructive actions must set `.ok_variant(ButtonVariant::Danger)` so Cancel stays focused on open.
- **Driver & verification**: Follow [docs/gpui-kit-driver.md](../../../docs/gpui-kit-driver.md) and [docs/testing.md](../../../docs/testing.md) (`./scripts/precheck.sh`, not upstream `script/check-ai`). Never enable `gpui-kit/driver-in-release`, keep `GPUI_KIT_DRIVER` unset in the shell, and use JSON assertions on Linux where native Driver screenshots are unsupported. Production UI integration tests live in [ui_tests.rs](../../../src/gui/board/ui_tests.rs); headless tests do not replace native desktop acceptance.

## Upstream doc corrections and locked APIs

- **Focus & activation**: Upstream `focus-handle.md` and `context.md` show stale `is_focused(cx)` / `is_window_focused()`. Use `handle.is_focused(window)` and `window.is_window_active()`. Retained tab stops need `cx.focus_handle().tab_stop(true)`.
- **Constructors & keystrokes**: Upstream `element-id.md` passes string IDs to `Input::new`/`Select::new`; the real constructors take retained state entities (`&Entity<InputState>`, `&Entity<SelectState<_>>`), and `Tab::new()` takes no ID. Use `KeyBinding::load(..., cx)`, `Keystroke::parse_with_os(..., cx.platform_info().os)` and `Keystroke::unparse(os)` for runtime host OS (`Kbd::format_for_os` is `pub(crate)`).
- **Elements & Masonry**: Do not copy upstream `element-advanced.md#masonry-layout-pinterest-style` (column-local indices revisit wrong children, bounds order mismatches paint, and `AnyElement` signatures are outdated — use `AnyElement::request_layout(window, cx)` / `prepaint(window, cx)` / `paint(window, cx)`). Retain `(child_ix, layout_id)` across layout, prepaint and paint.
- **Entity borrows & transactions**: Upstream `entity-best-practices.md` overstates external-read bans; only entities mutably leased in the active borrow chain panic (`Context::defer_in` already leases `&mut T`). Upstream `entity-advanced.md#entity-transaction-pattern` does not roll back on `Drop` or `?`; validate an isolated candidate before mutating once.
- **Animation clock**: Upstream `test.md` states non-synced `Animation` uses wall-clock time; in `gpui` `0.3.0`, all `Animation` and springs use `cx.background_executor().now()`. Render first, advance the executor clock, then render the next frame instead of sleeping.
- **Component 1.2.0 gotchas**: `Dialog` blocks `on_ok` until its first rendered frame's `window.defer` settles initial focus; because `TestWindowExt::render_frame` does not flush `window.defer`, exit `cx.update_window` before clicking `"ok"` or pressing `"enter"`. `ToggleGroup` is one tab stop with arrow-key roving focus. `Button::selected_accent` and themed `Slider::track_focus` are still absent (themed `Slider` exposes `tab_stop`/`tab_index`). `accessibility_id` sets AccessKit's `author_id()`, separate from GPUI's `ElementId`.
