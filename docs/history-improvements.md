# Proposed clipboard history improvements

These proposals reflect Ropy at `2b411bb`. The priorities are for discussion, not a release schedule.

[Automatic paging and full-history search](history-pagination.md) landed in #425. Users can find older records without scrolling to them first. The next question is how to distinguish matches when several records start with the same text.

## P0: Show where the query matched

[Search](../crates/ropy-core/src/search.rs) checks the full text and every file path, but the [list and grid](../src/gui/board/records_list/row.rs) show only the beginning of the text or the first few filenames. Two code samples with different timeouts can look identical.

For example, a default substring search for `timeout` could show the two values directly:

- … client.connect_**timeout**(Duration::from_secs(5)) …
- … client.connect_**timeout**(Duration::from_secs(30)) …

Show a snippet around the first match and highlight it. For a file list, show the matching filename first. If the directory matched, show the relevant path segment. Restore the original summary when the user clears the query.

**Acceptance:** Both layouts reveal matches at the end of long text or in the last path of a file list. Highlighting follows the existing [case and whole-word rules](search-performance.md) without splitting Chinese characters or emoji. Copying still writes the full text or file list.

## P1: Explain failures and prevent accidental data loss

### Distinguish saving, copying and pasting

Ropy added [write acknowledgement and cancellation](clipkit.md) in #428. Saving history, writing the system clipboard and sending the paste shortcut can still fail independently. Tell users which step failed and what they can do next.

| Scenario | Current behavior | Proposal and acceptance criteria |
| --- | --- | --- |
| Saving a new record fails | [Watcher shutdown triggers a warning](../src/app.rs), but individual save failures only appear in logs. | Show one warning for consecutive failures. Explain that some records were not saved, keep existing history accessible and remove the warning when saving resumes. |
| Writing a large image on macOS | The [writer](../src/clipboard/writer.rs) validates and reuses the cached PNG. The [UI](../src/gui/board/clipboard_ops.rs) waits up to 500 ms. | Compare acknowledgement latency and timeout rates before and after the change using the same screenshots. Check transparency, corrupt files and popup state after a timeout. Do not infer macOS performance from X11 measurements. |
| Copy succeeds but automatic paste fails | After the popup hides, the [paste handler](../src/gui/paste.rs) waits 50 ms before simulating the shortcut. It only logs failures. | Where supported, verify that the target regained focus. Do not send the shortcut to another window. If the shortcut was skipped or failed, tell users they can paste manually. Never resend automatically when delivery is uncertain. |

Test clipboard publication, shortcut delivery and receipt by the target separately. A failed or timed-out write must keep the popup open and prevent automatic paste. Check the actual content in an editor on an isolated desktop. Report macOS, Windows, X11 and [Wayland](wayland.md#capabilities-and-limits) results separately.

### Show disk use and allow undo for individual deletions

- **Disk use:** [Cleanup](../crates/ropy-core/src/repository/cleanup.rs) counts records, so a screenshot and a short string count equally. Show database, original image, thumbnail and rich-text attachment sizes separately before considering an optional byte limit. Remove the oldest ordinary records first. If pinned records and favorites alone exceed the limit, explain why and keep them. Automatic cleanup must remain paused during configuration recovery.
- **Undo:** Ropy [deletes ordinary records immediately](../src/gui/board/record_ops.rs). Offer a brief undo period only for manual deletion of a single ordinary record. Keep confirmations for pinned records, favorites and bulk clearing. Restored images must preview correctly and rich text must retain formatting. Copying the same content during the undo period must not create duplicates or overwrite newer content.

Open questions: Which files count toward a byte limit? How long should undo remain available? What happens to pending deletions after another deletion or when Ropy exits?

## P2: Reuse multiple records and frequent selections

Consider merging selected records first. Users can review the result before a single clipboard write. Sequential paste needs separate evaluation because focus can change between applications and delivery can fail partway through.

| Candidate | Use case | Acceptance criteria |
| --- | --- | --- |
| Merge and paste | Combine several quotations into one passage | Preview in selection order with newline, space or custom separators. Cancelling leaves the clipboard unchanged. |
| Sequential paste | Fill separate name and address fields | Show the next item and require confirmation for each step. Never advance after a failed write. Allow stopping at any time. |
| Favorite aliases | Find a script by searching for “deploy command” | Search both alias and original. Editing an alias neither changes the copied content nor creates another record. |
| Image text recognition (OCR) | Find an error message in a screenshot | Recognize text locally on demand. Make it searchable and copyable. Failure must not affect previewing or copying the original image. |

## Measure the user-visible impact

The [search benchmark and paging workload](search-performance.md) answer different questions. The former measures matching alone. The latter includes a temporary database, background tasks and rendering in a test window, but not native display latency. The [memory benchmark](benchmarks.md#fixed-workload-and-interpretation) hides the window and omits persistent services such as the clipboard watcher.

Compare builds on the same machine with the same build settings and data.

| Scenario | Measurement |
| --- | --- |
| Activation | From receipt of the global shortcut to the first visible history frame. Separate first and repeat activations. |
| Search | From query change to the first visible match. Measure time to confirm no matches separately. |
| Copy | From record confirmation to native write acknowledgement. Separate text, rich text and large images. Count failures and timeouts. |
| Background operation | With normal services running, measure resident memory (RSS) and CPU use both at idle and during continuous copying. |

Report sample count, median and 95th percentile for each latency, with separate failure and timeout counts. Identify where time is spent before adding indexes, caching data or changing timeouts.
