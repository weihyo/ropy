#![expect(
    clippy::unwrap_used,
    reason = "Promo fixtures require valid command options and a writable capture directory"
)]

use std::assert_matches;

use gpui_kit::{ReadGlobal, TestAppContext, test::TestWindowExt};
use rstest::rstest;

use super::*;
use crate::gui::board::ActivePanel;

#[rstest]
#[case(&["--promo"])]
#[case(&["--promo", "missing", "en", "ready"])]
#[case(&["--promo", "ropy-light", "missing", "ready"])]
#[case(&["--promo", "ropy-light", "en", "ready", "extra"])]
#[case(&["--promo", "--screenshot", "ropy-light", "en"])]
#[case(&["--promo", "--screenshot", "--grid", "ropy-dark", "en"])]
#[case(&["--promo", "--screenshot", "missing", "en", "frame.png"])]
#[case(&["--promo-preview", "--screenshot", "ropy-light", "en", "frame.png"])]
#[case(&["--compose-promo", "--hero", "out.png", "one.png"])]
#[case(&["--compose-promo", "out.png", "one.png"])]
fn test_promo_arguments_invalid_rejected(#[case] args: &[&str]) {
    let args = args.iter().map(OsString::from).collect::<Vec<_>>();
    assert!(PromoCommand::parse(&args).is_err());
}

#[test]
fn test_promo_arguments_normal_launch_unchanged() {
    assert!(PromoCommand::parse(&[]).unwrap().is_none());
}

#[rstest]
#[case(LayoutMode::List)]
#[case(LayoutMode::Grid)]
fn test_driver_screenshot_requires_opt_in_and_never_selects_a_native_window(
    #[case] layout: LayoutMode,
) {
    let mut args = vec!["--promo", "--screenshot"];
    if layout == LayoutMode::Grid {
        args.push("--grid");
    }
    args.extend(["ropy-dark", "ja", "out.png"]);
    let command = PromoCommand::parse(&args.into_iter().map(OsString::from).collect::<Vec<_>>());
    #[cfg(all(feature = "driver", debug_assertions))]
    assert_matches!(command, Ok(Some(PromoCommand::Capture {
        theme, language, output, mode: CaptureMode::Screenshot(actual),
    })) if actual == layout && theme.code() == "ropy-dark" && language.code() == "ja" && output == Path::new("out.png"));
    #[cfg(not(all(feature = "driver", debug_assertions)))]
    assert_matches!(command, Err(PromoError::DriverUnavailable));
}

#[cfg(all(feature = "driver", debug_assertions))]
#[test]
fn test_driver_hero_layers_grid_over_list_on_a_rounded_canvas() {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("list.png");
    let grid = dir.path().join("grid.png");
    let output = dir.path().join("hero.png");
    let light = Rgba([255, 255, 255, 255]);
    let dark = Rgba([45, 45, 45, 255]);
    for (path, color) in [(&list, light), (&grid, dark)] {
        let mut frame = RgbaImage::from_pixel(800, 1100, color);
        frame.put_pixel(400, 550, Rgba([0, 50, 50, 255]));
        frame.save(path).unwrap();
    }
    let args = [
        "--compose-promo".into(),
        "--hero".into(),
        output.clone().into_os_string(),
        list.into_os_string(),
        grid.into_os_string(),
    ];
    PromoCommand::parse(&args).unwrap().unwrap().run().unwrap();
    let hero = image::open(output).unwrap().into_rgba8();
    assert_eq!(hero.dimensions(), (1760, 1320));
    assert_eq!(hero.get_pixel(0, 0)[3], 0);
    assert_eq!(hero.get_pixel(1759, 1319)[3], 0);
    assert_ne!(hero.get_pixel(80, 80), hero.get_pixel(1680, 80));
    assert_eq!(hero.get_pixel(400, 300), &light);
    assert_eq!(hero.get_pixel(850, 500), &dark, "the grid owns the overlap");
    assert_eq!(hero.get_pixel(1400, 1100), &dark);
}

#[test]
fn test_demo_records_repeatable_and_localized() {
    let logo = Path::new("demo-logo.png");
    let english = Language::new("en");
    let records = demo_records(logo, &english).unwrap();
    assert_eq!(records, demo_records(logo, &english).unwrap());
    assert_eq!(
        records.iter().map(|r| r.id).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(
        records[0]
            .created_at
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        "2026-04-02 13:23:14"
    );
    assert_eq!(records[3].content_type, ContentType::Image);
    let chinese = demo_records(logo, &Language::new("zh-CN")).unwrap();
    assert_ne!(records[1].content, chinese[1].content);
}

#[gpui_kit::test]
fn test_promo_input_shield_prevents_settings_and_copy(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(GlobalSettings::new(demo_settings(
            ThemeId::default(),
            Language::new("en"),
        )));
    });
    let records = demo_records(Path::new("missing-logo.png"), &Language::default()).unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let (handle, view) = crate::gui::app::wait_for_test_window(cx, |cx| {
        open_promo_window(records, fixture.path(), cx).unwrap()
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("repository-unavailable").is_none(),
            "promotional captures must show a healthy demo board"
        );
        window.click("settings-button", cx);
        window.click(("favorite-btn", 1u64), cx);
        window.click(("pin-btn", 1u64), cx);
        window.click(("delete-btn", 1u64), cx);
        window.press("tab", cx);
        window.press("enter", cx);
        window.input("/", cx);
        window.render_frame(cx);
        let board = view.read(cx).board.read(cx);
        assert_eq!(board.active_panel, ActivePanel::ClipboardList);
        assert_eq!(board.selected_index, 0);
        assert!(board.search_input.read(cx).value().is_empty());
        assert!(board.copy_tx.is_closed());
        let repository = GlobalRepository::global(cx).cloned().unwrap();
        assert_eq!(repository.images_dir(), fixture.path().join("images"));
        assert_eq!(repository.count().unwrap(), 0);
        assert_eq!(crate::utils::read_or_recover(&board.records).len(), 4);
        assert_eq!(board.layout_mode, LayoutMode::List);
        assert!(board.pinned);
    })
    .unwrap();
}

fn preview_probe(cx: &TestAppContext, fixture: &Path) -> PromoWindow {
    let mut settings = demo_settings(ThemeId::default(), Language::new("en"));
    settings.preview.space_preview_enabled = true;
    let records = demo_records(Path::new("missing-logo.png"), &settings.language).unwrap();
    crate::gui::app::wait_for_test_window(cx, |cx| {
        gpui_kit::init(cx);
        cx.set_global(GlobalSettings::at_path(
            settings,
            Some(fixture.join("config.toml")),
        ));
        open_promo_window(records, fixture, cx).unwrap()
    })
    .unwrap()
}

#[cfg(all(feature = "driver", debug_assertions))]
#[gpui_kit::test]
fn test_driver_promo_previews_selected_record_through_shield(cx: &TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let _popup = preview_probe(cx, fixture.path());
    crate::demo::driver::verify(cx, crate::demo::driver::smoke::Fixture::Promo);
}

#[gpui_kit::test]
fn test_preview_probe_allows_inspection_but_shields_main_controls(cx: &mut TestAppContext) {
    use gpui_kit::test::TestEventExt;
    let fixture = tempfile::tempdir().unwrap();
    let (main, view) = preview_probe(cx, fixture.path());
    cx.update_window(main, |_, window, cx| {
        window.render_frame(cx);
        window.click("settings-button", cx);
        window.key_down("space", false, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(cx.windows().len(), 2));
    cx.update_window(main, |_, window, cx| {
        window.key_up("space", cx);
        window.click("settings-button", cx);
        window.press("enter", cx);
        window.press("d", cx);
        assert_eq!(
            view.read(cx).board.read(cx).active_panel,
            ActivePanel::ClipboardList
        );
        assert_eq!(view.read(cx).board.read(cx).filtered_record_len(), 4);
        assert!(view.read(cx).board.read(cx).copy_tx.is_closed());
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(cx.windows(), vec![main]));
}

#[gpui_kit::test]
fn test_record_action_labels_follow_state_and_locale(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    for (locale, labels) in [
        (
            "en",
            [
                "Add to favorites",
                "Remove from favorites",
                "Pin record",
                "Unpin record",
                "Delete record",
            ],
        ),
        (
            "zh-CN",
            ["收藏记录", "取消收藏", "置顶记录", "取消置顶", "删除记录"],
        ),
        (
            "ja",
            [
                "お気に入りに追加",
                "お気に入りから削除",
                "記録をピン留め",
                "記録のピン留めを解除",
                "記録を削除",
            ],
        ),
    ] {
        cx.update(|cx| {
            cx.set_global(GlobalSettings::new(demo_settings(
                ThemeId::default(),
                Language::new(locale),
            )));
        });
        let records = demo_records(Path::new("missing-logo.png"), &Language::new(locale)).unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let (handle, view) = crate::gui::app::wait_for_test_window(cx, |cx| {
            open_promo_window(records, fixture.path(), cx).unwrap()
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(("favorite-btn", 1u64)).label(), Some(labels[0]));
            assert_eq!(window.find(("pin-btn", 1u64)).label(), Some(labels[2]));
            assert_eq!(window.find(("delete-btn", 1u64)).label(), Some(labels[4]));
            view.read(cx).board.clone().update(cx, |board, cx| {
                board.favorite_ids = Arc::new(std::collections::HashSet::from([1]));
                crate::utils::write_or_recover(&board.records)[0].pinned = true;
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(window.find(("favorite-btn", 1u64)).label(), Some(labels[1]));
            assert_eq!(window.find(("pin-btn", 1u64)).label(), Some(labels[3]));
        })
        .unwrap();
    }
}

#[test]
fn test_compose_transparent_canvas_decorates_each_screenshot() {
    let temp = tempfile::tempdir().unwrap();
    let inputs = std::array::from_fn(|ix| temp.path().join(format!("{ix}.png")));
    for (path, value) in inputs.iter().zip([40, 80, 120, 160]) {
        let mut image = RgbaImage::from_pixel(40, 50, Rgba([value, 0, 0, 255]));
        image.put_pixel(1, 1, Rgba([0, value, 0, 255]));
        // A transparent corner must not acquire a rectangular frame.
        for y in 0..8 {
            for x in 0..8 {
                image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
        image.save(path).unwrap();
    }
    let output = temp.path().join("output.png");
    compose(&output, &inputs).unwrap();
    let result = image::open(output).unwrap().into_rgba8();
    assert_eq!(result.dimensions(), (180, 200));
    for (path, (x, y)) in inputs
        .iter()
        .zip([(28, 28), (112, 28), (28, 122), (112, 122)])
    {
        let original = image::open(path).unwrap().into_rgba8();
        for (px, py, pixel) in original.enumerate_pixels() {
            if pixel[3] == 255 {
                assert_eq!(result.get_pixel(x + px, y + py), pixel);
            }
        }
        let border = result.get_pixel(x - 1, y + 25);
        assert!(border[3] >= 180);
        assert!(border[0] > 80 && border[2] > border[0]);
        let shadow = result.get_pixel(x + 20, y + 54);
        assert_eq!(&shadow.0[..3], &[0, 0, 0]);
        assert!(shadow[3] > 0 && shadow[3] < 80);
        assert!(result.get_pixel(x, y)[3] < 180);
    }
    for (x, y) in [(0, 0), (90, 0), (179, 199)] {
        assert_eq!(result.get_pixel(x, y)[3], 0);
    }
}

#[test]
fn test_compose_mismatched_or_blank_images_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let inputs = std::array::from_fn(|ix| temp.path().join(format!("{ix}.png")));
    for path in &inputs {
        RgbaImage::new(2, 2).save(path).unwrap();
    }
    let output = temp.path().join("output.png");
    assert_matches!(
        compose(&output, &inputs),
        Err(PromoError::InvalidScreenshots)
    );
    for (path, width) in inputs.iter().zip([3, 2, 2, 2]) {
        let mut image = RgbaImage::new(width, 3);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        image.save(path).unwrap();
    }
    assert_matches!(
        compose(&output, &inputs),
        Err(PromoError::InvalidScreenshots)
    );
    assert!(!output.exists());
}

#[rstest]
#[case("ropy-light", "en")]
#[case("ropy-dark", "zh-CN")]
#[case("nord-light", "ja")]
#[case("everforest-night", "en")]
fn test_promo_arguments_valid_capture_accepted(#[case] theme: &str, #[case] language: &str) {
    let args = ["--promo", theme, language, "ready"].map(OsString::from);
    let Some(PromoCommand::Capture {
        theme: actual,
        language: locale,
        output,
        mode,
    }) = PromoCommand::parse(&args).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(mode, CaptureMode::Window);
    assert_eq!(actual.code(), theme);
    assert_eq!(locale.code(), language);
    assert_eq!(output, Path::new("ready"));
}

#[gpui_kit::test]
fn test_promo_readiness_after_image_load_and_render_writes_child_pid(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let logo = temp.path().join("logo.png");
    std::fs::write(&logo, Assets::get("logo.png").unwrap().data).unwrap();
    let ready = temp.path().join("ready");
    let failure = CaptureFailure::default();
    let window = cx.add_empty_window();
    window.update(|window, _| {
        signal_when_rendered(
            window,
            Resource::Path(logo.into()),
            ready.clone(),
            failure.clone(),
        );
    });
    assert!(!ready.exists());
    for _ in 0..10 {
        window.run_until_parked();
        window.update(|window, cx| {
            window.render_frame(cx);
            window.simulate_next_frame(cx);
        });
        if ready.exists() {
            break;
        }
    }
    assert!(failure.borrow().is_none());
    assert_eq!(
        std::fs::read_to_string(ready).unwrap(),
        std::process::id().to_string()
    );
}
