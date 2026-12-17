//! Upload decoded pictures as egui textures within the GPU's size limit.
//!
//! The main stream is 2560×1944. egui refuses (debug) or the GPU rejects
//! (release) a texture whose side exceeds `max_texture_side`, which some
//! adapters and software renderers cap at 2048, so oversized pictures are
//! box-downscaled by the smallest integer factor that fits.

use eframe::egui;

/// Build the image for `rgba` (`width`×`height`, RGBA8), downscaled if a side
/// exceeds `max_side`.
pub fn fitted_image(width: usize, height: usize, rgba: &[u8], max_side: usize) -> egui::ColorImage {
    let factor = width.max(height).div_ceil(max_side.max(1)).max(1);
    if factor == 1 || width == 0 || height == 0 {
        return egui::ColorImage::from_rgba_unmultiplied([width, height], rgba);
    }
    let (w, h) = ((width / factor).max(1), (height / factor).max(1));
    let mut out = vec![0u8; w * h * 4];
    let n = (factor * factor) as u32;
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            for dy in 0..factor {
                let row = (y * factor + dy).min(height - 1) * width;
                for dx in 0..factor {
                    let i = (row + (x * factor + dx).min(width - 1)) * 4;
                    for (s, v) in sum.iter_mut().zip(&rgba[i..i + 4]) {
                        *s += u32::from(*v);
                    }
                }
            }
            let o = (y * w + x) * 4;
            for (d, s) in out[o..o + 4].iter_mut().zip(sum) {
                *d = (s / n) as u8;
            }
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([w, h], &out)
}

/// Replace or create `slot`'s texture with the picture.
pub fn upload(
    ctx: &egui::Context,
    slot: &mut Option<egui::TextureHandle>,
    name: impl Into<String>,
    width: usize,
    height: usize,
    rgba: &[u8],
) {
    let max_side = ctx.input(|i| i.max_texture_side);
    let image = fitted_image(width, height, rgba, max_side);
    match slot {
        Some(t) => t.set(image, egui::TextureOptions::LINEAR),
        None => *slot = Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_pictures_are_unchanged() {
        let img = fitted_image(4, 2, &[7u8; 32], 2048);
        assert_eq!(img.size, [4, 2]);
    }

    #[test]
    fn main_stream_fits_a_2048_limit() {
        let rgba = vec![200u8; 2560 * 1944 * 4];
        let img = fitted_image(2560, 1944, &rgba, 2048);
        assert_eq!(img.size, [1280, 972]);
        assert!(img.size[0] <= 2048 && img.size[1] <= 2048);
        assert_eq!(
            img.pixels[0],
            egui::Color32::from_rgba_unmultiplied(200, 200, 200, 200)
        );
    }

    #[test]
    fn box_filter_averages() {
        // 2×1 picture, black and white, into 1×1 grey.
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255];
        let img = fitted_image(2, 1, &rgba, 1);
        assert_eq!(img.size, [1, 1]);
        assert_eq!(img.pixels[0], egui::Color32::from_rgb(127, 127, 127));
    }
}
