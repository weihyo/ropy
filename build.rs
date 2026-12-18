//! Build script for Ropy.
//!
//! Handles platform-specific build tasks such as:
//! - Injecting the build target triple for auto-update platform detection
//! - Rasterizing the vector logo SVG into a multi-resolution ICO on Windows

fn main() {
    let (Ok(host), Ok(target), Ok(target_os)) = (
        std::env::var("HOST"),
        std::env::var("TARGET"),
        std::env::var("CARGO_CFG_TARGET_OS"),
    ) else {
        println!("cargo:error=Cargo must set HOST, TARGET and CARGO_CFG_TARGET_OS");
        std::process::exit(1);
    };
    // Build dependencies and cfg below are selected for the build-script host.
    // Do not silently skip Windows resources or run winres for a non-Windows target.
    if host.contains("-windows-") != (target_os == "windows") {
        println!(
            "cargo:error=cross-OS Windows builds are not supported (HOST={host}, TARGET={target}); use a native Windows runner"
        );
        std::process::exit(1);
    }

    // Procedural macros read catalogues at compile time; track edits and added locales.
    println!("cargo:rerun-if-changed=assets");
    // Inject the build target triple for auto-update platform detection
    println!("cargo:rustc-env=TARGET={target}");

    #[cfg(target_os = "windows")]
    embed_windows_icon();
}

#[cfg(target_os = "windows")]
fn embed_windows_icon() {
    let out_dir = match std::env::var("OUT_DIR") {
        Ok(path) => path,
        Err(error) => {
            println!("cargo:warning=OUT_DIR is not set: {error}");
            return;
        }
    };
    let icon_path = std::path::Path::new(&out_dir).join("logo.ico");
    let svg_bytes = match std::fs::read("assets/logo.svg") {
        Ok(bytes) => bytes,
        Err(error) => {
            println!("cargo:warning=Failed to read assets/logo.svg: {error}");
            return;
        }
    };
    if let Err(error) = write_windows_ico(&svg_bytes, &icon_path) {
        println!("cargo:warning=Failed to generate logo.ico: {error}");
        return;
    }

    let mut res = winres::WindowsResource::new();
    let Some(icon_path_str) = icon_path.to_str() else {
        println!(
            "cargo:warning=Icon path is not valid UTF-8: {}",
            icon_path.display()
        );
        return;
    };
    res.set_icon(icon_path_str);
    if let Err(error) = res.compile() {
        println!("cargo:warning=Failed to compile Windows resource: {error}");
    }
}

#[cfg(target_os = "windows")]
fn write_windows_ico(svg_bytes: &[u8], icon_path: &std::path::Path) -> Result<(), String> {
    use image::{
        ExtendedColorType,
        codecs::ico::{IcoEncoder, IcoFrame},
    };
    use resvg::{
        tiny_skia::{Pixmap, Transform},
        usvg::{Options, Tree},
    };

    const SIZES: [u16; 6] = [16, 24, 32, 48, 64, 256];

    let tree = Tree::from_data(svg_bytes, &Options::default())
        .map_err(|error| format!("parse SVG: {error}"))?;
    let source_size = tree.size();
    let mut frames = Vec::with_capacity(SIZES.len());
    for size in SIZES {
        let side = u32::from(size);
        let mut pixmap =
            Pixmap::new(side, side).ok_or_else(|| format!("allocate {side}x{side} pixmap"))?;
        let scale_x = f32::from(size) / source_size.width();
        let scale_y = f32::from(size) / source_size.height();
        resvg::render(
            &tree,
            Transform::from_scale(scale_x, scale_y),
            &mut pixmap.as_mut(),
        );
        let mut rgba = Vec::with_capacity(pixmap.pixels().len() * 4);
        for pixel in pixmap.pixels() {
            let color = pixel.demultiply();
            rgba.extend_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
        }
        let frame = IcoFrame::as_png(&rgba, side, side, ExtendedColorType::Rgba8)
            .map_err(|error| format!("encode {side}x{side} ICO frame: {error}"))?;
        frames.push(frame);
    }

    let file = std::fs::File::create(icon_path)
        .map_err(|error| format!("create {}: {error}", icon_path.display()))?;
    IcoEncoder::new(file)
        .encode_images(&frames)
        .map_err(|error| format!("write {}: {error}", icon_path.display()))
}
