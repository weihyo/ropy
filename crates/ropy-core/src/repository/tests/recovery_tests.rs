use crate::repository::{
    ClipboardRepository,
    backend::{KvTree, StorageBackend, TIME_INDEX_TREE, memory::MemoryBackend},
};

#[rstest::rstest]
#[case(None)]
#[case(Some(vec![0]))]
#[case(Some(4_u64.to_be_bytes().to_vec()))]
fn test_invalid_schema_preserves_history_and_sidecars(#[case] version: Option<Vec<u8>>) {
    use crate::repository::{assets::load_rich_text_html, backend::META_TREE};
    let dir = tempfile::tempdir().unwrap();
    let images = dir.path().join("images");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), images.clone()).unwrap();
    let record = repo
        .save_rich_text("kept".into(), Some("<b>kept</b>"), None)
        .unwrap();
    repo.toggle_favorite(record.id).unwrap();
    drop(repo);
    let meta = backend.open_tree(META_TREE).unwrap();
    if let Some(bytes) = &version {
        meta.insert(b"schema_version", bytes).unwrap();
    } else {
        meta.remove(b"schema_version").unwrap();
    }
    assert!(ClipboardRepository::from_backend(backend.clone(), images.clone()).is_err());
    assert_eq!(meta.get(b"schema_version").unwrap(), version);
    meta.insert(b"schema_version", &3_u64.to_be_bytes())
        .unwrap();
    let reopened = ClipboardRepository::from_backend(backend, images).unwrap();
    let restored = reopened.get_by_id(record.id).unwrap().unwrap();
    assert_eq!(restored.content, "kept");
    assert_eq!(reopened.favorite_ids().unwrap(), [record.id]);
    assert_eq!(
        load_rich_text_html(restored.rich_text_meta.as_ref().unwrap()).as_deref(),
        Some("<b>kept</b>")
    );
}

#[test]
fn test_display_record_read_failure_returns_error_and_preserves_history() {
    use crate::repository::backend::RECORDS_TREE;
    let dir = tempfile::tempdir().expect("fixture directory");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("repository");
    let record = repo.save_text("retained".into()).expect("save");
    repo.toggle_pin(record.id).expect("pin");
    backend
        .open_tree(RECORDS_TREE)
        .expect("tree")
        .fail_next_get();
    assert!(repo.get_display_snapshot(10).is_err());
    let (records, favorites) = repo
        .get_display_snapshot(10)
        .expect("recovery")
        .into_parts();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].content, "retained");
    assert_eq!(records[0].id, record.id);
    assert!(records[0].pinned);
    assert!(favorites.is_empty());
    assert_eq!(repo.count().expect("count"), 1);
}

#[rstest::rstest]
#[case(false)]
#[case(true)]
fn test_display_corrupt_record_fills_limit_with_readable_history(#[case] reopen: bool) {
    use crate::repository::{backend::RECORDS_TREE, test_helpers::save_text_at};
    let dir = tempfile::tempdir().expect("fixture directory");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("repository");
    let favorite = save_text_at(&repo, "favorite", -2);
    repo.toggle_favorite(favorite.id).expect("favorite");
    let pinned = save_text_at(&repo, "pinned", -1);
    repo.toggle_pin(pinned.id).expect("pin");
    let good = save_text_at(&repo, "retained", 1);
    let bad = save_text_at(&repo, "corrupt", 2);
    backend
        .open_tree(RECORDS_TREE)
        .expect("tree")
        .insert(&bad.id.to_be_bytes(), b"broken")
        .expect("corrupt payload");
    let repo = if reopen {
        drop(repo);
        ClipboardRepository::from_backend(backend, dir.path().join("images")).expect("reopen")
    } else {
        repo
    };
    let (records, favorites) = repo
        .get_display_snapshot(1)
        .expect("display readable records")
        .into_parts();
    assert_eq!(
        records.iter().map(|record| record.id).collect::<Vec<_>>(),
        [pinned.id, good.id, favorite.id]
    );
    assert_eq!(favorites, std::collections::HashSet::from([favorite.id]));
    assert_eq!(repo.count().expect("count"), 4);
}

#[rstest::rstest]
#[case::indexed(true)]
#[case::unindexed(false)]
fn test_retention_counts_only_readable_ordinary_records(
    #[case] indexed: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::repository::test_helpers::save_text_at;

    let dir = tempfile::tempdir()?;
    let database = dir.path().join("history.redb");
    let images = dir.path().join("images");
    let repo = ClipboardRepository::open(&database, images.clone())?;
    let good = save_text_at(&repo, "keep", 1);
    for time in [2, 3] {
        let id = if indexed {
            save_text_at(&repo, time.to_string(), time).id
        } else {
            u64::try_from(time)?
        };
        repo.records.insert(&id.to_be_bytes(), b"broken")?;
    }
    drop(repo);

    let repo = ClipboardRepository::open(&database, images)?;
    assert_eq!(repo.cleanup_old_records_if_needed(1)?, 0);
    assert_eq!(repo.get_display_records(1)?, [good]);
    let newest = save_text_at(&repo, "newest", 4);
    assert_eq!(repo.cleanup_old_records(1)?, 1);
    assert_eq!(repo.get_display_records(1)?, [newest]);
    assert_eq!(repo.count()?, 3);
    Ok(())
}

#[test]
fn test_save_failed_commit_preserves_record_and_index() {
    use crate::repository::{
        ContentType,
        backend::TIME_INDEX_LOOKUP_TREE,
        test_helpers::{capture_time, save_text_at},
    };
    let dir = tempfile::tempdir().expect("fixture directory");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("repository");
    let before = save_text_at(&repo, "same", 1);
    backend.fail_next_batch();
    assert!(
        repo.save_at("same".into(), ContentType::Text, capture_time(10))
            .is_err()
    );
    let after = repo.get_by_id(before.id).expect("query").expect("record");
    assert_eq!(after.created_at, before.created_at);
    assert_eq!(
        backend
            .open_tree(TIME_INDEX_LOOKUP_TREE)
            .expect("lookup")
            .get(&before.id.to_be_bytes())
            .expect("lookup get"),
        Some(before.created_at.timestamp_millis().to_be_bytes().to_vec())
    );
    assert_eq!(repo.get_display_records(10).expect("display").len(), 1);
}

#[test]
fn test_reopen_missing_index_repairs_existing_record() {
    let dir = tempfile::tempdir().expect("fixture directory");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("repository");
    let record = repo.save_text("retained".into()).expect("save");
    backend
        .open_tree(TIME_INDEX_TREE)
        .expect("tree")
        .clear()
        .expect("damage index");
    drop(repo);
    let reopened =
        ClipboardRepository::from_backend(backend, dir.path().join("images")).expect("reopen");
    assert_eq!(
        reopened
            .get_display_records(10)
            .expect("display")
            .first()
            .map(|r| r.id),
        Some(record.id)
    );
}

#[rstest::rstest]
#[case(0)]
#[case(1)]
#[case(2)]
#[case(3)]
#[case(4)]
fn test_redb_recopy_aborted_write_reopen_preserves_snapshot(#[case] fail_after: usize) {
    use crate::repository::{
        ContentType,
        backend::{TIME_INDEX_LOOKUP_TREE, redb::redb_backend_factory},
        test_helpers::{capture_time, save_text_at},
    };
    let dir = tempfile::tempdir().expect("fixture directory");
    let path = dir.path().join("fixture.redb");
    let repo = ClipboardRepository::init(&path, dir.path().join("images"), redb_backend_factory)
        .expect("repository");
    let record = save_text_at(&repo, "same", 1);
    repo.toggle_pin(record.id).expect("pin");
    repo.toggle_favorite(record.id).expect("favorite");
    let before = repo.get_by_id(record.id).expect("query").expect("record");
    repo.backend.fail_write_after(fail_after);
    assert!(
        repo.save_at("same".into(), ContentType::Text, capture_time(10))
            .is_err()
    );
    // Inspect before reopening so startup repair cannot conceal a failed transaction.
    assert_eq!(
        repo.get_by_id(record.id)
            .expect("query")
            .expect("record")
            .created_at,
        before.created_at
    );
    assert_eq!(
        repo.backend
            .open_tree(TIME_INDEX_LOOKUP_TREE)
            .expect("lookup")
            .get(&record.id.to_be_bytes())
            .expect("lookup get"),
        Some(before.created_at.timestamp_millis().to_be_bytes().to_vec())
    );
    assert_eq!(repo.get_display_records(0).expect("display").len(), 1);
    drop(repo);
    let reopened =
        ClipboardRepository::init(&path, dir.path().join("images"), redb_backend_factory)
            .expect("reopen");
    let after = reopened
        .get_display_records(0)
        .expect("display")
        .pop()
        .expect("record");
    assert_eq!(after.created_at, before.created_at);
    assert!(after.pinned);
    assert_eq!(reopened.favorite_ids().expect("favorites"), vec![record.id]);
}

#[rstest::rstest]
#[case(0)]
#[case(1)]
#[case(2)]
#[case(3)]
fn test_redb_new_record_aborted_write_leaves_no_record_or_index(#[case] fail_after: usize) {
    use crate::repository::backend::{TIME_INDEX_LOOKUP_TREE, redb::redb_backend_factory};
    let (dir, repo) = crate::repository::test_helpers::create_test_repo_with(redb_backend_factory);
    repo.backend.fail_write_after(fail_after);
    assert!(repo.save_text("new".into()).is_err());
    assert_eq!(repo.count().expect("count"), 0);
    for tree in [TIME_INDEX_TREE, TIME_INDEX_LOOKUP_TREE] {
        assert_eq!(
            repo.backend
                .open_tree(tree)
                .expect("tree")
                .len()
                .expect("count"),
            0
        );
    }
    drop(repo);
    let reopened = ClipboardRepository::init(
        &dir.path().join("test.db"),
        dir.path().join("images"),
        redb_backend_factory,
    )
    .expect("reopen");
    assert_eq!(reopened.count().expect("count"), 0);
}

#[test]
fn test_repository_concurrent_recopy_pin_delete_keeps_indexes_consistent() {
    use std::sync::{Arc, Barrier};

    use crate::repository::backend::{TIME_INDEX_LOOKUP_TREE, redb::redb_backend_factory};
    let (_dir, repo) = crate::repository::test_helpers::create_test_repo_with(redb_backend_factory);
    let repo = Arc::new(repo);
    let barrier = Arc::new(Barrier::new(2));
    for _ in 0..30 {
        let record = repo.save_text("same".into()).expect("save");
        let saver = {
            let repo = repo.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                repo.save_text("same".into()).expect("recopy");
            })
        };
        barrier.wait();
        repo.toggle_pin(record.id).expect("pin");
        saver.join().expect("saver");
        assert!(
            repo.get_by_id(record.id)
                .expect("query")
                .expect("record")
                .pinned
        );
        assert_eq!(repo.cleanup_old_records(0).expect("cleanup"), 0);
        let saver = {
            let repo = repo.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                repo.save_text("same".into()).expect("recopy during delete");
            })
        };
        barrier.wait();
        repo.delete(record.id).expect("delete");
        saver.join().expect("saver");
        let count = repo.count().expect("count");
        assert_eq!(repo.get_display_records(10).expect("display").len(), count);
        for tree in [TIME_INDEX_TREE, TIME_INDEX_LOOKUP_TREE] {
            assert_eq!(
                repo.backend
                    .open_tree(tree)
                    .expect("tree")
                    .len()
                    .expect("count"),
                count
            );
        }
        repo.delete(record.id).expect("reset fixture");
    }
}

#[test]
fn test_reopen_unreadable_record_preserves_other_history() {
    use crate::repository::backend::RECORDS_TREE;
    let dir = tempfile::tempdir().expect("fixture directory");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("repository");
    let record = repo.save_text("readable".into()).expect("save");
    backend
        .open_tree(RECORDS_TREE)
        .expect("tree")
        .insert(&99_u64.to_be_bytes(), b"broken")
        .expect("corrupt fixture");
    drop(repo);
    let reopened = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("reopen preserves readable history");
    assert_eq!(
        reopened.get_display_records(10).expect("display")[0].id,
        record.id
    );
    assert_eq!(
        backend
            .open_tree(RECORDS_TREE)
            .expect("tree")
            .get(&99_u64.to_be_bytes())
            .expect("query"),
        Some(b"broken".to_vec())
    );
}

#[test]
fn test_redb_reopen_legacy_time_index_preserves_history_and_repairs_chronology() {
    use crate::repository::{ContentType, assets::load_rich_text_html};

    let directory = tempfile::tempdir().expect("fixture directory");
    let database = directory.path().join("history.redb");
    let images = directory.path().join("images");
    let repo = ClipboardRepository::open(&database, images.clone()).expect("repository");
    let older = repo
        .save_rich_text_at(
            "old".into(),
            Some("<b>old</b>"),
            None,
            "1969-12-31T23:59:59+00:00".parse().expect("timestamp"),
        )
        .expect("old record");
    let newer = repo
        .save_at(
            "new".into(),
            ContentType::Text,
            "2023-11-14T22:13:20+00:00".parse().expect("timestamp"),
        )
        .expect("new record");
    let protected = repo
        .save_rich_text_at(
            "protected".into(),
            Some("<i>keep</i>"),
            None,
            "1969-12-31T23:59:58+00:00".parse().expect("timestamp"),
        )
        .expect("protected record");
    repo.toggle_pin(protected.id).expect("pin");
    repo.toggle_favorite(protected.id).expect("favorite");
    let protected = repo.get_by_id(protected.id).expect("read").expect("record");
    let expected = [older, newer, protected];
    let entries = repo.backend.open_tree(TIME_INDEX_TREE).expect("index");
    entries.clear().expect("replace with legacy index");
    for record in &expected {
        // Previous clients stored signed BE timestamps without flipping the sign bit.
        let key = [
            record.created_at.timestamp_millis().to_be_bytes(),
            record.id.to_be_bytes(),
        ]
        .concat();
        entries
            .insert(
                &key,
                &[u8::from(record.pinned), record.content_type.as_tag()],
            )
            .expect("legacy entry");
    }
    drop(entries);
    drop(repo);

    let reopened = ClipboardRepository::open(&database, images).expect("repair legacy index");
    for record in &expected {
        assert_eq!(
            reopened.get_by_id(record.id).expect("read").as_ref(),
            Some(record)
        );
    }
    assert_eq!(
        reopened.favorite_ids().expect("favorites"),
        vec![expected[2].id]
    );
    for (record, html) in [(&expected[0], "<b>old</b>"), (&expected[2], "<i>keep</i>")] {
        assert_eq!(
            record
                .rich_text_meta
                .as_ref()
                .and_then(load_rich_text_html)
                .as_deref(),
            Some(html)
        );
    }
    let displayed = reopened.get_display_records(1).expect("display");
    assert_eq!(
        displayed.iter().map(|record| record.id).collect::<Vec<_>>(),
        [expected[2].id, expected[1].id]
    );
    assert_eq!(reopened.cleanup_old_records(1).expect("cleanup"), 1);
    assert!(
        reopened
            .get_by_id(expected[0].id)
            .expect("old record")
            .is_none()
    );
    assert_eq!(
        reopened
            .get_by_id(expected[1].id)
            .expect("new record")
            .as_ref(),
        Some(&expected[1])
    );
    assert_eq!(
        expected[2]
            .rich_text_meta
            .as_ref()
            .and_then(load_rich_text_html)
            .as_deref(),
        Some("<i>keep</i>")
    );
}

#[test]
fn test_redb_reopen_inconsistent_indexes_repairs_without_losing_pin_or_favorite() {
    use crate::repository::{
        backend::{TIME_INDEX_LOOKUP_TREE, redb::redb_backend_factory},
        time_index::TimeIndex,
    };
    let (dir, repo) = crate::repository::test_helpers::create_test_repo_with(redb_backend_factory);
    let record = repo.save_text("retained".into()).expect("save");
    repo.toggle_pin(record.id).expect("pin");
    repo.toggle_favorite(record.id).expect("favorite");
    let entries = repo.backend.open_tree(TIME_INDEX_TREE).expect("index");
    entries.clear().expect("damage index");
    entries
        .insert(
            &TimeIndex::<crate::repository::backend::redb::RedbTree>::encode_key(1, 99),
            &[0, 0],
        )
        .expect("orphan index");
    repo.backend
        .open_tree(TIME_INDEX_LOOKUP_TREE)
        .expect("lookup")
        .insert(&record.id.to_be_bytes(), b"invalid timestamp")
        .expect("damage lookup");
    drop(entries);
    drop(repo);
    let reopened = ClipboardRepository::init(
        &dir.path().join("test.db"),
        dir.path().join("images"),
        redb_backend_factory,
    )
    .expect("reopen");
    let display = reopened.get_display_records(0).expect("display");
    assert_eq!(display.len(), 1);
    assert_eq!(display[0].id, record.id);
    assert!(display[0].pinned);
    assert_eq!(reopened.favorite_ids().expect("favorites"), vec![record.id]);
    for tree in [TIME_INDEX_TREE, TIME_INDEX_LOOKUP_TREE] {
        assert_eq!(
            reopened
                .backend
                .open_tree(tree)
                .expect("tree")
                .len()
                .expect("count"),
            1
        );
    }
}

#[test]
fn test_delete_lookup_read_failure_preserves_record_and_indexes() {
    use crate::repository::backend::TIME_INDEX_LOOKUP_TREE;
    let directory = tempfile::tempdir().unwrap();
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), directory.path().join("images"))
        .unwrap();
    let record = repo.save_text("keep".into()).unwrap();
    backend
        .open_tree(TIME_INDEX_LOOKUP_TREE)
        .unwrap()
        .fail_next_get();
    assert!(repo.delete(record.id).is_err());
    assert_eq!(repo.get_display_records(1).unwrap(), [record]);
}

#[rstest::rstest]
#[case(None)]
#[case(Some(b"broken".as_slice()))]
#[case(Some(b"12345678".as_slice()))]
fn test_delete_damaged_lookup_then_recopy_retains_newest(#[case] broken: Option<&[u8]>) {
    use crate::repository::{backend::TIME_INDEX_LOOKUP_TREE, test_helpers::save_text_at};
    let directory = tempfile::tempdir().unwrap();
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), directory.path().join("images"))
        .unwrap();
    let a = save_text_at(&repo, "A", 0);
    let lookup = backend.open_tree(TIME_INDEX_LOOKUP_TREE).unwrap();
    if let Some(bytes) = broken {
        lookup.insert(&a.id.to_be_bytes(), bytes).unwrap();
    } else {
        lookup.remove(&a.id.to_be_bytes()).unwrap();
    }
    assert!(repo.delete(a.id).unwrap());
    let b = save_text_at(&repo, "B", 1);
    let latest = save_text_at(&repo, "A", 2);
    assert_eq!(repo.get_display_records(3).unwrap(), [latest.clone(), b]);
    assert_eq!(repo.cleanup_old_records(1).unwrap(), 1);
    assert_eq!(repo.get_display_records(3).unwrap(), [latest]);
}

#[test]
fn test_delete_corrupt_record_removes_record_and_index_entries() {
    use crate::repository::{
        backend::{FAVORITES_TREE, RECORDS_TREE, TIME_INDEX_LOOKUP_TREE},
        test_helpers::save_text_at,
    };
    let dir = tempfile::tempdir().expect("fixture directory");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("repository");
    let record = save_text_at(&repo, "corrupt", 1);
    repo.toggle_favorite(record.id).expect("favorite");
    backend
        .open_tree(RECORDS_TREE)
        .expect("tree")
        .insert(&record.id.to_be_bytes(), b"broken")
        .expect("corrupt payload");

    assert!(repo.get_by_id(record.id).is_err());
    assert!(repo.delete(record.id).expect("delete corrupt record"));
    assert_eq!(repo.count().expect("count"), 0);
    for tree in [TIME_INDEX_TREE, TIME_INDEX_LOOKUP_TREE, FAVORITES_TREE] {
        assert_eq!(
            backend.open_tree(tree).expect("tree").len().expect("count"),
            0,
            "delete must clear {tree}"
        );
    }
    assert!(!repo.delete(record.id).expect("repeat delete"));
}

#[test]
fn test_delete_missing_record_clears_orphan_index_entries() {
    use crate::repository::{
        backend::{RECORDS_TREE, TIME_INDEX_LOOKUP_TREE},
        test_helpers::save_text_at,
    };
    let dir = tempfile::tempdir().expect("fixture directory");
    let backend = MemoryBackend::new();
    let repo = ClipboardRepository::from_backend(backend.clone(), dir.path().join("images"))
        .expect("repository");
    let record = save_text_at(&repo, "orphaned", 1);
    backend
        .open_tree(RECORDS_TREE)
        .expect("tree")
        .remove(&record.id.to_be_bytes())
        .expect("drop payload");

    assert!(!repo.delete(record.id).expect("delete orphan"));
    for tree in [TIME_INDEX_TREE, TIME_INDEX_LOOKUP_TREE] {
        assert_eq!(
            backend.open_tree(tree).expect("tree").len().expect("count"),
            0,
            "delete must clear {tree}"
        );
    }
}

#[test]
fn test_schema_v2_reopen_clears_legacy_history_and_upgrades_version() {
    use std::path::Path;

    use crate::repository::{
        assets::{PendingImage, load_rich_text_html, thumb_path_for},
        backend::{META_TREE, TIME_INDEX_LOOKUP_TREE, redb::redb_backend_factory},
    };

    let dir = tempfile::tempdir().expect("fixture directory");
    let db_path = dir.path().join("legacy.redb");
    let images_dir = dir.path().join("images");
    let repo = ClipboardRepository::init(&db_path, images_dir.clone(), redb_backend_factory)
        .expect("open v3 repo");
    let rich = repo
        .save_rich_text("legacy rich".into(), Some("<b>legacy</b>"), None)
        .expect("save rich");
    let image = repo
        .save_pending_image(
            PendingImage::encode(&image::DynamicImage::new_rgba8(2, 2), 77, repo.images_dir())
                .expect("encode image"),
        )
        .expect("save image");
    repo.toggle_pin(rich.id).expect("pin");
    repo.toggle_favorite(rich.id).expect("favorite");
    repo.backend
        .open_tree(META_TREE)
        .expect("meta tree")
        .insert(b"schema_version", &2_u64.to_be_bytes())
        .expect("downgrade schema_version to v2");
    let rich_meta = rich.rich_text_meta.expect("rich meta");
    let image_path = Path::new(&image.content);
    let thumb_path = thumb_path_for(image_path);
    drop(repo);

    let reopened = ClipboardRepository::init(&db_path, images_dir, redb_backend_factory)
        .expect("migrate v2 to v3");
    assert_eq!(reopened.count().expect("count"), 0);
    assert_eq!(
        reopened.favorite_ids().expect("favorites"),
        Vec::<u64>::new()
    );
    assert_eq!(reopened.get_display_records(10).expect("display"), []);
    assert!(load_rich_text_html(&rich_meta).is_none());
    assert!(!image_path.exists());
    assert!(!thumb_path.exists());
    assert_eq!(
        reopened
            .backend
            .open_tree(META_TREE)
            .expect("meta tree")
            .get(b"schema_version")
            .expect("read schema_version"),
        Some(3_u64.to_be_bytes().to_vec())
    );
    for tree in [TIME_INDEX_TREE, TIME_INDEX_LOOKUP_TREE] {
        assert_eq!(
            reopened
                .backend
                .open_tree(tree)
                .expect("tree")
                .len()
                .expect("len"),
            0
        );
    }
}

#[test]
fn test_reopen_sweeps_orphaned_capture_directories_and_preserves_committed_images() {
    use std::path::Path;

    use crate::repository::{
        assets::{PendingImage, thumb_path_for},
        backend::redb::redb_backend_factory,
    };

    let dir = tempfile::tempdir().expect("fixture directory");
    let db_path = dir.path().join("history.redb");
    let images_dir = dir.path().join("images");
    let repo = ClipboardRepository::init(&db_path, images_dir.clone(), redb_backend_factory)
        .expect("open repo");
    let committed = repo
        .save_pending_image(
            PendingImage::encode(&image::DynamicImage::new_rgba8(2, 2), 88, repo.images_dir())
                .expect("encode image"),
        )
        .expect("save image");
    let orphan = images_dir.join(".capture-crashed");
    std::fs::create_dir_all(&orphan).expect("create orphan capture dir");
    std::fs::write(orphan.join("88.png"), b"partial").expect("write orphan payload");
    let unrelated_dir = images_dir.join("keep-dir");
    std::fs::create_dir_all(&unrelated_dir).expect("create unrelated dir");
    #[cfg(unix)]
    let (symlink_target, capture_link) = {
        let target = dir.path().join("external-target");
        let link = images_dir.join(".capture-link");
        std::fs::create_dir_all(&target).expect("create external target");
        std::fs::write(target.join("keep.txt"), b"safe").expect("write external file");
        std::os::unix::fs::symlink(&target, &link).expect("create capture symlink");
        (target, link)
    };
    drop(repo);

    let reopened =
        ClipboardRepository::init(&db_path, images_dir, redb_backend_factory).expect("reopen repo");
    assert!(!orphan.exists());
    assert!(unrelated_dir.is_dir());
    assert!(Path::new(&committed.content).is_file());
    assert!(thumb_path_for(Path::new(&committed.content)).is_file());
    assert!(
        reopened
            .get_by_id(committed.id)
            .expect("read committed")
            .is_some()
    );
    #[cfg(unix)]
    {
        assert!(symlink_target.join("keep.txt").is_file());
        assert!(capture_link.is_symlink());
    }
}

#[cfg(unix)]
#[test]
fn test_reopen_via_canonical_path_retains_symlink_sidecar_ownership() {
    use std::path::Path;

    use crate::repository::{
        assets::{PendingImage, load_rich_text_html, thumb_path_for},
        backend::redb::redb_backend_factory,
    };

    let dir = tempfile::tempdir().expect("fixture directory");
    let real_root = dir.path().join("real");
    let link_root = dir.path().join("link");
    std::fs::create_dir_all(&real_root).expect("create real root");
    std::os::unix::fs::symlink(&real_root, &link_root).expect("create root symlink");

    let link_db = link_root.join("history.redb");
    let link_images = link_root.join("images");
    let real_db = real_root.join("history.redb");
    let real_images = real_root.join("images");

    let repo =
        ClipboardRepository::init(&link_db, link_images, redb_backend_factory).expect("open link");
    let image = repo
        .save_pending_image(
            PendingImage::encode(&image::DynamicImage::new_rgba8(2, 2), 66, repo.images_dir())
                .expect("encode image"),
        )
        .expect("save image");
    let rich = repo
        .save_rich_text("formatted".into(), Some("<b>hi</b>"), None)
        .expect("save rich");
    let rich_meta = rich.rich_text_meta.expect("rich meta");
    let image_path = Path::new(&image.content);
    let thumb_path = thumb_path_for(image_path);
    drop(repo);

    let reopened =
        ClipboardRepository::init(&real_db, real_images, redb_backend_factory).expect("open real");
    let updated = reopened
        .save_pending_image(
            PendingImage::encode(
                &image::DynamicImage::new_rgba8(2, 2),
                66,
                reopened.images_dir(),
            )
            .expect("encode recopy"),
        )
        .expect("save recopy");
    assert_eq!(updated.id, image.id);

    reopened.clear().expect("clear via canonical path");
    assert!(!image_path.exists());
    assert!(!thumb_path.exists());
    assert!(load_rich_text_html(&rich_meta).is_none());
}
