use super::*;
use crate::gui::theme::{ThemeCatalog, ThemeId};
use gpui_kit::{App, MouseButton, Window, test::TestEventExt};

fn open_themes_from_settings(window: &mut Window, cx: &mut App) {
    window.click("theme-select", cx);
    window.render_frame(cx);
    window.click("customize-themes", cx);
}

fn trigger_themes_menu_item(window: &mut Window, label: &str, cx: &mut App) {
    window.click("themes-more", cx);
    window.render_frame(cx);
    let item = window.find_by_label(label);
    assert_eq!(item.role(), Some(gpui_kit::Role::MenuItem));
    let center = item.bounds().center();
    window.pointer_move(center, None, cx);
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

fn select_theme_by_keyboard(window: &mut Window, from_id: &str, target_id: &str, cx: &mut App) {
    let ids: Vec<String> = ThemeCatalog::global(cx)
        .definitions()
        .map(|definition| definition.id().code().to_owned())
        .collect();
    let start = ids.iter().position(|id| id == from_id).unwrap();
    let destination = ids.iter().position(|id| id == target_id).unwrap();
    let (key, steps) = if destination >= start {
        ("down", destination - start)
    } else {
        ("up", start - destination)
    };
    for _ in 0..steps {
        window.press(key, cx);
        window.render_frame(cx);
    }
    window.press("enter", cx);
}

#[gpui_kit::test]
fn test_theme_workspace_new_draft_cancel_keeps_live_theme_and_disk(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_settings_panel(window, cx));
        window.render_frame(cx);
        open_themes_from_settings(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click("theme-new", cx);
        assert!(window.find("theme-save").visible());
        window.click("theme-cancel", cx);
        assert!(window.find("theme-new").visible());
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.clone()),
            ThemeId::default()
        );
    })
    .unwrap();
    assert!(!directory.path().join("config.toml").exists());
    assert!(!directory.path().join("themes").exists());
}

#[gpui_kit::test]
fn test_user_theme_selection_reload_and_failure_preserve_saved_choice(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let themes = directory.path().join("themes");
    std::fs::create_dir(&themes).unwrap();
    let path = themes.join("midnight.toml");
    let source = include_str!("../../../../assets/themes/ropy-dark.toml");
    std::fs::write(&path, source.replace("#2d2d2d", "#123456")).unwrap();
    cx.update(|cx| cx.set_global(ThemeCatalog::default().reload(&themes)));
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_settings_panel(window, cx));
        window.render_frame(cx);
        window.render_frame(cx);
        window.click("theme-select", cx);
        window.render_frame(cx);
        assert_eq!(window.find("theme-select").expanded(), Some(true));
        // Exercise the real Select keyboard path without coupling to bundled theme order.
        select_theme_by_keyboard(window, "ropy-light", "user:midnight", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, _, cx| {
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.code().to_owned()),
            "user:midnight"
        );
        assert_eq!(
            gpui_kit::component::Theme::global(cx).background,
            gpui_kit::rgb(0x0012_3456).into()
        );
    })
    .unwrap();
    assert_eq!(
        Settings::load_from_dir(directory.path())
            .unwrap()
            .theme
            .code(),
        "user:midnight"
    );
    cx.update_window(handle, |_, window, cx| {
        open_themes_from_settings(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    std::fs::write(&path, source.replace("#2d2d2d", "#234567")).unwrap();
    cx.update_window(handle, |_, window, cx| {
        let reload_label = t!("themes_reload", locale = "en");
        trigger_themes_menu_item(window, reload_label.as_ref(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert!(!board.read(cx).theme_files.is_busy());
        assert_eq!(
            gpui_kit::component::Theme::global(cx).background,
            gpui_kit::rgb(0x0023_4567).into()
        );
        std::fs::write(&path, "invalid TOML").unwrap();
        let reload_label = t!("themes_reload", locale = "en");
        trigger_themes_menu_item(window, reload_label.as_ref(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(ThemeCatalog::global(cx).diagnostics("en").len(), 1);
        assert_eq!(
            gpui_kit::component::Theme::global(cx).background,
            gpui_kit::rgb(0x0023_4567).into()
        );
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.clone()),
            ThemeId::new("user:midnight")
        );
        assert!(window.find("themes-more").visible());
    })
    .unwrap();
    assert_eq!(
        Settings::load_from_dir(directory.path())
            .unwrap()
            .theme
            .code(),
        "user:midnight"
    );
}

#[gpui_kit::test]
fn test_theme_file_failure_uses_the_current_language(cx: &TestAppContext) {
    let (_, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(Settings::default(), None));
        board.update(cx, RopyBoard::reload_themes);
        let state = board.read(cx).theme_files;
        for locale in ["en", "zh-CN"] {
            assert_eq!(
                state.message(locale).unwrap(),
                t!("themes_location_failed", locale = locale)
            );
        }
    });
}

#[gpui_kit::test]
fn test_user_theme_export_writes_complete_template_without_changing_selection(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().unwrap();
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_settings_panel(window, cx));
        window.render_frame(cx);
        open_themes_from_settings(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let export_label = t!("themes_export", locale = "en");
        trigger_themes_menu_item(window, export_label.as_ref(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|folder| Some(folder.join("exported.toml")));
    cx.run_until_parked();
    let source = std::fs::read_to_string(directory.path().join("themes/exported.toml")).unwrap();
    assert_eq!(
        source,
        include_str!("../../../../assets/themes/ropy-light.toml")
    );
    let catalog = ThemeCatalog::default().reload(&directory.path().join("themes"));
    assert!(catalog.get(&ThemeId::new("user:exported")).is_some());
    cx.update(|cx| {
        assert!(matches!(
            board.read(cx).theme_files,
            crate::gui::board::theme_workspace::ThemeFileState::Idle
        ));
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.clone()),
            ThemeId::default()
        );
    });
    assert!(!directory.path().join("config.toml").exists());
}

#[gpui_kit::test]
fn test_theme_workspace_save_failure_preserves_draft_then_retry_persists(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::create_dir(&config).unwrap();
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(config.clone()),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_themes(window, cx));
        window.click("theme-new", cx);
        let input = board
            .read(cx)
            .theme_workspace
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .colors[0]
            .editor
            .read(cx)
            .input
            .clone();
        input.update(cx, |input, cx| input.set_value("#123456", window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.attach_window(window, cx));
        window.click("theme-save", cx);
        assert!(window.find("theme-save").visible());
        assert!(
            board
                .read(cx)
                .theme_workspace
                .as_ref()
                .unwrap()
                .error
                .is_some()
        );
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.clone()),
            ThemeId::default()
        );
    })
    .unwrap();
    assert_eq!(
        std::fs::read_dir(directory.path().join("themes"))
            .unwrap()
            .count(),
        0
    );
    std::fs::remove_dir(&config).unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.click("theme-save", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let settings = Settings::load_from_dir(directory.path()).unwrap();
    assert!(settings.theme.code().starts_with("user:custom-"));
    let catalog = ThemeCatalog::default().reload(&directory.path().join("themes"));
    assert_eq!(catalog.diagnostics("en").len(), 0);
    assert_eq!(
        catalog.get(&settings.theme).unwrap().palette().background,
        0x0012_3456
    );
    cx.update_window(handle, |_, window, cx| {
        assert!(window.find("theme-new").visible());
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.clone()),
            settings.theme
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_theme_workspace_selection_previews_until_use(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_themes(window, cx));
        let background = gpui_kit::component::Theme::global(cx).background;
        window.click("theme-choice-ropy-dark", cx);
        assert_eq!(
            gpui_kit::component::Theme::global(cx).background,
            background
        );
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.clone()),
            ThemeId::default()
        );
        window.click("theme-use", cx);
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.code().to_owned()),
            "ropy-dark"
        );
        assert_ne!(
            gpui_kit::component::Theme::global(cx).background,
            background
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_theme_save_while_reload_busy_preserves_draft_and_disk(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_themes(window, cx));
        window.render_frame(cx);
        window.click("theme-new", cx);
        board.update(cx, RopyBoard::reload_themes);
        window.render_frame(cx);
        assert!(board.read(cx).theme_files.is_busy());
        assert_eq!(window.find("theme-save").disabled(), Some(true));
        window.click("theme-save", cx);
        assert!(
            board
                .read(cx)
                .theme_workspace
                .as_ref()
                .unwrap()
                .draft
                .is_some()
        );
    })
    .unwrap();
    assert!(!directory.path().join("config.toml").exists());
    assert!(!directory.path().join("themes").exists());
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!board.read(cx).theme_files.is_busy());
        assert_ne!(window.find("theme-save").disabled(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_theme_workspace_dirty_draft_discard_dialog_preserves_or_discards_edits(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().unwrap();
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_themes(window, cx));
        window.render_frame(cx);
        window.click("theme-new", cx);
        let input = board
            .read(cx)
            .theme_workspace
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .colors[0]
            .editor
            .read(cx)
            .input
            .clone();
        input.update(cx, |input, cx| input.set_value("#123456", window, cx));
        window.render_frame(cx);
        window.click("theme-cancel", cx);
        assert!(window.has_active_dialog(cx));
        window.click("cancel", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        let draft = board
            .read(cx)
            .theme_workspace
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap();
        assert_eq!(
            draft.colors[0]
                .editor
                .read(cx)
                .input
                .read(cx)
                .value()
                .as_ref(),
            "#123456"
        );
        window.click("themes-back", cx);
        assert!(window.has_active_dialog(cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.click("ok", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        assert!(window.find("theme-new").visible());
        assert!(
            board
                .read(cx)
                .theme_workspace
                .as_ref()
                .unwrap()
                .draft
                .is_none()
        );
    })
    .unwrap();
    assert!(!directory.path().join("config.toml").exists());
    assert!(!directory.path().join("themes").exists());
}

#[gpui_kit::test]
fn test_user_theme_edit_updates_existing_file_in_place(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let themes = directory.path().join("themes");
    std::fs::create_dir(&themes).unwrap();
    let path = themes.join("midnight.toml");
    let source = include_str!("../../../../assets/themes/ropy-dark.toml");
    std::fs::write(&path, source.replace("#2d2d2d", "#123456")).unwrap();
    cx.update(|cx| cx.set_global(ThemeCatalog::default().reload(&themes)));
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_themes(window, cx));
        window.render_frame(cx);
        window.click("theme-choice-user:midnight", cx);
        window.render_frame(cx);
        assert!(window.find("theme-edit").visible());
        window.click("theme-edit", cx);
        let (name_input, color_input) = {
            let draft = board
                .read(cx)
                .theme_workspace
                .as_ref()
                .unwrap()
                .draft
                .as_ref()
                .unwrap();
            (
                draft.name.clone(),
                draft.colors[0].editor.read(cx).input.clone(),
            )
        };
        name_input.update(cx, |input, cx| {
            input.set_value("Midnight Edited", window, cx);
        });
        color_input.update(cx, |input, cx| input.set_value("#345678", window, cx));
        window.render_frame(cx);
        window.click("theme-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let entries: Vec<_> = std::fs::read_dir(&themes)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec!["midnight.toml"]);
    let settings = Settings::load_from_dir(directory.path()).unwrap();
    assert_eq!(settings.theme.code(), "user:midnight");
    let catalog = ThemeCatalog::default().reload(&themes);
    assert_eq!(catalog.diagnostics("en").len(), 0);
    let edited = catalog.get(&ThemeId::new("user:midnight")).unwrap();
    assert_eq!(edited.name(), "Midnight Edited");
    assert_eq!(edited.palette().background, 0x0034_5678);
    cx.update_window(handle, |_, window, cx| {
        assert!(window.find("theme-new").visible());
        assert_eq!(
            GlobalSettings::read(cx, |settings| settings.theme.code().to_owned()),
            "user:midnight"
        );
        assert_eq!(
            gpui_kit::component::Theme::global(cx).background,
            gpui_kit::rgb(0x0034_5678).into()
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_theme_preview_identifies_current_follow_system_theme(cx: &mut TestAppContext) {
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        GlobalSettings::update(cx, |settings| settings.appearance.follow_system = true);
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| board.open_themes(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("themes-preview-status").label(),
            Some(rust_i18n::t!("themes_current", locale = "en").as_ref())
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn test_theme_invalid_rgb_survives_window_rebind_and_cannot_save(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let (handle, board, _) = open_board(cx, vec![]);
    cx.update(|cx| {
        cx.set_global(GlobalSettings::at_path(
            Settings::default(),
            Some(directory.path().join("config.toml")),
        ));
    });
    cx.update_window(handle, |_, window, cx| {
        board.update(cx, |board, cx| {
            board.open_themes(window, cx);
            board.new_theme_draft(true, window, cx);
            let input = board
                .theme_workspace
                .as_ref()
                .unwrap()
                .draft
                .as_ref()
                .unwrap()
                .colors[0]
                .editor
                .read(cx)
                .input
                .clone();
            input.update(cx, |input, cx| input.set_value("#12345680", window, cx));
            board.attach_window(window, cx);
            board.save_theme_draft(window, cx);
            let workspace = board.theme_workspace.as_ref().unwrap();
            assert!(workspace.error.is_some());
            let editor = workspace.draft.as_ref().unwrap().colors[0].editor.read(cx);
            assert_eq!(editor.input.read(cx).value().as_ref(), "#12345680");
        });
    })
    .unwrap();
    assert!(!directory.path().join("themes").exists());
}
