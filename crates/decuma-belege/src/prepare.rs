//! Preparation of a captured or uploaded picture of a document, without any model (ADR 0053):
//! measure it (sharpness, brightness, glare, resolution, frame fill, cut off at an edge), then
//! deskew, crop to the document and stretch the contrast. The same bytes give the same prepared
//! bytes. The quality gate compares the measurements with documented, configurable limits.
//!
//! The document is found as the bright part of the picture (paper on a darker background, Otsu's
//! threshold); a picture without a darker background (a scan, a screenshot) is the document.
//! ponytail: no corner or perspective detection; a document photographed at a steep angle is
//! deskewed by its main axis only. Add a quadrilateral fit when such photos read badly.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GrayImage, ImageDecoder, ImageReader, Rgb, RgbImage, imageops};
use serde::{Deserialize, Serialize};

/// The media types whose pictures are measured and prepared. Every other file (PDF, XML, HEIC)
/// is handed on as it was stored.
pub const PREPARED_TYPES: [&str; 3] = ["image/jpeg", "image/png", "image/webp"];

/// Long side of the picture the measurements are taken on, in pixels.
const ANALYSIS: u32 = 1000;
/// Long side of a prepared page at most: A4 at 300 dpi.
const MAX_SIDE: u32 = 3508;
/// A skew below this is left as it is, in degrees.
const MIN_SKEW: f32 = 0.5;
/// The contrast step amplifies the brightness at most this much; more turns the noise of a dark
/// photo into grain as strong as the text.
const MAX_GAIN: f32 = 4.0;

/// What the analysis of a picture measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Quality {
    /// False when the file could not be decoded as a picture; every other value is then 0.
    pub decoded: bool,
    /// Size of the picture as stored, in pixels (after its orientation tag).
    pub width: u32,
    pub height: u32,
    /// Edge sharpness, 0 to 1: the steepest brightness steps relative to the contrast.
    pub sharpness: f32,
    /// Mean brightness of the paper after the contrast step, 0 to 255.
    pub brightness: f32,
    /// Share of the document covered by burnt-out highlights, 0 to 1.
    pub glare: f32,
    /// Share of the picture the document takes, 0 to 1.
    pub fill: f32,
    /// The document runs over one to three edges of the picture.
    pub cut_off: bool,
    /// Deviation of the document from upright, in degrees.
    pub skew_degrees: f32,
    /// Height of a line of text on the prepared page (the median), in pixels; 0 when no line was
    /// found.
    #[serde(default)]
    pub text_height: f32,
}

/// The limits of the quality gate. Every field has a default; the installation sets them with
/// `DECUMA_CAPTURE_LIMITS`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// The height of a line of text on the prepared page, at least, in pixels.
    pub min_text_height: f32,
    pub min_sharpness: f32,
    pub min_brightness: f32,
    pub max_glare: f32,
    pub min_fill: f32,
}

impl Default for Limits {
    fn default() -> Self {
        // ponytail: set on the synthetic case catalog (tests/cases/capture); tune on real
        // captures, the limits are configuration.
        Self {
            min_text_height: 10.0,
            min_sharpness: 0.2,
            min_brightness: 90.0,
            max_glare: 0.02,
            min_fill: 0.3,
        }
    }
}

/// Why a picture is below the limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "CaptureProblem")] // the name Problem is the refusal schema of every route
pub enum Problem {
    Unreadable,
    LowResolution,
    TooDark,
    Glare,
    Blurred,
    TooFar,
    CutOff,
}

impl Problem {
    /// One sentence why, in English and German.
    pub fn why(self) -> (&'static str, &'static str) {
        match self {
            Problem::Unreadable => (
                "The file cannot be opened as a picture.",
                "Die Datei lässt sich nicht als Bild öffnen.",
            ),
            Problem::LowResolution => (
                "The resolution is too low to read the figures.",
                "Die Auflösung ist zu gering, um die Zahlen zu lesen.",
            ),
            Problem::TooDark => (
                "The picture is too dark, amounts cannot be made out.",
                "Das Bild ist zu dunkel, Beträge sind nicht zu erkennen.",
            ),
            Problem::Glare => (
                "A bright spot covers part of the Beleg.",
                "Ein heller Fleck verdeckt einen Teil des Belegs.",
            ),
            Problem::Blurred => (
                "The picture is blurred, the text cannot be read reliably.",
                "Das Bild ist unscharf, die Schrift lässt sich nicht sicher lesen.",
            ),
            Problem::TooFar => (
                "The Beleg is too small in the picture; move closer.",
                "Der Beleg ist im Bild zu klein; geh näher heran.",
            ),
            Problem::CutOff => (
                "Part of the Beleg is outside the picture.",
                "Ein Teil des Belegs liegt außerhalb des Bildes.",
            ),
        }
    }
}

impl Limits {
    /// The first limit the picture does not meet, in the order a person fixes them.
    pub fn check(&self, q: &Quality) -> Option<Problem> {
        if !q.decoded {
            Some(Problem::Unreadable)
        } else if q.cut_off {
            Some(Problem::CutOff)
        } else if q.fill < self.min_fill {
            Some(Problem::TooFar)
        } else if q.brightness < self.min_brightness {
            Some(Problem::TooDark)
        } else if q.glare > self.max_glare {
            Some(Problem::Glare)
        } else if q.sharpness < self.min_sharpness {
            Some(Problem::Blurred)
        } else if q.text_height < self.min_text_height {
            Some(Problem::LowResolution)
        } else {
            None
        }
    }

    /// The first page (0-based) of a document below the limits, with why: one page refuses all.
    pub fn check_pages<'a>(&self, pages: impl IntoIterator<Item = &'a Quality>) -> Option<(usize, Problem)> {
        pages
            .into_iter()
            .enumerate()
            .find_map(|(i, q)| Some((i, self.check(q)?)))
    }

    /// From `key=value` pairs separated by commas, over the defaults.
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut l = Self::default();
        for pair in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = pair
                .split_once('=')
                .ok_or_else(|| format!("{pair:?} is not key=value"))?;
            let f = || v.trim().parse::<f32>().map_err(|_| format!("{k}: {v:?} is no number"));
            match k.trim() {
                "min_text_height" => l.min_text_height = f()?,
                "min_sharpness" => l.min_sharpness = f()?,
                "min_brightness" => l.min_brightness = f()?,
                "max_glare" => l.max_glare = f()?,
                "min_fill" => l.min_fill = f()?,
                other => return Err(format!("unknown limit {other:?}")),
            }
        }
        Ok(l)
    }
}

/// A prepared page: JPEG bytes, upright, cropped to the document.
pub struct Prepared {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub quality: Quality,
}

pub const PREPARED_MEDIA_TYPE: &str = "image/jpeg";

fn undecoded() -> Quality {
    Quality {
        decoded: false,
        width: 0,
        height: 0,
        sharpness: 0.0,
        brightness: 0.0,
        glare: 0.0,
        fill: 0.0,
        cut_off: false,
        skew_degrees: 0.0,
        text_height: 0.0,
    }
}

fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut d = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let o = d.orientation().ok();
    let mut img = DynamicImage::from_decoder(d).ok()?;
    if let Some(o) = o {
        img.apply_orientation(o);
    }
    Some(img)
}

/// Measures and prepares a picture. `Err` with the measurements when it cannot be decoded.
pub fn prepare(bytes: &[u8]) -> Result<Prepared, Quality> {
    let img = decode(bytes).ok_or_else(undecoded)?;
    let (w, h) = (img.width(), img.height());
    let mut rgb = img.to_rgb8();
    drop(img);
    let m = measure(&small(&rgb));
    let mut quality = Quality {
        decoded: true,
        width: w,
        height: h,
        sharpness: m.sharpness,
        brightness: m.brightness,
        glare: m.glare,
        fill: m.fill,
        cut_off: m.edges > 0 && m.edges < 4,
        skew_degrees: m.skew,
        text_height: 0.0,
    };
    let mut found = m;
    if found.skew.abs() >= MIN_SKEW {
        rgb = rotate(&rgb, -found.skew);
        found = measure(&small(&rgb));
    }
    let s = rgb.width().max(rgb.height()) as f32 / ANALYSIS.min(rgb.width().max(rgb.height())) as f32;
    let (x0, y0) = ((found.x0 as f32 * s) as u32, (found.y0 as f32 * s) as u32);
    let x1 = (((found.x1 + 1) as f32 * s).ceil() as u32).min(rgb.width());
    let y1 = (((found.y1 + 1) as f32 * s).ceil() as u32).min(rgb.height());
    let mut page = imageops::crop_imm(&rgb, x0, y0, x1 - x0, y1 - y0).to_image();
    drop(rgb);
    stretch(&mut page);
    if page.width().max(page.height()) > MAX_SIDE {
        let f = MAX_SIDE as f32 / page.width().max(page.height()) as f32;
        let (nw, nh) = ((page.width() as f32 * f) as u32, (page.height() as f32 * f) as u32);
        page = imageops::thumbnail(&page, nw.max(1), nh.max(1));
    }
    // Brightness and text are judged on what the reader gets: the prepared page (D-342).
    let g = small(&page);
    quality.brightness = measure(&g).brightness;
    quality.text_height = text_height(&g) * page.width().max(page.height()) as f32 / g.width().max(g.height()) as f32;
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, 90)
        .encode_image(&page)
        .map_err(|_| quality.clone())?;
    Ok(Prepared {
        bytes: out,
        width: page.width(),
        height: page.height(),
        quality,
    })
}

/// The brightness of a picture, scaled to `ANALYSIS` on its long side.
fn small(rgb: &RgbImage) -> GrayImage {
    let (w, h) = rgb.dimensions();
    let f = (ANALYSIS as f32 / w.max(h) as f32).min(1.0);
    let small = imageops::thumbnail(rgb, ((w as f32 * f) as u32).max(1), ((h as f32 * f) as u32).max(1));
    DynamicImage::ImageRgb8(small).to_luma8()
}

/// The document found in the analysis picture: its box (inclusive), the edges it touches and
/// the measurements.
struct Found {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    edges: u8,
    fill: f32,
    brightness: f32,
    glare: f32,
    sharpness: f32,
    skew: f32,
}

fn otsu(hist: &[u64; 256]) -> u8 {
    let total: u64 = hist.iter().sum();
    let sum: f64 = hist.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
    let (mut wb, mut sb, mut best, mut t) = (0f64, 0f64, -1f64, 0u8);
    for (i, &c) in hist.iter().enumerate() {
        wb += c as f64;
        if wb == 0.0 {
            continue;
        }
        let wf = total as f64 - wb;
        if wf == 0.0 {
            break;
        }
        sb += i as f64 * c as f64;
        let (mb, mf) = (sb / wb, (sum - sb) / wf);
        let between = wb * wf * (mb - mf) * (mb - mf);
        if between > best {
            best = between;
            t = i as u8;
        }
    }
    t
}

/// The value below which `share` of the counted pixels lie.
fn percentile(hist: &[u64; 256], share: f64) -> u8 {
    let total: u64 = hist.iter().sum();
    let goal = (total as f64 * share) as u64;
    let mut n = 0;
    for (i, &c) in hist.iter().enumerate() {
        n += c;
        if n > goal {
            return i as u8;
        }
    }
    255
}

fn measure(g: &GrayImage) -> Found {
    let (w, h) = g.dimensions();
    let mut hist = [0u64; 256];
    for p in g.pixels() {
        hist[p.0[0] as usize] += 1;
    }
    let t = otsu(&hist);
    // The box of the bright part, leaving out rows and columns with only a few bright pixels.
    let (mut rows, mut cols) = (vec![0u32; h as usize], vec![0u32; w as usize]);
    for (x, y, p) in g.enumerate_pixels() {
        if p.0[0] > t {
            rows[y as usize] += 1;
            cols[x as usize] += 1;
        }
    }
    let span = |v: &[u32], n: u32| {
        let min = (n / 100).max(2);
        let first = v.iter().position(|&c| c >= min)?;
        let last = v.iter().rposition(|&c| c >= min)?;
        Some((first as u32, last as u32))
    };
    let (x0, x1, y0, y1) = match (span(&cols, h), span(&rows, w)) {
        (Some((x0, x1)), Some((y0, y1))) => (x0, x1, y0, y1),
        _ => (0, w - 1, 0, h - 1),
    };
    let margin = 2;
    let edges = [x0 <= margin, y0 <= margin, x1 + margin >= w - 1, y1 + margin >= h - 1]
        .iter()
        .filter(|&&e| e)
        .count() as u8;
    let fill = ((x1 - x0 + 1) * (y1 - y0 + 1)) as f32 / (w * h) as f32;

    let (mut inner, mut paper) = ([0u64; 256], [0u64; 256]);
    let (mut grad, mut m) = ([0u64; 256], [0f64; 6]);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let v = g.get_pixel(x, y).0[0];
            inner[v as usize] += 1;
            if v > t {
                paper[v as usize] += 1;
                let (fx, fy) = (x as f64, y as f64);
                m[0] += 1.0;
                m[1] += fx;
                m[2] += fy;
                m[3] += fx * fx;
                m[4] += fy * fy;
                m[5] += fx * fy;
            }
            if x < x1 {
                grad[v.abs_diff(g.get_pixel(x + 1, y).0[0]) as usize] += 1;
            }
            if y < y1 {
                grad[v.abs_diff(g.get_pixel(x, y + 1).0[0]) as usize] += 1;
            }
        }
    }
    let n_paper: u64 = paper.iter().sum();
    let brightness = if n_paper == 0 {
        0.0
    } else {
        (paper.iter().enumerate().map(|(i, &c)| i as u64 * c).sum::<u64>() as f64 / n_paper as f64) as f32
    };
    // Burnt-out highlights on paper that is not itself white (a scan's white is the paper): a
    // clipped pixel counts only when its eight neighbours are clipped too, so the single bright
    // pixels a JPEG leaves along fine print on bright paper are no glare.
    let n_inner: u64 = inner.iter().sum();
    let glare = if n_paper == 0 || percentile(&paper, 0.5) >= 245 {
        0.0
    } else {
        let clipped = |x: u32, y: u32| g.get_pixel(x, y).0[0] >= 250;
        let burnt = (y0.max(1)..=y1.min(h - 2))
            .flat_map(|y| (x0.max(1)..=x1.min(w - 2)).map(move |x| (x, y)))
            .filter(|&(x, y)| clipped(x, y) && (y - 1..=y + 1).all(|j| (x - 1..=x + 1).all(|i| clipped(i, j))))
            .count();
        burnt as f32 / n_inner as f32
    };
    // The steepest 0.2 % of the steps between neighbours, relative to the contrast: about 1 for a
    // hard edge, falling as the edge is spread over more pixels.
    let contrast = percentile(&inner, 0.99).saturating_sub(percentile(&inner, 0.01));
    let sharpness = if contrast < 30 {
        0.0
    } else {
        let k = ((grad.iter().sum::<u64>() as f64 * 0.002) as u64).max(1);
        let (mut n, mut s) = (0u64, 0f64);
        for (i, &c) in grad.iter().enumerate().rev() {
            let take = c.min(k - n);
            n += take;
            s += take as f64 * i as f64;
            if n == k {
                break;
            }
        }
        ((s / n as f64) / contrast as f64).min(1.0) as f32
    };
    // The main axis of the paper from its second moments; a document filling the picture (a scan)
    // and a square one are left as they are.
    let skew = if edges == 4 || m[0] == 0.0 {
        0.0
    } else {
        let (mx, my) = (m[1] / m[0], m[2] / m[0]);
        let (u20, u02, u11) = (m[3] / m[0] - mx * mx, m[4] / m[0] - my * my, m[5] / m[0] - mx * my);
        let ecc = ((u20 - u02).powi(2) + 4.0 * u11 * u11).sqrt() / (u20 + u02);
        if ecc < 0.1 {
            0.0
        } else {
            let mut d = (0.5 * (2.0 * u11).atan2(u20 - u02)).to_degrees();
            while d > 45.0 {
                d -= 90.0;
            }
            while d <= -45.0 {
                d += 90.0;
            }
            d as f32
        }
    };
    Found {
        x0,
        y0,
        x1,
        y1,
        edges,
        fill,
        brightness,
        glare,
        sharpness,
        skew,
    }
}

/// Rotates by `degrees` (clockwise on screen) about the centre, on a canvas large enough for every
/// corner, filled black; bilinear.
pub fn rotate(src: &RgbImage, degrees: f32) -> RgbImage {
    let (w, h) = src.dimensions();
    let (s, c) = degrees.to_radians().sin_cos();
    let nw = (w as f32 * c.abs() + h as f32 * s.abs()).ceil() as u32;
    let nh = (w as f32 * s.abs() + h as f32 * c.abs()).ceil() as u32;
    let (cx, cy, ncx, ncy) = (w as f32 / 2.0, h as f32 / 2.0, nw as f32 / 2.0, nh as f32 / 2.0);
    let mut out = RgbImage::new(nw, nh);
    for (x, y, p) in out.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 + 0.5 - ncx, y as f32 + 0.5 - ncy);
        let sx = c * dx + s * dy + cx - 0.5;
        let sy = -s * dx + c * dy + cy - 0.5;
        if sx < 0.0 || sy < 0.0 || sx > (w - 1) as f32 || sy > (h - 1) as f32 {
            continue;
        }
        let (x0, y0) = (sx as u32, sy as u32);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
        let (a, b, cc, d) = (
            src.get_pixel(x0, y0),
            src.get_pixel(x1, y0),
            src.get_pixel(x0, y1),
            src.get_pixel(x1, y1),
        );
        *p = Rgb(std::array::from_fn(|i| {
            let top = a.0[i] as f32 * (1.0 - fx) + b.0[i] as f32 * fx;
            let bottom = cc.0[i] as f32 * (1.0 - fx) + d.0[i] as f32 * fx;
            (top * (1.0 - fy) + bottom * fy + 0.5) as u8
        }));
    }
    out
}

/// The median height of the lines of text, in pixels of `g`: runs of at least two rows holding
/// ink. Ink is darker than its surroundings (a shadow across the page is not ink); the margin, a
/// column dark in most rows (a strip of table left by the crop, a vertical rule) and a row dark
/// across nearly all of the page are not text.
fn text_height(g: &GrayImage) -> f32 {
    let (w, h) = g.dimensions();
    let around = imageops::fast_blur(g, w.max(h) as f32 / 20.0);
    let mut hist = [0u64; 256];
    for p in g.pixels() {
        hist[p.0[0] as usize] += 1;
    }
    let step = ((percentile(&hist, 0.99).saturating_sub(percentile(&hist, 0.01))) / 4).max(20);
    let m = w / 50;
    let ink = |x: u32, y: u32| {
        x >= m && x + m < w && g.get_pixel(x, y).0[0].saturating_add(step) < around.get_pixel(x, y).0[0]
    };
    let mut cols = vec![0u32; w as usize];
    for y in 0..h {
        for x in 0..w {
            cols[x as usize] += ink(x, y) as u32;
        }
    }
    let min = (w / 200).max(2) as usize;
    let (mut runs, mut run) = (vec![], 0u32);
    for y in 0..=h {
        let n = if y < h {
            (0..w).filter(|&x| cols[x as usize] <= h / 2 && ink(x, y)).count()
        } else {
            0
        };
        if n >= min && n <= w as usize * 9 / 10 {
            run += 1;
        } else {
            if run >= 2 {
                runs.push(run);
            }
            run = 0;
        }
    }
    runs.sort_unstable();
    runs.get(runs.len() / 2).map_or(0.0, |&r| r as f32)
}

/// Stretches the brightness so that the darkest and brightest percent reach black and white, by
/// at most `MAX_GAIN`.
fn stretch(page: &mut RgbImage) {
    let mut hist = [0u64; 256];
    for p in page.pixels().step_by(7) {
        let [r, g, b] = p.0;
        hist[((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as usize] += 1;
    }
    let (lo, hi) = (percentile(&hist, 0.01), percentile(&hist, 0.99));
    if hi <= lo || (lo == 0 && hi == 255) {
        return;
    }
    let gain = (255.0 / (hi - lo) as f32).min(MAX_GAIN);
    let lut: [u8; 256] = std::array::from_fn(|v| ((v as f32 - lo as f32) * gain).clamp(0.0, 255.0) as u8);
    for p in page.pixels_mut() {
        p.0 = p.0.map(|v| lut[v as usize]);
    }
}
