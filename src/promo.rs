//! Isolated, deterministic renders of the production board for documentation.

use std::{
    cell::RefCell,
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, RwLock},
};

use chrono::{Local, TimeZone};
use gpui_kit::{
    App, AppContext, Bounds, Context, Entity, ImgResourceLoader, IntoElement, Render, Resource,
    Window, WindowBounds, WindowKind, WindowOptions, div,
    prelude::{InteractiveElement, ParentElement, Styled},
};
#[cfg(any(all(feature = "driver", debug_assertions), test))]
use image::RgbaImage;
use rust_i18n::t;
use thiserror::Error;

use crate::{
    clipboard::CopyTracker,
    config::{LayoutMode, Settings, language_id::Language},
    gui::{
        Assets, app::set_app_theme, board::RopyBoard, repository::GlobalRepository,
        settings::GlobalSettings, theme::ThemeId,
    },
    repository::{ClipboardRecord, ClipboardRepository, ContentType, errors::RepositoryError},
};

const LOGO: &str = crate::gui::icons::BRAND_LOGO_PATH;

#[cfg(all(feature = "driver", debug_assertions))]
mod hero;
#[cfg(all(feature = "driver", debug_assertions))]
mod screenshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureMode {
    Window,
    Preview,
    #[cfg(all(feature = "driver", debug_assertions))]
    Screenshot(LayoutMode),
}

#[derive(Debug)]
pub(crate) enum PromoCommand {
    Capture {
        theme: ThemeId,
        language: Language,
        output: PathBuf,
        mode: CaptureMode,
    },
    #[cfg(all(feature = "driver", debug_assertions))]
    Hero {
        output: PathBuf,
        list: PathBuf,
        grid: PathBuf,
    },
}

#[derive(Debug, Error)]
pub(crate) enum PromoError {
    #[error(
        "usage: --promo[-preview] THEME LOCALE READY_FILE | --promo --screenshot [--grid] THEME LOCALE PNG | --compose-promo --hero OUTPUT LIST GRID"
    )]
    Arguments,
    #[cfg(not(all(feature = "driver", debug_assertions)))]
    #[error("offscreen promotional images require a debug build with --features driver")]
    DriverUnavailable,
    #[cfg(all(feature = "driver", debug_assertions))]
    #[error("promotional Driver capture failed: {0}")]
    Driver(String),
    #[error("unknown promotional theme or locale")]
    UnknownPreset,
    #[error("promotional capture I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[cfg(all(feature = "driver", debug_assertions))]
    #[error("promotional image failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("failed to create promotional window: {0}")]
    Window(String),
    #[error("failed to load promotional logo: {0}")]
    Logo(String),
    #[error("could not resolve the fixed demonstration date in the local timezone")]
    Timestamp,
    #[error("failed to initialize promotional storage: {0}")]
    Repository(#[from] RepositoryError),
}

impl PromoCommand {
    pub(crate) fn parse(args: &[OsString]) -> Result<Option<Self>, PromoError> {
        match args.first().and_then(|arg| arg.to_str()) {
            Some(command @ ("--promo" | "--promo-preview")) => {
                // Use a distinct arity: older --promo binaries reject the
                // screenshot request rather than opening a native window.
                let (mode, args) = if command == "--promo-preview" {
                    (CaptureMode::Preview, &args[1..])
                } else if args.get(1).is_some_and(|arg| arg == "--screenshot") {
                    #[cfg(not(all(feature = "driver", debug_assertions)))]
                    return Err(PromoError::DriverUnavailable);
                    #[cfg(all(feature = "driver", debug_assertions))]
                    if args.get(2).is_some_and(|arg| arg == "--grid") {
                        (CaptureMode::Screenshot(LayoutMode::Grid), &args[3..])
                    } else {
                        (CaptureMode::Screenshot(LayoutMode::List), &args[2..])
                    }
                } else {
                    (CaptureMode::Window, &args[1..])
                };
                let [theme, language, output] = args else {
                    return Err(PromoError::Arguments);
                };
                let theme = ThemeId::new(theme.to_str().ok_or(PromoError::Arguments)?);
                let language = Language::new(language.to_str().ok_or(PromoError::Arguments)?);
                if !crate::gui::theme::available_themes().contains(&theme)
                    || !crate::gui::settings::available_languages().contains(&language)
                {
                    return Err(PromoError::UnknownPreset);
                }
                Ok(Some(Self::Capture {
                    theme,
                    language,
                    output: output.into(),
                    mode,
                }))
            }
            Some("--compose-promo") => {
                if args.get(1).is_none_or(|arg| arg != "--hero") {
                    return Err(PromoError::Arguments);
                }
                #[cfg(all(feature = "driver", debug_assertions))]
                {
                    let [_, _, output, list, grid] = args else {
                        return Err(PromoError::Arguments);
                    };
                    Ok(Some(Self::Hero {
                        output: output.into(),
                        list: list.into(),
                        grid: grid.into(),
                    }))
                }
                #[cfg(not(all(feature = "driver", debug_assertions)))]
                Err(PromoError::DriverUnavailable)
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn run(self) -> Result<(), PromoError> {
        match self {
            Self::Capture {
                theme,
                language,
                output,
                mode,
            } => capture(theme, language, output, mode),
            #[cfg(all(feature = "driver", debug_assertions))]
            Self::Hero { output, list, grid } => hero::compose(&output, &list, &grid),
        }
    }
}

fn demo_settings(theme: ThemeId, language: Language) -> Settings {
    let mut settings = Settings::default();
    settings.theme = theme;
    settings.language = language;
    settings.layout.mode = LayoutMode::List;
    settings.window.opacity_percent = 100;
    settings.autostart.enabled = false;
    settings.update.auto_check = false;
    settings.preview.hover_preview_enabled = false;
    settings.preview.space_preview_enabled = false;
    settings
}

fn demo_records(logo: &Path, language: &Language) -> Result<Vec<ClipboardRecord>, PromoError> {
    fixed_records([
        (
            t!("promo_name", locale = language.code()).into_owned(),
            ContentType::Text,
        ),
        (
            t!("promo_description", locale = language.code()).into_owned(),
            ContentType::Text,
        ),
        (
            t!("promo_code", locale = language.code()).into_owned(),
            ContentType::Text,
        ),
        (logo.to_string_lossy().into_owned(), ContentType::Image),
    ])
}

fn fixed_records(
    items: impl IntoIterator<Item = (String, ContentType)>,
) -> Result<Vec<ClipboardRecord>, PromoError> {
    // A local wall-clock value keeps the displayed date identical in every timezone.
    let created_at = Local
        .with_ymd_and_hms(2026, 4, 2, 13, 23, 14)
        .earliest()
        .ok_or(PromoError::Timestamp)?;
    Ok(items
        .into_iter()
        .zip(0u32..)
        .map(|((content, content_type), ix)| {
            ClipboardRecord::new(
                u64::from(ix) + 1,
                content,
                created_at - chrono::Duration::seconds(i64::from(ix)),
                content_type,
            )
        })
        .collect())
}

struct PromoView {
    board: Entity<RopyBoard>,
}

impl Render for PromoView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // Keep all main-window controls shielded, including in preview inspection
        // mode. Only transient selection and preview commands may pass through.
        div()
            .size_full()
            .relative()
            .capture_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if GlobalSettings::read(cx, |s| s.preview.space_preview_enabled) {
                        // Native key events may reach capture before key binding
                        // dispatch; leave Space available to the preview action.
                        if event.keystroke.key == "space" {
                            return;
                        }
                        this.board.update(cx, |board, cx| {
                            use crate::gui::board::actions::Hide;
                            match event.keystroke.key.as_str() {
                                "escape" => board.on_hide_action(&Hide, window, cx),
                                "up" => {
                                    board.selected_index = board.selected_index.saturating_sub(1);
                                }
                                "down" => {
                                    board.selected_index = (board.selected_index + 1)
                                        .min(board.filtered_record_len().saturating_sub(1));
                                }
                                _ => {}
                            }
                            board.reveal_selected_record();
                            cx.notify();
                        });
                    }
                    cx.stop_propagation();
                }),
            )
            .capture_key_up(
                cx.listener(|this, event: &gpui_kit::KeyUpEvent, window, cx| {
                    if GlobalSettings::read(cx, |s| s.preview.space_preview_enabled) {
                        this.board
                            .update(cx, |board, cx| board.on_key_up(event, window, cx));
                    }
                    cx.stop_propagation();
                }),
            )
            .child(self.board.clone())
            .child(
                div()
                    .id("promo-input-shield")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                        let focus = this.board.read(cx).focus_handle.clone();
                        window.focus(&focus, cx);
                        cx.stop_propagation();
                    }))
                    .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation()),
            )
    }
}

type CaptureFailure = Rc<RefCell<Option<PromoError>>>;

fn signal_when_rendered(
    window: &mut Window,
    logo: Resource,
    ready: PathBuf,
    failure: CaptureFailure,
) {
    window.refresh();
    window.on_next_frame(move |window, cx| {
        match window.get_asset::<ImgResourceLoader>(&logo, cx) {
            Some(Ok(_)) => {
                window.refresh();
                window.on_next_frame(move |_, cx| {
                    if let Err(error) = std::fs::write(ready, std::process::id().to_string()) {
                        *failure.borrow_mut() = Some(error.into());
                        cx.quit();
                    }
                });
            }
            Some(Err(error)) => {
                *failure.borrow_mut() = Some(PromoError::Logo(error.to_string()));
                cx.quit();
            }
            None => signal_when_rendered(window, logo, ready, failure),
        }
    });
}

type PromoWindow = (gpui_kit::AnyWindowHandle, Entity<PromoView>);
type Opening = Result<gpui_kit::Task<gpui_kit::Result<PromoWindow>>, PromoError>;

fn open_promo_window(records: Vec<ClipboardRecord>, fixture: &Path, cx: &mut App) -> Opening {
    // The board needs a healthy repository even though its deterministic records
    // are supplied directly. All storage stays inside the capture's temporary
    // directory; never open the user's default repository here.
    let repository =
        ClipboardRepository::open(&fixture.join("clipboard.redb"), fixture.join("images"))?;
    cx.set_global(GlobalRepository::new(Some(Arc::new(repository))));
    // Only bind inspection: the shield must never expose history mutations.
    if GlobalSettings::read(cx, |s| s.preview.space_preview_enabled) {
        cx.bind_keys([gpui_kit::KeyBinding::new(
            "space",
            crate::gui::board::actions::PreviewSelection,
            Some("RopyHistory"),
        )]);
    }
    let bounds = Bounds::centered(None, crate::gui::default_window_size(), cx);
    Ok(gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            kind: WindowKind::PopUp,
            titlebar: None,
            show: true,
            focus: false,
            is_resizable: false,
            ..WindowOptions::default()
        },
        cx,
        move |window, cx| {
            window.set_window_title(crate::gui::app::MAIN_WINDOW_TITLE);
            let theme = GlobalSettings::read(cx, |s| s.theme.clone());
            set_app_theme(window, cx, &theme, 100);
            gpui_kit::component::theme::Theme::set_scrollbar_mode(
                gpui_kit::component::scroll::ScrollbarMode::Scrolling,
                cx,
            );
            let (tx, rx) = async_channel::bounded(1);
            drop(rx);
            let board = cx.new(|cx| {
                let mut board = RopyBoard::new(
                    Arc::new(RwLock::new(records)),
                    Arc::new(Mutex::new(CopyTracker::default())),
                    tx,
                    window,
                    cx,
                );
                board.activated = true;
                board.pinned = true;
                #[cfg(all(feature = "driver", debug_assertions))]
                if board.layout_mode == LayoutMode::Grid {
                    Arc::make_mut(&mut board.favorite_ids).insert(screenshot::GRID_FAVORITE);
                }
                board
            });
            cx.new(|_| PromoView { board })
        },
    ))
}

// NSApplication can terminate without returning from Application::run. Own
// cleanup in GPUI shutdown and close the database before removing its files.
fn cleanup_on_quit(
    fixture: Rc<RefCell<Option<tempfile::TempDir>>>,
    failure: CaptureFailure,
    cx: &App,
) {
    cx.on_app_quit(move |cx| {
        if cx.has_global::<GlobalRepository>() {
            drop(cx.remove_global::<GlobalRepository>());
        }
        let directory = fixture.borrow_mut().take();
        let error = failure.borrow_mut().take();
        async move {
            let cleanup = directory.map(tempfile::TempDir::close).transpose();
            if let Some(error) = error.or_else(|| cleanup.err().map(PromoError::from)) {
                let _ = writeln!(std::io::stderr(), "promo: {error}");
                std::process::exit(1);
            }
        }
    })
    .detach();
}

fn capture(
    theme: ThemeId,
    language: Language,
    output: PathBuf,
    mode: CaptureMode,
) -> Result<(), PromoError> {
    let fixture = tempfile::tempdir_in(
        output
            .parent()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| Path::new(".")),
    )?;
    // Keep the TempDir alive until screenshot rendering returns or GPUI shuts down.
    let fixture_path = fixture.path().to_path_buf();
    let logo = fixture_path.join(LOGO);
    let mut settings = demo_settings(theme, language);
    settings.preview.space_preview_enabled = mode == CaptureMode::Preview;
    let mut records = match mode {
        #[cfg(all(feature = "driver", debug_assertions))]
        CaptureMode::Screenshot(LayoutMode::Grid) => {
            settings.layout.mode = LayoutMode::Grid;
            screenshot::grid_records(&settings.language)?
        }
        _ => {
            let asset = Assets::get(LOGO)
                .ok_or_else(|| PromoError::Logo("bundled logo is missing".into()))?;
            std::fs::write(&logo, asset)?;
            demo_records(&logo, &settings.language)?
        }
    };
    if mode == CaptureMode::Preview {
        records[0].content = std::iter::repeat_n(records[0].content.clone(), 1000)
            .collect::<Vec<_>>()
            .join("\n");
    }
    let open = move |cx: &mut App| {
        crate::demo::init_fixture(cx);
        rust_i18n::set_locale(settings.language.code());
        cx.set_global(GlobalSettings::at_path(
            settings,
            Some(fixture_path.join("config.toml")),
        ));
        open_promo_window(records, &fixture_path, cx)
    };
    #[cfg(all(feature = "driver", debug_assertions))]
    if let CaptureMode::Screenshot(layout) = mode {
        return screenshot::render(open, fixture.path(), &output, layout);
    }

    let failure = CaptureFailure::default();
    let failure_for_app = Rc::clone(&failure);
    let fixture = Rc::new(RefCell::new(Some(fixture)));
    let platform = crate::demo::promo_platform();
    #[cfg(target_os = "macos")]
    crate::gui::set_activation_policy_accessory(platform.as_ref());
    let application = gpui_kit::Application::with_platform(platform);
    application.with_assets(Assets).run(move |cx| {
        cleanup_on_quit(fixture, Rc::clone(&failure_for_app), cx);
        let opening = open(cx);
        cx.spawn(async move |cx| {
            let result = match opening {
                Ok(task) => task
                    .await
                    .map_err(|error| PromoError::Window(error.to_string())),
                Err(error) => Err(error),
            };
            cx.update(|cx| match result {
                Ok((handle, _)) => {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.activate_window();
                        cx.activate(true);
                        window.refresh();
                        signal_when_rendered(
                            window,
                            Resource::Path(logo.into()),
                            output,
                            failure_for_app,
                        );
                    });
                }
                Err(error) => {
                    *failure_for_app.borrow_mut() = Some(error);
                    cx.quit();
                }
            });
        })
        .detach();
    });
    failure.take().map_or(Ok(()), Err)
}

#[cfg(any(all(feature = "driver", debug_assertions), test))]
fn is_blank(image: &RgbaImage) -> bool {
    let mut pixels = image.pixels();
    pixels
        .next()
        .is_none_or(|first| pixels.all(|pixel| pixel == first))
}

#[cfg(test)]
mod tests;
