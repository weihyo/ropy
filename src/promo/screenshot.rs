//! Render on the test platform with real text shaping and a GPU-backed atlas.
//! No native window, Driver transport or desktop screenshot is involved.

use std::{path::Path, sync::Arc};

use gpui_kit::{App, HeadlessAppContext, ImgResourceLoader, Resource, driver::Session};
use image::RgbaImage;
use rust_i18n::t;
use serde_json::Value;

use super::{
    Assets, ClipboardRecord, ContentType, Language, LayoutMode, Opening, PromoError, fixed_records,
    is_blank,
};

pub(super) const GRID_FAVORITE: u64 = 4;

pub(super) fn grid_records(language: &Language) -> Result<Vec<ClipboardRecord>, PromoError> {
    let locale = language.code();
    let files = crate::repository::serialize_file_paths(&["main.rs".into(), "Cargo.toml".into()])
        .map_err(|error| PromoError::Driver(error.to_string()))?;
    let mut records = fixed_records([
        (env!("CARGO_PKG_REPOSITORY").into(), ContentType::Text),
        (
            t!("promo_grid_command", locale = locale).into_owned(),
            ContentType::Text,
        ),
        ("#89D5C9".into(), ContentType::Text),
        (
            t!("promo_grid_preview", locale = locale).into_owned(),
            ContentType::RichText,
        ),
        ("#FFDA9E".into(), ContentType::Text),
        (files, ContentType::FilePath),
        (
            t!("promo_grid_meeting", locale = locale).into_owned(),
            ContentType::Text,
        ),
        (
            t!("promo_grid_tasks", locale = locale).into_owned(),
            ContentType::Text,
        ),
    ])?;
    records[0].pinned = true;
    Ok(records)
}

pub(super) fn render(
    open: impl FnOnce(&mut App) -> Opening,
    profile: &Path,
    output: &Path,
    layout: LayoutMode,
) -> Result<(), PromoError> {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    let mut driver = ready_session(&mut cx, open, layout, profile)?;

    // Keep the raw frame in the disposable profile until the render passes
    // validation. Quote the path for the Driver tokenizer, not a shell.
    let frame = profile.join("frame.png");
    let path = frame
        .to_str()
        .ok_or(PromoError::Arguments)?
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    command(&mut cx, &mut driver, &format!(r#"screenshot "{path}""#))?;
    let mut image = image::open(frame)?.into_rgba8();
    prepare_frame(&mut image)?;
    image.save_with_format(output, image::ImageFormat::Png)?;
    Ok(())
}

fn ready_session(
    cx: &mut HeadlessAppContext,
    open: impl FnOnce(&mut App) -> Opening,
    layout: LayoutMode,
    profile: &Path,
) -> Result<Session, PromoError> {
    let opening = cx.update(open)?;
    let (window, _view) = cx
        .foreground_executor()
        .block_test(opening)
        .map_err(|error| PromoError::Window(error.to_string()))?;
    let mut driver = Session::new();
    driver.add_window(window);
    let (container, count) = match layout {
        LayoutMode::List => {
            wait_for_logo(cx, &mut driver, &profile.join(super::LOGO).into())?;
            ("records-list", 4)
        }
        LayoutMode::Grid => ("records-grid-scroll", 8),
    };
    let rows = command(
        cx,
        &mut driver,
        &format!("find role:listitem within={container}"),
    )?;
    if !rows["elements"]
        .as_array()
        .is_some_and(|rows| rows.len() == count && rows.iter().all(|row| row["visible"] == true))
    {
        return Err(PromoError::Driver(format!(
            "expected {count} visible records in {container}: {rows}"
        )));
    }
    Ok(driver)
}

fn wait_for_logo(
    cx: &mut HeadlessAppContext,
    driver: &mut Session,
    logo: &Resource,
) -> Result<(), PromoError> {
    // Rendering the image row first tries the thumbnail, then loads the
    // original logo. Drain the scheduled loads between frames.
    for _ in 0..10 {
        command(cx, driver, "frame")?;
        cx.run_until_parked();
        // fetch_asset would otherwise start the load itself and report a
        // ready logo even if the board never requested it.
        if !cx.update(|cx| cx.has_asset::<ImgResourceLoader>(logo)) {
            continue;
        }
        match cx.update(|cx| cx.fetch_asset::<ImgResourceLoader>(logo)) {
            Some(Ok(_)) => return Ok(()),
            Some(Err(error)) => return Err(PromoError::Logo(error.to_string())),
            None => {}
        }
    }
    Err(PromoError::Logo("not ready after ten frames".into()))
}

pub(super) fn validate_frame(image: &RgbaImage) -> Result<(), PromoError> {
    // A mask would make even a blank frame look nonuniform.
    if image.dimensions() != (800, 1100) || is_blank(image) {
        return Err(PromoError::Driver(
            "expected a nonblank 800×1100 frame".into(),
        ));
    }
    Ok(())
}

fn prepare_frame(image: &mut RgbaImage) -> Result<(), PromoError> {
    validate_frame(image)?;
    // The offscreen renderer omits the window server's corner mask. Apply a
    // 16-point radius at 2× with one pixel of antialiasing at the boundary.
    round_corners(image, 32);
    Ok(())
}

pub(super) fn round_corners(image: &mut RgbaImage, radius: u32) {
    let (width, height) = image.dimensions();
    let center = f64::from(radius) - 0.5;
    for y in 0..radius {
        for x in 0..radius {
            let distance = (center - f64::from(x)).hypot(center - f64::from(y));
            let coverage = (f64::from(radius) + 0.5 - distance).clamp(0.0, 1.0);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "coverage is clamped to the unit interval"
            )]
            let alpha = (coverage * 255.0).round() as u8;
            for x in [x, width - 1 - x] {
                for y in [y, height - 1 - y] {
                    let pixel = image.get_pixel_mut(x, y);
                    pixel[3] = pixel[3].min(alpha);
                }
            }
        }
    }
}

fn command(
    cx: &mut HeadlessAppContext,
    driver: &mut Session,
    line: &str,
) -> Result<Value, PromoError> {
    let raw = cx
        .update(|cx| driver.execute(line, cx))
        .ok_or_else(|| PromoError::Driver(format!("no reply for {line}")))?;
    let reply: Value = serde_json::from_str(&raw).map_err(|e| PromoError::Driver(e.to_string()))?;
    if reply["ok"] != true {
        return Err(PromoError::Driver(format!("{line}: {raw}")));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use gpui_kit::NoopTextSystem;
    use image::Rgba;

    use super::*;
    use crate::promo::{GlobalSettings, ThemeId, demo_records, demo_settings, open_promo_window};

    #[test]
    fn test_driver_promo_only_accepts_a_logo_requested_by_the_board() -> Result<(), PromoError> {
        let dir = tempfile::tempdir()?;
        let logo = dir.path().join("logo.png");
        let unused = dir.path().join("unused.png");
        let asset =
            Assets::get("logo.png").ok_or_else(|| PromoError::Logo("missing logo".into()))?;
        std::fs::write(&logo, &asset.data)?;
        std::fs::write(&unused, &asset.data)?;
        let settings = demo_settings(ThemeId::default(), Language::new("en"));
        let records = demo_records(&logo, &settings.language)?;
        let mut cx =
            HeadlessAppContext::with_asset_source(Arc::new(NoopTextSystem), Arc::new(Assets));
        let mut driver = ready_session(
            &mut cx,
            |cx| {
                gpui_kit::init(cx);
                cx.set_global(GlobalSettings::at_path(
                    settings,
                    Some(dir.path().join("config.toml")),
                ));
                open_promo_window(records, dir.path(), cx)
            },
            LayoutMode::List,
            dir.path(),
        )?;
        assert_matches!(
            wait_for_logo(&mut cx, &mut driver, &unused.into()),
            Err(PromoError::Logo(_))
        );
        Ok(())
    }

    #[test]
    fn test_driver_promo_grid_shows_pinned_link_and_favorite_tip_without_logo()
    -> Result<(), PromoError> {
        let dir = tempfile::tempdir()?;
        let mut settings = demo_settings(ThemeId::new("ropy-dark"), Language::new("zh-CN"));
        settings.layout.mode = LayoutMode::Grid;
        let records = grid_records(&settings.language)?;
        let mut cx =
            HeadlessAppContext::with_asset_source(Arc::new(NoopTextSystem), Arc::new(Assets));
        let mut driver = ready_session(
            &mut cx,
            |cx| {
                gpui_kit::init(cx);
                cx.set_global(GlobalSettings::at_path(
                    settings,
                    Some(dir.path().join("config.toml")),
                ));
                open_promo_window(records, dir.path(), cx)
            },
            LayoutMode::Grid,
            dir.path(),
        )?;
        for id in ["pin-btn-1", "favorite-btn-4"] {
            let button = command(&mut cx, &mut driver, &format!("find id:{id}"))?;
            assert_eq!(button["elements"][0]["checked"], true, "{id}: {button}");
        }
        Ok(())
    }

    #[test]
    fn test_driver_promo_rejects_blank_frames_before_rounding_corners() -> Result<(), PromoError> {
        let color = Rgba([45, 45, 45, 255]);
        let mut image = RgbaImage::from_pixel(800, 1100, color);
        assert_matches!(prepare_frame(&mut image), Err(PromoError::Driver(_)));
        let content = Rgba([255; 4]);
        image.put_pixel(400, 550, content);
        prepare_frame(&mut image)?;
        for (x, y) in [(0, 0), (799, 0), (0, 1099), (799, 1099)] {
            assert_eq!(image.get_pixel(x, y)[3], 0);
        }
        assert!((0..32).any(|x| (1..255).contains(&image.get_pixel(x, 0)[3])));
        assert_eq!(image.get_pixel(400, 0), &color);
        assert_eq!(image.get_pixel(400, 550), &content);
        Ok(())
    }
}
