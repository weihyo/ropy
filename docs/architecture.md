# Architecture

This reference explains the current source's package boundaries, data ownership and asynchronous lifecycles for contributors. It is not a proposal or a statement that every platform has passed GUI acceptance. Use [Testing](testing.md) to verify changes.

Ropy is a two-package Cargo workspace:

- The root `ropy` package owns the desktop executable, GPUI, capture and paste policy, resources, updater and packaging.
- `crates/ropy-core` owns history persistence, literal search and portable configuration. It has no GPUI, native clipboard, hotkey, tray or GTK dependency.

The root package is the default member, so existing `cargo run`, bundle paths and application version metadata still refer to the desktop application. Use `--workspace` for checks of both packages, or `-p ropy-core` for core-only work.

## Dependency direction

Core modules below live under `crates/ropy-core/src`; desktop modules live under `src`. The desktop depends on `ropy-core` and the [clipkit crate](https://crates.io/crates/clipkit). The two libraries do not depend on each other. `clipkit` handles native clipboard access, format conversion and change notifications. Ropy enables `image` on every platform and `wayland` only on Linux.

```mermaid
flowchart TD
    App[app: startup and task scheduling] --> GUI[gui: views and GPUI adapters]
    App --> Clipboard[clipboard: format preference and capture acknowledgement]
    Clipboard --> Clipkit[clipkit: native clipboard I/O]
    App --> Repository[repository: history and payload persistence]
    App --> Config[config/settings and identifiers]
    GUI --> Repository
    GUI --> Search[search: pure record filtering]
    Search --> Repository
    GUI --> Config
    GUI --> Clipboard
    Clipboard --> Repository
```

The diagram shows application dependencies, not every third-party dependency. In particular, `repository` may use redb, image encoding, filesystem I/O, and serialization. Being independent of GPUI does not imply being free of I/O.

| Owner | Responsibility | Boundary |
| --- | --- | --- |
| `repository` | Records, ordering, favorites, indexes, hashes, file-list encoding, payload files and cleanup | No dependency on GPUI, clipboard I/O, configuration, or application utilities |
| `search` | Literal text matching, word boundaries and content/favorite filtering | Reads immutable records and returns source indices; no GUI state, database I/O or retained index |
| `config/settings.rs`, `config/*_id.rs` | TOML format, defaults, validation, recovery protection, theme and locale identifiers | No GUI context, bundled resource discovery, or translated labels |
| `clipboard` | Format preference, safe write fallback, capture deduplication and persistence acknowledgement | No GPUI context or executor; application schedules its work |
| `gui/repository.rs` | Optional shared repository exposed as a GPUI global | Wraps `Arc<ClipboardRepository>`; storage initialization failure remains representable |
| `gui/settings.rs` | GPUI global for live settings, localized labels and bundled language discovery | `GlobalSettings` wraps the serializable `Settings` value |
| `gui/theme.rs` | Discover bundled resources and resolve display names | Consume core identifiers through free functions |
| `app.rs` | Bootstrap, channels, task scheduling and UI notification wiring | Connects native I/O, persistence and GPUI |

Localization uses `rust-i18n` directly: `main.rs` embeds `assets/locales/*.toml` with English fallback; UI code calls `t!`. Startup and successful language changes set the shared rust-i18n locale used by both Ropy and GPUI Component. Language changes also refresh retained selector labels, input placeholders and native tray menus through the application-owned `TrayState`. The theme catalog stores diagnostic arguments and formats them in the current language when the panel renders. Linux uses the KSNI D-Bus backend, whose worker threads are managed by `tray-icon`; no GTK event loop is required. Promo fixtures and translation tests pass an explicit locale so they do not change process-wide language state. Core retains only the serializable `Language` identifier and has no translation dependency.

`config/autostart.rs` serializes launch and settings changes to the native login registration. A successful settings change cancels any pending launch reconciliation. The settings and identifier modules live in core; the desktop `config` module re-exports their types alongside the autostart adapter. Likewise, `utils` contains application facilities such as logging, lock recovery, file-manager launching and single-instance enforcement; it is not a core API.

## History and payload ownership

`ClipboardRepository` owns database operations and the associated storage paths. The existing operation lock continues to cover compound database/index updates and sidecar cleanup. redb and the in-memory test backend implement the existing storage seam; no additional repository abstraction is required.

`repository/assets.rs` owns image encoding, thumbnails and HTML/RTF file I/O. `repository/sidecar.rs` owns record-level removal and superseded-payload cleanup. Image capture receives the image directory from the initialized repository, rather than resolving a separate default path in the clipboard layer. Captures encode into a private `PendingImage` staging directory. Dropping a capture removes that directory after encoding, delivery or persistence failure. The repository installs the hash-named PNG and thumbnail under its operation lock before committing the record. A failed new-record commit removes those payloads; failed recopy commits preserve the existing record's referenced files.

Content hashing and file-list normalization/serialization belong to the repository's data contract. Both native capture and rendering use the repository exports, so the repository does not depend on a utility module that imports its own record types in return.

Keep these persistence contracts stable during structural changes:

- Content tags, hash algorithms, postcard field order and schema version.
- Existing database, image, thumbnail and rich-text paths and names.
- Pinned/favorite ordering and retention exemptions.
- Atomic payload writes, duplicate handling and cleanup after failures.

Time-index keys flip the timestamp sign bit before big-endian encoding, so byte ordering follows signed capture time across the Unix epoch. The ID lookup still stores the original signed timestamp. Startup transactionally repairs derived keys from the authoritative records, including indexes written by older clients. This index repair does not change the record schema or delete payloads; earlier clients can rebuild their own index encoding on downgrade.

A module move does not justify a schema migration. A format change needs its own compatibility design and tests.

Opening an empty database initializes its schema version. Version 2 uses the existing reset migration to version 3. A populated database with missing, malformed or unrecognized version metadata fails to open and retains its history, favorites and payloads. Restore a known-good database backup or use a client that supports the stored version.

Each redb database claims its configured image directory with a persistent `.ropy-database` marker before migration or capture. If another database owns that directory, open the second database with its own image directory. Existing records keep their stored paths. After a profile moves, recapturing an image can repair a missing hash-named path if the repository recorded ownership of the old image directory. The capture restores the PNG in the new directory even if the original file was lost. Paths of unknown origin remain unchanged. Deleting or trimming an image record only removes the PNG and thumbnail inside the current database's image directory.

Repositories using the conventional `images` directory write rich text to its sibling `rich_text`. Repositories configured with a different image directory write new HTML and RTF under that directory's `rich_text` subdirectory. Stored paths remain authoritative for existing records. Clearing or migrating a database removes referenced payloads after the database clear commits. Single-record deletion, retention and rich-text replacement respect the same current and legacy directory bounds. Files outside those directories or not referenced by the record can belong to another repository and are left in place.

Keep the single-path file-list decoder until every supported database has migrated those records to JSON arrays. On macOS, keep the old LaunchAgent cleanup while users can upgrade directly from releases that installed it.

## Capture and task lifecycle

`prepare_clipboard_monitor` prepares two work units: an image-processing future and a blocking native watcher closure. `app.rs` schedules them with the existing GPUI background executor. `write_clipboard` consumes the application's request channel and owns its long-lived native clipboard context. Clipboard modules do not choose an executor or receive an `App`.

The workers share the first successful backend choice, not native handles. A failed probe does not prevent a later attempt. The writer opens its backend on demand. The writer does not depend on the repository or watcher starting. The watcher reads a single change in a short closure. Only a successful outer read can enter the pipeline. If an image offers multiple encodings, copy the alternatives from that same selection within the aggregate read budget. File lists already contain local paths; do not decode percent escapes again.

For examples of where to diagnose capture, storage and paste failures, see [Ropy and clipkit](clipkit.md).

The pipeline and channel policies are:

1. The watcher takes a snapshot of the [enabled formats](configuration.md#clipboard-formats) before reading each change. It skips the read if none are enabled. Among enabled formats, prefer a nonempty local file list, then plain text with HTML or RTF, then an image, then plain text. A failed read discards that change, not the event stream. Start a tracked copy attempt only for usable data.
2. Record the capture time and generation before queuing an encoded image. Keep only the newest waiting image. A single worker decodes, hashes the color type and pixels, and stages the PNG and thumbnail. A clear invalidates pending generations. For a pending image without a hash, remember concurrent record deletions until the worker can compare IDs. Late image decoding must not replace a newer text or file identity. Ordinary captures use the bounded persistence channel.
3. A capture is acknowledged only after repository persistence succeeds.
4. Dropping or evicting an unacknowledged attempt permits retry. Its generation prevents an older failure from clearing a newer attempt.
5. Successful persistence sends a coalescible UI refresh notification. On a connection failure, reconnect after 250, 500 and 1,000 ms, resetting the retry count after receiving an event. Each connection skips its initial selection. If recovery fails, the capture channel drains and the board shows a persistent warning without disabling reads from history.
6. Serialize writes with at most one waiting request. Validate the stored PNG and use its original bytes rather than re-encoding it. Retry once only for a format combination rejected before any native write: use plain text for rich text, or the native file list without path text. Never retry partial or unknown results. Report the final result once through the completion channel before either confirmation mode hides the popup or synthesizes paste. Failure, disconnection or timeout keeps the popup open and shows a localized notification. Dismissal or the 500 ms timeout closes the reply channel. The writer skips abandoned requests and checks the channel again just before native submission. It cannot roll back an already submitted write. A stale reply cannot hide a reopened board or trigger automatic paste.

The 64 MiB clipboard read budget applies to the incoming selection, not to the PNG stored on disk. Converting a JPEG to PNG can expand it beyond that budget. The writer limits the local file to 528 MiB to accommodate up to 256 MiB of pixels, a filter byte per scanline and framing. PNG validation still enforces the 256 MiB pixel limit. A successful write of more than 64 MiB does not imply that the watcher will recapture it.

Native watcher and clipboard writer tasks retain their application-lifetime ownership and executor placement. Background history work does not introduce a new shutdown protocol. A shutdown redesign must account for the blocking native watcher and in-flight writes separately.

### History paging and retention

For the design trade-offs and migration examples, see [history pagination](history-pagination.md).

The [repository history query](../crates/ropy-core/src/repository/history.rs) builds an in-memory directory from the existing time index and favorite IDs once per data version. No table, encoding or database version changes. Pinned records come first. Within each group, full capture time and then ID sort descending. Unpinned favorites stay in time order. The query resolves millisecond ties before splitting a page and carries any remaining ordered IDs in the cursor.

A page contains at most 100 **matches**. The cursor belongs to one repository version and query, not to a row number. Only an absent cursor means the stream ended. Core holds the operation lock while building the directory or reading up to 32 candidates in one redb transaction. It releases the lock before matching and projecting rows. A sparse text query can return early once it has matches and has passed 512 directory entries. The cursor resumes at the next candidate. It skips missing or undecodable records and propagates storage errors. Filtering by type and favorite membership precedes body reads. Text and decoded file paths use the same matcher as the [pure search benchmark](search-performance.md). A miss can still read every eligible record.

The [board](../src/gui/board/history.rs) owns one background read for both layouts. It starts with the first page on activation and prefetches when roughly one viewport remains. Changing the query clears the previous results and cancels pending confirmation. A failed continuation waits for an explicit retry. Scrolling back can still reload evicted summaries without retrying or advancing that cursor. Only a completion with the current generation, query, cursor and data version can update the board. Preview and confirmation retrieve originals by ID in the background.

The [summary window](../src/gui/board/history/window.rs) holds at most 500 rows. The board keeps IDs, pin and favorite state, and estimated grid heights for the browsed range. Scrolling back reloads missing summaries by ID without rerunning search or changing the forward cursor. The grid keeps its column assignments and the list remeasures refilled rows. Hiding the popup cancels reads and releases the window unless it still includes the first page, in which case only that page remains. Switching panels does not discard rows.

Writes invalidate the directory under the operation lock after each commit, including partial cleanup. A refresh reads a new prefix long enough to restore the current selection and fill the viewport, not the entire range browsed earlier. If navigation overtakes the read, the board checks the new anchors before replacing the visible results. A missing ID may have moved several pages after unpinning. The board checks whether it still matches before falling back to a nearby survivor.

After insertions alone, the fresh directory can supply an offscreen page without reading its bodies if every ID was a known match for the same query and no millisecond tie needs resolving. Any other write invalidates this optimization. The board never carries an old cursor into a new version.

[Retention](../crates/ropy-core/src/repository/cleanup.rs) counts only readable ordinary records with matching time-index entries. Missing or unreadable records do not displace readable ones. Cleanup scans outside the operation lock and checks the history version under the lock before deleting anything. If a write interrupted the scan, cleanup repeats it under the lock. Each transaction deletes up to 256 records and their index entries. It removes the corresponding payloads only after commit, then releases the operation lock. If another write occurs between batches, the next batch rechecks the order and protections without increasing the original deletion budget. A saved [storage limit](configuration.md#history-retention) requests an immediate trim that survives coalescing with ordinary buffered refreshes. Recovery disables automatic cleanup.

Explicit history mutations (clear, delete, favorite and pin) also run on the background executor. The board owns one pending mutation, disables duplicate submissions and shows localized progress or failure feedback. Starting a mutation invalidates old refresh completions; refresh requests received during it retain any pending storage-limit trim. A successful pin or favorite change updates deletion protection before the board accepts another action, even if the next read fails. Completion requests a refresh even on failure, because ordinary-history cleanup can have committed some deletions. Clearing all history or deleting one record invalidates tracked captures only after storage succeeds. Clearing ordinary history also invalidates them on error: some deletions may already have committed, and queued captures must not undo them. Submitted writes finish independently of popup visibility, and their UI completion uses a weak board handle.

The masonry grid retains layout geometry keyed by the filtered snapshot identity, available width and rem size. Appending rows extends the cached columns. Scroll frames reuse that geometry and construct only cards in the viewport plus overscan. One content extent preserves the full scroll range; keyboard navigation and selection reveal use model coordinates, including for cards that have no rendered element.

## Settings and presentation

Board commands are GPUI Actions in `gui/board/actions.rs`. Default shortcuts, including character aliases and numbered record selection, are registered in `gui/board/actions/shortcuts.rs`. The board supplies the `Ropy` context and adds `RopyHistory` only while the history panel is active without a confirmation dialog. Binding predicates let inputs and native selectors keep their editing and navigation keys. Search retains up/down result navigation, filter shortcuts, Enter to keep the query and return focus to the list, and Escape to clear the query and return focus to the list.

`Settings.keybindings.history` stores only user overrides as stable action IDs and key lists; core has no GPUI dependency. The GUI shortcut module owns those IDs, localized labels and groups alongside default bindings. It compiles overrides at startup and when a shortcut draft is applied. Missing entries inherit defaults, empty lists disable history bindings, and nonempty lists replace them. GPUI parses user keys fallibly; the adapter rejects unsupported keys, reserved window/focus controls and normalized conflicts before registering any history bindings. Invalid overrides pause all configurable history shortcuts and produce a localized persistent alert without substituting defaults. Settings recovery also skips history registration. Fixed search/window bindings remain available. `gui/board/shortcut_editor.rs` owns the page-local draft and recording state. Recording intercepts keystrokes before action dispatch. Apply validates the whole draft and persists a candidate settings snapshot before publishing it. Only then does it replace the catalog-owned history bindings in the current GPUI keymap, preserving component bindings registered since startup. Failed saves keep the old live settings and bindings. Closing/recreating a popup retains the draft; recording is canceled when focus is lost. There is no file watcher or second runtime keymap; see [History shortcuts](keybindings.md).

The help panel groups actions by purpose and reads their registered bindings from GPUI; it does not maintain another list of key names. Ordinary shortcuts that remain available only in search are labeled accordingly. Board commands have no separate key-down dispatcher. Hold-to-preview tracks the key that dispatched the action. Only releasing that key ends the hold, even after focus or modifiers change. Settings hotkey recording remains a raw-event consumer because it captures keystrokes rather than executing board commands.

`Settings` is a plain serializable value. `GlobalSettings` is the GPUI-owned live snapshot; UI callers read it through a closure and mutate it through the adapter. The adapter saves a candidate before publishing it, so a failed save leaves the current settings active. An application-lifetime observer passes the enabled capture formats to the native watcher. Recovery defaults pause capture and automatic cleanup so Ropy cannot record excluded formats or apply a default retention policy while the configuration is unreadable. The recovery alert directs the user to repair the configuration and restart Ropy. Core validates storage limits and opacity. After loading, the desktop adapter validates the global activation shortcut with `global-hotkey` and restores the default for invalid values before native registration. The parser and its tests remain outside core. Recovery defaults still block saving after an invalid configuration load, so a broken user file is not overwritten by defaults.

`ThemeId` and `Language` own stable serialized codes. Theme aliases are normalized in the core identifier type. Resource enumeration and display names belong to `available_themes` with `ThemeCatalog`/`ThemeDefinition::name`, and to `available_languages` with `language_display_name`, in the presentation modules. Localized layout labels also belong to the GUI adapter. These entry points live in the desktop package so it does not need to define inherent methods on types owned by the core crate.

The settings adapter is a newtype rather than an implementation of GPUI's `Global` on the external `Settings` type. This keeps the boundary compatible with Rust's trait coherence rules.

## Public core API

The library exports [`config`](../crates/ropy-core/src/config.rs), [`repository`](../crates/ropy-core/src/repository.rs) and [`search`](../crates/ropy-core/src/search.rs). Internal index, cleanup and serialization implementation modules remain private. Serializable record and settings structs use `#[non_exhaustive]`; consumers construct records through `ClipboardRecord::new` and settings through `Default` or the loading APIs.

The existing generic storage seam is public because capture tests use its fault-injection backend. `backend::memory` is available only under core's `test` feature (or core unit tests); the desktop enables it through a dev-dependency. Normal desktop builds use redb without the in-memory backend. Repositories can be opened with explicit database/image paths, and settings can be loaded/saved at explicit paths, so consumers and integration tests need not touch user data.

## Verification

The maintained precheck formats, lints, tests and documents the entire workspace, and it validates resource contracts, Markdown links and the vendored skill snapshots. `scripts/check/check_core_dependencies.py` checks all target platforms with all workspace features and the `clipkit` features selected by Ropy. It rejects desktop dependencies in core, application and storage dependencies in `clipkit`, and the benchmark alternatives `arboard` and `clipboard-rs` anywhere in Ropy's dependency graph. CI also runs `cargo test --locked -p ropy-core --all-features` in a separate Linux job without installing desktop system libraries. The aggregate CI gate requires that job as well as the desktop checks.

`scripts/tests/test_architecture.py` retains a source-level check for module layering and clipboard scheduling, while the separate Cargo package prevents core from importing desktop application modules. Public API integration tests exercise real database reopen, rich-text persistence and settings recovery as an external consumer. Behavior tests live next to their owners. See [Testing](testing.md) for commands and test design.

## Build and release ownership

Both members inherit the workspace lint policy. The private `ropy-core` library has its own version and is excluded from release packaging; [release-targets.toml](../release-targets.toml) packages only the root `ropy` application. [clipkit](https://github.com/weihyo/clipkit) is released separately. `scripts/release.py prepare` explicitly updates `ropy`, as does macOS bundling. Root metadata, `build.rs`, assets and updater `CARGO_PKG_VERSION` therefore keep their application meaning.

`cargo test -p ropy-core` builds only core and its test dependency graph. Full workspace tests still build GPUI. Independent compilation is verified, but no end-to-end build-time or runtime performance improvement is claimed without a controlled before/after measurement.

## Lifecycle boundary

- Give long-lived native services explicit stop/completion ownership if restart or shutdown requirements need it.

The remaining native-service lifecycle change requires its own behavioral validation. Database initialization still runs synchronously; background history operations do not introduce a shutdown protocol.
