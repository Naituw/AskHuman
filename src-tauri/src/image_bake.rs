//! Local raster baking of vector image annotations (spec `attachment-annotations` §6).
//!
//! Clients (Desktop popup, iOS app, remote Console) submit lightweight normalized vector marks
//! (`0.0..=1.0` in EXIF-upright space). The owning Mac/PC daemon decodes the original image,
//! applies EXIF orientation, caps the long edge at `MAX_BAKED_LONG_EDGE`, renders high-contrast
//! numbered markers (`1..=50`) with a white halo for both light and dark backgrounds, and writes
//! a lossless PNG copy under `temp/askhuman/<request_id>/annotated/`. The original file on disk
//! is never modified.

use crate::annotations::{ImageMark, ImageMarkGeometry};
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// Longest baked edge in pixels; larger originals are downscaled proportionally to keep PNG
/// payloads fast for MCP base64 inlining while preserving the clean original on disk.
pub const MAX_BAKED_LONG_EDGE: u32 = 2560;

/// Maximum input image bytes accepted by the baker (matches `image_resource::IMAGE_BYTES`).
const MAX_SOURCE_BYTES: usize = 20 * 1024 * 1024;
/// Maximum input image pixel count accepted by the baker (matches `image_resource::IMAGE_PIXELS`).
const MAX_SOURCE_PIXELS: u64 = 40_000_000;
/// Maximum single dimension accepted by the decoder.
const MAX_SOURCE_DIM: u32 = 32_768;
/// Maximum decoder allocation ceiling.
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;

/// Primary annotation stroke and badge fill (`#AF52DE`, unified annotation purple).
const MARK_ACCENT: Rgba<u8> = Rgba([175, 82, 222, 255]);
/// Outer halo and badge text/border color for readability on both dark and light screenshots.
const MARK_WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);

/// In-memory result of baking vector marks onto an image.
#[derive(Debug, Clone)]
pub struct BakedCanvas {
    pub png: Vec<u8>,
    pub baked_width: u32,
    pub baked_height: u32,
    pub natural_width: u32,
    pub natural_height: u32,
}

/// On-disk result of baking vector marks for one annotated image.
#[derive(Debug, Clone)]
pub struct BakedImage {
    pub annotated_path: String,
    pub original_path: String,
    pub baked_width: u32,
    pub baked_height: u32,
    pub natural_width: u32,
    pub natural_height: u32,
}

#[derive(Debug)]
pub enum BakeError {
    TooLarge,
    Io(std::io::Error),
    Decode(String),
    Encode(String),
}

impl std::fmt::Display for BakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BakeError::TooLarge => write!(f, "source image exceeds baking size limits"),
            BakeError::Io(err) => write!(f, "cannot read/write image: {err}"),
            BakeError::Decode(msg) => write!(f, "cannot decode image: {msg}"),
            BakeError::Encode(msg) => write!(f, "cannot encode baked PNG: {msg}"),
        }
    }
}

impl std::error::Error for BakeError {}

/// Decodes `original_bytes`, applies EXIF orientation, caps the long edge to `MAX_BAKED_LONG_EDGE`,
/// paints `marks` with high-contrast numbered badges, and encodes a PNG.
pub fn bake_image_bytes(
    original_bytes: &[u8],
    marks: &[ImageMark],
) -> Result<BakedCanvas, BakeError> {
    if original_bytes.len() > MAX_SOURCE_BYTES {
        return Err(BakeError::TooLarge);
    }
    let mut reader = ImageReader::new(Cursor::new(original_bytes))
        .with_guessed_format()
        .map_err(|e| BakeError::Decode(e.to_string()))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_DIM);
    limits.max_image_height = Some(MAX_SOURCE_DIM);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);

    let mut decoder = reader
        .into_decoder()
        .map_err(|e| BakeError::Decode(e.to_string()))?;
    let (raw_w, raw_h) = decoder.dimensions();
    if raw_w == 0 || raw_h == 0 || (raw_w as u64) * (raw_h as u64) > MAX_SOURCE_PIXELS {
        return Err(BakeError::TooLarge);
    }
    let orientation = decoder.orientation().ok();
    let mut picture =
        DynamicImage::from_decoder(decoder).map_err(|e| BakeError::Decode(e.to_string()))?;
    if let Some(orient) = orientation {
        picture.apply_orientation(orient);
    }
    let natural_width = picture.width();
    let natural_height = picture.height();
    if natural_width == 0 || natural_height == 0 {
        return Err(BakeError::Decode("empty image".into()));
    }

    let resized = if natural_width.max(natural_height) > MAX_BAKED_LONG_EDGE {
        picture.resize(
            MAX_BAKED_LONG_EDGE,
            MAX_BAKED_LONG_EDGE,
            FilterType::Lanczos3,
        )
    } else {
        picture
    };
    let mut canvas = resized.to_rgba8();
    let baked_width = canvas.width();
    let baked_height = canvas.height();

    draw_marks(&mut canvas, marks);

    let mut png = Vec::new();
    DynamicImage::ImageRgba8(canvas)
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| BakeError::Encode(e.to_string()))?;

    Ok(BakedCanvas {
        png,
        baked_width,
        baked_height,
        natural_width,
        natural_height,
    })
}

/// Reads `source_path`, bakes `marks`, and writes a PNG copy into `out_dir`.
pub fn bake_image_to_dir(
    source_path: &Path,
    out_dir: &Path,
    stem_hint: &str,
    slot: usize,
    marks: &[ImageMark],
) -> Result<BakedImage, BakeError> {
    let meta = std::fs::metadata(source_path).map_err(BakeError::Io)?;
    if meta.len() > MAX_SOURCE_BYTES as u64 {
        return Err(BakeError::TooLarge);
    }
    let bytes = std::fs::read(source_path).map_err(BakeError::Io)?;
    let baked = bake_image_bytes(&bytes, marks)?;

    std::fs::create_dir_all(out_dir).map_err(BakeError::Io)?;
    let stem = sanitize_filename_stem(stem_hint);
    let filename = format!("{stem}-{slot}-annotated.png");
    let target = out_dir.join(filename);
    write_atomic(&target, &baked.png).map_err(BakeError::Io)?;

    Ok(BakedImage {
        annotated_path: target.to_string_lossy().into_owned(),
        original_path: source_path.to_string_lossy().into_owned(),
        baked_width: baked.baked_width,
        baked_height: baked.baked_height,
        natural_width: baked.natural_width,
        natural_height: baked.natural_height,
    })
}

/// Convenience helper targeting `temp/askhuman/<request_id>/annotated/`.
pub fn bake_to_request_dir(
    request_id: &str,
    source_path: &Path,
    stem_hint: &str,
    slot: usize,
    marks: &[ImageMark],
) -> Result<BakedImage, BakeError> {
    let dir = annotated_dir_for_request(request_id);
    bake_image_to_dir(source_path, &dir, stem_hint, slot, marks)
}

/// Directory storing baked annotated copies for `request_id`.
pub fn annotated_dir_for_request(request_id: &str) -> PathBuf {
    crate::paths::request_temp_dir(request_id).join("annotated")
}

fn write_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = target.with_extension(format!("png.tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, target)?;
    Ok(())
}

fn sanitize_filename_stem(raw: &str) -> String {
    let base = Path::new(raw)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    let truncated: String = trimmed.chars().take(48).collect();
    if truncated.is_empty() {
        "image".to_string()
    } else {
        truncated
    }
}

fn draw_marks(canvas: &mut RgbaImage, marks: &[ImageMark]) {
    let w = canvas.width() as f32;
    let h = canvas.height() as f32;
    let short_edge = w.min(h);
    let stroke = (short_edge * 0.004).round().clamp(2.0, 8.0);
    let halo = (stroke * 0.45).max(1.5);
    let badge_r = (short_edge * 0.018).round().clamp(12.0, 32.0);

    // Draw shapes first so numbered badges stay crisp on top of overlapping boxes/arrows.
    for mark in marks {
        match mark.geometry {
            ImageMarkGeometry::Box { x, y, w: bw, h: bh } => {
                let x0 = (x as f32 * w).clamp(0.0, w - 1.0);
                let y0 = (y as f32 * h).clamp(0.0, h - 1.0);
                let x1 = ((x + bw) as f32 * w).clamp(x0 + 1.0, w);
                let y1 = ((y + bh) as f32 * h).clamp(y0 + 1.0, h);
                let radius = (stroke * 1.5).min((x1 - x0) * 0.25).min((y1 - y0) * 0.25);
                let rect = RectF { x0, y0, x1, y1 };
                draw_rounded_rect_stroke(canvas, rect, radius, stroke + halo * 2.0, MARK_WHITE);
                draw_rounded_rect_stroke(canvas, rect, radius, stroke, MARK_ACCENT);
            }
            ImageMarkGeometry::Arrow { x1, y1, x2, y2 } => {
                let sx = (x1 as f32 * w).clamp(0.0, w - 1.0);
                let sy = (y1 as f32 * h).clamp(0.0, h - 1.0);
                let ex = (x2 as f32 * w).clamp(0.0, w - 1.0);
                let ey = (y2 as f32 * h).clamp(0.0, h - 1.0);
                draw_arrow(canvas, sx, sy, ex, ey, stroke, halo);
            }
            ImageMarkGeometry::Pin { x, y } => {
                let px = (x as f32 * w).clamp(0.0, w - 1.0);
                let py = (y as f32 * h).clamp(0.0, h - 1.0);
                draw_pin_pointer(canvas, px, py, badge_r, halo);
            }
        }
    }

    for mark in marks {
        let (cx, cy) = match mark.geometry {
            ImageMarkGeometry::Box { x, y, .. } => {
                let x0 = x as f32 * w;
                let y0 = y as f32 * h;
                // Anchor near the top-left corner, nudging inside canvas edges when near borders.
                let preferred_x = x0;
                let preferred_y = if y0 >= badge_r * 1.3 {
                    y0 - badge_r * 0.35
                } else {
                    y0 + badge_r * 1.15
                };
                (preferred_x, preferred_y)
            }
            ImageMarkGeometry::Arrow { x1, y1, .. } => (x1 as f32 * w, y1 as f32 * h),
            ImageMarkGeometry::Pin { x, y } => {
                let px = x as f32 * w;
                let py = (y as f32 * h) - badge_r * 1.15;
                (px, py)
            }
        };
        let clamped_x = cx.clamp(
            badge_r + halo + 1.0,
            (w - badge_r - halo - 1.0).max(badge_r),
        );
        let clamped_y = cy.clamp(
            badge_r + halo + 1.0,
            (h - badge_r - halo - 1.0).max(badge_r),
        );
        draw_badge(canvas, clamped_x, clamped_y, badge_r, halo, mark.number);
    }
}

fn blend_pixel(canvas: &mut RgbaImage, x: i32, y: i32, color: Rgba<u8>, alpha: f32) {
    if x < 0 || y < 0 || x >= canvas.width() as i32 || y >= canvas.height() as i32 {
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.001 {
        return;
    }
    let dst = canvas.get_pixel_mut(x as u32, y as u32);
    let inv = 1.0 - a;
    dst[0] = (color[0] as f32 * a + dst[0] as f32 * inv).round() as u8;
    dst[1] = (color[1] as f32 * a + dst[1] as f32 * inv).round() as u8;
    dst[2] = (color[2] as f32 * a + dst[2] as f32 * inv).round() as u8;
    dst[3] = (255.0 * a + dst[3] as f32 * inv).round().min(255.0) as u8;
}

/// Signed distance to a rounded rectangle centered at `(cx, cy)` with half-extents `(hx, hy)`.
fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - hx + r;
    let qy = (py - cy).abs() - hy + r;
    let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    out + inside - r
}

#[derive(Clone, Copy)]
struct RectF {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

fn draw_rounded_rect_stroke(
    canvas: &mut RgbaImage,
    rect: RectF,
    radius: f32,
    thickness: f32,
    color: Rgba<u8>,
) {
    let RectF { x0, y0, x1, y1 } = rect;
    let half = thickness * 0.5;
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = ((x1 - x0) * 0.5).max(0.5);
    let hy = ((y1 - y0) * 0.5).max(0.5);
    let pad = half + 2.0;

    let min_x = (x0 - pad).floor().max(0.0) as i32;
    let max_x = (x1 + pad).ceil().min(canvas.width() as f32 - 1.0) as i32;
    let min_y = (y0 - pad).floor().max(0.0) as i32;
    let max_y = (y1 + pad).ceil().min(canvas.height() as f32 - 1.0) as i32;

    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let d = sd_rounded_box(px, py, cx, cy, hx, hy, radius).abs() - half;
            if d < 1.0 {
                let cov = (0.5 - d).clamp(0.0, 1.0);
                blend_pixel(canvas, x, y, color, cov);
            }
        }
    }
}

fn dist_to_segment(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-6 {
        return ((px - x1).powi(2) + (py - y1).powi(2)).sqrt();
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = x1 + t * dx;
    let proj_y = y1 + t * dy;
    ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt()
}

fn draw_capsule(
    canvas: &mut RgbaImage,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    radius: f32,
    color: Rgba<u8>,
) {
    let pad = radius + 2.0;
    let min_x = (x1.min(x2) - pad).floor().max(0.0) as i32;
    let max_x = (x1.max(x2) + pad).ceil().min(canvas.width() as f32 - 1.0) as i32;
    let min_y = (y1.min(y2) - pad).floor().max(0.0) as i32;
    let max_y = (y1.max(y2) + pad).ceil().min(canvas.height() as f32 - 1.0) as i32;

    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let d = dist_to_segment(px, py, x1, y1, x2, y2) - radius;
            if d < 1.0 {
                let cov = (0.5 - d).clamp(0.0, 1.0);
                blend_pixel(canvas, x, y, color, cov);
            }
        }
    }
}

fn draw_filled_triangle(
    canvas: &mut RgbaImage,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    expand: f32,
    color: Rgba<u8>,
) {
    let pad = expand + 2.0;
    let min_x = (a.0.min(b.0).min(c.0) - pad).floor().max(0.0) as i32;
    let max_x = (a.0.max(b.0).max(c.0) + pad)
        .ceil()
        .min(canvas.width() as f32 - 1.0) as i32;
    let min_y = (a.1.min(b.1).min(c.1) - pad).floor().max(0.0) as i32;
    let max_y = (a.1.max(b.1).max(c.1) + pad)
        .ceil()
        .min(canvas.height() as f32 - 1.0) as i32;

    let cross = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| -> f32 {
        (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
    };

    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let d1 = cross((px, py), a, b);
            let d2 = cross((px, py), b, c);
            let d3 = cross((px, py), c, a);
            let inside =
                (d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0) || (d1 <= 0.0 && d2 <= 0.0 && d3 <= 0.0);
            let edge = dist_to_segment(px, py, a.0, a.1, b.0, b.1)
                .min(dist_to_segment(px, py, b.0, b.1, c.0, c.1))
                .min(dist_to_segment(px, py, c.0, c.1, a.0, a.1));
            let sd = if inside { -edge } else { edge } - expand;
            if sd < 1.0 {
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                blend_pixel(canvas, x, y, color, cov);
            }
        }
    }
}

fn draw_arrow(canvas: &mut RgbaImage, x1: f32, y1: f32, x2: f32, y2: f32, stroke: f32, halo: f32) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (stroke * 4.2).min(len * 0.45).max(10.0);
    let head_half_w = head_len * 0.52;
    let base_x = x2 - ux * head_len;
    let base_y = y2 - uy * head_len;
    let left = (base_x - uy * head_half_w, base_y + ux * head_half_w);
    let right = (base_x + uy * head_half_w, base_y - ux * head_half_w);

    // Halo pass
    draw_capsule(
        canvas,
        x1,
        y1,
        base_x,
        base_y,
        stroke * 0.5 + halo,
        MARK_WHITE,
    );
    draw_filled_triangle(canvas, (x2, y2), left, right, halo, MARK_WHITE);
    // Primary accent pass
    draw_capsule(canvas, x1, y1, base_x, base_y, stroke * 0.5, MARK_ACCENT);
    draw_filled_triangle(canvas, (x2, y2), left, right, 0.0, MARK_ACCENT);
}

fn draw_pin_pointer(canvas: &mut RgbaImage, px: f32, py: f32, badge_r: f32, halo: f32) {
    let cy = (py - badge_r * 1.15).max(badge_r + halo + 1.0);
    let tip = (px, py);
    let left = (px - badge_r * 0.52, cy + badge_r * 0.35);
    let right = (px + badge_r * 0.52, cy + badge_r * 0.35);
    draw_filled_triangle(canvas, tip, left, right, halo, MARK_WHITE);
    draw_filled_triangle(canvas, tip, left, right, 0.0, MARK_ACCENT);
}

fn draw_circle(canvas: &mut RgbaImage, cx: f32, cy: f32, radius: f32, color: Rgba<u8>) {
    let pad = radius + 2.0;
    let min_x = (cx - pad).floor().max(0.0) as i32;
    let max_x = (cx + pad).ceil().min(canvas.width() as f32 - 1.0) as i32;
    let min_y = (cy - pad).floor().max(0.0) as i32;
    let max_y = (cy + pad).ceil().min(canvas.height() as f32 - 1.0) as i32;

    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - radius;
            if d < 1.0 {
                let cov = (0.5 - d).clamp(0.0, 1.0);
                blend_pixel(canvas, x, y, color, cov);
            }
        }
    }
}

fn draw_badge(canvas: &mut RgbaImage, cx: f32, cy: f32, badge_r: f32, halo: f32, number: u32) {
    draw_circle(canvas, cx, cy, badge_r + halo, MARK_WHITE);
    draw_circle(canvas, cx, cy, badge_r, MARK_ACCENT);

    let digits = number.to_string();
    let count = digits.len() as f32;
    let digit_h = badge_r * 1.08;
    let digit_w = if digits.len() == 1 {
        badge_r * 0.62
    } else {
        badge_r * 0.52
    };
    let gap = badge_r * 0.16;
    let total_w = count * digit_w + (count - 1.0).max(0.0) * gap;
    let start_x = cx - total_w * 0.5;
    let top_y = cy - digit_h * 0.5;
    let stroke_r = (badge_r * 0.115).clamp(1.2, 3.6);

    for (idx, ch) in digits.chars().enumerate() {
        let ox = start_x + idx as f32 * (digit_w + gap);
        let cell = RectF {
            x0: ox,
            y0: top_y,
            x1: ox + digit_w,
            y1: top_y + digit_h,
        };
        draw_digit(canvas, ch, cell, stroke_r, MARK_WHITE);
    }
}

/// Minimal vector stroke glyphs for ASCII digits `0`–`9` in normalized `[0, 1] x [0, 1]` cell space.
/// Keeps baking 100% deterministic with zero external font dependencies across macOS/Windows/Linux.
fn draw_digit(canvas: &mut RgbaImage, ch: char, cell: RectF, stroke_r: f32, color: Rgba<u8>) {
    let ox = cell.x0;
    let oy = cell.y0;
    let w = cell.x1 - cell.x0;
    let h = cell.y1 - cell.y0;
    let polylines: &[&[(f32, f32)]] = match ch {
        '0' => &[&[
            (0.2, 0.05),
            (0.8, 0.05),
            (0.95, 0.2),
            (0.95, 0.8),
            (0.8, 0.95),
            (0.2, 0.95),
            (0.05, 0.8),
            (0.05, 0.2),
            (0.2, 0.05),
        ]],
        '1' => &[
            &[(0.22, 0.22), (0.55, 0.05), (0.55, 0.95)],
            &[(0.2, 0.95), (0.85, 0.95)],
        ],
        '2' => &[&[
            (0.1, 0.24),
            (0.26, 0.06),
            (0.74, 0.06),
            (0.92, 0.22),
            (0.92, 0.4),
            (0.1, 0.95),
            (0.94, 0.95),
        ]],
        '3' => &[&[
            (0.12, 0.16),
            (0.3, 0.05),
            (0.76, 0.05),
            (0.92, 0.2),
            (0.92, 0.36),
            (0.74, 0.48),
            (0.42, 0.48),
            (0.76, 0.5),
            (0.94, 0.64),
            (0.94, 0.8),
            (0.76, 0.95),
            (0.28, 0.95),
            (0.1, 0.84),
        ]],
        '4' => &[&[(0.72, 0.95), (0.72, 0.05), (0.08, 0.66), (0.94, 0.66)]],
        '5' => &[&[
            (0.88, 0.06),
            (0.18, 0.06),
            (0.14, 0.46),
            (0.72, 0.46),
            (0.92, 0.6),
            (0.92, 0.8),
            (0.74, 0.95),
            (0.26, 0.95),
            (0.1, 0.84),
        ]],
        '6' => &[&[
            (0.82, 0.12),
            (0.66, 0.05),
            (0.32, 0.05),
            (0.1, 0.28),
            (0.1, 0.78),
            (0.28, 0.95),
            (0.74, 0.95),
            (0.92, 0.78),
            (0.92, 0.6),
            (0.74, 0.46),
            (0.26, 0.46),
            (0.1, 0.6),
        ]],
        '7' => &[&[(0.1, 0.06), (0.92, 0.06), (0.38, 0.95)]],
        '8' => &[&[
            (0.26, 0.48),
            (0.12, 0.36),
            (0.12, 0.18),
            (0.28, 0.05),
            (0.72, 0.05),
            (0.88, 0.18),
            (0.88, 0.36),
            (0.74, 0.48),
            (0.26, 0.48),
            (0.08, 0.62),
            (0.08, 0.82),
            (0.26, 0.95),
            (0.74, 0.95),
            (0.92, 0.82),
            (0.92, 0.62),
            (0.74, 0.48),
        ]],
        '9' => &[&[
            (0.18, 0.88),
            (0.34, 0.95),
            (0.68, 0.95),
            (0.9, 0.72),
            (0.9, 0.22),
            (0.72, 0.05),
            (0.26, 0.05),
            (0.08, 0.22),
            (0.08, 0.4),
            (0.26, 0.54),
            (0.74, 0.54),
            (0.9, 0.4),
        ]],
        _ => &[],
    };

    for poly in polylines {
        for pair in poly.windows(2) {
            let (ax, ay) = pair[0];
            let (bx, by) = pair[1];
            draw_capsule(
                canvas,
                ox + ax * w,
                oy + ay * h,
                ox + bx * w,
                oy + by * h,
                stroke_r,
                color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_png(width: u32, height: u32, color: Rgba<u8>) -> Vec<u8> {
        let img = RgbaImage::from_pixel(width, height, color);
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn bakes_box_arrow_and_pin_with_high_contrast_pixels() {
        let src = solid_png(600, 400, Rgba([24, 24, 28, 255]));
        let marks = vec![
            ImageMark {
                number: 1,
                geometry: ImageMarkGeometry::Box {
                    x: 0.1,
                    y: 0.2,
                    w: 0.3,
                    h: 0.4,
                },
                note: Some("tight padding".into()),
            },
            ImageMark {
                number: 2,
                geometry: ImageMarkGeometry::Arrow {
                    x1: 0.6,
                    y1: 0.2,
                    x2: 0.85,
                    y2: 0.7,
                },
                note: None,
            },
            ImageMark {
                number: 3,
                geometry: ImageMarkGeometry::Pin { x: 0.5, y: 0.85 },
                note: Some("check icon".into()),
            },
        ];
        let baked = bake_image_bytes(&src, &marks).unwrap();
        assert_eq!((baked.natural_width, baked.natural_height), (600, 400));
        assert_eq!((baked.baked_width, baked.baked_height), (600, 400));

        let decoded = image::load_from_memory(&baked.png).unwrap().to_rgba8();
        // Verify purple accent stroke pixels and white halo pixels exist on the dark background.
        let mut accent_count = 0usize;
        let mut white_count = 0usize;
        for px in decoded.pixels() {
            if px[0] > 150 && px[1] < 110 && px[2] > 190 {
                accent_count += 1;
            }
            if px[0] > 230 && px[1] > 230 && px[2] > 230 {
                white_count += 1;
            }
        }
        assert!(
            accent_count > 500,
            "expected purple accent mark pixels, got {accent_count}"
        );
        assert!(
            white_count > 200,
            "expected white halo/digit pixels, got {white_count}"
        );
    }

    #[test]
    fn downscales_oversized_images_to_2560_long_edge() {
        let src = solid_png(3200, 1600, Rgba([240, 240, 240, 255]));
        let marks = vec![ImageMark {
            number: 12,
            geometry: ImageMarkGeometry::Pin { x: 0.0, y: 0.0 },
            note: None,
        }];
        let baked = bake_image_bytes(&src, &marks).unwrap();
        assert_eq!((baked.natural_width, baked.natural_height), (3200, 1600));
        assert_eq!((baked.baked_width, baked.baked_height), (2560, 1280));
        let decoded = image::load_from_memory(&baked.png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2560, 1280));
    }

    #[test]
    fn writes_baked_copy_without_modifying_original() {
        let tmp = tempfile::tempdir().unwrap();
        let orig_path = tmp.path().join("screen shot.png");
        let bytes = solid_png(300, 200, Rgba([200, 210, 220, 255]));
        std::fs::write(&orig_path, &bytes).unwrap();
        let out_dir = tmp.path().join("annotated");
        let marks = vec![ImageMark {
            number: 1,
            geometry: ImageMarkGeometry::Pin { x: 0.5, y: 0.5 },
            note: Some("center".into()),
        }];
        let result = bake_image_to_dir(&orig_path, &out_dir, "screen shot.png", 1, &marks).unwrap();
        assert!(Path::new(&result.annotated_path).exists());
        assert_ne!(result.annotated_path, result.original_path);
        assert_eq!(std::fs::read(&orig_path).unwrap(), bytes);
    }

    #[test]
    fn rejects_corrupt_bytes_gracefully() {
        let err = bake_image_bytes(b"not an image", &[]);
        assert!(err.is_err());
    }
}
