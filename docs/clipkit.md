# How Ropy uses clipkit

Ropy adopted the independently published [clipkit crate](https://github.com/weihyo/clipkit) in #428. At `2b411bb`, [Cargo.lock](../Cargo.lock) pins version 0.1.1. The native drivers live upstream, where `docs/architecture.md` describes source consistency and resource lifetimes. This guide helps identify whether a failure occurred during capture, storage, copying or pasting.

## Why format lists cannot identify a copy

Two consecutive screenshots may both offer only PNG. Comparing the format list and text can miss the second screenshot. Conversely, reading plain text and then opening the clipboard again for HTML can pair the first copy's text with the second copy's markup.

The [listener](../src/clipboard/listener.rs) reads related formats from one change and passes them to Ropy only after the outer read succeeds. If content appears mixed, check whether the formats came from separate reads. For a missing record, check whether the system still offered the selection, whether Ropy obtained usable content and whether storage succeeded. The system may already have overwritten an intermediate copy.

## Trace a failure

| Symptom | Where to look | What to check |
| --- | --- | --- |
| An older image displaces text copied later | [Capture order and deduplication](../src/clipboard/capture.rs) | Image decoding can finish after the text is saved. Use capture time and generation, not the time decoding finished. |
| Copying the same content again after a failed save produces no record | [Persistence acknowledgement](../src/clipboard/listener.rs) | A successful read does not confirm storage. A failed attempt must allow a retry without invalidating a newer acknowledgement. |
| A literal `%20` in a filename becomes a space | [File path handling](../crates/ropy-core/src/repository/clipboard_files.rs) | The native layer already returned a local path. It decoded `a%2520b` in the URI to `a%20b`. Do not decode it again. |
| A large image previews correctly but cannot be copied | [Cached PNG writes](../src/clipboard/writer.rs) | A compressed source can expand when converted to PNG. Check the file size, PNG validation and decoded pixel budget separately. Do not raise the external clipboard read limit. |
| The clipboard is correct but the target application received nothing | [Confirmation](../src/gui/board/clipboard_ops.rs) and [simulated keystrokes](../src/gui/paste.rs) | Check the confirmation mode and write acknowledgement, then target focus and shortcut delivery. A successful write does not prove that the target pasted the content. |

## When to retry a write

The [writer](../src/clipboard/writer.rs) retries once with fewer formats only when the backend explicitly rejects the combination before writing anything. Rich text can fall back to plain text. A file list can omit the accompanying path text, but it must retain the native file list. Copying paths as text alone does not count as copying files.

A timeout does not justify a retry. When the user dismisses the popup or the 500 ms wait expires, the UI stops accepting replies for that request. The writer can skip a pending request but cannot undo a submitted write. Even if the clipboard changes later, a stale reply must not close a reopened popup or trigger a paste.

## Verification

The [architecture guide](architecture.md#capture-and-task-lifecycle) covers queueing, reconnection and size limits. [UI tests](../src/gui/board/ui_tests.rs) cover pending writes, timeouts and reopening the popup. For a desktop investigation, follow the [testing guide](testing.md) with isolated data. Record what appears in history, on the clipboard and in the target application separately. The [X11 benchmark](../scripts/bench/clipboard/README.md) cannot establish behavior on other desktops.
