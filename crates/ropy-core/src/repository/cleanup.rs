//! Cleanup strategies for the clipboard repository.

use super::{
    backend::{
        KvTree, RECORDS_TREE, StorageBackend, TIME_INDEX_LOOKUP_TREE, TIME_INDEX_TREE, TreeKey,
    },
    errors::RepositoryError,
    models::ContentType,
    repo::ClipboardRepository,
    time_index::TimeIndex,
};

/// Let the repository grow slightly past the configured limit so cleanup can
/// batch deletions instead of scanning on every successful save.
const CLEANUP_BUFFER_DIVISOR: usize = 10;
const MIN_CLEANUP_BUFFER_RECORDS: usize = 1;
// Bound transaction size without a durable commit for every discarded item.
const TRIM_BATCH: usize = 256;

type Candidate = (chrono::DateTime<chrono::Local>, u64);

#[derive(Default)]
struct Trim {
    version: Option<u64>,
    remaining: usize,
    candidates: std::vec::IntoIter<Candidate>,
}

/// Extra ordinary records a buffered cleanup tolerates before it scans.
fn cleanup_buffer_record_count(keep_count: usize) -> usize {
    keep_count
        .saturating_div(CLEANUP_BUFFER_DIVISOR)
        .max(MIN_CLEANUP_BUFFER_RECORDS)
}

fn cleanup_trigger_record_count(keep_count: usize) -> usize {
    keep_count.saturating_add(cleanup_buffer_record_count(keep_count))
}

impl<B: StorageBackend> ClipboardRepository<B> {
    /// "Clear history" without losing user-curated records: pinned and
    /// favorited entries survive.
    ///
    /// # Errors
    /// Returns an error if selecting or deleting ordinary records fails.
    pub fn clear_ordinary_records(&self) -> Result<usize, RepositoryError> {
        self.cleanup_old_records(0)
    }

    /// Trim ordinary records down to the most recent `keep_count`. Pinned
    /// entries are skipped so users can't lose deliberately-kept records.
    ///
    /// # Errors
    /// Returns an error if querying retention exemptions or deleting old records fails.
    pub fn cleanup_old_records(&self, keep_count: usize) -> Result<usize, RepositoryError> {
        self.trim(keep_count, keep_count)
    }

    /// Hot-path variant of [`Self::cleanup_old_records`]: skip the scan
    /// until ordinary record count exceeds `keep_count` by the buffer, so
    /// the common save → cleanup pair doesn't pay for an iteration on
    /// every insert.
    ///
    /// # Errors
    /// Returns an error if retention cleanup cannot query or delete records.
    pub fn cleanup_old_records_if_needed(
        &self,
        keep_count: usize,
    ) -> Result<usize, RepositoryError> {
        self.trim(keep_count, cleanup_trigger_record_count(keep_count))
    }

    fn trim(&self, keep: usize, trigger: usize) -> Result<usize, RepositoryError> {
        let mut trim = Trim::default();
        let mut removed = 0;
        while let Some(count) = self.trim_batch(keep, trigger, &mut trim)? {
            removed += count;
            if trim.remaining != 0 {
                // An immediate relock can repeatedly beat a waiting capture
                // thread on platforms with unfair mutexes.
                std::thread::yield_now();
            }
        }
        Ok(removed)
    }

    /// Count only readable ordinary records. An opaque row may have a surviving
    /// index entry, but must never displace a readable record.
    fn trim_candidates(
        &self,
        threshold: usize,
        version: u64,
    ) -> Result<Vec<Candidate>, RepositoryError> {
        let total = self.count()?;
        if total <= threshold {
            return Ok(Vec::new());
        }
        let favorites = self.favorite_id_set()?;
        let mut indexed = self.time_index.oldest_unpinned(total)?;
        indexed.retain(|(_, id)| !favorites.contains(id));
        if indexed.len() <= threshold {
            return Ok(Vec::new());
        }

        // Share a read transaction per batch. Retain timestamps, not text bodies.
        let mut candidates = Vec::with_capacity(indexed.len());
        for batch in indexed.chunks(TRIM_BATCH) {
            if self.history_version() != version {
                return Ok(Vec::new());
            }
            let keys: Vec<_> = batch.iter().map(|(key, _)| &key[8..]).collect();
            self.records.visit_values(&keys, &mut |index, bytes| {
                let (key, id) = batch[index];
                if let Some(record) = Self::decode_record(id, bytes)
                    && !record.pinned
                    && record.id == id
                    && key
                        == TimeIndex::<B::Tree>::encode_key(
                            record.created_at.timestamp_millis(),
                            id,
                        )
                {
                    candidates.push((record.created_at, id));
                }
            })?;
        }
        // Resolve sub-millisecond ties before selecting the oldest records.
        candidates.sort_unstable();
        Ok(candidates)
    }

    /// Release the operation lock between commits. A capture, pin, favorite or
    /// competing trim invalidates both the ordering and the retention count.
    fn trim_batch(
        &self,
        keep: usize,
        trigger: usize,
        trim: &mut Trim,
    ) -> Result<Option<usize>, RepositoryError> {
        if trim.version.is_some() && trim.remaining == 0 {
            return Ok(None);
        }
        let threshold = if trim.version.is_some() {
            keep
        } else {
            trigger
        };
        let version = self.history_version();
        // Decoding a large history must not monopolize the capture lock.
        let prepared = if trim.version == Some(version) {
            None
        } else {
            Some((version, self.trim_candidates(threshold, version)?))
        };
        self.commit_trim_batch(keep, threshold, trim, prepared)
    }

    fn commit_trim_batch(
        &self,
        keep: usize,
        threshold: usize,
        trim: &mut Trim,
        prepared: Option<(u64, Vec<Candidate>)>,
    ) -> Result<Option<usize>, RepositoryError> {
        let _operation = self.lock_operation();
        let current = self.history_version();
        if trim.version != Some(current) {
            let mut candidates = match prepared {
                Some((version, rows)) if version == current => rows,
                // A writer raced the scan. Retry once under the lock to make progress.
                _ => self.trim_candidates(threshold, current)?,
            };
            if candidates.len() <= threshold {
                return Ok(None);
            }
            // Never chase new arrivals indefinitely or use an old deletion
            // budget when other operations have already removed records.
            let excess = candidates.len() - keep;
            trim.remaining = if trim.version.is_some() {
                trim.remaining.min(excess)
            } else {
                excess
            };
            candidates.truncate(trim.remaining);
            trim.candidates = candidates.into_iter();
        }
        if trim.candidates.len() == 0 {
            return Ok(None);
        }
        let removed = self.remove_ordinary_batch(trim)?;
        trim.remaining -= removed;
        trim.version = Some(self.history_version());
        Ok(Some(removed))
    }

    fn remove_ordinary_batch(&self, trim: &mut Trim) -> Result<usize, RepositoryError> {
        let mut keys = Vec::with_capacity(trim.remaining.min(TRIM_BATCH));
        let mut images = Vec::new();
        let mut rich_text = Vec::new();
        for (created_at, id) in trim.candidates.by_ref().take(TRIM_BATCH) {
            // Check the record against the index. Keep only the paths needed
            // after commit, not a whole transaction's worth of text bodies.
            let Some(record) = self.load_record(id)? else {
                continue;
            };
            if record.pinned || record.id != id || record.created_at != created_at {
                continue;
            }
            if record.content_type == ContentType::Image {
                images.push(record.content);
            }
            if let Some(meta) = record.rich_text_meta {
                rich_text.push(meta);
            }
            let time_key = TimeIndex::<B::Tree>::encode_key(created_at.timestamp_millis(), id);
            keys.push((time_key, id.to_be_bytes()));
        }
        if keys.is_empty() {
            return Ok(0);
        }
        let mut removals = Vec::with_capacity(keys.len() * 3);
        removals.extend(keys.iter().map(|(_, key)| TreeKey::new(RECORDS_TREE, key)));
        removals.extend(
            keys.iter()
                .map(|(key, _)| TreeKey::new(TIME_INDEX_TREE, key)),
        );
        removals.extend(
            keys.iter()
                .map(|(_, key)| TreeKey::new(TIME_INDEX_LOOKUP_TREE, key)),
        );
        self.backend.remove_batch(&removals)?;
        // A later batch can still fail. Reconcile only committed removals.
        self.invalidate_history();
        for path in images {
            self.remove_owned_image(&path);
        }
        for meta in rich_text {
            self.remove_owned_rich_text(&meta, None);
        }
        Ok(keys.len())
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "Cleanup assertions require seeded records and a readable repository"
)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::repository::test_helpers::{create_test_repo, save_numbered_records, save_text_at};

    #[rstest]
    #[case::clear(0)]
    #[case::trim(1)]
    #[case::buffered_trim(2)]
    fn test_cleanup_count_failure_preserves_history_and_allows_retry(#[case] operation: u8) {
        let (_directory, repo) = crate::repository::test_helpers::create_test_repo_with(
            crate::repository::backend::redb::redb_backend_factory,
        );
        let record = repo
            .save_rich_text("keep".into(), Some("<b>keep</b>"), None)
            .unwrap();
        let cleanup = || match operation {
            0 => repo.clear_ordinary_records(),
            1 => repo.cleanup_old_records(0),
            _ => repo.cleanup_old_records_if_needed(0),
        };
        // Two records exceed the buffered limit, so a successful retry must delete both.
        repo.save_text("other".into()).unwrap();
        repo.records.fail_next_len();
        assert!(matches!(cleanup(), Err(RepositoryError::Query(_))));
        assert_eq!(repo.get_display_records(10).unwrap().len(), 2);
        assert_eq!(
            crate::repository::assets::load_rich_text_html(record.rich_text_meta.as_ref().unwrap())
                .as_deref(),
            Some("<b>keep</b>"),
        );
        assert_eq!(cleanup().unwrap(), 2);
        assert_eq!(repo.get_display_records(10).unwrap(), []);
        assert!(
            crate::repository::assets::load_rich_text_html(record.rich_text_meta.as_ref().unwrap())
                .is_none()
        );
    }

    #[rstest]
    #[case(0, 1)]
    #[case(1, 1)]
    #[case(5, 1)]
    #[case(9, 1)]
    #[case(10, 1)]
    #[case(11, 1)]
    #[case(20, 2)]
    #[case(100, 10)]
    #[case(1000, 100)]
    fn test_cleanup_buffer_record_count_returns_expected(
        #[case] keep_count: usize,
        #[case] expected: usize,
    ) {
        assert_eq!(cleanup_buffer_record_count(keep_count), expected);
    }

    #[rstest]
    #[case(0, 1)]
    #[case(1, 2)]
    #[case(10, 11)]
    #[case(20, 22)]
    #[case(100, 110)]
    fn test_cleanup_trigger_record_count_returns_keep_plus_buffer(
        #[case] keep_count: usize,
        #[case] expected: usize,
    ) {
        assert_eq!(cleanup_trigger_record_count(keep_count), expected);
    }

    #[test]
    fn test_trim_failure_invalidates_only_committed_batches_and_preserves_uncommitted_assets() {
        let (_dir, repo) = create_test_repo();
        let protected = save_text_at(&repo, "protected", -1);
        repo.toggle_favorite(protected.id).unwrap();
        save_numbered_records(&repo, TRIM_BATCH + 1);
        let rich = repo
            .save_rich_text("last".into(), Some("<b>last</b>"), None)
            .unwrap();
        let meta = rich.rich_text_meta.as_ref().unwrap();
        let query = super::super::HistoryQuery::default();
        let first = repo.history_page(&query, None, || false).unwrap().unwrap();
        let version = first.version;
        repo.backend.fail_removal_at(2);
        assert!(repo.clear_ordinary_records().is_err());
        assert_ne!(repo.history_version(), version);
        assert!(
            repo.history_page(&query, first.next.as_ref(), || false)
                .unwrap()
                .is_none()
        );
        assert_eq!(repo.count().unwrap(), 3);
        assert_eq!(
            crate::repository::assets::load_rich_text_html(meta).as_deref(),
            Some("<b>last</b>")
        );
        assert_eq!(repo.clear_ordinary_records().unwrap(), 2);
        assert!(crate::repository::assets::load_rich_text_html(meta).is_none());
        assert_eq!(repo.get_display_records(10).unwrap(), [protected]);
    }

    #[test]
    fn test_trim_rechecks_favorites_changed_during_the_unlocked_scan() {
        let (_dir, repo) = create_test_repo();
        let protected = save_text_at(&repo, "favorite", 1);
        let oldest = save_text_at(&repo, "oldest ordinary", 2);
        let newest = save_text_at(&repo, "keep", 3);
        let version = repo.history_version();
        let prepared = repo.trim_candidates(1, version).unwrap();
        assert_eq!(prepared.len(), 3);
        repo.toggle_favorite(protected.id).unwrap();

        let removed = repo
            .commit_trim_batch(1, 1, &mut Trim::default(), Some((version, prepared)))
            .unwrap();
        assert_eq!(removed, Some(1));
        assert!(repo.get_by_id(protected.id).unwrap().is_some());
        assert!(repo.get_by_id(oldest.id).unwrap().is_none());
        assert!(repo.get_by_id(newest.id).unwrap().is_some());
    }

    #[test]
    fn test_trim_between_commits_rechecks_favorites_recaptures_and_retention_count() {
        let (_dir, repo) = create_test_repo();
        save_numbered_records(&repo, TRIM_BATCH);
        let protected = save_text_at(&repo, "keep", 300);
        let moved = save_text_at(&repo, "again", 301);
        let gone = save_text_at(&repo, "gone", 302);
        let oldest = save_text_at(&repo, "ordinary", 303);
        let mut trim = Trim::default();
        assert_eq!(repo.trim_batch(1, 1, &mut trim).unwrap(), Some(TRIM_BATCH));
        repo.toggle_favorite(protected.id).unwrap();
        assert_eq!(save_text_at(&repo, "again", 304).id, moved.id);
        repo.delete(gone.id).unwrap();
        assert_eq!(repo.trim_batch(1, 1, &mut trim).unwrap(), Some(1));
        assert_eq!(repo.trim_batch(1, 1, &mut trim).unwrap(), None);
        assert!(repo.get_by_id(protected.id).unwrap().is_some());
        assert!(repo.get_by_id(moved.id).unwrap().is_some());
        assert!(repo.get_by_id(oldest.id).unwrap().is_none());
    }

    #[test]
    fn test_cleanup_old_records_when_all_favorited_removes_none() {
        let (_temp_dir, repo) = create_test_repo();

        let record_one = save_text_at(&repo, "One", 1);
        let record_two = save_text_at(&repo, "Two", 2);
        let record_three = save_text_at(&repo, "Three", 3);

        repo.toggle_favorite(record_one.id)
            .expect("Failed to favorite");
        repo.toggle_favorite(record_two.id)
            .expect("Failed to favorite");
        repo.toggle_favorite(record_three.id)
            .expect("Failed to favorite");

        let removed = repo.cleanup_old_records(1).expect("Failed to cleanup");

        assert_eq!(removed, 0);
        assert_eq!(repo.count().expect("count"), 3);
    }

    #[test]
    fn test_cleanup_old_records_when_mixed_pinned_and_favorited_preserves_both() {
        let (_temp_dir, repo) = create_test_repo();

        let pinned = save_text_at(&repo, "Pinned", -2);
        let favorited = save_text_at(&repo, "Favorited", -1);
        save_numbered_records(&repo, 5);

        repo.toggle_pin(pinned.id).expect("Failed to pin");
        repo.toggle_favorite(favorited.id)
            .expect("Failed to favorite");

        let removed = repo.cleanup_old_records(2).expect("Failed to cleanup");

        assert_eq!(removed, 3);
        assert_eq!(repo.count().expect("count"), 4);
        assert!(repo.get_by_id(pinned.id).expect("query").is_some());
        assert!(repo.get_by_id(favorited.id).expect("query").is_some());
    }

    #[test]
    fn test_cleanup_below_trigger_skips_retention_record_reads() {
        let (_temp_dir, repo) = create_test_repo();
        let record = repo.save_text("Favorite".into()).expect("save");
        repo.toggle_favorite(record.id).expect("favorite");
        repo.records.fail_next_get();

        assert_eq!(repo.cleanup_old_records_if_needed(10).expect("cleanup"), 0);
        // The injected failure remains pending: cleanup did not read the record.
        assert!(repo.get_by_id(record.id).is_err());
        assert!(repo.get_by_id(record.id).expect("query").is_some());
    }

    #[test]
    fn test_cleanup_old_records_if_needed_when_below_trigger_removes_none() {
        let (_temp_dir, repo) = create_test_repo();

        // keep_count=10, buffer=1, trigger=11. Save exactly 11 records.
        save_numbered_records(&repo, 11);

        let removed = repo
            .cleanup_old_records_if_needed(10)
            .expect("Failed to cleanup");

        assert_eq!(removed, 0);
        assert_eq!(repo.count().expect("count"), 11);
    }

    #[test]
    fn test_cleanup_old_records_if_needed_when_above_trigger_trims_to_keep_count() {
        let (_temp_dir, repo) = create_test_repo();

        // keep_count=10, buffer=1, trigger=11. Save 12 records to exceed trigger.
        save_numbered_records(&repo, 12);

        let removed = repo
            .cleanup_old_records_if_needed(10)
            .expect("Failed to cleanup");

        assert_eq!(removed, 2);
        assert_eq!(repo.count().expect("count"), 10);
    }

    #[test]
    fn test_cleanup_old_records_if_needed_when_favorited_records_present_excludes_from_ordinary_count()
     {
        let (_temp_dir, repo) = create_test_repo();

        // Save 12 records, favorite 2 of them.
        // ordinary_total = 12 - 2 = 10, trigger for keep=10 is 11, so no cleanup.
        let first = save_text_at(&repo, "First", -2);
        let second = save_text_at(&repo, "Second", -1);
        save_numbered_records(&repo, 10);

        repo.toggle_favorite(first.id).expect("Failed to favorite");
        repo.toggle_favorite(second.id).expect("Failed to favorite");

        let removed = repo
            .cleanup_old_records_if_needed(10)
            .expect("Failed to cleanup");

        assert_eq!(removed, 0);
        assert_eq!(repo.count().expect("count"), 12);
    }

    #[test]
    fn test_clear_ordinary_records_when_empty_repo_returns_zero() {
        let (_temp_dir, repo) = create_test_repo();

        let removed = repo.clear_ordinary_records().expect("Failed to clear");

        assert_eq!(removed, 0);
        assert_eq!(repo.count().expect("count"), 0);
    }

    #[test]
    fn test_clear_ordinary_records_when_all_ordinary_removes_all() {
        let (_temp_dir, repo) = create_test_repo();
        save_numbered_records(&repo, 5);

        let removed = repo.clear_ordinary_records().expect("Failed to clear");

        assert_eq!(removed, 5);
        assert_eq!(repo.count().expect("count"), 0);
    }
}
