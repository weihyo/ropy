#![expect(
    clippy::panic,
    clippy::expect_used,
    reason = "Board fixtures require a valid local time, an open board and matching copy request variants"
)]

use std::{assert_matches, collections::HashSet};

use chrono::{Local, TimeZone};
use gpui_kit::{Bounds, Pixels, point, px, size};
use rstest::rstest;

use super::{
    actions::horizontal_grid_target_index,
    clipboard_ops::{ConfirmFormat, build_copy_request_for_record, wait_for_clipboard_write},
    filtering::filter_and_sort_record_indices,
    grid_reveal_offset,
    search::{ContentFilter, SearchOptions},
    updater_ui::UpdateManager,
};
use crate::{
    clipboard::ClipboardWriteError,
    config::LayoutMode,
    repository::{ClipboardRecord, ContentType, RichTextMeta},
    updater::{
        errors::UpdateFailure,
        models::{ReleaseInfo, UpdateStatus},
    },
};

#[gpui_kit::test]
#[expect(
    clippy::future_not_send,
    reason = "GPUI test contexts stay on the UI thread"
)]
async fn test_wait_for_clipboard_write_when_writer_succeeds_returns_true(
    cx: &gpui_kit::TestAppContext,
) {
    let (tx, rx) = async_channel::bounded(1);
    assert!(tx.try_send(Ok(())).is_ok());

    assert!(wait_for_clipboard_write(&rx, &cx.background_executor).await);
}

#[gpui_kit::test]
#[expect(
    clippy::future_not_send,
    reason = "GPUI test contexts stay on the UI thread"
)]
async fn test_wait_for_clipboard_write_when_writer_fails_returns_false(
    cx: &gpui_kit::TestAppContext,
) {
    let (tx, rx) = async_channel::bounded(1);
    assert!(
        tx.try_send(Err(ClipboardWriteError::Clipboard(
            "injected failure".to_string(),
        )))
        .is_ok()
    );

    assert!(!wait_for_clipboard_write(&rx, &cx.background_executor).await);
}

fn test_datetime(hour: u32) -> chrono::DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 3, 31, hour, 0, 0)
        .single()
        .unwrap_or_else(|| panic!("invalid local datetime for test hour {hour}"))
}

fn test_record(
    id: u64,
    content: &str,
    content_type: ContentType,
    pinned: bool,
    created_at: chrono::DateTime<Local>,
) -> ClipboardRecord {
    ClipboardRecord::new(id, content.to_string(), created_at, content_type).pinned(pinned)
}

fn test_release(version: &str) -> ReleaseInfo {
    ReleaseInfo {
        version: version.into(),
        release_notes: String::new(),
        download_url: "https://example.invalid/archive".into(),
        checksum_url: String::new(),
        asset_size: 0,
    }
}

#[test]
fn test_update_manager_begin_check_ignores_duplicate_in_flight_request() {
    let mut manager = UpdateManager::new();

    assert!(manager.begin_check());
    assert_matches!(manager.status, UpdateStatus::Checking);
    assert!(!manager.begin_check());
}

#[rstest]
#[case(UpdateStatus::Available(test_release("2.0.0")))]
#[case(UpdateStatus::UpToDate)]
#[case(UpdateStatus::RolledBack)]
#[case(UpdateStatus::Error(UpdateFailure::Network))]
#[case(UpdateStatus::Error(UpdateFailure::Installation))]
fn test_update_manager_recoverable_state_begins_check_and_clears_stale_release(
    #[case] status: UpdateStatus,
) {
    let mut manager = UpdateManager::new();
    manager.status = status;
    manager.release = Some(test_release("1.9.0"));

    assert!(manager.begin_check());
    assert_eq!(manager.status, UpdateStatus::Checking);
    assert!(manager.release.is_none());
}

#[rstest]
#[case(UpdateStatus::Downloading(0.5))]
#[case(UpdateStatus::Verifying)]
#[case(UpdateStatus::Extracting)]
#[case(UpdateStatus::Staging)]
#[case(UpdateStatus::ReadyToRestart)]
#[case(UpdateStatus::Restarting)]
#[case(UpdateStatus::Error(UpdateFailure::Restart))]
fn test_update_manager_busy_or_staged_rejects_check_without_losing_state(
    #[case] status: UpdateStatus,
) {
    let mut manager = UpdateManager::new();
    manager.status = status.clone();
    assert!(!manager.begin_check());
    assert_eq!(manager.status, status);
}

#[test]
fn test_horizontal_grid_target_index_moves_to_nearest_card_in_adjacent_column() {
    let item_bounds = vec![
        test_bounds(0.0, 0.0, 100.0, 120.0),
        test_bounds(108.0, 0.0, 100.0, 80.0),
        test_bounds(0.0, 128.0, 100.0, 100.0),
        test_bounds(108.0, 88.0, 100.0, 120.0),
    ];

    assert_eq!(
        horizontal_grid_target_index(0, &item_bounds, true, LayoutMode::Grid),
        Some(1)
    );
    assert_eq!(
        horizontal_grid_target_index(2, &item_bounds, true, LayoutMode::Grid),
        Some(3)
    );
    assert_eq!(
        horizontal_grid_target_index(3, &item_bounds, false, LayoutMode::Grid),
        Some(2)
    );
}

#[test]
fn test_horizontal_grid_target_index_respects_missing_column_and_list_mode() {
    let single_column_bounds = vec![
        test_bounds(0.0, 0.0, 100.0, 120.0),
        test_bounds(0.0, 128.0, 100.0, 100.0),
    ];

    assert_eq!(
        horizontal_grid_target_index(0, &single_column_bounds, true, LayoutMode::Grid),
        None
    );
    assert_eq!(
        horizontal_grid_target_index(0, &single_column_bounds, true, LayoutMode::List),
        None
    );
}

fn test_bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

#[rstest]
#[case::visible_unchanged(test_bounds(0.0, 80.0, 100.0, 120.0), (0.0, 0.0), None)]
#[case::visible_with_non_zero_offset(test_bounds(60.0, 260.0, 100.0, 120.0), (-40.0, -200.0), None)]
#[case::scrolls_down_for_bottom_edge(test_bounds(0.0, 420.0, 100.0, 120.0), (0.0, 0.0), Some((0.0, -240.0)))]
#[case::scrolls_up_for_top_edge(test_bounds(0.0, 80.0, 100.0, 120.0), (0.0, -200.0), Some((0.0, -80.0)))]
#[case::scrolls_left_for_right_edge(test_bounds(260.0, 40.0, 100.0, 120.0), (0.0, 0.0), Some((-140.0, 0.0)))]
#[case::scrolls_right_for_left_edge(test_bounds(60.0, 260.0, 100.0, 120.0), (-150.0, -200.0), Some((-60.0, -200.0)))]
#[case::scrolls_both_axes_from_non_zero_offset(test_bounds(40.0, 500.0, 100.0, 120.0), (-120.0, -100.0), Some((-40.0, -320.0)))]
fn test_grid_reveal_offset_adjusts_only_out_of_view_axes(
    #[case] item: Bounds<Pixels>,
    #[case] current_offset: (f32, f32),
    #[case] expected: Option<(f32, f32)>,
) {
    let viewport = test_bounds(0.0, 0.0, 220.0, 300.0);

    let next_offset = grid_reveal_offset(
        viewport,
        item,
        point(px(current_offset.0), px(current_offset.1)),
    );

    assert_eq!(next_offset, expected.map(|(x, y)| point(px(x), px(y))));
}

#[test]
fn test_surface_with_opacity_scales_alpha() {
    let color = gpui_kit::hsla(0.4, 0.5, 0.6, 1.0);
    let faded = crate::gui::surface_with_opacity(color, 65);

    assert!((faded.a - 0.65).abs() < 0.000_1);
    assert!((faded.h - color.h).abs() < f32::EPSILON);
    assert!((faded.s - color.s).abs() < f32::EPSILON);
    assert!((faded.l - color.l).abs() < f32::EPSILON);
}

#[test]
fn test_filter_and_sort_record_indices_display_order_returns_sorted_indices() {
    let records = vec![
        test_record(1, "alpha", ContentType::Text, false, test_datetime(9)),
        test_record(2, "beta", ContentType::Text, true, test_datetime(8)),
        test_record(3, "alphabet", ContentType::Text, true, test_datetime(10)),
        test_record(4, "gamma", ContentType::Image, false, test_datetime(11)),
    ];

    let indices = filter_and_sort_record_indices(
        &records,
        "alp",
        ContentFilter::All,
        SearchOptions::default(),
        &HashSet::new(),
        false,
    );

    assert_eq!(indices, vec![2, 0]);
}

#[test]
fn test_filter_and_sort_record_indices_image_filter_ignores_query() {
    let records = vec![
        test_record(1, "hello", ContentType::Text, false, test_datetime(9)),
        test_record(2, "image-a", ContentType::Image, false, test_datetime(8)),
        test_record(3, "image-b", ContentType::Image, true, test_datetime(10)),
    ];

    let indices = filter_and_sort_record_indices(
        &records,
        "hello",
        ContentFilter::Image,
        SearchOptions::default(),
        &HashSet::new(),
        false,
    );

    assert_eq!(indices, vec![2, 1]);
}

#[test]
fn test_filter_and_sort_record_indices_files_filter_matches_file_records() {
    let records = vec![
        test_record(
            1,
            "[\"/tmp/notes.txt\"]",
            ContentType::FilePath,
            false,
            test_datetime(9),
        ),
        test_record(2, "hello", ContentType::Text, false, test_datetime(8)),
        test_record(
            3,
            "[\"/tmp/archive.zip\"]",
            ContentType::FilePath,
            true,
            test_datetime(10),
        ),
    ];

    let indices = filter_and_sort_record_indices(
        &records,
        "",
        ContentFilter::Files,
        SearchOptions::default(),
        &HashSet::new(),
        false,
    );

    assert_eq!(indices, vec![2, 0]);
}

#[test]
fn test_build_copy_request_for_record_when_file_payload_is_json_returns_files_request() {
    let (completion_tx, completion_rx) = async_channel::bounded(1);
    let record = test_record(
        5,
        "[\"/tmp/alpha.txt\",\"/tmp/beta.txt\"]",
        ContentType::FilePath,
        false,
        test_datetime(9),
    );
    let request = build_copy_request_for_record(&record, ConfirmFormat::Default, completion_tx);

    match request {
        Some(crate::clipboard::CopyRequest::Files { paths, completion }) => {
            assert_eq!(paths, vec!["/tmp/alpha.txt", "/tmp/beta.txt"]);
            assert!(completion.try_send(Ok(())).is_ok());
            assert!(completion_rx.try_recv().is_ok());
        }
        _ => panic!("expected files copy request"),
    }
}

#[test]
fn test_build_copy_request_for_record_when_file_payload_is_legacy_string_returns_single_file() {
    let (completion_tx, completion_rx) = async_channel::bounded(1);
    let record = test_record(
        6,
        "/tmp/legacy.txt",
        ContentType::FilePath,
        false,
        test_datetime(10),
    );
    let request = build_copy_request_for_record(&record, ConfirmFormat::Default, completion_tx);

    match request {
        Some(crate::clipboard::CopyRequest::Files { paths, completion }) => {
            assert_eq!(paths, vec!["/tmp/legacy.txt"]);
            assert!(completion.try_send(Ok(())).is_ok());
            assert!(completion_rx.try_recv().is_ok());
        }
        _ => panic!("expected files copy request"),
    }
}

#[test]
fn test_build_copy_request_for_record_when_file_payload_is_empty_returns_none() {
    let (completion_tx, _completion_rx) = async_channel::bounded(1);
    let record = test_record(7, "[]", ContentType::FilePath, false, test_datetime(10));

    assert!(
        build_copy_request_for_record(&record, ConfirmFormat::Default, completion_tx).is_none()
    );
}

#[test]
fn test_build_copy_request_for_record_when_rich_text_loads_sidecars_and_plain_mode_strips_them() {
    let dir = tempfile::tempdir().expect("tempdir");
    let html_path = dir.path().join("snippet.html");
    let rtf_path = dir.path().join("snippet.rtf");
    std::fs::write(&html_path, "<p>Formatted text</p>").expect("write html sidecar");
    std::fs::write(&rtf_path, "{\\rtf1 Formatted text}").expect("write rtf sidecar");

    let record = test_record(
        8,
        "Formatted text",
        ContentType::RichText,
        false,
        test_datetime(11),
    )
    .with_rich_text_meta(Some(RichTextMeta::new(
        Some(html_path.to_string_lossy().into_owned()),
        Some(rtf_path.to_string_lossy().into_owned()),
    )));

    let (default_tx, default_rx) = async_channel::bounded(1);
    match build_copy_request_for_record(&record, ConfirmFormat::Default, default_tx) {
        Some(crate::clipboard::CopyRequest::RichText {
            plain_text,
            html,
            rtf,
            completion,
        }) => {
            assert_eq!(plain_text, "Formatted text");
            assert_eq!(html.as_deref(), Some("<p>Formatted text</p>"));
            assert_eq!(rtf.as_deref(), Some("{\\rtf1 Formatted text}"));
            assert!(completion.try_send(Ok(())).is_ok());
            assert!(default_rx.try_recv().is_ok());
        }
        _ => panic!("expected rich text copy request"),
    }

    let (plain_tx, plain_rx) = async_channel::bounded(1);
    match build_copy_request_for_record(&record, ConfirmFormat::PlainText, plain_tx) {
        Some(crate::clipboard::CopyRequest::Text { text, completion }) => {
            assert_eq!(text, "Formatted text");
            assert!(completion.try_send(Ok(())).is_ok());
            assert!(plain_rx.try_recv().is_ok());
        }
        _ => panic!("expected plain text copy request"),
    }
}
