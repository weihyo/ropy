# Ropy integration with GPUI Kit 1.0.0

## Scope and attribution

This reference records Ropy's current-state integration contracts and recommendations for [GPUI Kit v1.0.0](https://github.com/longbridge/gpui-kit/releases/tag/v1.0.0) (commit `9c586e3a6ee147841a75aed97a33dcc8f47a870f`, engine `gpui` 0.3.0). See [ropy-gpui](../SKILL.md) for official snapshot rules, backend pinning, localization policy, and verification gates; see [locked API notes](locked-api.md) for verified API signatures and upstream doc corrections. First read the relevant guide sections, then the component family convention, then verify the exact signature in the installed crate source.

This reference adapts [GPUI Kit documentation](https://gpui-kit.com) under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), adding Ropy-specific scope, verification and recommendations. Code examples retain their upstream Apache-2.0 terms.

## Current integration contracts

- **Dependency features**: Because `Cargo.toml` sets `default-features = false` on `gpui-kit`, keep `gpui-pre` and `x11` enabled explicitly in both `[dependencies]` (alongside `component` and `assets`) and `[dev-dependencies]` (alongside `component` and `test-support`) so both X11 and Wayland remain supported on the official `gpui` 0.3.0 engine.
- **Public Kit boundaries and control semantics**: Use public Kit exports and convert application errors into `gpui_kit::Result` at the API boundary; the hidden `private` module is for macros. Use `Switch::on_change` with the requested value, not an inversion of the last rendered state. Pair a button's visual selection with `toggled` for switches or `aria_selected` for a choice within a set.
- **Window lifecycle**: Window creation returns a foreground task. Await startup and retain or await popup requests; never block the GUI thread or drop a pending open as if it were a synchronous result. Keep the retained board and one in-flight main popup. An outdated preview completion must not remain visible.
- **Input, IME, and Wayland keymap**: Single-line inputs paste each line break as a space (covered in [ui_tests.rs](../../../../src/gui/board/ui_tests.rs)). When leaving the clipboard panel, use `InputState::is_composing()` to check for an active IME composition before unmarking text; a UTF-16 range is unnecessary for this decision. The [Wayland modifier handler](https://docs.rs/crate/gpui_platform_linux/0.3.0/source/src/linux/wayland/client.rs#2122) still unwraps the keymap state, so the 1.0.0 upgrade does not resolve [#397](https://github.com/weihyo/ropy/issues/397).
- **Theme construction and palette tokens**: Public upstream theme structs are `#[non_exhaustive]`. Construct them with their existing constructors or `Default::default()`, then assign fields; struct literals with `..Default::default()` are not supported. `apply_palette` in [app.rs](../../../../src/gui/app.rs) sets `theme.colors.list_highlight_foreground = theme.primary` so the list highlight token matches Ropy's theme palette instead of falling back to the default blue.
- **Shortcuts and scroll events**: Dynamic shortcut loading uses `KeyBinding::load` with the application context. Parsing and formatting use `cx.platform_info().os` so shortcut validation, recording, and display stay consistent with the runtime host; static default bindings use string literals. The input-blocking promotion overlay uses `on_scroll`.
- **Window-bound subscriptions and sliders**: Keep window-bound control subscriptions with the [settings editor](../../../../src/gui/board/settings_editor.rs) or [theme editor](../../../../src/gui/board/settings_editor/theme.rs) so replacing the editor drops them. Use `SliderEvent::Change` for previews and `Release` for persistence. In [Base 1.0.0](https://docs.rs/crate/gpui-base/1.0.0/source/src/slider.rs), keyboard and accessibility steps emit both events when the value changes; `set_value` only resynchronizes the control. Test user edits through Tab and arrow keys, not by calling the setter.
- **Scrolling, layout, and text system**: [Panel scrolling](../../../../src/gui/panel/common.rs) uses `overflow_y_scrollbar` for ordinary content and `vertical_scrollbar` with a retained handle when a validation error must scroll into view. Let deferred focus navigation finish before asserting visibility. Keep history virtualized. Measure masonry heights and gaps in rem and convert them to pixels at layout time (see [GridMasonry](../../../../src/gui/board/records_list/masonry.rs)). Use the image loader's fallback rather than probing the filesystem in a row renderer. `Window::text_system()` returns `&Rc<WindowTextSystem>` (not `Send`/`Sync`).
- **Promotional captures**: For [README screenshots](../../../../docs/promo-screenshots.md), use the [in-process Driver session](../../../../src/promo/screenshot.rs) with `HeadlessAppContext` and the platform renderer. Check `has_asset` before `fetch_asset`: fetching an uncached image starts the load and can hide a missing image row. Keep external Driver transports disabled for this mode.

## Adopted integration

- `Slider::accessibility_label` names the opacity slider and each RGB channel using existing localized labels. The settings UI integration test queries the opacity label through `TestQueryExt` and checks that it identifies a slider.
- `TestQueryExt` provides accessible-label and role queries. `TestEventExt` supports individual pointer/key transitions. `TestInput` exercises an explicitly supplied input handler's composition protocol (covered on the production `search_input` by `test_board_search_input_ime_composition_commit_cancel_and_unmark`). See [Testing](../../gpui-kit/references/gpui/test.md) for their contracts and limits.
- Input caret/reflow, Select keyboard reconciliation, Popover keyboard activation, Tooltip dismissal, Slider keyboard/accessibility stepping, and built-in reduced-motion support arrive through the component crate. Do not add duplicate application workarounds.

## Optimization choices

| Priority | Ropy surface | Recommendation and evidence needed |
| --- | --- | --- |
| Supported | Slider keyboard focus | The themed `Slider` owns its focus handle and exposes `tab_stop` and `tab_index`. Only the unstyled Base slider exposes `track_focus`. Use the themed control and verify focus and keyboard changes through its localized label. |
| Blocked upstream | Theme catalog selection | `gpui_component::button::Button` still has no `selected_accent` builder in 1.0.0. Keep the catalog's outline buttons with `.selected(...)`; recheck the published API before adopting accent-filled selection in a later release. |
| Covered | Search input and Chinese text entry | `TestInput` now covers preedit, commit, cancellation, and `unmark_text` on the production search input. Still verify native IME candidate windows and focus separately; the helper does not run an OS IME. |
| Next | Hold-Space preview and modified gestures | Use `TestEventExt` or `click_with_modifiers` when adding regression cases, reducing manually constructed event boilerplate while keeping held-key and focus-loss assertions. Do not rewrite passing tests solely for style. |
| Evaluate | History list and masonry scrolling | The custom history layouts own virtualized scroll state. Verify trackpad edge behavior, selection visibility and scrollbar geometry before adopting the shared boundary-bounce behavior; the upgrade alone does not prove custom surfaces inherit it. |
| Conditional | Long text preview | Consider Textarea `prewrap` only if measurement identifies repeated wrapping cost. Current previews render plain text; TextView selection fixes and `SelectionFormat::SourceAcrossStyles` are not automatic benefits for those previews. |
| Deferred | Syntax-highlighted previews | `syntect` is useful if code preview becomes a product requirement. Measure startup, memory and binary size before enabling it. Ropy currently leaves highlighting, Shell and WebView features disabled. |

Do not replace the virtualized history list or masonry layout with the new draggable `GridLayout`: dashboard drag/resize behavior is not clipboard-history virtualization. Markdown task toggles, right-pinned table columns, vertical toolbars and retained `TransitionState` have no immediate production use here. Plain-text previews do not automatically gain TextView's Markdown table, selection or link-tooltip fixes.

Keep the existing core/UI boundary and virtualized history layout. This release does not justify a Shell rewrite, WebView dependency, renderer switch or replacement of the clipboard-specific selection model.

## Verification

Follow [Ropy testing](../../../../docs/testing.md) and [ropy-gpui](../SKILL.md) for precheck gates and native acceptance boundaries. For a focused accessibility check, run `cargo test --locked -p ropy test_board_controls_expose_localized_accessible_names`.
