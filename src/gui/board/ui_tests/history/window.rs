use super::*;
use crate::utils::read_or_recover;

impl HistoryFixture {
    pub(super) fn load_through(&self, cx: &mut TestAppContext, count: usize) {
        let start = cx.read(|cx| self.board.read(cx).filtered_record_len());
        for expected in (start + 100..=count).step_by(100) {
            cx.update_window(self.handle, |_, window, cx| {
                self.board
                    .update(cx, |b, _| b.selected_index = b.filtered_record_len() - 1);
                window.press("down", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.read(|cx| {
                let b = self.board.read(cx);
                assert_eq!(b.filtered_record_len(), expected);
                assert_eq!(
                    b.filtered_record_id_at(b.selected_index),
                    Some(self.ids[expected - 100])
                );
                assert!(read_or_recover(&b.records).len() <= 500);
            });
        }
        assert_eq!(
            self.repo.history_read_counts(),
            (1, u64::try_from(count).unwrap())
        );
    }

    pub(super) fn jump(&self, cx: &mut TestAppContext, index: usize) {
        cx.update_window(self.handle, |_, window, cx| {
            self.board.update(cx, |b, cx| {
                b.selected_index = index;
                b.reveal_selected_record();
                cx.notify();
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    pub(super) fn check_window(&self, cx: &mut TestAppContext, index: usize) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            let b = self.board.read(cx);
            let records = read_or_recover(&b.records);
            assert_eq!(records.len(), 500);
            assert_eq!(b.history.cached.len(), records.len());
            assert_eq!(b.selected_index, index);
            assert!(window.find(("record", self.ids[index])).visible());
            assert!(
                records
                    .iter()
                    .map(|r| r.id)
                    .eq(self.ids[b.history.cached.clone()].iter().copied())
            );
            drop(records);
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn test_batch_paste_loads_originals_after_summary_eviction(cx: &mut TestAppContext) {
    let f = fixture_with_text(cx, LayoutMode::List, 800, |i| {
        if i == 0 {
            long_text() + "first"
        } else {
            format!("history {i}")
        }
    });
    cx.update_window(f.handle, |_, window, cx| window.press("m", cx))
        .unwrap();
    f.load_through(cx, 800);
    f.check_window(cx, 700);
    cx.update_window(f.handle, |_, window, cx| {
        window.press("m", cx);
        window.press("shift-enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let CopyRequest::Text { text, .. } = f.copies.try_recv().unwrap() else {
        unreachable!();
    };
    assert_eq!(text, long_text() + "first\nhistory 700");
}

#[gpui_kit::test]
fn test_batch_paste_missing_item_rejects_whole_request(cx: &mut TestAppContext) {
    let f = fixture(cx, LayoutMode::Grid);
    cx.update_window(f.handle, |_, window, cx| {
        window.press("m", cx);
        window.press("j", cx);
        window.press("m", cx);
        f.repo.delete(f.ids[0]).unwrap();
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(f.copies.is_empty());
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.notifications(cx).len(), 1);
        assert_eq!(window.find("batch-confirm").disabled(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_history_window_refills_overlaps_and_preserves_forward_cursor_in_both_layouts(
    cx: &mut TestAppContext,
) {
    for layout in [LayoutMode::List, LayoutMode::Grid] {
        let f = fixture_with_size(cx, layout, 1_200);
        f.load_through(cx, 1_000);
        f.check_window(cx, 900);
        let mut reads = 1_000;
        for (index, newly_read) in [(420, 300), (100, 200), (880, 500)] {
            f.jump(cx, index);
            f.check_window(cx, index);
            reads += newly_read;
            assert_eq!(
                f.repo.history_read_counts(),
                (1, reads),
                "{layout:?}: {index}"
            );
            cx.read(|cx| {
                let b = f.board.read(cx);
                assert_eq!(b.filtered_record_id_at(0), Some(f.ids[0]));
                assert_eq!(b.filtered_record_len(), 1_000);
                if index == 100 {
                    assert_eq!(b.history.file_counts.get(&f.ids[101]), Some(&3));
                }
            });
        }
        cx.update_window(f.handle, |_, window, cx| {
            f.board.update(cx, |b, _| b.selected_index = 999);
            window.press("j", cx);
        })
        .unwrap();
        cx.run_until_parked();
        f.check_window(cx, 1_000);
        assert_eq!(f.repo.history_read_counts(), (1, reads + 100));
        cx.update_window(f.handle, |_, window, cx| {
            f.board.update(cx, |b, _| b.suspend_history());
            let b = f.board.read(cx);
            assert!(b.filtered_record_len() <= 100);
            assert!(
                read_or_recover(&b.records).is_empty(),
                "a deep window is not a valid first page"
            );
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn test_history_refill_cannot_replace_a_new_search_or_copy_another_record(cx: &mut TestAppContext) {
    let f = fixture_with_size(cx, LayoutMode::List, 800);
    f.load_through(cx, 800);
    cx.update_window(f.handle, |_, window, cx| {
        f.board.update(cx, |b, cx| {
            b.selected_index = 100;
            b.reveal_selected_record();
            b.prefetch_history(100, false, false, cx);
            assert!(b.history.show_loading(false));
        });
        window.press("/", cx);
        window.input("timeout", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        let b = f.board.read(cx);
        assert_eq!(b.filtered_record_len(), 1);
        assert_eq!(b.filtered_record_id_at(0), Some(f.ids[229]));
        assert!(window.find(("record", f.ids[229])).visible());
    })
    .unwrap();
    assert!(f.copies.is_empty());
}

#[gpui_kit::test]
fn test_history_failed_backward_refill_retries_by_id_after_exhaustion(cx: &mut TestAppContext) {
    let f = fixture_with_size(cx, LayoutMode::List, 800);
    f.load_through(cx, 800);
    f.repo.fail_next_history_read();
    f.jump(cx, 100);
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("history-page-error").visible());
        assert_eq!(f.repo.history_read_counts(), (1, 801));
        assert_eq!(f.board.read(cx).history.cached, 300..800);
        window.click("history-retry", cx);
    })
    .unwrap();
    cx.run_until_parked();
    f.check_window(cx, 100);
    assert_eq!(f.repo.history_read_counts(), (1, 1_101));
}

#[gpui_kit::test]
fn test_history_trim_below_the_resident_window_displays_survivors_without_a_refill(
    cx: &mut TestAppContext,
) {
    let f = fixture_with_size(cx, LayoutMode::List, 900);
    f.load_through(cx, 900);
    assert_eq!(f.repo.cleanup_old_records(80).unwrap(), 820);
    cx.update(|cx| {
        f.board
            .update(cx, |b, cx| b.refresh_records_from_repository(cx));
    });
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        let b = f.board.read(cx);
        assert_eq!(b.history.cached, 0..80);
        assert_eq!(b.filtered_record_len(), 80);
        assert_eq!(b.filtered_record_id_at(b.selected_index), Some(f.ids[79]));
        assert!(window.find(("record", f.ids[79])).visible());
    })
    .unwrap();
    assert_eq!(f.repo.history_read_counts(), (2, 980));
}

#[gpui_kit::test]
fn test_history_head_insertions_only_extend_the_prefix_when_selection_crosses_a_page(
    cx: &mut TestAppContext,
) {
    let f = fixture_with_size(cx, LayoutMode::List, 3_000);
    f.load_through(cx, 200);
    cx.update(|cx| {
        f.board.update(cx, |b, _| {
            b.selected_index = 180;
            b.list_state.scroll_to(gpui_kit::ListOffset {
                item_ix: 160,
                offset_in_item: px(9.),
            });
        });
    });
    for i in 1..=20 {
        f.repo.save_text(format!("new {i}")).unwrap();
        cx.update(|cx| {
            f.board
                .update(cx, |b, cx| b.refresh_records_from_repository(cx));
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let b = f.board.read(cx);
            assert_eq!(b.filtered_record_len(), if i == 20 { 300 } else { 200 });
            assert_eq!(b.filtered_record_id_at(b.selected_index), Some(f.ids[180]));
            let top = b.list_state.logical_scroll_top();
            assert_eq!(b.filtered_record_id_at(top.item_ix), Some(f.ids[160]));
            assert_eq!(top.offset_in_item, px(9.));
        });
    }
    assert_eq!(f.repo.history_read_counts(), (21, 200 + 19 * 200 + 300));
}
