//! A real popup over a disposable history. No normal startup services run here.

use std::{
    ffi::OsString,
    io::Write as _,
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use chrono::{Local, TimeZone};
use gpui_kit::{App, ClipboardItem, Entity, ImgResourceLoader, Resource, Task, Window};
use rust_i18n::t;
use thiserror::Error;

use super::{Session, platform::DemoPlatform};
use crate::{
    clipboard::{ClipboardWriteError, CopyRequest, CopyTracker},
    config::{LayoutMode, Settings, language_id::Language},
    gui::{
        self, Assets,
        app::OpenedPopup,
        board::{RopyBoard, bind_application_keys},
        icons::{BRAND_LOGO_PATH, SvgRenderError, render_svg_rgba},
        repository::GlobalRepository,
        settings::GlobalSettings,
        theme::{ThemeCatalog, ThemeId},
    },
    repository::{
        ClipboardRepository, ContentType,
        assets::{ImageSaveError, PendingImage, thumb_path_for},
        errors::RepositoryError,
    },
};

#[derive(Debug, Error)]
pub(super) enum DemoError {
    #[error(
        "usage: --demo [--theme ID] [--locale CODE] [--layout list|grid] [--reduce-motion] [--fail-copy] [--smoke]"
    )]
    Arguments,
    #[error("unknown bundled theme or locale")]
    Preset,
    #[error("could not resolve the demo timestamp")]
    Timestamp,
    #[error("missing bundled logo")]
    Logo,
    #[error("demo logo render: {0}")]
    LogoRender(#[from] SvgRenderError),
    #[error("demo profile: {0}")]
    Io(#[from] std::io::Error),
    #[error("demo settings: {0}")]
    Settings(#[from] ropy_core::config::settings::SettingsError),
    #[error("demo thumbnail: {0}")]
    Encode(#[from] ImageSaveError),
    #[error("demo repository: {0}")]
    Repository(#[from] RepositoryError),
}

enum Mode {
    Interactive,
    Smoke,
    #[cfg(feature = "driver")]
    Paging,
}

struct Options {
    settings: Settings,
    reduce_motion: bool,
    fail_copy: bool,
    mode: Mode,
}

impl Options {
    fn parse(args: &[OsString]) -> Result<Self, DemoError> {
        let mut args = args
            .iter()
            .map(|arg| arg.to_str().ok_or(DemoError::Arguments));
        if args.next().transpose()? != Some("--demo") {
            return Err(DemoError::Arguments);
        }
        let mut settings = Settings::default();
        settings.autostart.enabled = false;
        settings.update.auto_check = false;
        settings.preview.hover_preview_enabled = false;
        settings.preview.space_preview_enabled = true;
        settings.window.opacity_percent = 100;
        let mut flags = std::collections::HashSet::new();
        while let Some(arg) = args.next() {
            let flag = arg?;
            if !flags.insert(flag) {
                return Err(DemoError::Arguments);
            }
            let mut value = || args.next().ok_or(DemoError::Arguments)?;
            match flag {
                "--theme" => settings.theme = ThemeId::new(value()?),
                "--locale" => settings.language = Language::new(value()?),
                "--layout" => {
                    settings.layout.mode = match value()? {
                        "list" => LayoutMode::List,
                        "grid" => LayoutMode::Grid,
                        _ => return Err(DemoError::Arguments),
                    }
                }
                #[cfg(feature = "driver")]
                "--demo-paging" if cfg!(test) || std::env::var_os("GPUI_KIT_DRIVER").is_some() => {
                    settings.storage.max_storage_records = 500;
                }
                "--reduce-motion" | "--fail-copy" | "--smoke" => {}
                _ => return Err(DemoError::Arguments),
            }
        }
        if !gui::theme::available_themes().contains(&settings.theme)
            || !gui::settings::available_languages().contains(&settings.language)
        {
            return Err(DemoError::Preset);
        }
        Ok(Self {
            settings,
            reduce_motion: flags.contains("--reduce-motion"),
            fail_copy: flags.contains("--fail-copy"),
            mode: match (flags.contains("--smoke"), flags.contains("--demo-paging")) {
                (false, false) => Mode::Interactive,
                (true, false) => Mode::Smoke,
                #[cfg(feature = "driver")]
                (false, true) => Mode::Paging,
                _ => return Err(DemoError::Arguments),
            },
        })
    }

    fn profile(&self) -> Result<Profile, DemoError> {
        let profile = Profile::create(&self.settings)?;
        #[cfg(feature = "driver")]
        if matches!(self.mode, Mode::Paging) {
            // Keep the five demo records first. The older synthetic text is
            // the displayed row number, independent of locale and temp paths.
            for row in 6..=235 {
                profile.repository.save_at(
                    row.to_string(),
                    ContentType::Text,
                    (chrono::DateTime::UNIX_EPOCH + chrono::Duration::seconds(235 - row))
                        .with_timezone(&Local),
                )?;
            }
        }
        Ok(profile)
    }
}

struct Profile {
    // Drop the database before the directory, including on setup errors.
    repository: ClipboardRepository,
    directory: tempfile::TempDir,
    thumbnail: Resource,
}

impl Profile {
    fn create(settings: &Settings) -> Result<Self, DemoError> {
        let directory = tempfile::Builder::new().prefix("ropy-demo-").tempdir()?;
        let root = directory.path();
        settings.save_to_file(&root.join("config.toml"))?;
        let repository =
            ClipboardRepository::open(&root.join("history.redb"), root.join("images"))?;
        let thumbnail = seed(&repository, root, &settings.language)?;
        Ok(Self {
            repository,
            directory,
            thumbnail,
        })
    }
}

fn seed(
    repo: &ClipboardRepository,
    root: &Path,
    language: &Language,
) -> Result<Resource, DemoError> {
    let time = Local
        .with_ymd_and_hms(2026, 4, 2, 13, 23, 14)
        .earliest()
        .ok_or(DemoError::Timestamp)?;
    let earlier = |seconds| time - chrono::Duration::seconds(seconds);
    let name = t!("promo_name", locale = language.code()).into_owned();
    let code = t!("promo_code", locale = language.code()).into_owned();
    let description = t!("promo_description", locale = language.code()).into_owned();
    let pinned = repo.save_at(name, ContentType::Text, time)?;
    repo.toggle_pin(pinned.id)?;
    repo.save_at(code.clone(), ContentType::Text, earlier(1))?;
    let rich = repo.save_rich_text_at(
        description.clone(),
        Some(&format!("<strong>{description}</strong>")),
        None,
        earlier(2),
    )?;
    repo.toggle_favorite(rich.id)?;

    let logo = Assets::get(BRAND_LOGO_PATH).ok_or(DemoError::Logo)?;
    let (rgba, width, height) = render_svg_rgba(logo, 256)?;
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .map(image::DynamicImage::ImageRgba8)
        .ok_or(DemoError::Logo)?;
    let pending = PendingImage::encode(&image, seahash::hash(logo), repo.images_dir())?;
    let saved = repo.save_pending_image_at(pending, earlier(3))?;

    // Two files keep the displayed list independent of the temporary directory.
    let files = [root.join("main.rs"), root.join("README.txt")];
    std::fs::write(&files[0], code)?;
    std::fs::write(&files[1], description)?;
    let paths = files.map(|path| path.to_string_lossy().into_owned());
    repo.save_files_at(&paths, earlier(4))?;
    Ok(Resource::Path(
        thumb_path_for(Path::new(&saved.content)).into(),
    ))
}

fn simulated_writer(cx: &App, fail: bool) -> async_channel::Sender<CopyRequest> {
    let (tx, rx) = async_channel::unbounded();
    cx.spawn(async move |cx| {
        while let Ok(request) = rx.recv().await {
            let (text, reply) = match request {
                CopyRequest::Text { text, completion }
                | CopyRequest::RichText {
                    plain_text: text,
                    completion,
                    ..
                }
                | CopyRequest::Image {
                    path: text,
                    completion,
                } => (text, completion),
                CopyRequest::Files { paths, completion } => (paths.join("\n"), completion),
            };
            let result = if fail {
                Err(ClipboardWriteError::Clipboard("simulated failure".into()))
            } else {
                // DemoPlatform keeps the component clipboard in memory.
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
                Ok(())
            };
            let _ = reply.try_send(result);
        }
    })
    .detach();
    tx
}

fn open(options: Options, profile: Profile, cx: &mut App) -> Task<gpui_kit::Result<OpenedPopup>> {
    let Profile {
        repository,
        directory,
        thumbnail,
    } = profile;
    let Options {
        settings,
        reduce_motion,
        fail_copy,
        mode,
    } = options;
    let timeout = cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_secs(10))
            .await;
        cx.update(|cx| {
            super::fail(
                cx,
                "timed out loading the demo window, history or thumbnail",
            );
        });
    });
    cx.set_global(Session {
        timeout: Some(timeout),
        ..Session::default()
    });
    cx.set_global(GlobalSettings::at_path(
        settings,
        Some(directory.path().join("config.toml")),
    ));
    cx.set_global(ThemeCatalog::default());
    cx.set_global(GlobalRepository::new(Some(Arc::new(repository))));
    // Language changes refresh the menu. Register empty state, not a native tray.
    gui::tray::TrayState::register(cx);
    bind_application_keys(cx);
    if reduce_motion {
        gpui_kit::base::set_reduce_motion_preference(
            gpui_kit::base::ReduceMotionPreference::Reduce,
            cx,
        );
    }
    cleanup_on_quit(directory, cx);
    let writer = simulated_writer(cx, fail_copy);
    let opening = gui::create_window(
        cx,
        Arc::new(RwLock::new(Vec::new())),
        Arc::new(Mutex::new(CopyTracker::default())),
        writer,
    );
    cx.spawn(async move |cx| {
        let popup = opening.await?;
        cx.update(|cx| {
            match mode {
                #[cfg(feature = "driver")]
                Mode::Paging => gui::window::install_driver_reopen(&popup, cx),
                Mode::Interactive | Mode::Smoke => quit_on_close(&popup, cx),
            }
            popup.handle.update(cx, |_, window, cx| {
                popup.board.update(cx, |board, cx| {
                    board.activated = true;
                    board.set_window_pinned(window, true);
                    board.refresh_records_from_repository(cx);
                    cx.notify();
                });
                wait_for_render(
                    window,
                    popup.board.clone(),
                    thumbnail,
                    matches!(mode, Mode::Smoke),
                );
            })
        })?;
        Ok(popup)
    })
}

fn quit_on_close(popup: &OpenedPopup, cx: &App) {
    let main = popup.handle.window_id();
    cx.on_window_closed(move |cx, id| {
        if id == main {
            cx.quit();
        }
    })
    .detach();
}

// NSApplication can terminate without returning from Application::run. Own
// cleanup in GPUI shutdown and close the database before removing its files.
fn cleanup_on_quit(directory: tempfile::TempDir, cx: &App) {
    let mut profile = Some(directory);
    cx.on_app_quit(move |cx| {
        // Keep isolation active while GPUI drains callbacks and closes the windows.
        let session = cx.global_mut::<Session>();
        session.timeout = None;
        let failure = session.failure.take();
        drop(cx.remove_global::<GlobalRepository>());
        let directory = profile.take();
        async move {
            let cleanup = directory.map(tempfile::TempDir::close).transpose();
            if let Some(error) = failure.or_else(|| cleanup.err().map(|err| err.to_string())) {
                let _ = writeln!(std::io::stderr(), "demo: {error}");
                std::process::exit(1);
            }
        }
    })
    .detach();
}

fn wait_for_render(window: &Window, board: Entity<RopyBoard>, thumbnail: Resource, smoke: bool) {
    window.on_next_frame(move |window, cx| {
        let loaded = !crate::utils::read_or_recover(&board.read(cx).records).is_empty();
        match window.get_asset::<ImgResourceLoader>(&thumbnail, cx) {
            Some(Err(error)) => super::fail(cx, error),
            Some(Ok(_)) if loaded => {
                // Draw the loaded snapshot first, then expose the selector in the next frame.
                window.refresh();
                window.on_next_frame(move |window, cx| {
                    cx.global_mut::<Session>().ready = true;
                    window.refresh();
                    window.on_next_frame(move |_, cx| {
                        cx.global_mut::<Session>().timeout = None;
                        if smoke {
                            match writeln!(std::io::stdout(), "demo-ready") {
                                Ok(()) => cx.quit(),
                                Err(error) => super::fail(cx, error),
                            }
                        }
                    });
                });
            }
            _ => wait_for_render(window, board, thumbnail, smoke),
        }
    });
}

pub(super) fn run(args: &[OsString]) -> Result<(), DemoError> {
    let options = Options::parse(args)?;
    let profile = options.profile()?;
    rust_i18n::set_locale(options.settings.language.code());
    gpui_kit::Application::with_platform(Rc::new(DemoPlatform::new()))
        .with_assets(Assets)
        .run(move |cx| {
            super::init_fixture(cx);
            let opening = open(options, profile, cx);
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    cx.update(|cx| super::fail(cx, error));
                }
            })
            .detach();
        });
    Ok(())
}

#[cfg(test)]
mod tests;
