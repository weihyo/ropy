use gpui_kit::{Modifiers, MouseButton, test::TestEventExt};

use super::*;
use crate::{config::LayoutMode, repository::ContentType};

#[gpui_kit::test]
fn test_batch_paste_clicks_keep_selection_order_in_both_layouts(cx: &mut TestAppContext) {
    for layout in LayoutMode::all() {
        let mut settings = Settings::default();
        settings.layout.mode = layout;
        let mut rich = record(3);
        rich.content_type = ContentType::RichText;
        rich.content = "  C\nline two ".into();
        let (handle, _, copies) =
            open_board_with_settings(cx, vec![record(1), record(2), rich], settings);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click_with_modifiers(("record", 3_u64), Modifiers::secondary_key(cx), cx);
            window.click(("record", 1_u64), cx);
            window.hover(("record", 2_u64), cx);
            assert_eq!(window.find(("record", 3_u64)).selected(), Some(true));
            assert_eq!(window.find(("record", 1_u64)).selected(), Some(true));
            assert_eq!(window.find(("record", 2_u64)).selected(), Some(false));
            assert!(window.try_find(("delete-btn", 2_u64)).is_none());
            for key in ["1", "d", "f"] {
                window.press(key, cx);
            }
            assert!(copies.is_empty());
            window.press("enter", cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let CopyRequest::Text { text, completion } = copies.try_recv().unwrap() else {
            unreachable!("mixed selection must write plain text");
        };
        assert_eq!(text, "  C\nline two \nrecord 1");
        assert!(copies.is_empty());
        completion.try_send(Ok(())).unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("batch-select").visible());
            window.remove_window();
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn test_batch_paste_releasing_modifier_before_mouse_up_selects_without_copying(
    cx: &mut TestAppContext,
) {
    let (handle, _, copies) = open_board(cx, vec![record(1), record(2)]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let position = window.find(("record", 1_u64)).bounds().center();
        window.change_modifiers(Modifiers::secondary_key(cx), cx);
        window.pointer_down(position, MouseButton::Left, cx);
        window.change_modifiers(Modifiers::none(), cx);
        window.pointer_up(position, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(copies.is_empty());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("batch-confirm").visible());
        assert_eq!(window.find(("record", 1_u64)).selected(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_batch_paste_reselection_appends_and_failed_write_can_retry(cx: &mut TestAppContext) {
    let (handle, _, copies) = open_board(cx, vec![record(1), record(2), record(3)]);
    cx.update_window(handle, |_, window, cx| {
        crate::gui::app::apply_current_theme(window, cx, 100);
        window.render_frame(cx);
        for key in ["m", "j", "m", "k", "m", "m"] {
            window.press(key, cx);
        }
        window.click("batch-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let CopyRequest::Text { text, completion } = copies.try_recv().unwrap() else {
        unreachable!();
    };
    assert_eq!(text, "record 2\nrecord 3");
    cx.update_window(handle, |_, window, cx| {
        window.click(("record", 1_u64), cx);
        window.press("enter", cx);
    })
    .unwrap();
    completion
        .try_send(Err(ClipboardWriteError::EmptyFileList))
        .unwrap();
    cx.run_until_parked();
    assert!(copies.is_empty());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.notifications(cx).len(), 1);
        assert_eq!(window.find(("record", 1_u64)).selected(), Some(false));
        window.click("batch-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let CopyRequest::Text { text: retry, .. } = copies.try_recv().unwrap() else {
        unreachable!();
    };
    assert_eq!(retry, text);
}

#[gpui_kit::test]
fn test_batch_paste_empty_selection_never_confirms_the_highlight(cx: &mut TestAppContext) {
    let mut file = record(2);
    file.content_type = ContentType::FilePath;
    let (handle, board, copies) = open_board(cx, vec![record(1), file]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("batch-select", cx);
        window.click(("record", 2_u64), cx);
        assert_eq!(window.find("batch-confirm").disabled(), Some(true));
        window.click(("record", 1_u64), cx);
        window.click(("record", 1_u64), cx);
        window.press("enter", cx);
        assert!(!board.read(cx).copy_in_progress);
        window.click(("record", 1_u64), cx);
        window.press("/", cx);
        window.input("record", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
        assert_eq!(window.find("batch-confirm").disabled(), Some(true));
        window.press("escape", cx);
        assert!(window.find("batch-select").visible());
        assert_eq!(board.read(cx).search_input.read(cx).value(), "record");
    })
    .unwrap();
    cx.run_until_parked();
    assert!(copies.is_empty());
}

#[gpui_kit::test]
fn test_batch_paste_single_rich_item_uses_its_format_and_identity(cx: &mut TestAppContext) {
    let mut rich = record(2);
    rich.content_type = ContentType::RichText;
    let (handle, _, copies) = open_board(cx, vec![rich, record(1)]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("m", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let CopyRequest::RichText { plain_text, .. } = copies.try_recv().unwrap() else {
        unreachable!();
    };
    assert_eq!(plain_text, "record 2");
}

#[gpui_kit::test]
fn test_batch_paste_cancel_discards_pending_write_and_restores_single_click(
    cx: &mut TestAppContext,
) {
    let (handle, _, copies) = open_board(cx, vec![record(1), record(2)]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for key in ["m", "j", "m", "enter"] {
            window.press(key, cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
    let CopyRequest::Text { completion, .. } = copies.try_recv().unwrap() else {
        unreachable!();
    };
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("batch-cancel", cx);
        assert!(completion.is_closed());
        window.click(("record", 2_u64), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(matches!(copies.try_recv(), Ok(CopyRequest::Text { text, .. }) if text == "record 2"));
}

#[gpui_kit::test]
fn test_batch_paste_existing_m_binding_keeps_history_shortcuts_active(cx: &mut TestAppContext) {
    let mut settings = Settings::default();
    settings
        .keybindings
        .history
        .insert("select_next".into(), vec![" m ".into()]);
    let (handle, _, copies) = open_board_with_settings(cx, vec![record(1), record(2)], settings);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("keybindings-error").is_none());
        window.press("m", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let CopyRequest::Text { text, .. } = copies.try_recv().unwrap() else {
        unreachable!();
    };
    assert_eq!(text, "record 1");
}
