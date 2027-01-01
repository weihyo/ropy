//! Read-only history paging. The operation lock protects directory construction and
//! each bounded read, never matching or a caller's wait between pages.

use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use super::{
    ClipboardRecord, ClipboardRepository,
    backend::{KvTree, StorageBackend},
    errors::RepositoryError,
    sort_for_display,
    time_index::IndexEntry,
};
use crate::search::{ContentFilter, Matcher, SearchOptions};

/// Maximum number of matching records returned in one page, including pins.
pub const HISTORY_PAGE_SIZE: usize = 100;
const READ_BATCH: usize = 32;
// Let the first hits reach the board before scanning an entire sparse query.
const FIRST_SEARCH_BUDGET: usize = 512;

pub(super) fn next_version() -> u64 {
    // A cursor from another repository must not accidentally resume here.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(any(test, feature = "test"))]
#[derive(Debug, Default)]
pub(super) struct HistoryProbe {
    scans: AtomicU64,
    reads: AtomicU64,
    fail: std::sync::atomic::AtomicBool,
}

#[cfg(any(test, feature = "test"))]
impl<B: StorageBackend> ClipboardRepository<B> {
    /// Directory scans and candidate reads since opening this test repository.
    pub fn history_read_counts(&self) -> (u64, u64) {
        (
            self.history_probe.scans.load(Ordering::Relaxed),
            self.history_probe.reads.load(Ordering::Relaxed),
        )
    }

    /// Inject a single candidate read failure for desktop retry tests.
    pub fn fail_next_history_read(&self) {
        self.history_probe.fail.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub(super) struct Directory {
    version: u64,
    entries: Vec<IndexEntry>,
    favorites: HashSet<u64>,
}

/// Search and membership constraints for one ordered stream of history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryQuery {
    text: String,
    filter: ContentFilter,
    options: SearchOptions,
    favorites_only: bool,
}

impl HistoryQuery {
    /// Combine literal search with independent type and favorite filters.
    #[must_use]
    pub const fn new(
        text: String,
        filter: ContentFilter,
        options: SearchOptions,
        favorites_only: bool,
    ) -> Self {
        Self {
            text,
            filter,
            options,
            favorites_only,
        }
    }
}

/// Opaque continuation valid only for the same repository version and query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryCursor {
    version: u64,
    query: HistoryQuery,
    next: usize,
    // Only an unusually large same-millisecond bucket needs a separate order.
    tied: Arc<[u64]>,
    tie_position: usize,
}

impl HistoryCursor {
    /// Consume an already sorted tie bucket without advancing the directory twice.
    fn take_tied(&mut self, capacity: usize) -> Vec<u64> {
        let end = (self.tie_position + capacity).min(self.tied.len());
        let ids = self.tied[self.tie_position..end].to_vec();
        if end == self.tied.len() {
            self.tied = Arc::default();
            self.tie_position = 0;
        } else {
            self.tie_position = end;
        }
        ids
    }
}

/// A page and its continuation. Only an absent cursor indicates exhaustion.
#[derive(Debug)]
#[non_exhaustive]
pub struct HistoryPage<T = ClipboardRecord> {
    /// Version of the repository used for all reads.
    pub version: u64,
    /// Ordered matches, including pins and favorites in the page size.
    pub records: Vec<T>,
    /// Favorite membership for these matches only.
    pub favorite_ids: HashSet<u64>,
    /// The first unprocessed candidate, if any.
    pub next: Option<HistoryCursor>,
}

fn same_bucket(left: IndexEntry, right: IndexEntry) -> bool {
    left.is_pinned == right.is_pinned && left.timestamp == right.timestamp
}

impl<B: StorageBackend> ClipboardRepository<B> {
    /// Current history version. This check does not wait for the operation lock.
    pub fn history_version(&self) -> u64 {
        self.history_version.load(Ordering::Acquire)
    }

    // Called immediately after a successful commit, still under the operation lock.
    pub(super) fn invalidate_history(&self) {
        let version = next_version();
        self.history_reuse_floor.store(version, Ordering::Release);
        self.history_version.store(version, Ordering::Release);
    }

    // Insertions invalidate cursors, but do not change any existing row.
    pub(super) fn history_inserted(&self) {
        self.history_version
            .store(next_version(), Ordering::Release);
    }

    fn history_directory(&self) -> Result<Arc<Directory>, RepositoryError> {
        let mut cache = self.lock_operation();
        let version = self.history_version();
        if let Some(directory) = cache.as_ref()
            && directory.version == version
        {
            return Ok(directory.clone());
        }
        #[cfg(any(test, feature = "test"))]
        self.history_probe.scans.fetch_add(1, Ordering::Relaxed);
        let directory = Arc::new(Directory {
            version,
            entries: self.time_index.history_entries()?,
            favorites: self.favorite_ids()?.into_iter().collect(),
        });
        *cache = Some(directory.clone());
        drop(cache);
        Ok(directory)
    }

    /// Read up to one page. Returns `None` if cancelled or the cursor is stale.
    /// The caller can retry a failed read with the same cursor.
    ///
    /// # Errors
    /// Returns a storage error if the index, favorites or a candidate cannot be read.
    pub fn history_page(
        &self,
        query: &HistoryQuery,
        cursor: Option<&HistoryCursor>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<HistoryPage>, RepositoryError> {
        self.history_page_with(query, cursor, cancelled, std::convert::identity)
    }

    /// Project ordered matches between small reads, outside the operation lock.
    /// The caller can discard large bodies without retaining a page of originals.
    /// A sparse first page may be short; only the cursor signals exhaustion.
    ///
    /// # Errors
    /// Propagates storage failures. Discard projections on error or cancellation.
    pub fn history_page_with<T>(
        &self,
        query: &HistoryQuery,
        cursor: Option<&HistoryCursor>,
        cancelled: impl Fn() -> bool,
        mut project: impl FnMut(ClipboardRecord) -> T,
    ) -> Result<Option<HistoryPage<T>>, RepositoryError> {
        let version = self.history_version();
        let stale = || cancelled() || self.history_version() != version;
        if stale() || cursor.is_some_and(|c| c.version != version || &c.query != query) {
            return Ok(None);
        }
        let directory = self.history_directory()?;
        let entries = &directory.entries;
        let favorites = &directory.favorites;
        let matcher = Matcher::new(&query.text, query.filter, query.options);
        let eligible = |entry: &&IndexEntry| {
            (!query.favorites_only || favorites.contains(&entry.id))
                && entry.tag.is_none_or(|tag| matcher.accepts(tag))
        };
        let mut position = cursor.cloned().unwrap_or_else(|| HistoryCursor {
            version,
            query: query.clone(),
            next: 0,
            tied: Arc::default(),
            tie_position: 0,
        });
        let mut favorite_ids = HashSet::new();
        let mut records = Vec::with_capacity(HISTORY_PAGE_SIZE);
        while records.len() < HISTORY_PAGE_SIZE {
            if stale() {
                return Ok(None);
            }
            if cursor.is_none()
                && !query.text.is_empty()
                && position.next >= FIRST_SEARCH_BUDGET
                && !records.is_empty()
            {
                break;
            }
            let capacity = (HISTORY_PAGE_SIZE - records.len()).min(READ_BATCH);
            let mut push = |record: ClipboardRecord| {
                if favorites.contains(&record.id) {
                    favorite_ids.insert(record.id);
                }
                records.push(project(record));
            };
            if position.tie_position < position.tied.len() {
                let ids = position.take_tied(capacity);
                for record in self.read_batch(Some(version), ids.into_iter())? {
                    push(record);
                }
                continue;
            }
            let start = position.next;
            if start == entries.len() {
                break;
            }
            let mut end = (start + capacity).min(entries.len());
            // Never sort half a bucket. Shorten a regular batch, or resolve a
            // crossing bucket separately without retaining all of its bodies.
            while end > start && end < entries.len() && same_bucket(entries[end - 1], entries[end])
            {
                end -= 1;
            }
            if end == start {
                let bucket_len =
                    entries[start..].partition_point(|entry| same_bucket(*entry, entries[start]));
                end = start + bucket_len;
                let mut timed = Vec::new();
                for chunk in entries[start..end].chunks(READ_BATCH) {
                    if stale() {
                        return Ok(None);
                    }
                    let ids = chunk.iter().filter(eligible).map(|entry| entry.id);
                    timed.extend(
                        self.read_batch(Some(version), ids)?
                            .into_iter()
                            .filter(|record| matcher.matches(record))
                            .map(|record| (record.created_at, record.id)),
                    );
                }
                timed.sort_unstable_by(|a, b| b.cmp(a));
                position.tied = timed.into_iter().map(|(_, id)| id).collect();
                position.tie_position = 0;
            } else {
                let ids = entries[start..end]
                    .iter()
                    .filter(eligible)
                    .map(|entry| entry.id);
                let mut batch = self.read_batch(Some(version), ids)?;
                batch.retain(|record| matcher.matches(record));
                sort_for_display(&mut batch);
                for record in batch {
                    push(record);
                }
            }
            position.next = end;
        }
        if stale() {
            return Ok(None);
        }
        let more = position.next < entries.len() || position.tie_position < position.tied.len();
        Ok(Some(HistoryPage {
            version,
            favorite_ids,
            records,
            next: more.then_some(position),
        }))
    }

    /// Distinguish a moved selection from one that was removed or filtered
    /// out. The caller must still check the version of its pending refresh.
    ///
    /// # Errors
    /// Returns an error if favorite membership or the record cannot be read.
    pub fn history_matches_id(
        &self,
        query: &HistoryQuery,
        id: u64,
    ) -> Result<bool, RepositoryError> {
        let key = id.to_be_bytes();
        let bytes = {
            let _operation = self.lock_operation();
            if query.favorites_only && self.favorites.get(&key)?.is_none() {
                return Ok(false);
            }
            self.records.get(&key)?
        };
        let Some(record) = bytes.and_then(|bytes| Self::decode_record(id, &bytes)) else {
            return Ok(false);
        };
        let matcher = Matcher::new(&query.text, query.filter, query.options);
        Ok(matcher.matches(&record))
    }

    /// Reuse a page of offscreen matches from the same query after insertions.
    /// The caller must supply only rows previously returned for this query.
    /// Always use the new directory and cursor. Unknown IDs, timestamp ties or
    /// any other kind of mutation require a normal read at the same cursor.
    ///
    /// # Errors
    /// Propagates directory read failures.
    pub fn history_cached_page<T>(
        &self,
        previous_version: u64,
        cursor: &HistoryCursor,
        mut lookup: impl FnMut(u64) -> Option<T>,
    ) -> Result<Option<HistoryPage<T>>, RepositoryError> {
        let version = self.history_version();
        if cursor.version != version
            || !cursor.tied.is_empty()
            || previous_version > version
            || previous_version < self.history_reuse_floor.load(Ordering::Acquire)
        {
            return Ok(None);
        }
        let directory = self.history_directory()?;
        if directory.version != version {
            return Ok(None);
        }
        let entries = &directory.entries;
        let end = (cursor.next + HISTORY_PAGE_SIZE).min(entries.len());
        // Include the following key in the tie check so no bucket is split.
        if entries[cursor.next..(end + 1).min(entries.len())]
            .windows(2)
            .any(|pair| same_bucket(pair[0], pair[1]))
        {
            return Ok(None);
        }
        let page = &entries[cursor.next..end];
        let Some(records) = page
            .iter()
            .map(|entry| lookup(entry.id))
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(None);
        };
        if self.history_version() != version {
            return Ok(None);
        }
        let favorite_ids = page
            .iter()
            .map(|entry| entry.id)
            .filter(|id| directory.favorites.contains(id))
            .collect();
        Ok(Some(HistoryPage {
            version,
            records,
            favorite_ids,
            next: (end < entries.len()).then(|| HistoryCursor {
                next: end,
                ..cursor.clone()
            }),
        }))
    }

    /// Load records in request order by their stable IDs without binding to a
    /// history snapshot version. A missing or unreadable record, or
    /// cancellation, returns `Ok(None)` instead of a partial batch.
    ///
    /// # Errors
    /// Propagates a storage failure without publishing partial records.
    pub fn get_records_by_id(
        &self,
        ids: &[u64],
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Vec<ClipboardRecord>>, RepositoryError> {
        let mut rows = Vec::with_capacity(ids.len());
        for ids in ids.chunks(READ_BATCH) {
            if cancelled() {
                return Ok(None);
            }
            let batch = self.read_batch(None, ids.iter().copied())?;
            if !batch.iter().map(|r| r.id).eq(ids.iter().copied()) {
                return Ok(None);
            }
            rows.extend(batch);
        }
        Ok((!cancelled()).then_some(rows))
    }

    /// Reload already ordered rows by ID, without repeating a search. A missing
    /// row, version change or cancellation rejects the whole window.
    ///
    /// # Errors
    /// Propagates a storage failure without publishing a partial window.
    pub fn history_rows_by_id<T>(
        &self,
        version: u64,
        ids: &[u64],
        cancelled: impl Fn() -> bool,
        mut project: impl FnMut(ClipboardRecord) -> T,
    ) -> Result<Option<Vec<T>>, RepositoryError> {
        let stale = || cancelled() || self.history_version() != version;
        let mut rows = Vec::with_capacity(ids.len());
        for ids in ids.chunks(READ_BATCH) {
            if stale() {
                return Ok(None);
            }
            let batch = self.read_batch(Some(version), ids.iter().copied())?;
            if !batch.iter().map(|r| r.id).eq(ids.iter().copied()) {
                return Ok(None);
            }
            rows.extend(batch.into_iter().map(&mut project));
        }
        Ok((!stale()).then_some(rows))
    }

    fn read_batch(
        &self,
        version: Option<u64>,
        ids: impl Iterator<Item = u64>,
    ) -> Result<Vec<ClipboardRecord>, RepositoryError> {
        let keys: Vec<_> = ids.map(u64::to_be_bytes).collect();
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let refs: Vec<&[u8]> = keys.iter().map(<[_; 8]>::as_slice).collect();
        let mut records = Vec::with_capacity(keys.len());
        let _operation = self.lock_operation();
        if version.is_some_and(|version| self.history_version() != version) {
            return Ok(records);
        }
        #[cfg(any(test, feature = "test"))]
        {
            if self.history_probe.fail.swap(false, Ordering::Relaxed) {
                self.history_probe.reads.fetch_add(1, Ordering::Relaxed);
                return Err(RepositoryError::Query(
                    "injected history read failure".into(),
                ));
            }
            self.history_probe
                .reads
                .fetch_add(keys.len() as u64, Ordering::Relaxed);
        }
        self.records.visit_values(&refs, &mut |index, value| {
            if let Some(record) = Self::decode_record(u64::from_be_bytes(keys[index]), value) {
                records.push(record);
            }
        })?;
        Ok(records)
    }
}
