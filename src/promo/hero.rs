//! The README hero layers two unmodified Driver captures over a soft backdrop.

use std::path::Path;

use image::{
    GrayImage, Luma, Rgba, RgbaImage,
    imageops::{self, FilterType},
};

use super::{PromoError, screenshot};

pub(super) fn compose(output: &Path, list: &Path, grid: &Path) -> Result<(), PromoError> {
    let list = image::open(list)?.into_rgba8();
    let grid = image::open(grid)?.into_rgba8();
    screenshot::validate_frame(&list)?;
    screenshot::validate_frame(&grid)?;

    let mut canvas = backdrop();
    // Leave the list's text and filter icons visible behind the grid.
    place(&mut canvas, &list, 198, 78, 720);
    place(&mut canvas, &grid, 792, 166, 768);
    screenshot::round_corners(&mut canvas, 50);
    canvas.save(output)?;
    Ok(())
}

fn backdrop() -> RgbaImage {
    // Interpolate on a 1:10 canvas. The mint and sand highlights echo the
    // logo and the two color records without tinting the windows.
    let stops = [
        (0.0, 4.0, [180, 217, 214]),
        (16.0, 130.0, [104, 154, 157]),
        (92.0, 36.0, [244, 243, 220]),
        (145.0, 140.0, [199, 217, 206]),
        (180.0, 8.0, [255, 227, 186]),
    ];
    let field = RgbaImage::from_fn(176, 132, |x, y| {
        let mut channels = [0.0; 3];
        let mut total = 0.0;
        for (sx, sy, rgb) in stops {
            let dx = f64::from(x) - sx;
            let dy = f64::from(y) - sy;
            let weight = dx.mul_add(dx, dy * dy).max(1.0).recip();
            for (channel, value) in channels.iter_mut().zip(rgb) {
                *channel = f64::from(value).mul_add(weight, *channel);
            }
            total += weight;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a weighted average of byte channels stays in the byte range"
        )]
        let [r, g, b] = channels.map(|channel| (channel / total).round() as u8);
        Rgba([r, g, b, 255])
    });
    imageops::resize(
        &imageops::blur(&field, 12.0),
        1760,
        1320,
        FilterType::Triangle,
    )
}

fn place(canvas: &mut RgbaImage, frame: &RgbaImage, x: i64, y: i64, width: u32) {
    const PAD: u32 = 72;
    let height = width * frame.height() / frame.width();
    let window = imageops::resize(frame, width, height, FilterType::Lanczos3);
    let mut mask = GrayImage::new(width + 2 * PAD, height + 2 * PAD);
    for (x, y, pixel) in window.enumerate_pixels() {
        mask.put_pixel(x + PAD, y + PAD, Luma([pixel[3]]));
    }
    // A broad ambient shadow and a short contact shadow follow the alpha mask.
    for (blur, offset, percent) in [(24.0, 20, 30_u16), (4.0, 3, 15_u16)] {
        let blurred = imageops::fast_blur(&mask, blur);
        let shadow = RgbaImage::from_fn(blurred.width(), blurred.height(), |x, y| {
            let alpha = u16::from(blurred.get_pixel(x, y)[0]) * percent / 100;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "opacity only reduces the input alpha"
            )]
            Rgba([14, 34, 40, alpha as u8])
        });
        imageops::overlay(
            canvas,
            &shadow,
            x - i64::from(PAD),
            y - i64::from(PAD) + offset,
        );
    }
    let mut outline = RgbaImage::from_pixel(width + 2, height + 2, Rgba([123, 133, 142, 128]));
    screenshot::round_corners(&mut outline, width / 25 + 1);
    imageops::overlay(canvas, &outline, x - 1, y - 1);
    imageops::overlay(canvas, &window, x, y);
}
