# History paging and retention

Ropy implemented automatic paging, full-history search and a single retention limit in #425 (`08be9f0`). This page explains the design choices. See [configuration](configuration.md#history-retention) for settings and [architecture](architecture.md#history-paging-and-retention) for implementation details.

## Why remove the display limit?

By default, older versions kept 200 ordinary records but displayed and searched only 100. When a search missed a record, users could not tell whether Ropy had deleted it or simply had not loaded it.

The retention limit now determines which ordinary records Ropy can delete. The query determines which records match. Paging controls how many results arrive at once. For example, a history containing only 235 readable ordinary records takes three batches to browse in either layout. If only record 230 contains `timeout`, searching from the top finds it without scrolling through the first two pages.

## Why a row number cannot identify the next page

A new copy shifts every subsequent row. Resuming at the old row number can repeat or skip records. Even without new writes, records captured in the same millisecond can span a page boundary.

The [repository query](../crates/ropy-core/src/repository/history.rs) builds an in-memory directory from the existing time index and favorite IDs. No database migration is necessary. Pinned records come first. Within each group, records sort by full capture time and then ID, both descending. Unpinned favorites stay in chronological position. The query resolves millisecond ties before splitting a page.

A cursor identifies the next candidate for one query and data version. Each batch returns at most 100 matches. A sparse search can return fewer matches early, so a short page does not mean the search is complete. Only the absence of a continuation cursor signals the end. This lets users see early matches sooner, although a miss can still require reading every eligible record.

## Why scrolling back can read from storage

Keeping every summary would increase memory use throughout a long browsing session. The [board](../src/gui/board/history.rs) retains IDs and layout information for the browsed range, but the [summary window](../src/gui/board/history/window.rs) holds at most 500 summaries. Scrolling back reloads missing summaries by ID without rerunning the search or advancing the forward cursor. Preview and copy also fetch the original by ID so a truncated summary never reaches the clipboard.

- **A page fails to load.** Keep existing results and wait for an explicit retry. Reloading earlier summaries does not retry the failed page.
- **The query changes.** A late response cannot replace newer results. If the first page of the new query fails, the user cannot confirm the previous selection.
- **History changes.** Never append a new page to an old data version. Refresh only enough of the new result set to restore the selection and fill the viewport. Unpinning can move a record several pages away, so its absence from the old position does not prove deletion.

## Why the settings format needs a version marker

Older versions kept the larger of the display and storage limits. Dropping the display limit without accounting for it could delete history on upgrade. For example, a display limit of 500 and a storage limit of 100 must retain 500 records. An old file specifying only a storage limit of 80 effectively kept 100 because the display limit defaulted to 100. A user can now explicitly choose to keep just 80.

The version marker distinguishes these two meanings. Startup leaves the old file untouched. The next successful settings save writes the new format. See [configuration](configuration.md#history-retention) for valid ranges, downgrade risks and recovery. Paging and searching never trigger cleanup.

## Verification

- [Repository tests](../crates/ropy-core/src/repository/tests/history_tests.rs) compare pages and filters with the full ordering and cover corrupt records and resuming after read errors.
- [Board tests](../src/gui/board/ui_tests/history.rs) cover both layouts, scrolling across pages and superseded queries. [Window tests](../src/gui/board/ui_tests/history/window.rs) check that refilling earlier summaries preserves the forward cursor.
- The [paging workload](search-performance.md) measures search, refresh and long browsing sessions separately. Test-window timings do not establish how scrolling feels on a real desktop. See the [testing guide](testing.md) for native verification.

Showing the matching part of each result remains a [proposal](history-improvements.md), separate from paging.
