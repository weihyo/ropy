use super::*;

fn refresh(f: &HistoryFixture, cx: &TestAppContext, text: &str) {
    f.repo.save_text(text.into()).unwrap();
    cx.update(|cx| {
        f.board
            .update(cx, |b, cx| b.refresh_records_from_repository(cx));
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn test_batch_paste_refresh_keeps_marked_ids_and_order(cx: &mut TestAppContext) {
    let f = fixture(cx, LayoutMode::List);
    cx.update_window(f.handle, |_, window, cx| {
        for key in ["j", "j", "m", "k", "k", "m"] {
            window.press(key, cx);
        }
    })
    .unwrap();
    refresh(&f, cx, "newest");
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(f.board.read(cx).filtered_record_id_at(1), Some(f.ids[0]));
        assert_eq!(window.find(("record", f.ids[2])).selected(), Some(true));
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        matches!(f.copies.try_recv(), Ok(CopyRequest::Text { text, .. }) if text == "history 2\nhistory 0")
    );
}

#[gpui_kit::test]
fn test_history_refresh_uses_selection_moved_after_dispatch(cx: &mut TestAppContext) {
    let f = fixture_with_size(cx, LayoutMode::List, 400);
    f.load_through(cx, 200);
    f.repo.save_text("new".into()).unwrap();
    cx.update(|cx| {
        f.board.update(cx, |b, cx| {
            b.selected_index = 180;
            // Dispatch the actual page read, not just the preceding cleanup.
            b.reload_history(cx);
            b.selected_index = 199;
            b.reveal_selected_record();
        });
    });
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        let b = f.board.read(cx);
        assert_eq!(b.filtered_record_id_at(b.selected_index), Some(f.ids[199]));
        assert!(window.find(("record", f.ids[199])).visible());
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        matches!(f.copies.try_recv(), Ok(CopyRequest::Text { text, .. }) if text == "history 199")
    );
}

#[gpui_kit::test]
fn test_history_refresh_preserves_a_viewport_spanning_a_page_boundary(cx: &mut TestAppContext) {
    let f = fixture_with_size(cx, LayoutMode::List, 400);
    f.load_through(cx, 300);
    cx.update_window(f.handle, |_, window, cx| {
        f.board.update(cx, |b, _| {
            b.selected_index = 0;
            b.list_state.scroll_to(gpui_kit::ListOffset {
                item_ix: 98,
                offset_in_item: px(7.),
            });
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    refresh(&f, cx, "push the viewport down");
    cx.read(|cx| {
        let b = f.board.read(cx);
        let top = b.list_state.logical_scroll_top();
        assert_eq!(b.filtered_record_id_at(top.item_ix), Some(f.ids[98]));
        assert_eq!(top.offset_in_item, px(7.));
    });
}

#[gpui_kit::test]
fn test_history_unpin_keeps_a_selection_that_moves_multiple_pages(cx: &mut TestAppContext) {
    let f = fixture_with_size(cx, LayoutMode::List, 450);
    let id = f.ids[350];
    f.repo.toggle_pin(id).unwrap();
    cx.update(|cx| f.board.update(cx, |b, cx| b.reload_history(cx)));
    cx.run_until_parked();
    cx.update(|cx| {
        f.board.update(cx, |b, cx| {
            assert_eq!(b.filtered_record_id_at(0), Some(id));
            b.selected_index = 0;
            b.toggle_record_pin(id, cx);
        });
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let b = f.board.read(cx);
        assert_eq!(b.filtered_record_id_at(b.selected_index), Some(id));
        assert_eq!(b.list_state.logical_scroll_top().item_ix, 0);
    });
}

#[gpui_kit::test]
fn test_history_sparse_refresh_does_not_chase_the_previous_page_length(cx: &mut TestAppContext) {
    let f = fixture_with_text(cx, LayoutMode::List, 1_200, |i| {
        if i < 492 {
            format!("other {i}")
        } else {
            format!("needle {i}")
        }
    });
    cx.update_window(f.handle, |_, window, cx| {
        window.press("/", cx);
        window.input("needle", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(f.board.read(cx).filtered_record_len(), 20));
    for i in 1..=3 {
        let before = f.repo.history_read_counts().1;
        refresh(&f, cx, &format!("other new {i}"));
        cx.read(|cx| {
            let b = f.board.read(cx);
            assert_eq!(b.filtered_record_len(), 20 - i);
            assert_eq!(b.filtered_record_id_at(0), Some(f.ids[492]));
        });
        assert_eq!(f.repo.history_read_counts().1 - before, 512);
    }
    f.jump(cx, 16);
    cx.read(|cx| {
        let b = f.board.read(cx);
        assert_eq!(b.filtered_record_id_at(17), Some(f.ids[509]));
        assert_eq!(b.filtered_record_id_at(116), Some(f.ids[608]));
    });
}

#[gpui_kit::test]
fn test_history_refresh_after_returning_to_top_reads_only_the_visible_prefix(
    cx: &mut TestAppContext,
) {
    let f = fixture_with_size(cx, LayoutMode::List, 2_000);
    f.load_through(cx, 1_800);
    f.jump(cx, 0);
    let before = f.repo.history_read_counts().1;
    refresh(&f, cx, "fresh");
    assert_eq!(f.repo.history_read_counts().1 - before, 100);
    cx.read(|cx| {
        let b = f.board.read(cx);
        assert_eq!(b.filtered_record_id_at(b.selected_index), Some(f.ids[0]));
        assert_eq!(b.list_state.logical_scroll_top().item_ix, 0);
    });
}

#[gpui_kit::test]
fn test_history_refresh_scroll_to_top_keeps_offscreen_selection_without_rereading_all_bodies(
    cx: &mut TestAppContext,
) {
    let f = fixture_with_size(cx, LayoutMode::List, 2_000);
    f.load_through(cx, 1_800);
    cx.update_window(f.handle, |_, window, cx| {
        f.board
            .read(cx)
            .list_state
            .scroll_to(gpui_kit::ListOffset::default());
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    let before = f.repo.history_read_counts().1;
    refresh(&f, cx, "newest");
    cx.read(|cx| {
        let b = f.board.read(cx);
        assert_eq!(b.filtered_record_id_at(b.selected_index), Some(f.ids[1700]));
        assert_eq!(b.list_state.logical_scroll_top().item_ix, 0);
    });
    assert!(f.repo.history_read_counts().1 - before <= 600);
    f.jump(cx, 1_701);
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(("record", f.ids[1700])).visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_continuation_error_does_not_block_reverse_reads_or_retry_itself(
    cx: &mut TestAppContext,
) {
    let f = fixture_with_size(cx, LayoutMode::List, 1_000);
    f.load_through(cx, 800);
    f.repo.fail_next_history_read();
    f.jump(cx, 799);
    cx.read(|cx| assert!(f.board.read(cx).history.failed()));
    f.jump(cx, 100);
    f.check_window(cx, 100);
    f.jump(cx, 799);
    f.check_window(cx, 799);
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("history-page-error").visible());
        assert_eq!(f.board.read(cx).filtered_record_len(), 800);
        window.click("history-retry", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let b = f.board.read(cx);
        assert!(!b.history.failed());
        assert_eq!(b.filtered_record_id_at(800), Some(f.ids[800]));
    });
}
