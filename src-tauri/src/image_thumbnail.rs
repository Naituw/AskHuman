//! Bounded, single-frame thumbnails shared by desktop, mobile and Todo attachments.
use crate::{attachment_preview, image_resource, local_image::Stamp};
use base64::Engine;
use image::{
    codecs::jpeg::{JpegDecoder, JpegEncoder},
    metadata::Orientation,
    DynamicImage, ImageDecoder, ImageFormat, ImageReader,
};
use std::{
    borrow::Cow,
    collections::VecDeque,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

pub const DESKTOP_MAX_EDGE: u32 = 512;
pub const DESKTOP_MAX_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_DECODE_ALLOC: u64 = 160 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 256;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;

pub(crate) static WORKERS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));

#[derive(Clone, Debug)]
pub struct RenderedThumbnail {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

impl RenderedThumbnail {
    pub fn to_data_url(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.mime,
            base64::engine::general_purpose::STANDARD.encode(&self.bytes)
        )
    }
}

type CacheKey = (PathBuf, Stamp, u32);

#[derive(Default)]
struct Cache {
    entries: VecDeque<(CacheKey, RenderedThumbnail)>,
    bytes: usize,
}

impl Cache {
    fn get(&mut self, key: &CacheKey) -> Option<RenderedThumbnail> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(i)?;
        let result = entry.1.clone();
        self.entries.push_back(entry);
        Some(result)
    }

    fn insert(&mut self, key: CacheKey, thumb: RenderedThumbnail) {
        // Another worker may have finished the same file while we were decoding.
        if self.entries.iter().any(|(k, _)| *k == key) {
            return;
        }
        self.bytes += thumb.bytes.len();
        self.entries.push_back((key, thumb));
        while self.entries.len() > MAX_CACHE_ENTRIES || self.bytes > MAX_CACHE_BYTES {
            let (_, evicted) = self.entries.pop_front().unwrap();
            self.bytes -= evicted.bytes.len();
        }
    }
}

pub fn render_desktop_thumbnail_data_url(path: &Path) -> Option<String> {
    Some(render_desktop_thumbnail(path)?.to_data_url())
}

pub fn render_desktop_thumbnail(path: &Path) -> Option<RenderedThumbnail> {
    static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
    let path = path.canonicalize().ok()?;
    let ext = attachment_preview::ext(&path);
    if !attachment_preview::is_image_extension(&ext) {
        return None;
    }
    let stamp = Stamp::read(&path).ok()?;
    let key = (path, stamp, DESKTOP_MAX_EDGE);
    if let Some(thumb) = CACHE.lock().unwrap().get(&key) {
        return Some(thumb);
    }
    let path = &key.0;
    let thumb = if ext == "svg" {
        let bytes = image_resource::read(path, image_resource::SVG_BYTES).ok()?;
        let (width, height) = image_resource::svg_dimensions(&bytes).ok()?;
        RenderedThumbnail {
            bytes,
            mime: "image/svg+xml",
            width,
            height,
        }
    } else {
        let bytes = image_resource::read(path, image_resource::IMAGE_BYTES).ok()?;
        let image =
            decode_bounded_raster(&bytes, &ext, image_resource::IMAGE_PIXELS, DESKTOP_MAX_EDGE)?;
        encode_desktop(image)?
    };
    if Stamp::read(path).ok()? != stamp {
        return None;
    }
    CACHE.lock().unwrap().insert(key, thumb.clone());
    Some(thumb)
}

/// Callers bound the input bytes. Check the source pixel budget before decoding.
pub(crate) fn decode_bounded_raster(
    bytes: &[u8],
    ext: &str,
    max_pixels: u64,
    max_edge_hint: u32,
) -> Option<DynamicImage> {
    if max_edge_hint == 0 {
        return None;
    }
    #[cfg(target_os = "macos")]
    if max_pixels >= image_resource::IMAGE_PIXELS && ext != "tga" {
        use crate::macos_attachment_preview::{decode_thumbnail, DecodedImage};
        match decode_thumbnail(bytes, max_edge_hint) {
            Ok(DecodedImage::Png { bytes, .. }) => {
                return image::load_from_memory_with_format(&bytes, ImageFormat::Png).ok();
            }
            Err("limit") if max_pixels == image_resource::IMAGE_PIXELS => return None,
            Ok(DecodedImage::Multipage { .. }) => return None,
            Err(_) if attachment_preview::is_system_image_extension(ext) => return None,
            Err(_) => {} // Fall back to the portable codecs for standard formats.
        }
    }

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if reader.format().is_none() && ext == "tga" {
        reader.set_format(ImageFormat::Tga);
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    let pixels = u64::from(w).checked_mul(u64::from(h))?;
    if pixels == 0 || pixels > max_pixels {
        return None;
    }
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Some(match downscale_ref(&image, max_edge_hint) {
        Cow::Borrowed(_) => image,
        Cow::Owned(small) => small,
    })
}

fn downscale_ref(image: &DynamicImage, edge: u32) -> Cow<'_, DynamicImage> {
    if image.width().max(image.height()) > edge {
        Cow::Owned(image.resize(edge, edge, image::imageops::FilterType::Triangle))
    } else {
        Cow::Borrowed(image)
    }
}

pub fn composite_over_white(image: &DynamicImage) -> image::RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let a = u16::from(a);
        image::Rgb([r, g, b].map(|fg| ((u16::from(fg) * a + 255 * (255 - a) + 127) / 255) as u8))
    })
}

pub fn render_wire_jpeg_thumbnail(
    path: &Path,
    ladder: &[(u32, u8)],
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let ext = attachment_preview::ext(path);
    if ext == "svg" {
        return None;
    }
    let bytes = image_resource::read(path, image_resource::IMAGE_BYTES).ok()?;
    let max_edge = ladder.iter().map(|&(edge, _)| edge).max()?;
    let base = decode_bounded_raster(&bytes, &ext, image_resource::IMAGE_PIXELS, max_edge)?;
    encode_wire_jpeg(&base, ladder, max_bytes)
}

pub fn render_wire_jpeg_thumbnail_from_bytes(
    bytes: &[u8],
    ladder: &[(u32, u8)],
    max_bytes: usize,
) -> Option<Vec<u8>> {
    if bytes.len() > image_resource::IMAGE_BYTES {
        return None;
    }
    let max_edge = ladder.iter().map(|&(edge, _)| edge).max()?;
    let base = decode_bounded_raster(bytes, "", image_resource::IMAGE_PIXELS, max_edge)?;
    // The decoded pixels are upright, but only an upright original can be reused as-is.
    if bytes.len() <= max_bytes
        && bytes.starts_with(&[0xff, 0xd8])
        && JpegDecoder::new(Cursor::new(bytes))
            .and_then(|mut decoder| decoder.orientation())
            .is_ok_and(|orientation| orientation == Orientation::NoTransforms)
    {
        return Some(bytes.to_vec());
    }
    encode_wire_jpeg(&base, ladder, max_bytes)
}

fn encode_wire_jpeg(
    base: &DynamicImage,
    ladder: &[(u32, u8)],
    max_bytes: usize,
) -> Option<Vec<u8>> {
    for &(edge, quality) in ladder {
        let small = downscale_ref(base, edge);
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&composite_over_white(&small))
            .ok()?;
        if out.len() <= max_bytes {
            return Some(out);
        }
    }
    None
}

fn encode_desktop(image: DynamicImage) -> Option<RenderedThumbnail> {
    let rgba = image.into_rgba8();
    let transparent = rgba.pixels().any(|p| p[3] < 255);
    let base = DynamicImage::ImageRgba8(rgba);
    let ladder: &[(u32, Option<u8>)] = if transparent {
        &[
            (DESKTOP_MAX_EDGE, None),
            (384, None),
            (256, None),
            (192, None),
            (160, None),
        ]
    } else {
        &[
            (DESKTOP_MAX_EDGE, Some(82)),
            (DESKTOP_MAX_EDGE, Some(68)),
            (384, Some(65)),
            (256, Some(55)),
        ]
    };
    for &(edge, quality) in ladder {
        if edge != DESKTOP_MAX_EDGE && edge >= base.width().max(base.height()) {
            continue;
        }
        let candidate = downscale_ref(&base, edge);
        let mut bytes = Vec::new();
        let mime = if let Some(quality) = quality {
            JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode_image(candidate.as_ref())
                .ok()?;
            "image/jpeg"
        } else {
            candidate
                .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
                .ok()?;
            "image/png"
        };
        if bytes.len() <= DESKTOP_MAX_OUTPUT_BYTES {
            return Some(RenderedThumbnail {
                bytes,
                mime,
                width: candidate.width(),
                height: candidate.height(),
            });
        }
    }
    None
}

#[cfg(test)]
pub(crate) fn rotated_test_jpeg(width: u32, height: u32) -> Vec<u8> {
    use image::{ImageEncoder, Rgb, RgbImage};

    let pixels = RgbImage::from_fn(width, height, |x, _| {
        if x < width / 2 {
            Rgb([255, 0, 0])
        } else {
            Rgb([0, 0, 255])
        }
    });
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new(&mut bytes);
    // Little-endian TIFF with one SHORT field, Orientation = 6 (90 degrees clockwise).
    encoder
        .set_exif_metadata(
            b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
        )
        .unwrap();
    encoder.encode_image(&pixels).unwrap();
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, RgbImage, Rgba, RgbaImage};
    use std::fs;

    #[test]
    fn white_compositing_rounds_each_channel() {
        let image = RgbaImage::from_pixel(1, 1, Rgba([0, 127, 255, 128]));
        let rgb = composite_over_white(&DynamicImage::ImageRgba8(image));
        assert_eq!(rgb.get_pixel(0, 0).0, [127, 191, 255]);
    }

    fn check_raster(path: &Path, mime: &str) -> DynamicImage {
        let thumb = render_desktop_thumbnail(path).unwrap();
        assert_eq!(thumb.mime, mime);
        assert!(thumb.bytes.len() <= DESKTOP_MAX_OUTPUT_BYTES);
        assert!(thumb.width.max(thumb.height) <= DESKTOP_MAX_EDGE);
        let decoded = image::load_from_memory(&thumb.bytes).unwrap();
        assert_eq!(decoded.dimensions(), (thumb.width, thumb.height));
        decoded
    }

    #[test]
    fn large_bmp_and_fully_opaque_rgba_become_compact_jpegs() {
        let dir = tempfile::tempdir().unwrap();
        let bmp = dir.path().join("photo.bmp");
        RgbImage::new(1024, 800).save(&bmp).unwrap();
        assert!(bmp.metadata().unwrap().len() > 2 * 1024 * 1024);
        assert_eq!(check_raster(&bmp, "image/jpeg").dimensions(), (512, 400));

        let png = dir.path().join("opaque.PNG");
        RgbaImage::from_pixel(80, 45, Rgba([35, 110, 220, 255]))
            .save(&png)
            .unwrap();
        assert_eq!(check_raster(&png, "image/jpeg").dimensions(), (80, 45));
    }

    #[test]
    fn noisy_images_fit_the_output_limit_with_and_without_transparency() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("noise.png");
        let mut seed = 1_u32;
        let mut image = RgbaImage::from_fn(512, 512, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let [r, g, b, _] = seed.to_be_bytes();
            Rgba([r, g, b, 128])
        });
        image.save(&path).unwrap();
        let result = check_raster(&path, "image/png");
        assert!(result.width() < 512);
        assert_eq!(result.height(), result.width());
        assert_eq!(result.get_pixel(0, 0)[3], 128);

        for pixel in image.pixels_mut() {
            pixel[3] = 255;
        }
        let path = dir.path().join("opaque-noise.png");
        image.save(&path).unwrap();
        let mut first_attempt = Vec::new();
        JpegEncoder::new_with_quality(&mut first_attempt, 82)
            .encode_image(&image)
            .unwrap();
        assert!(first_attempt.len() > DESKTOP_MAX_OUTPUT_BYTES);
        let opaque = check_raster(&path, "image/jpeg");
        assert_eq!(opaque.width(), opaque.height());
    }

    #[test]
    fn jpeg_orientation_is_applied_before_scaling_on_both_decoders() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rotated.jpg");
        let bytes = rotated_test_jpeg(800, 400);
        fs::write(&path, &bytes).unwrap();
        let result = check_raster(&path, "image/jpeg");
        assert_eq!(result.dimensions(), (256, 512));
        assert!(result.get_pixel(20, 20)[0] > 240);
        assert!(result.get_pixel(20, 490)[2] > 240);

        assert!(decode_bounded_raster(&bytes, "jpg", 319_999, 120).is_none());
        let portable = decode_bounded_raster(&bytes, "jpg", 320_000, 120).unwrap();
        assert_eq!(portable.dimensions(), (60, 120));
    }

    #[test]
    fn validated_svg_is_preserved_and_cached_by_file_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drawing.svg");
        let source = b"<svg viewBox='0 0 800 600'/>";
        fs::write(&path, source).unwrap();
        let thumb = render_desktop_thumbnail(&path).unwrap();
        assert_eq!(thumb.mime, "image/svg+xml");
        assert_eq!(thumb.bytes, source);
        assert_eq!((thumb.width, thumb.height), (800, 600));
        assert_eq!(render_desktop_thumbnail(&path).unwrap().bytes, source);
        for bad in [
            "<not-svg/>",
            "<!DOCTYPE svg [<!ENTITY test 'text'>]><svg>&test;</svg>",
            "<svg width='10000' height='5000'/>",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(render_desktop_thumbnail(&path).is_none());
        }
        fs::File::create(&path)
            .unwrap()
            .set_len(image_resource::SVG_BYTES as u64 + 1)
            .unwrap();
        assert!(render_desktop_thumbnail(&path).is_none());
    }

    #[test]
    fn rejects_unsupported_extensions_and_oversized_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.txt");
        RgbImage::new(10, 10)
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        assert!(render_desktop_thumbnail(&path).is_none());
        let path = dir.path().join("large.png");
        fs::File::create(&path)
            .unwrap()
            .set_len(image_resource::IMAGE_BYTES as u64 + 1)
            .unwrap();
        assert!(render_desktop_thumbnail(&path).is_none());
    }

    #[test]
    fn cache_evicts_the_least_recently_used_entry_by_count_and_bytes() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let stamp = Stamp::read(file.path()).unwrap();
        let key = |edge| (file.path().to_owned(), stamp, edge);
        let thumb = |len| RenderedThumbnail {
            mime: "image/svg+xml",
            width: 1,
            height: 1,
            bytes: vec![0; len],
        };
        let mut cache = Cache::default();
        for i in 1..=MAX_CACHE_ENTRIES as u32 {
            cache.insert(key(i), thumb(1));
        }
        assert!(cache.get(&key(1)).is_some());
        cache.insert(key(300), thumb(1));
        assert!(cache.get(&key(2)).is_none());
        assert!(cache.get(&key(1)).is_some());
        for i in 301..=309 {
            cache.insert(key(i), thumb(image_resource::SVG_BYTES));
        }
        assert!(cache.get(&key(301)).is_none());
        assert!(cache.get(&key(302)).is_some());
        assert_eq!(cache.bytes, MAX_CACHE_BYTES);
    }
}
