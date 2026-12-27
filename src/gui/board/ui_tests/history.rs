use super::*;

mod refresh;
mod window;
mod workload;
use crate::{config::LayoutMode, repository::ContentType};
use gpui_kit::{ScrollDelta, point, px, size, test::TestEventExt};

struct HistoryFixture {
    handle: AnyWindowHandle,
    board: Entity<RopyBoard>,
    copies: async_channel::Receiver<CopyRequest>,
    repo: Arc<ClipboardRepository>,
    ids: Vec<u64>,
    _dir: tempfile::TempDir,
}

fn long_text() -> String {
    format!("  {}end", "内容".repeat(500))
}

fn fixture(cx: &mut TestAppContext, layout: LayoutMode) -> HistoryFixture {
    fixture_with_size(cx, layout, 235)
}

fn fixture_with_size(cx: &mut TestAppContext, layout: LayoutMode, count: i64) -> HistoryFixture {
    fixture_with_text(cx, layout, count, |i| format!("history {i}"))
}

fn fixture_with_text(
    cx: &mut TestAppContext,
    layout: LayoutMode,
    count: i64,
    text_at: impl Fn(i64) -> String,
) -> HistoryFixture {
    let dir = tempfile::tempdir().unwrap();
    let mut repo =
        ClipboardRepository::open(&dir.path().join("history.redb"), dir.path().join("images"))
            .unwrap();
    let start = chrono::DateTime::from_timestamp(1_700_000_000, 0)
        .unwrap()
        .with_timezone(&chrono::Local);
    let mut ids = Vec::new();
    repo.seed_history_fixture((0..count).map(|i| {
        let time = start - chrono::Duration::seconds(i);
        let (text, kind) = match i {
            100 => (long_text(), ContentType::Text),
            101 => (
                crate::repository::serialize_file_paths(&["/a".into(), "/b".into(), "/c".into()])
                    .unwrap(),
                ContentType::FilePath,
            ),
            229 => ("timeout".into(), ContentType::Text),
            _ => (text_at(i), ContentType::Text),
        };
        let id = crate::repository::content_hash(&text, &kind);
        ids.push(id);
        ClipboardRecord::new(id, text, time, kind)
    }))
    .unwrap();
    let repo = Arc::new(repo);
    let mut settings = Settings::default();
    settings.storage.max_storage_records = 500.max(usize::try_from(count).unwrap());
    settings.layout.mode = layout;
    settings.preview.space_preview_enabled = true;
    settings.preview.hover_preview_enabled = false;
    let (handle, board, copies) = open_board_with_settings(cx, vec![], settings.clone());
    cx.simulate_window_resize(handle, size(px(440.), px(550.)));
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            settings,
            Some(dir.path().join("config.toml")),
        ));
        cx.set_global(GlobalRepository::new(Some(repo.clone())));
        board.update(cx, |board, cx| board.refresh_records_from_repository(cx));
    });
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(board.read(cx).filtered_record_len(), 100);
        assert_eq!(repo.history_read_counts(), (1, 100));
    })
    .unwrap();
    HistoryFixture {
        handle,
        board,
        copies,
        repo,
        ids,
        _dir: dir,
    }
}

#[gpui_kit::test]
fn test_history_favorite_keeps_rows_in_place_during_write(cx: &mut TestAppContext) {
    let f = fixture(cx, LayoutMode::List);
    let id = f.ids[1];
    let before = cx
        .update_window(f.handle, |_, window, cx| {
            let before = window.find(("record", id)).bounds();
            window.click(("favorite-btn", id), cx);
            assert!(f.board.read(cx).is_history_mutation_running());
            assert_eq!(window.find(("record", id)).bounds(), before);
            assert_ne!(
                window.find(("favorite-btn", f.ids[0])).disabled(),
                Some(true)
            );
            before
        })
        .unwrap();
    cx.run_until_parked();
    // A completed write must not leave a delayed progress update behind.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!f.board.read(cx).is_history_mutation_running());
        assert_eq!(window.find(("favorite-btn", id)).checked(), Some(true));
        assert_eq!(window.find(("record", id)).bounds(), before);
        assert!(f.copies.is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_failed_refresh_preserves_favorite_delete_confirmation(cx: &mut TestAppContext) {
    assert_delete_protected_after_failed_refresh(cx, "favorite-btn");
}

#[gpui_kit::test]
fn test_history_failed_refresh_preserves_pin_delete_confirmation(cx: &mut TestAppContext) {
    assert_delete_protected_after_failed_refresh(cx, "pin-btn");
}

fn assert_delete_protected_after_failed_refresh(cx: &mut TestAppContext, button: &'static str) {
    let f = fixture(cx, LayoutMode::List);
    let id = f.ids[0];
    f.repo.fail_next_history_read();
    cx.update_window(f.handle, |_, window, cx| window.click((button, id), cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(f.board.read(cx).history.failed());
        assert_eq!(window.find((button, id)).checked(), Some(true));
        window.press("d", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(f.board.read(cx).ui_state.delete_confirm_visible()));
    assert!(f.repo.get_by_id(id).unwrap().is_some());
}

#[gpui_kit::test]
fn test_history_slow_toggle_shows_progress_in_place(cx: &mut TestAppContext) {
    use crate::gui::board::record_ops::{HistoryMutation, HistoryMutationState};

    let f = fixture(cx, LayoutMode::Grid);
    let id = f.ids[1];
    let before = cx
        .update_window(f.handle, |_, window, cx| {
            // Start the UI transition without a storage completion racing the test clock.
            f.board.update(cx, |board, cx| {
                board.history_mutation =
                    HistoryMutationState::start(HistoryMutation::TogglePin(id), cx);
            });
            window.find(("record", id)).bounds()
        })
        .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        let button = window.find(("pin-btn", id));
        assert_eq!(button.disabled(), Some(true));
        assert_eq!(
            button.description(),
            Some(t!("history_operation_pending", locale = "en").as_ref())
        );
        assert_eq!(window.find(("record", id)).bounds(), before);
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_alt_f_filters_after_favoriting_and_in_search(cx: &mut TestAppContext) {
    let f = fixture(cx, LayoutMode::Grid);
    let id = f.ids[1];
    cx.update_window(f.handle, |_, window, cx| {
        window.click(("favorite-btn", id), cx);
        window.press("alt-f", cx);
        assert_eq!(window.find("filter-favorites-btn").checked(), Some(true));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(f.board.read(cx).filtered_record_len(), 1);
        assert!(window.find(("record", id)).visible());
        window.press("/", cx);
        window.input("history", cx);
        // Option+F can carry a printable character on macOS.
        window.press("alt-f->ƒ", cx);
        assert_eq!(window.find("filter-favorites-btn").checked(), Some(false));
        assert_eq!(f.board.read(cx).search_input.read(cx).value(), "history");
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(f.board.read(cx).filtered_record_id_at(0), Some(f.ids[0])));
}

#[gpui_kit::test]
fn test_history_search_reaches_last_page_and_discards_superseded_queries(cx: &mut TestAppContext) {
    let HistoryFixture {
        handle,
        board,
        copies,
        repo,
        ids,
        _dir,
    } = fixture(cx, LayoutMode::List);
    cx.update_window(handle, |_, window, cx| {
        window.press("/", cx);
        window.input("history", cx);
        window.press("secondary-a", cx);
        window.input("timeout", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(board.read(cx).filtered_record_len(), 1);
        assert!(window.find(("record", ids[229])).visible());
        assert_eq!(repo.history_read_counts(), (1, 335));
        window.press("escape", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(board.read(cx).filtered_record_id_at(0), Some(ids[0]));
        window.click("filter-image-btn", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(copies.is_empty());
    cx.update(|cx| assert_eq!(board.read(cx).filtered_record_len(), 0));
}

#[gpui_kit::test]
fn test_history_key_repeat_advances_once_and_copy_and_preview_use_originals(
    cx: &mut TestAppContext,
) {
    let HistoryFixture {
        handle,
        board,
        copies,
        repo,
        ids,
        _dir,
    } = fixture(cx, LayoutMode::List);
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, _| board.selected_index = 98);
        for key in ["j", "down", "down", "j"] {
            window.press(key, cx);
        }
        assert_eq!(board.read(cx).selected_index, 99);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(board.read(cx).selected_index, 100);
        assert_eq!(repo.history_read_counts(), (1, 200));
        assert!(window.find(("record", ids[100])).visible());
        assert!(
            crate::utils::read_or_recover(&board.read(cx).records)[100]
                .content
                .len()
                < long_text().len()
        );
    })
    .unwrap();
    for (ix, line, expected) in [(100, 0_usize, long_text()), (101, 2, "/c".into())] {
        cx.update_window(handle, |_, window, cx| {
            if ix == 101 {
                window.press("down", cx);
            }
            window.key_down("space", false, cx);
        })
        .unwrap();
        cx.run_until_parked();
        let preview = cx.windows().into_iter().find(|w| *w != handle).unwrap();
        cx.update_window(preview, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find(("preview-line", line)).label(),
                Some(expected.as_str())
            );
            window.key_up("space", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let completion = match copies.try_recv().unwrap() {
            CopyRequest::Text { text, completion } => {
                assert_eq!(ix, 100);
                assert_eq!(text, long_text());
                completion
            }
            CopyRequest::Files { paths, completion } => {
                assert_eq!(ix, 101);
                assert_eq!(paths, ["/a", "/b", "/c"]);
                completion
            }
            _ => unreachable!(),
        };
        completion.try_send(Ok(())).unwrap();
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn test_history_first_page_failure_cannot_confirm_the_previous_query(cx: &mut TestAppContext) {
    let HistoryFixture {
        handle,
        board,
        repo,
        copies,
        ids,
        _dir,
    } = fixture(cx, LayoutMode::List);
    repo.fail_next_history_read();
    cx.update_window(handle, |_, window, cx| {
        window.press("/", cx);
        window.input("timeout", cx);
        window.press("enter", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(board.read(cx).filtered_record_len(), 0);
        assert!(window.find("history-page-error").visible());
        assert!(copies.is_empty());
        window.click("history-retry", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(board.read(cx).filtered_record_id_at(0), Some(ids[229])));
}

#[gpui_kit::test]
fn test_history_confirmation_does_not_copy_a_replacement_row(cx: &mut TestAppContext) {
    let HistoryFixture {
        handle,
        board,
        repo,
        copies,
        ids,
        _dir,
    } = fixture(cx, LayoutMode::List);
    repo.delete(ids[0]).unwrap();
    cx.update_window(handle, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert!(copies.is_empty());
    cx.update(|cx| assert_eq!(board.read(cx).filtered_record_id_at(0), Some(ids[1])));
}

#[gpui_kit::test]
fn test_history_continuation_failure_waits_for_keyboard_retry(cx: &mut TestAppContext) {
    let HistoryFixture {
        handle,
        board,
        repo,
        ids,
        copies,
        _dir,
    } = fixture(cx, LayoutMode::Grid);
    repo.fail_next_history_read();
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, _| board.selected_index = 98);
        window.press("down", cx);
        window.press("j", cx);
        window.press("k", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("history-page-error").visible());
        assert_eq!(board.read(cx).filtered_record_len(), 100);
        assert_eq!(board.read(cx).filtered_record_id_at(98), Some(ids[98]));
        window.press("shift-tab", cx);
        assert_eq!(window.find("history-retry").focused(), Some(true));
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("history-page-error").is_none());
        assert_eq!(board.read(cx).filtered_record_len(), 200);
        assert_eq!(board.read(cx).selected_index, 98);
        assert_eq!(board.read(cx).filtered_record_id_at(100), Some(ids[100]));
        assert!(copies.is_empty());
        assert_eq!(repo.history_read_counts(), (1, 201));
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_wheel_pages_both_layouts_without_reloading_previous_rows(cx: &mut TestAppContext) {
    for (layout, target) in [
        (LayoutMode::List, "records-list"),
        (LayoutMode::Grid, "records-grid-scroll"),
    ] {
        let HistoryFixture {
            handle,
            board,
            repo,
            ids,
            _dir,
            ..
        } = fixture(cx, layout);
        for total in [200, 235] {
            cx.update_window(handle, |_, window, cx| {
                for _ in 0..32 {
                    window.scroll(target, ScrollDelta::Pixels(point(px(0.), px(-1000.))), cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(board.read(cx).filtered_record_len(), total, "{layout:?}");
                assert_eq!(
                    board.read(cx).filtered_record_id_at(total - 1),
                    Some(ids[total - 1])
                );
                assert_eq!(
                    repo.history_read_counts(),
                    (1, u64::try_from(total).unwrap())
                );
                assert!(board.read(cx).focus_handle.is_focused(window));
            })
            .unwrap();
        }
        cx.update_window(handle, |_, window, cx| {
            window.scroll(target, ScrollDelta::Pixels(point(px(0.), px(1000.))), cx);
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(repo.history_read_counts(), (1, 235));
    }
}

#[gpui_kit::test]
fn test_history_scrollbar_drag_fetches_once_at_each_boundary(cx: &mut TestAppContext) {
    for (layout, target) in [
        (LayoutMode::List, "records-list"),
        (LayoutMode::Grid, "records-grid-scroll"),
    ] {
        let HistoryFixture {
            handle,
            board,
            repo,
            _dir,
            ..
        } = fixture(cx, layout);
        for total in [200, 235] {
            cx.update_window(handle, |_, window, cx| {
                // Show the scrolling-only thumb at the top, then drag in the gutter.
                window.scroll(target, ScrollDelta::Pixels(point(px(0.), px(40_000.))), cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.scroll(target, ScrollDelta::Pixels(point(px(0.), px(-48.))), cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let viewport = window.find(target).bounds();
                let x = viewport.right() + window.rem_size() / 2.;
                let start = point(x, viewport.top() + px(24.));
                let end = point(x, viewport.bottom() - px(1.));
                let left = gpui_kit::MouseButton::Left;
                window.pointer_move(start, None, cx);
                window.pointer_down(start, left, cx);
                window.pointer_move(end, Some(left), cx);
                window.pointer_up(end, left, cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| {
                assert_eq!(board.read(cx).filtered_record_len(), total, "{layout:?}");
                assert_eq!(
                    repo.history_read_counts(),
                    (1, u64::try_from(total).unwrap())
                );
            });
        }
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn test_history_layout_switch_keeps_second_page_selection_and_cursor(cx: &mut TestAppContext) {
    let HistoryFixture {
        handle,
        board,
        repo,
        ids,
        _dir,
        ..
    } = fixture(cx, LayoutMode::List);
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |b, _| b.selected_index = 99);
        window.press("down", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("settings-button", cx);
        window.click("layout-select", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("cancel-button", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(board.read(cx).layout_mode, LayoutMode::Grid);
        assert_eq!(board.read(cx).selected_index, 100);
        assert!(window.find(("record", ids[100])).visible());
        assert_eq!(repo.history_read_counts(), (1, 200));
        board.update(cx, |b, _| b.selected_index = 199);
        window.press("j", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(("record", ids[200])).visible());
        assert_eq!(board.read(cx).selected_index, 200);
        assert_eq!(repo.history_read_counts(), (1, 235));
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_deep_refresh_preserves_visible_anchor_and_hide_releases_pages(
    cx: &mut TestAppContext,
) {
    let HistoryFixture {
        handle,
        board,
        repo,
        ids,
        _dir,
        ..
    } = fixture(cx, LayoutMode::List);
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |b, _| b.selected_index = 99);
        window.press("down", cx);
    })
    .unwrap();
    cx.run_until_parked();
    repo.save_text("just copied".into()).unwrap();
    cx.update_window(handle, |_, _, cx| {
        board.update(cx, |board, cx| {
            board.refresh_records_from_repository(cx);
            board.selected_index = 199;
            board.list_state.scroll_to(gpui_kit::ListOffset {
                item_ix: 160,
                offset_in_item: px(12.),
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let view = board.read(cx);
        let top = view.list_state.logical_scroll_top();
        assert_eq!(
            view.filtered_record_id_at(view.selected_index),
            Some(ids[199])
        );
        assert_eq!(view.filtered_record_id_at(top.item_ix), Some(ids[160]));
        assert_eq!(top.offset_in_item, px(12.));
        // The GPUI test platform does not implement native hide().
        board.update(cx, |b, _| b.suspend_history());
        assert!(board.read(cx).filtered_record_len() <= 100);
        assert!(!board.read(cx).activated);
    })
    .unwrap();
    let newest = repo.save_text("while hidden".into()).unwrap();
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |b, cx| {
            b.on_active_action(&super::super::Active, window, cx);
            assert!(
                b.filtered_record_id_at(0).is_none(),
                "old first page is stale"
            );
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(board.read(cx).filtered_record_len(), 100);
        let view = board.read(cx);
        assert_eq!(
            view.filtered_record_id_at(view.selected_index),
            Some(newest.id)
        );
        assert_eq!(view.list_state.logical_scroll_top().item_ix, 0);
    });
}

#[gpui_kit::test]
fn test_history_reopen_resets_only_favorites_and_discards_filtered_page(cx: &mut TestAppContext) {
    let f = fixture(cx, LayoutMode::Grid);
    let favorite = f.ids[1];
    f.repo.toggle_favorite(favorite).unwrap();
    cx.update_window(f.handle, |_, window, cx| {
        window.click("filter-text-btn", cx);
        window.click("filter-favorites-btn", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        let board = f.board.read(cx);
        assert_eq!(board.filtered_record_len(), 1);
        assert_eq!(board.filtered_record_id_at(0), Some(favorite));
        f.board.update(cx, |board, cx| {
            board.suspend_history();
            board.on_active_action(&super::super::Active, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(window.find("filter-favorites-btn").checked(), Some(false));
        assert_eq!(window.find("filter-text-btn").checked(), Some(true));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(f.board.read(cx).filtered_record_id_at(0), Some(f.ids[0]));
        assert_eq!(
            window.find(("favorite-btn", favorite)).checked(),
            Some(true)
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_pinned_refocus_keeps_favorites_until_reopen(cx: &mut TestAppContext) {
    let (handle, board, _) = open_board(cx, vec![record(1)]);
    cx.update_window(handle, |_, window, cx| {
        window.press("alt-f", cx);
        board.update(cx, |board, cx| {
            board.on_active_action(&super::super::Active, window, cx);
            assert!(board.filter_state.favorites_only);
            assert_eq!(board.filtered_record_len(), 0);
            board.suspend_history();
            board.on_active_action(&super::super::Active, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(window.find("filter-favorites-btn").checked(), Some(false));
        assert!(window.find(("record", 1_u64)).visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_warm_reopen_reuses_first_page_with_zero_reads_and_preserves_continuation(
    cx: &mut TestAppContext,
) {
    for layout in [LayoutMode::List, LayoutMode::Grid] {
        let HistoryFixture {
            handle,
            board,
            copies,
            repo,
            ids,
            _dir,
        } = fixture(cx, layout);
        cx.update_window(handle, |_, window, cx| {
            board.update(cx, |b, _| b.selected_index = 99);
            window.press("down", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(repo.history_read_counts(), (1, 200));

        cx.update_window(handle, |_, window, cx| {
            board.update(cx, |b, _| b.suspend_history());
            assert_eq!(board.read(cx).filtered_record_len(), 100);
            board.update(cx, |b, cx| {
                b.on_active_action(&super::super::Active, window, cx);
                assert!(
                    !b.history.show_loading(false),
                    "cache hit must not flash loading spinner ({layout:?})"
                );
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            repo.history_read_counts(),
            (1, 200),
            "warm reopen must perform zero repository scans or reads ({layout:?})"
        );
        cx.update_window(handle, |_, window, cx| {
            let view = board.read(cx);
            assert_eq!(view.filtered_record_len(), 100);
            assert_eq!(view.filtered_record_id_at(0), Some(ids[0]));
            assert_eq!(view.selected_index, 0);
            board.update(cx, |b, _| b.selected_index = 99);
            window.press("down", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let view = board.read(cx);
            assert_eq!(view.filtered_record_len(), 200, "{layout:?}");
            assert_eq!(view.filtered_record_id_at(100), Some(ids[100]));
            assert_eq!(repo.history_read_counts(), (1, 300));
            board.update(cx, |b, _| b.selected_index = 0);
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let completion = match copies.try_recv().unwrap() {
            CopyRequest::Text { text, completion } => {
                assert_eq!(text, "history 0");
                completion
            }
            _ => unreachable!(),
        };
        completion.try_send(Ok(())).unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn test_history_empty_db_cache_hit_distinguished_from_evicted_and_search_cleared_buffers(
    cx: &mut TestAppContext,
) {
    // Validated empty database: warm reopen must hit cache with zero reads.
    let dir = tempfile::tempdir().unwrap();
    let repo = Arc::new(
        ClipboardRepository::open(&dir.path().join("empty.redb"), dir.path().join("images"))
            .unwrap(),
    );
    let (handle, board, _) = open_board_with_settings(cx, vec![], Settings::default());
    cx.update(|cx| {
        cx.set_global(GlobalRepository::new(Some(repo.clone())));
        board.update(cx, |b, cx| b.refresh_records_from_repository(cx));
    });
    cx.run_until_parked();
    assert_eq!(repo.history_read_counts(), (1, 0));
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |b, _| b.suspend_history());
        board.update(cx, |b, cx| {
            b.on_active_action(&super::super::Active, window, cx);
            assert!(!b.history.show_loading(true));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        repo.history_read_counts(),
        (1, 0),
        "validated empty DB must reuse cache without rescanning"
    );
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();

    // Evicted deep window (cached.start > 0) must never be mistaken for an empty DB.
    let f = fixture_with_size(cx, LayoutMode::List, 800);
    f.load_through(cx, 800);
    let before_evict = f.repo.history_read_counts();
    cx.update_window(f.handle, |_, window, cx| {
        f.board.update(cx, |b, _| b.suspend_history());
        assert_eq!(f.board.read(cx).filtered_record_len(), 0);
        f.board.update(cx, |b, cx| {
            b.on_active_action(&super::super::Active, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(f.board.read(cx).filtered_record_len(), 100);
        assert_eq!(f.board.read(cx).filtered_record_id_at(0), Some(f.ids[0]));
        assert_eq!(f.repo.history_read_counts().1, before_evict.1 + 100);
    });

    // Clearing a non-empty search on hide must invalidate cache and reload unfiltered page 0.
    cx.update_window(f.handle, |_, window, cx| {
        window.press("/", cx);
        window.input("timeout", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(f.board.read(cx).filtered_record_len(), 1));
    cx.update_window(f.handle, |_, window, cx| {
        f.board.update(cx, |b, cx| {
            b.clear_search(window, cx);
            b.suspend_history();
        });
    })
    .unwrap();
    cx.run_until_parked();
    let before_reopen = f.repo.history_read_counts();
    cx.update_window(f.handle, |_, window, cx| {
        f.board.update(cx, |b, cx| {
            b.on_active_action(&super::super::Active, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(f.board.read(cx).filtered_record_len(), 100);
        assert_eq!(f.board.read(cx).filtered_record_id_at(0), Some(f.ids[0]));
        assert_eq!(f.repo.history_read_counts().1, before_reopen.1 + 100);
    });
}

#[gpui_kit::test]
fn test_history_hidden_capture_reloads_one_first_page_and_confirms_newest_record(
    cx: &mut TestAppContext,
) {
    let HistoryFixture {
        handle,
        board,
        copies,
        repo,
        _dir,
        ..
    } = fixture(cx, LayoutMode::List);
    cx.update_window(handle, |_, _, cx| {
        board.update(cx, |b, _| b.suspend_history());
    })
    .unwrap();
    let before = repo.history_read_counts();
    let newest = repo.save_text("captured while hidden".into()).unwrap();
    cx.update_window(handle, |_, _, cx| {
        board.update(cx, |b, cx| b.refresh_records_from_repository(cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        repo.history_read_counts(),
        before,
        "hidden capture cleanup must not perform history page reads while hidden"
    );

    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |b, cx| {
            b.on_active_action(&super::super::Active, window, cx);
            assert!(
                b.filtered_record_id_at(0).is_none(),
                "stale rows must be cleared before read completes"
            );
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        repo.history_read_counts(),
        (before.0 + 1, before.1 + 100),
        "reopen after hidden capture must do exactly one directory scan and one first-page read"
    );
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(board.read(cx).filtered_record_id_at(0), Some(newest.id));
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let completion = match copies.try_recv().unwrap() {
        CopyRequest::Text { text, completion } => {
            assert_eq!(text, "captured while hidden");
            completion
        }
        _ => unreachable!(),
    };
    completion.try_send(Ok(())).unwrap();
    cx.run_until_parked();
}
