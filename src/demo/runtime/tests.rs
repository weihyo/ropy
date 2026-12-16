#![expect(
    clippy::unwrap_used,
    reason = "Demo fixtures use valid options and must produce a usable profile"
)]

use std::path::PathBuf;

use gpui_kit::{
    AppContext, TestAppContext,
    component::WindowExt,
    test::{TestAppContextExt, TestEventExt, TestWindowExt},
};

use super::*;
use crate::{
    config::ConfirmMode,
    repository::{assets::load_rich_text_html, deserialize_file_paths},
    updater::models::UpdateStatus,
};

fn options(flags: &[&str]) -> Options {
    let args = ["--demo", "--reduce-motion"]
        .into_iter()
        .chain(flags.iter().copied())
        .map(OsString::from)
        .collect::<Vec<_>>();
    Options::parse(&args).unwrap()
}

fn launch(cx: &mut TestAppContext, flags: &[&str]) -> (OpenedPopup, PathBuf) {
    let options = options(flags);
    let profile = options.profile().unwrap();
    let directory = profile.directory.path().to_path_buf();
    let popup = gui::app::wait_for_test_window(cx, |cx| {
        gpui_kit::init(cx);
        open(options, profile, cx)
    })
    .unwrap();
    for _ in 0..10 {
        cx.run_until_parked();
        let ready = cx
            .update_window(popup.handle.into(), |_, window, cx| {
                window.render_frame(cx);
                let ready = window.try_find("demo-ready").is_some();
                window.simulate_next_frame(cx);
                ready
            })
            .unwrap();
        if ready {
            break;
        }
    }
    cx.update_window(popup.handle.into(), |_, window, cx| {
        assert!(window.find("demo-ready").visible());
        assert!(cx.reduce_motion());
        assert!(cx.global::<Session>().timeout.is_none());
    })
    .unwrap();
    (popup, directory)
}

#[gpui_kit::test]
fn test_demo_stalled_render_reports_timeout_and_cleans_up(cx: &TestAppContext) {
    let options = options(&["--smoke"]);
    let profile = Profile::create(&options.settings).unwrap();
    let root = profile.directory.path().to_path_buf();
    let _popup = gui::app::wait_for_test_window(cx, |cx| {
        gpui_kit::init(cx);
        open(options, profile, cx)
    })
    .unwrap();
    // Deliberately withhold frames even though the repository task has completed.
    cx.executor().advance_clock(Duration::from_secs(11));
    cx.run_until_parked();
    let failure = cx.update(|cx| cx.global_mut::<Session>().failure.take());
    assert!(failure.unwrap().contains("timed out"));
    assert!(!cx.read(crate::demo::ready));
    cx.quit();
    assert!(!root.exists());
}

#[test]
fn test_demo_profile_seed_uses_only_disposable_payloads() {
    let settings = options(&[
        "--locale",
        "zh-CN",
        "--layout",
        "grid",
        "--theme",
        "ropy-dark",
    ])
    .settings;
    let profile = Profile::create(&settings).unwrap();
    let root = profile.directory.path();
    let saved = Settings::load_from_dir(root).unwrap();
    assert_eq!(saved.language.code(), "zh-CN");
    assert_eq!(saved.theme.code(), "ropy-dark");
    assert_eq!(saved.layout.mode, LayoutMode::Grid);
    let repo = &profile.repository;
    let records = repo.get_display_records(10).unwrap();
    assert_eq!(records.len(), 5);
    assert!(records[0].pinned);
    assert_eq!(records[0].content, "Ropy");
    let rich = records
        .iter()
        .find(|r| r.content_type == ContentType::RichText)
        .unwrap();
    assert!(repo.favorite_ids().unwrap().contains(&rich.id));
    let meta = rich.rich_text_meta.as_ref().unwrap();
    assert!(Path::new(meta.html_path.as_ref().unwrap()).starts_with(root));
    let html = load_rich_text_html(meta).unwrap();
    assert!(html.contains(&rich.content));
    let image = records
        .iter()
        .find(|r| r.content_type == ContentType::Image)
        .unwrap();
    let path = Path::new(&image.content);
    assert!(path.starts_with(root) && path.is_file() && thumb_path_for(path).is_file());
    let files = records
        .iter()
        .find(|r| r.content_type == ContentType::FilePath)
        .unwrap();
    let paths = deserialize_file_paths(&files.content);
    assert_eq!(paths.len(), 2);
    for file in paths {
        assert!(Path::new(&file).starts_with(root) && Path::new(&file).is_file());
    }
}

#[cfg(feature = "driver")]
#[gpui_kit::test]
fn test_driver_demo_opens_settings_and_previews_search_result(cx: &mut TestAppContext) {
    let (_popup, directory) = launch(cx, &["--theme", "ropy-light", "--layout", "list"]);
    crate::demo::driver::verify(cx, crate::demo::driver::smoke::Fixture::Demo);
    let saved = Settings::load_from_dir(&directory).unwrap();
    assert_eq!(saved.theme.code(), "ropy-dark");
    assert_eq!(saved.layout.mode, LayoutMode::Grid);
    assert_eq!(saved.storage.max_storage_records, 80);
    cx.quit();
    assert!(!directory.exists());
}

#[cfg(feature = "driver")]
fn check_driver_paging(
    cx: &mut TestAppContext,
    layout: &str,
    fixture: crate::demo::driver::smoke::Fixture,
) {
    let (popup, directory) = launch(cx, &["--demo-paging", "--layout", layout]);
    crate::demo::driver::verify(cx, fixture);
    cx.read(|cx| {
        let board = popup.board.read(cx);
        assert_eq!(board.filtered_record_len(), 100);
        assert_eq!(board.selected_index, 0);
    });
    cx.quit();
    assert!(!directory.exists());
}

#[cfg(feature = "driver")]
#[gpui_kit::test]
fn test_driver_history_scroll_drag_and_reopen_list(cx: &mut TestAppContext) {
    check_driver_paging(cx, "list", crate::demo::driver::smoke::Fixture::PagingList);
}

#[cfg(feature = "driver")]
#[gpui_kit::test]
fn test_driver_history_scroll_drag_and_reopen_grid(cx: &mut TestAppContext) {
    check_driver_paging(cx, "grid", crate::demo::driver::smoke::Fixture::PagingGrid);
}

#[gpui_kit::test]
fn test_demo_search_and_preview_keep_main_window_until_dismissal(cx: &mut TestAppContext) {
    let (OpenedPopup { handle, board }, directory) = launch(cx, &[]);
    let main = handle.into();
    cx.update_window(main, |_, window, cx| {
        assert!(board.read(cx).pinned);
        assert_eq!(board.read(cx).filtered_record_len(), 5);
        let id = board.read(cx).filtered_record_id_at(0).unwrap();
        assert_eq!(window.find(("record", id)).selected(), Some(true));
        window.click("history-search", cx);
        window.input("println", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(main, |_, window, cx| {
        assert_eq!(board.read(cx).filtered_record_len(), 1);
        window.press("enter", cx);
        window.key_down("space", false, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let preview = cx
        .windows()
        .into_iter()
        .find(|window| *window != main)
        .unwrap();
    let selected = cx.read(|cx| board.read(cx).filtered_record_id_at(0).unwrap());
    cx.update_window(preview, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(("preview-record", selected)).visible());
        assert!(
            window
                .find(("preview-line", 0_usize))
                .label()
                .unwrap()
                .contains("println")
        );
        window.key_up("space", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.windows(), vec![main]);
    cx.update_window(main, |_, window, cx| window.press("escape", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
    cx.quit();
    assert!(!directory.exists());
}

#[gpui_kit::test]
#[expect(
    clippy::future_not_send,
    reason = "GPUI test contexts stay on the UI thread"
)]
async fn test_demo_image_preview_exposes_loaded_record(cx: &mut TestAppContext) {
    let (OpenedPopup { handle, board }, _) = launch(cx, &["--layout", "grid"]);
    let main = handle.into();
    cx.update_window(main, |_, window, cx| window.click("filter-image-btn", cx))
        .unwrap();
    cx.run_until_parked();
    let image_id = cx
        .update_window(main, |_, window, cx| {
            assert_eq!(board.read(cx).filtered_record_len(), 1);
            let focus = board.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
            window.key_down("space", false, cx);
            board.read(cx).filtered_record_id_at(0).unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    let preview = cx
        .windows()
        .into_iter()
        .find(|window| *window != main)
        .unwrap();
    cx.wait_for(preview, Duration::from_secs(3), |window, _| {
        assert!(window.try_find("preview-load-error").is_none());
        window.try_find(("preview-record", image_id)).is_some()
    })
    .await;
    cx.update_window(preview, |_, window, cx| {
        assert!(window.find("preview-image").visible());
        window.key_up("space", cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_demo_grid_changes_survive_refresh_but_not_restart(cx: &mut TestAppContext) {
    let (OpenedPopup { handle, board }, directory) =
        launch(cx, &["--locale", "zh-CN", "--layout", "grid"]);
    let id = cx
        .update_window(handle.into(), |_, window, cx| {
            let id = board.read(cx).filtered_record_id_at(0).unwrap();
            assert!(window.find(("record", id)).visible());
            assert!(window.find("history-search").visible());
            window.click(("favorite-btn", id), cx);
            id
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(board.read(cx).favorite_ids.contains(&id));
        board.update(cx, |board, cx| board.delete_record(id, cx));
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(board.read(cx).filtered_record_len(), 4);
        assert!(!board.read(cx).favorite_ids.contains(&id));
        board.update(cx, RopyBoard::clear_history);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(board.read(cx).filtered_record_len(), 0);
        GlobalRepository::read(cx, |repo| assert_eq!(repo.unwrap().count().unwrap(), 0));
    });
    cx.quit();
    assert!(!directory.exists());
    let new = Profile::create(&options(&[]).settings).unwrap();
    assert_eq!(new.repository.count().unwrap(), 5);
    assert!(!new.repository.favorite_ids().unwrap().contains(&id));
}

#[gpui_kit::test]
fn test_demo_settings_are_local_and_immediate_paste_keeps_popup(cx: &mut TestAppContext) {
    let (OpenedPopup { handle, board }, directory) = launch(cx, &[]);
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("settings-button", cx);
        for id in [
            "open-log-button",
            "open-config-button",
            "hotkey-save-button",
        ] {
            assert_eq!(window.find(id).disabled(), Some(true));
        }
        board.update(cx, |board, cx| {
            board.save_autostart_enabled(true, window, cx);
            board.save_confirm_mode(ConfirmMode::PasteImmediately, window, cx);
            board.check_for_update_async(cx);
            assert_eq!(board.update_manager.status, UpdateStatus::Idle);
            assert!(!board.pinned);
        });
        window.click("cancel-button", cx);
        board.update(cx, |board, cx| board.confirm_record(window, cx, 0));
    })
    .unwrap();
    cx.run_until_parked();
    let saved = Settings::load_from_dir(&directory).unwrap();
    assert!(saved.autostart.enabled);
    assert_eq!(saved.confirm.mode, ConfirmMode::PasteImmediately);
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("Ropy")
    );
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("settings-button").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_demo_copy_failure_preserves_contents_and_notifies(cx: &mut TestAppContext) {
    let (OpenedPopup { handle, .. }, _directory) = launch(cx, &["--fail-copy"]);
    cx.write_to_clipboard(ClipboardItem::new_string("previous".into()));
    cx.update_window(handle.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("previous")
    );
    cx.update_window(handle.into(), |_, window, cx| {
        assert_eq!(window.notifications(cx).len(), 1);
    })
    .unwrap();
}
