# Configuration and recovery

Use Settings for normal changes. Ropy saves a candidate configuration before applying supported live changes; a failed save leaves the previous settings active. For history shortcuts and custom themes, see their dedicated guides rather than copying full configuration tables.

## Configuration file

| Platform | Configuration file |
| --- | --- |
| Linux | `$XDG_CONFIG_HOME/ropy/config.toml`, or `~/.config/ropy/config.toml` |
| macOS | `~/Library/Application Support/ropy/config.toml` |
| Windows | `%APPDATA%\ropy\config.toml` |

Before editing the file outside the app, quit Ropy and keep a backup. Restart after editing; there is no configuration file watcher. A missing file uses defaults. Omitted fields receive defaults; settings are defined in [the core settings module](../crates/ropy-core/src/config/settings.rs), not by an exhaustive table in this guide.

## Common changes

- [History shortcuts](keybindings.md) explains action IDs, replacement versus disabled bindings, scope and conflict recovery. The global activation shortcut is separate.
- [Custom themes](themes.md) explains personal theme files, appearance slots and reload/fallback behavior.
- Set confirmation mode in Settings. `copy_to_clipboard` writes the chosen record for manual paste; `paste_immediately` waits for clipboard-write completion, dismisses the popup and sends a paste to the previous application. A failed or timed-out write keeps the popup open with an error.
- **Settings → Behavior → Select multiple text items** is on by default. Turn it off to disable [multi-selection](keybindings.md#copy-or-paste-multiple-items) without changing your shortcuts. In `config.toml`, set `enabled = false` under `[multi_selection]`.
- [Choose which clipboard formats to save](#clipboard-formats), or turn them all off to pause capture.
- Set the [history retention limit](#history-retention) to control how many ordinary records Ropy keeps. Search and filters cover all saved records, including those you haven’t scrolled to yet.
- Update preferences control automatic checks and prerelease selection. Package-manager installations can check releases but do not self-replace; see [update behavior and recovery](releasing.md#update-behavior-and-recovery).
- On Wayland, activation, clipboard capture and immediate paste have independent protocol requirements. Changing settings cannot add missing compositor support; see [capability limits](wayland.md#capabilities-and-limits).

## Clipboard formats

In **Settings → Storage → Formats to save**, select the formats you want to keep. All four are selected by default. Deselect all four to pause capture. Changes apply to new copies without restarting Ropy. They don’t change the system clipboard or delete existing records and their files.

The search bar and filter shortcuts use only the enabled categories: text (plain or rich), images and files. If fewer than two categories are enabled, Ropy hides the category buttons and expands the search field. Favorites stay available. If the active category disappears, Ropy clears that filter without changing the search or favorites selection. Older records of every type remain in history.

Select **Plain text only** to skip formatting files, images and thumbnails. Ropy saves the plain text the source app provides and skips copies with no plain text.

If an app offers several formats, Ropy saves one of the enabled formats in this order: file paths, rich text, images, plain text. A file manager may also offer paths as plain text. Rich text entries include the plain text and its HTML or RTF formatting, even when **Plain text** isn’t selected.

For the same text-only setup in `config.toml`:

```toml
[capture]
formats = ["text"]
```

The other values are `"rich_text"`, `"image"` and `"files"`. Use `formats = []` to pause capture. You can still search and copy existing records.

## History retention

Lowering the storage limit deletes the oldest ordinary records above the new limit. Pinned records and favorites are exempt. Unreadable records do not count toward the limit, and automatic cleanup leaves them in place. In Settings, enter a number from 1 to 100,000 (default 200) and press Enter or click the checkmark. A successful change requests immediate cleanup in the background. If saving fails, the old limit stays active and the edit does not trigger cleanup. During normal capture Ropy batches deletions, so the count may temporarily exceed the limit.

To keep 80 ordinary records in a hand-edited file, use:

```toml
[storage]
limits_version = 2
max_storage_records = 80
```

Keep the format marker when editing the file. Without it, Ropy preserves the old effective limit: the larger of the old display limit (`max_history_records`, default 100, range 1–10,000) and storage limit (default 200, range 1–100,000), after clamping each to its range. For example, display 500 and storage 100 retain 500. Storage 80 alone retains 100 in an unversioned file, but 80 with the marker above.

Startup does not rewrite the file. The next successful settings save writes the effective storage limit and the marker atomically and drops `max_history_records`. Update scripts that use the old field. Downgrading can raise a limit below 100 to 100. An unknown format version or a field of the wrong type triggers recovery.

## Recovery after a load error

If the configuration cannot be read or parsed, Ropy uses protected recovery defaults and shows a persistent alert. This includes a `config.toml` symlink whose target is missing. Ropy pauses clipboard capture, settings saves, configurable history shortcuts and automatic history cleanup. You can still browse and search every readable record. Ropy does not overwrite the broken file with defaults.

1. Keep a copy of the original file and note the reported error. Quit Ropy before repairs.
2. Repair the TOML, value types, file permissions or symlink target at the path above. For shortcut-specific errors, follow [Configuration errors](keybindings.md#configuration-errors); a valid TOML file with an invalid shortcut catalog has a separate recovery path.
3. Restart Ropy. Confirm that the recovery alert is gone, intended settings loaded and shortcuts work before making further changes.

If you intentionally start over, move the backed-up configuration out of the way while Ropy is stopped, then restart with defaults. Review retention settings before resuming normal use: defaults permit automatic cleanup. Do not delete clipboard databases or payload directories to repair a settings file.

Settings serialization, validation and atomic persistence are owned by [core](../crates/ropy-core/src/config/settings.rs); native hotkey validation and live application are desktop responsibilities. See [Architecture](architecture.md#settings-and-presentation) for those boundaries.
