use std::collections::HashSet;

use crate::{
    repository::{
        ClipboardRepository, ContentType, HISTORY_PAGE_SIZE, HistoryQuery,
        backend::{
            BackendFactory, KvTree, StorageBackend, memory::memory_backend_factory,
            redb::redb_backend_factory,
        },
        test_helpers::{
            capture_time, create_test_repo, create_test_repo_with, save_numbered_records,
            save_text_at,
        },
    },
    search::{ContentFilter, SearchOptions},
};

fn pages(repo: &ClipboardRepository<impl StorageBackend>, query: &HistoryQuery) -> Vec<u64> {
    let all_favorites: HashSet<u64> = repo.favorite_ids().unwrap().into_iter().collect();
    let mut ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = repo
            .history_page(query, cursor.as_ref(), || false)
            .unwrap()
            .unwrap();
        assert_eq!(page.version, repo.history_version());
        assert!(page.records.len() <= HISTORY_PAGE_SIZE);
        let expected_favorites: HashSet<u64> = page
            .records
            .iter()
            .map(|r| r.id)
            .filter(|id| all_favorites.contains(id))
            .collect();
        assert_eq!(page.favorite_ids, expected_favorites);
        ids.extend(page.records.iter().map(|r| r.id));
        if page.next.is_none() {
            return ids;
        }
        assert_ne!(page.records, []);
        cursor = page.next;
    }
}

fn verify_pages(repo: &ClipboardRepository<impl StorageBackend>) {
    let mut expected = Vec::new();
    for size in [0, 1, 99, 100, 101, 200, 235] {
        for i in expected.len()..size {
            let time =
                capture_time(1) + chrono::Duration::nanoseconds(i64::try_from(i / 2).unwrap());
            let record = repo
                .save_at(format!("item {i:03}"), ContentType::Text, time)
                .unwrap();
            expected.push(record);
        }
        expected.sort_by_key(|r| std::cmp::Reverse((r.created_at, r.id)));
        assert_eq!(
            pages(repo, &HistoryQuery::default()),
            expected.iter().map(|r| r.id).collect::<Vec<_>>()
        );
    }
    let oldest = expected.last().unwrap().id;
    repo.toggle_favorite(oldest).unwrap();
    for record in &mut expected[111..221] {
        repo.toggle_pin(record.id).unwrap();
        record.pinned = true;
    }
    expected.sort_by_key(|r| std::cmp::Reverse((r.pinned, r.created_at, r.id)));
    assert_eq!(
        pages(repo, &HistoryQuery::default()),
        expected.iter().map(|r| r.id).collect::<Vec<_>>()
    );
    let query = |text: &str, favorites| {
        HistoryQuery::new(
            text.into(),
            ContentFilter::Text,
            SearchOptions::default(),
            favorites,
        )
    };
    assert_eq!(
        pages(repo, &query("1", false)),
        expected
            .iter()
            .filter(|record| record.content.contains('1'))
            .map(|record| record.id)
            .collect::<Vec<_>>(),
        "a filtered page boundary can fall inside a same-millisecond bucket"
    );
    let (_, before_favorites) = repo.history_read_counts();
    assert_eq!(pages(repo, &query("ItEm", true)), [oldest]);
    assert!(
        repo.history_read_counts().1 - before_favorites <= 2,
        "only the favorite and its possible tie-break read are needed"
    );
    assert_eq!(
        pages(repo, &query(&expected.last().unwrap().content, false)),
        [oldest]
    );
    assert_eq!(pages(repo, &query("absent", false)), Vec::<u64>::new());
    let paths = repo
        .save_files(&[r"C:\a\b".into(), "/second".into()])
        .unwrap();
    let image = repo.save("photo".into(), ContentType::Image).unwrap();
    assert_eq!(
        pages(
            repo,
            &HistoryQuery::new(
                r"\a\".into(),
                ContentFilter::Files,
                SearchOptions::default(),
                false
            )
        ),
        [paths.id]
    );
    assert_eq!(
        pages(
            repo,
            &HistoryQuery::new(
                "ignored".into(),
                ContentFilter::Image,
                SearchOptions::default(),
                false
            )
        ),
        [image.id]
    );
}

#[test]
fn test_history_pages_match_full_order_and_filters_on_both_backends() {
    let (_dir, repo) = create_test_repo();
    verify_pages(&repo);
    let (_dir, repo) = create_test_repo_with(redb_backend_factory);
    verify_pages(&repo);
}

fn assert_non_tied_history_paging<B: StorageBackend>(factory: BackendFactory<B>) {
    let (_dir, repo) = create_test_repo_with(factory);
    let expected = (0..235)
        .rev()
        .filter_map(|i| {
            let matches = i % 2 == 0;
            let prefix = if matches { "match" } else { "skip" };
            let record = save_text_at(&repo, format!("{prefix} {i}"), i);
            matches.then_some(record.id)
        })
        .collect::<Vec<_>>();
    repo.toggle_favorite(expected[0]).unwrap();
    repo.toggle_favorite(expected[HISTORY_PAGE_SIZE]).unwrap();
    let query = HistoryQuery::new(
        "match".into(),
        ContentFilter::All,
        SearchOptions::default(),
        false,
    );
    assert_eq!(pages(&repo, &query), expected);
    assert_eq!(repo.history_read_counts(), (1, 235));

    let images = HistoryQuery::new(
        String::new(),
        ContentFilter::Image,
        SearchOptions::default(),
        false,
    );
    assert_eq!(pages(&repo, &images), Vec::<u64>::new());
    assert_eq!(repo.history_read_counts(), (1, 235));
}

#[test]
fn test_history_paging_counts_matches_and_does_not_rescan_skipped_candidates_memory() {
    assert_non_tied_history_paging(memory_backend_factory);
}

#[test]
fn test_history_paging_counts_matches_and_does_not_rescan_skipped_candidates_redb() {
    assert_non_tied_history_paging(redb_backend_factory);
}

#[test]
fn test_history_page_skips_unreadable_and_retries_at_same_cursor() {
    let (_dir, repo) = create_test_repo();
    save_numbered_records(&repo, 101);
    let bad = save_text_at(&repo, "bad", 103);
    let gone = save_text_at(&repo, "missing", 102);
    repo.records.insert(&bad.id.to_be_bytes(), &[0xff]).unwrap();
    repo.records.remove(&gone.id.to_be_bytes()).unwrap();
    let query = HistoryQuery::default();
    let first = repo.history_page(&query, None, || false).unwrap().unwrap();
    assert_eq!(first.records.len(), 100);
    let cursor = first.next.as_ref().unwrap();
    repo.records.fail_next_get();
    assert!(repo.history_page(&query, Some(cursor), || false).is_err());
    let last = repo
        .history_page(&query, Some(cursor), || false)
        .unwrap()
        .unwrap();
    assert_eq!(last.records[0].content, "Record 1");
    assert!(last.next.is_none());
    let other = HistoryQuery::new(
        "new".into(),
        ContentFilter::All,
        SearchOptions::default(),
        false,
    );
    assert!(
        repo.history_page(&other, Some(cursor), || false)
            .unwrap()
            .is_none()
    );
    repo.toggle_favorite(first.records[0].id).unwrap();
    assert!(
        repo.history_page(&query, Some(cursor), || false)
            .unwrap()
            .is_none()
    );
}

#[test]
fn test_sparse_search_publishes_early_and_continues_without_gaps_or_rescans() {
    let (_dir, repo) = create_test_repo();
    let tail = save_text_at(&repo, "marker last", -1);
    save_numbered_records(&repo, 1_000);
    let head = save_text_at(&repo, "marker first", 1_001);
    let query = HistoryQuery::new(
        "marker".into(),
        ContentFilter::All,
        SearchOptions::default(),
        false,
    );
    let first = repo
        .history_page_with(&query, None, || false, |row| row.id)
        .unwrap()
        .unwrap();
    assert_eq!(first.records, [head.id]);
    assert!(repo.history_read_counts().1 < 1_000);
    let cursor = first.next.unwrap();
    let last = repo
        .history_page_with(&query, Some(&cursor), || false, |row| row.id)
        .unwrap()
        .unwrap();
    assert_eq!(last.records, [tail.id]);
    assert!(last.next.is_none());
    assert_eq!(repo.history_read_counts(), (1, 1_002));
}

#[test]
fn test_history_refill_returns_only_complete_ordered_windows_of_the_requested_version() {
    let (_dir, repo) = create_test_repo();
    let ids: Vec<_> = (0..70)
        .map(|i| save_text_at(&repo, format!("id {i}"), i).id)
        .collect();
    let version = repo.history_version();
    let read = || {
        repo.history_rows_by_id(version, &ids, || false, |row| row.id)
            .unwrap()
    };
    assert_eq!(read().unwrap(), ids);
    assert_eq!(repo.history_read_counts(), (0, 70));
    assert!(
        repo.history_rows_by_id(version, &[ids[0], 0], || false, |row| row.id)
            .unwrap()
            .is_none()
    );
    assert!(
        repo.history_rows_by_id(version, &ids, || true, |row| row.id)
            .unwrap()
            .is_none()
    );
    let mixed = repo
        .history_rows_by_id(
            version,
            &ids,
            || false,
            |row| {
                if row.id == ids[1] {
                    repo.toggle_pin(ids[0]).unwrap();
                }
                row.id
            },
        )
        .unwrap();
    assert!(mixed.is_none());
    assert!(read().is_none());
}

#[test]
fn test_get_records_by_id_preserves_order_across_unrelated_writes_and_rejects_missing() {
    let (_dir, repo) = create_test_repo();
    let ids: Vec<_> = (0..6)
        .map(|i| save_text_at(&repo, format!("record {i}"), i).id)
        .collect();
    let requested = [ids[4], ids[1], ids[5], ids[0], ids[2]];
    let loaded = repo
        .get_records_by_id(&requested, || false)
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.iter().map(|row| row.id).collect::<Vec<_>>(),
        requested
    );

    // Unrelated writes increment history_version without affecting existing IDs.
    save_text_at(&repo, "unrelated newest", 100);
    repo.toggle_pin(ids[3]).unwrap();
    let reloaded = repo
        .get_records_by_id(&requested, || false)
        .unwrap()
        .unwrap();
    assert_eq!(
        reloaded
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["record 4", "record 1", "record 5", "record 0", "record 2"]
    );

    assert!(
        repo.get_records_by_id(&[ids[0], 0], || false)
            .unwrap()
            .is_none()
    );
    assert!(
        repo.get_records_by_id(&requested, || true)
            .unwrap()
            .is_none()
    );
}

#[test]
fn test_cached_history_page_reuses_known_rows_and_rejects_unknown_or_invalidated_versions() {
    let (_dir, repo) = create_test_repo();
    // Use even timestamps so non-tied insertions can land strictly between existing records.
    for i in 1_i64..=210 {
        save_text_at(&repo, format!("Record {i}"), i * 2);
    }
    let query = HistoryQuery::default();
    let original = pages(&repo, &query);
    let fav_page1 = original[0];
    let fav_page2 = original[HISTORY_PAGE_SIZE];
    repo.toggle_favorite(fav_page1).unwrap();
    repo.toggle_favorite(fav_page2).unwrap();
    let version = repo.history_version();
    let first_cursor = || {
        repo.history_page(&query, None, || false)
            .unwrap()
            .unwrap()
            .next
            .unwrap()
    };
    let stale = first_cursor();
    save_text_at(&repo, "newest", 500);
    let read_known = |cursor: &_| {
        repo.history_cached_page(version, cursor, |id| original.contains(&id).then_some(id))
            .unwrap()
    };
    assert!(read_known(&stale).is_none());
    let current = first_cursor();
    let counts = repo.history_read_counts();
    let page = read_known(&current).unwrap();
    assert_eq!(page.records, original[99..199]);
    assert_eq!(page.favorite_ids, HashSet::from([fav_page2]));
    assert_eq!(repo.history_read_counts(), counts);
    let tail = repo
        .history_page(&query, page.next.as_ref(), || false)
        .unwrap()
        .unwrap();
    assert!(
        tail.records
            .iter()
            .map(|r| r.id)
            .eq(original[199..].iter().copied())
    );
    assert!(tail.favorite_ids.is_empty());

    // Non-tied unknown record inside page 2: rejected only because lookup returns None.
    let unknown = save_text_at(&repo, "unknown-in-page-2", 111);
    let with_unknown = first_cursor();
    assert!(
        repo.history_cached_page(version, &with_unknown, Some)
            .unwrap()
            .is_some()
    );
    assert!(read_known(&with_unknown).is_none());

    // Deleting bumps history_reuse_floor, rejecting reuse even when every ID is known.
    repo.delete(unknown.id).unwrap();
    let after_delete = first_cursor();
    assert!(
        repo.history_cached_page(version, &after_delete, Some)
            .unwrap()
            .is_none()
    );
}

#[rstest::rstest]
#[case::within_page(55)]
#[case::across_page_boundary(11)]
fn test_cached_history_page_rejects_tie_within_page_and_across_boundary(#[case] tie_seconds: i64) {
    let (_dir, repo) = create_test_repo();
    save_numbered_records(&repo, 210);
    let query = HistoryQuery::default();
    let version = repo.history_version();
    let first_cursor = || {
        let first = repo.history_page(&query, None, || false).unwrap().unwrap();
        assert_eq!(first.records.len(), HISTORY_PAGE_SIZE);
        first.next.unwrap()
    };

    assert!(
        repo.history_cached_page(version, &first_cursor(), Some)
            .unwrap()
            .is_some()
    );

    save_text_at(&repo, "tie", tie_seconds);
    assert!(
        repo.history_cached_page(version, &first_cursor(), Some)
            .unwrap()
            .is_none()
    );
}

#[test]
fn test_history_matches_id_checks_query_favorites_missing_and_images() {
    let (_dir, repo) = create_test_repo();
    let hello = save_text_at(&repo, "Hello world", 1);
    let other = save_text_at(&repo, "Goodbye", 2);
    let image = repo
        .save_at("photo.png".into(), ContentType::Image, capture_time(3))
        .unwrap();
    let corrupt = save_text_at(&repo, "corrupt", 4);
    repo.records
        .insert(&corrupt.id.to_be_bytes(), &[0xff])
        .unwrap();
    repo.toggle_favorite(hello.id).unwrap();

    let text_query = HistoryQuery::new(
        "hello".into(),
        ContentFilter::All,
        SearchOptions::default(),
        false,
    );
    assert!(repo.history_matches_id(&text_query, hello.id).unwrap());
    assert!(!repo.history_matches_id(&text_query, other.id).unwrap());
    assert!(!repo.history_matches_id(&text_query, 999_999).unwrap());
    assert!(!repo.history_matches_id(&text_query, image.id).unwrap());
    assert!(!repo.history_matches_id(&text_query, corrupt.id).unwrap());

    let favorites_query = HistoryQuery::new(
        String::new(),
        ContentFilter::All,
        SearchOptions::default(),
        true,
    );
    assert!(repo.history_matches_id(&favorites_query, hello.id).unwrap());
    assert!(!repo.history_matches_id(&favorites_query, other.id).unwrap());
    assert!(!repo.history_matches_id(&favorites_query, 999_999).unwrap());

    let image_filter_query = HistoryQuery::new(
        "ignored".into(),
        ContentFilter::Image,
        SearchOptions::default(),
        false,
    );
    assert!(
        repo.history_matches_id(&image_filter_query, image.id)
            .unwrap()
    );
    assert!(
        repo.history_matches_id(&HistoryQuery::default(), image.id)
            .unwrap()
    );

    assert_eq!(repo.history_read_counts().0, 0);
}

#[test]
fn test_history_search_allows_writes_between_batches_and_discards_mixed_version() {
    let (_dir, repo) = create_test_repo();
    save_numbered_records(&repo, 235);
    let calls = std::cell::Cell::new(0);
    let query = HistoryQuery::new(
        "absent".into(),
        ContentFilter::All,
        SearchOptions::default(),
        false,
    );
    let result = repo
        .history_page(&query, None, || {
            calls.set(calls.get() + 1);
            if calls.get() == 3 {
                save_text_at(&repo, "absent", 0);
            }
            false
        })
        .unwrap();
    assert!(result.is_none());
    assert_eq!(pages(&repo, &query).len(), 1);
}
