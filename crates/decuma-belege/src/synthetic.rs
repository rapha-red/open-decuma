//! Synthetic captures for tests: a page with lines of "text" photographed on a dark table, with
//! the faults of a real capture (blur, low light, glare, skew, cut off, too far). Written fresh,
//! no real document; used by the case catalog `tests/cases/capture` and the server tests.

use image::{Rgb, RgbImage, imageops};
use serde::Deserialize;

/// One capture, as a case file gives it. Sizes are pixels of the picture; `scale` is the page's
/// long side relative to the picture's.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Capture {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    /// Rotation of the page, degrees clockwise.
    pub angle: f32,
    /// Shift of the page down, relative to the picture's height.
    pub shift: f32,
    /// Gaussian blur, sigma in pixels.
    pub blur: f32,
    /// Factor on every pixel (below 1: darker).
    pub light: f32,
    /// Radius of a burnt-out spot relative to the page width.
    pub glare: f32,
    pub paper: u8,
    pub background: u8,
    /// The page lies across (landscape).
    pub landscape: bool,
    /// The lines are fine print: strokes two pixels wide, two apart, as on a small Kassenbon.
    pub fine: bool,
    /// Varies the lines, so that two captures differ.
    pub seed: u32,
    /// `jpeg` (default) or `png`.
    pub format: String,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            width: 1500,
            height: 2000,
            scale: 0.85,
            angle: 0.0,
            shift: 0.0,
            blur: 0.0,
            light: 1.0,
            glare: 0.0,
            paper: 225,
            background: 45,
            landscape: false,
            fine: false,
            seed: 1,
            format: "jpeg".into(),
        }
    }
}

impl Capture {
    pub fn image(&self) -> RgbImage {
        let (w, h) = (self.width as f32, self.height as f32);
        let long = w.max(h) * self.scale;
        let (dw, dh) = if self.landscape {
            (long, long / 1.414)
        } else {
            (long / 1.414, long)
        };
        let (cx, cy) = (w / 2.0, h / 2.0 + self.shift * h);
        let (s, c) = self.angle.to_radians().sin_cos();
        let mut img = RgbImage::from_pixel(self.width, self.height, Rgb([self.background; 3]));
        for (x, y, p) in img.enumerate_pixels_mut() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let u = (c * dx + s * dy) / dw + 0.5;
            let v = (-s * dx + c * dy) / dh + 0.5;
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                continue;
            }
            let g = if self.glare > 0.0 && ((u - 0.6) * dw).hypot((v - 0.4) * dh) < self.glare * dw {
                255
            } else if self.text(u, v) && !(self.fine && (u * dw) as u32 % 4 >= 2) {
                35
            } else {
                self.paper
            };
            *p = Rgb([g; 3]);
        }
        if self.blur > 0.0 {
            img = imageops::fast_blur(&img, self.blur);
        }
        if self.light != 1.0 {
            for p in img.pixels_mut() {
                p.0 = p.0.map(|v| (v as f32 * self.light).min(255.0) as u8);
            }
        }
        img
    }

    fn text(&self, u: f32, v: f32) -> bool {
        if !(0.08..0.92).contains(&v) || u < 0.08 {
            return false;
        }
        let line = ((v - 0.08) / 0.04) as u32;
        let within = (v - 0.08) - line as f32 * 0.04 < 0.014;
        let len = 0.25
            + ((line
                .wrapping_mul(2_654_435_761)
                .wrapping_add(self.seed.wrapping_mul(40_503)))
                % 60) as f32
                / 100.0;
        within && u < 0.08 + len
    }

    /// The capture encoded as its `format`.
    pub fn bytes(&self) -> Vec<u8> {
        let img = self.image();
        let mut out = std::io::Cursor::new(vec![]);
        let f = if self.format == "png" {
            image::ImageFormat::Png
        } else {
            image::ImageFormat::Jpeg
        };
        img.write_to(&mut out, f).expect("encode a synthetic capture");
        out.into_inner()
    }

    pub fn media_type(&self) -> &'static str {
        if self.format == "png" {
            "image/png"
        } else {
            "image/jpeg"
        }
    }
}
