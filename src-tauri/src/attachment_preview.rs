//! Bounded readers for attachments already assigned to a preview owner: the current Popup
//! request, or one entry of the history window.
pub mod limits;

pub use crate::image_resource::IMAGE_BYTES;
use crate::image_resource::{checked_pixels, read, SVG_BYTES};
use base64::Engine;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageResource {
    pub scope: String,
    pub byte_length: u64,
    pub display_pixels: u64,
}

/// Owner ids of history entries start with this prefix; every other id is a Popup request.
pub const HISTORY_OWNER_PREFIX: &str = "history:";
/// The Popup and the history window each have one active owner at a time. They live in separate
/// slots so one window's reads and permits can never invalidate the other's.
fn slot(owner: &str) -> usize {
    usize::from(owner.starts_with(HISTORY_OWNER_PREFIX))
}
const HISTORY_SLOT: usize = 1;

#[derive(Default)]
pub struct ReadGeneration(std::sync::Mutex<[(String, u64); 2]>);
impl ReadGeneration {
    pub fn invalidate(&self, request: &str, generation: u64) {
        let mut state = self.0.lock().unwrap();
        let state = &mut state[slot(request)];
        if state.0 != request {
            *state = (request.to_owned(), generation);
        } else {
            state.1 = state.1.max(generation);
        }
    }
    pub fn current(&self, request: &str, generation: u64) -> bool {
        let state = self.0.lock().unwrap();
        let state = &state[slot(request)];
        state.0 == request && state.1 == generation
    }
    /// A recreated history window restarts its generation counter, so the previous window's
    /// high-water mark must not outlive it.
    pub fn forget_history(&self) {
        self.0.lock().unwrap()[HISTORY_SLOT] = Default::default();
    }
}
pub const NATIVE_BYTES: u64 = 100 * 1024 * 1024;
/// List thumbnails stay cheap whatever the full preview allows.
const THUMBNAIL_SOURCE_BYTES: usize = 2 * 1024 * 1024;
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Content {
    Markdown {
        text: String,
        html: String,
    },
    Diff {
        text: String,
        parsed: crate::attachment_diff::ParsedDiff,
    },
    Html {
        text: String,
    },
    Text {
        text: String,
        /// The file has a richer format that was too large to render; this is its complete source.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        degraded: bool,
    },
    Image {
        url: String,
        width: u32,
        height: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        resource: Option<ImageResource>,
    },
    Native {
        image_count: Option<u32>,
    },
    Unavailable {
        reason: &'static str,
    },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Loaded {
    pub request_id: String,
    pub index: usize,
    pub generation: u64,
    pub content: Content,
}
fn unavailable(reason: &'static str) -> Content {
    Content::Unavailable { reason }
}
fn decode_text(bytes: &[u8], utf16: bool) -> Result<String, &'static str> {
    if utf16 && (bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff])) {
        let little = bytes[0] == 0xff;
        let bytes = &bytes[2..];
        if !bytes.len().is_multiple_of(2) {
            return Err("encoding");
        }
        let units: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| {
                if little {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        String::from_utf16(&units).map_err(|_| "encoding")
    } else {
        let source = std::str::from_utf8(bytes).map_err(|_| {
            if bytes
                .iter()
                .any(|b| *b < 0x20 && !matches!(*b, b'\n' | b'\r' | b'\t'))
            {
                "unsupported"
            } else {
                "encoding"
            }
        })?;
        Ok(source.strip_prefix('\u{feff}').unwrap_or(source).to_owned())
    }
}
fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}
fn html_extension(ext: &str) -> bool {
    matches!(ext, "html" | "htm")
}
fn image_extension(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "svg"
            | "ico"
            | "tga"
            | "pnm"
            | "ppm"
            | "pgm"
            | "pbm"
            | "pam"
    ) || (cfg!(target_os = "macos") && system_image_extension(ext))
}
fn system_image_extension(ext: &str) -> bool {
    matches!(
        ext,
        "icns"
            | "cur"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "avif"
            | "jp2"
            | "j2k"
            | "jpf"
            | "jpx"
            | "psd"
            | "exr"
            | "jxl"
            | "hdr"
            | "sgi"
            | "dds"
            | "ktx"
            | "pict"
            | "pct"
            | "raw"
            | "dng"
            | "cr2"
            | "cr3"
            | "crw"
            | "nef"
            | "nrw"
            | "arw"
            | "srf"
            | "sr2"
            | "orf"
            | "rw2"
            | "raf"
            | "pef"
            | "srw"
            | "3fr"
            | "fff"
            | "iiq"
            | "mos"
            | "kdc"
            | "dcr"
            | "mrw"
    )
}
fn system_document_extension(ext: &str) -> bool {
    matches!(
        ext,
        "pdf"
            | "rtf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "pages"
            | "numbers"
            | "key"
            | "odt"
            | "ods"
            | "odp"
            | "mp3"
            | "m4a"
            | "aac"
            | "wav"
            | "aiff"
            | "aif"
            | "flac"
            | "ogg"
            | "mp4"
            | "m4v"
            | "mov"
            | "avi"
            | "mpeg"
            | "mpg"
            | "webm"
            | "mkv"
            | "usdz"
            | "reality"
            | "epub"
    )
}
fn native_content(path: &Path) -> Result<Content, &'static str> {
    let metadata = std::fs::metadata(path).map_err(|_| "readFailed")?;
    if !metadata.is_file() {
        return Err("unsupported");
    }
    if metadata.len() > NATIVE_BYTES {
        return Err("limit");
    }
    Ok(Content::Native { image_count: None })
}
fn image_content(bytes: Vec<u8>, extension: &str) -> Result<Content, &'static str> {
    image_content_with(bytes, extension, &data_image)
}
type ImageRenderer<'a> =
    dyn Fn(Vec<u8>, crate::image_resource::ImageInfo) -> Result<Content, &'static str> + 'a;
fn image_content_with(
    bytes: Vec<u8>,
    extension: &str,
    render: &ImageRenderer<'_>,
) -> Result<Content, &'static str> {
    #[cfg(target_os = "macos")]
    if system_image_extension(extension) || extension == "ico" {
        return match crate::macos_attachment_preview::decode_image(&bytes, false) {
            Ok(crate::macos_attachment_preview::DecodedImage::Png {
                bytes,
                width,
                height,
            }) => render_png(bytes, width, height, render),
            Ok(crate::macos_attachment_preview::DecodedImage::Multipage { count }) => {
                Ok(Content::Native {
                    image_count: Some(count),
                })
            }
            Err("unsupported") => Ok(Content::Native { image_count: None }),
            Err(reason) => Err(reason),
        };
    }
    if matches!(
        extension,
        "ico" | "tga" | "pnm" | "ppm" | "pgm" | "pbm" | "pam"
    ) {
        let format = if extension == "tga" {
            image::ImageFormat::Tga
        } else {
            image::guess_format(&bytes).map_err(|_| "imageFailed")?
        };
        let reader = || image::ImageReader::with_format(std::io::Cursor::new(&bytes), format);
        let (w, h) = reader().into_dimensions().map_err(|_| "imageFailed")?;
        checked_pixels(w, h)?;
        let mut decoder = reader();
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(160 * 1024 * 1024);
        decoder.limits(limits);
        let decoded = decoder.decode().map_err(|_| "imageFailed")?;
        let mut png = std::io::Cursor::new(Vec::new());
        decoded
            .write_to(&mut png, image::ImageFormat::Png)
            .map_err(|_| "imageFailed")?;
        if png.get_ref().len() > IMAGE_BYTES {
            return Err("limit");
        }
        return render_png(png.into_inner(), w, h, render);
    }
    let info = crate::image_resource::inspect(&bytes, extension)?;
    render(bytes, info)
}
fn data_image(
    bytes: Vec<u8>,
    info: crate::image_resource::ImageInfo,
) -> Result<Content, &'static str> {
    Ok(Content::Image {
        url: format!(
            "data:{};base64,{}",
            info.mime,
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
        width: info.width,
        height: info.height,
        resource: None,
    })
}
fn render_png(
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    render: &ImageRenderer<'_>,
) -> Result<Content, &'static str> {
    if bytes.len() > IMAGE_BYTES {
        return Err("limit");
    }
    render(
        bytes,
        crate::image_resource::ImageInfo {
            mime: "image/png",
            width,
            height,
            display_pixels: checked_pixels(width, height)?,
        },
    )
}
/// Loads a file as its format's own rendering only; a file too large to render is refused rather
/// than shown as source.
pub fn load(path: &str) -> Content {
    load_with(path, &data_image, false)
}
fn load_with(path: &str, render: &ImageRenderer<'_>, degrade: bool) -> Content {
    let path = Path::new(path);
    let extension = ext(path);
    if cfg!(target_os = "macos") && system_document_extension(&extension) {
        return native_content(path).unwrap_or_else(unavailable);
    }
    let image = image_extension(&extension);
    let max = match (image, extension.as_str()) {
        (true, "svg") => SVG_BYTES,
        (true, _) => IMAGE_BYTES,
        (false, _) => limits::SOURCE_BYTES,
    };
    let result = (|| {
        let bytes = read(path, max)?;
        if image {
            return image_content_with(bytes, &extension, render);
        }
        let name = path.to_str().unwrap_or("");
        let kind = if crate::attachment_diff::supports(name) {
            limits::Kind::Diff
        } else if html_extension(&extension) {
            limits::Kind::Html
        } else if crate::attachment_markdown::supports(name) {
            limits::Kind::Markdown
        } else {
            limits::Kind::Text
        };
        match text_content(kind, &bytes, degrade) {
            Err("unsupported" | "encoding")
                if cfg!(target_os = "macos") && kind == limits::Kind::Text =>
            {
                native_content(path)
            }
            result => result,
        }
    })();
    result.unwrap_or_else(unavailable)
}

enum Rich {
    Diff(crate::attachment_diff::ParsedDiff),
    Markdown(String),
    Html,
}

/// Picks the format's renderer or, when the shared limits (or a renderer's own safety valve) rule
/// it out, the complete source. A prefix of the file is never returned.
fn text_content(kind: limits::Kind, bytes: &[u8], degrade: bool) -> Result<Content, &'static str> {
    let source = decode_text(bytes, kind != limits::Kind::Diff)?;
    let measure = limits::Measure::of(kind, &source);
    // Bundled JavaScript can store lookup tables as literal control characters.
    // Only allow them in HTML with markup, and never accept an embedded NUL.
    let binary = if kind == limits::Kind::Html && measure.elements > 0 {
        source.contains('\0')
    } else {
        source
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    };
    if binary {
        return Err("unsupported");
    }
    let tier = limits::decide(kind, &measure);
    let rich = match (tier, kind) {
        (limits::Tier::External, _) => return Err("limit"),
        (limits::Tier::Rich, limits::Kind::Diff) => {
            crate::attachment_diff::parse(&source).ok().map(Rich::Diff)
        }
        (limits::Tier::Rich, limits::Kind::Markdown) => {
            crate::attachment_markdown::render_popup(&source)
                .ok()
                .map(Rich::Markdown)
        }
        (limits::Tier::Rich, limits::Kind::Html) => Some(Rich::Html),
        _ => None,
    };
    match rich {
        Some(Rich::Diff(parsed)) => Ok(Content::Diff {
            text: source,
            parsed,
        }),
        Some(Rich::Markdown(html)) => Ok(Content::Markdown { text: source, html }),
        Some(Rich::Html) => Ok(Content::Html { text: source }),
        None if kind == limits::Kind::Text => Ok(Content::Text {
            text: source,
            degraded: false,
        }),
        None if degrade => Ok(Content::Text {
            text: source,
            degraded: true,
        }),
        None => Err("limit"),
    }
}

fn url_image(
    registry: &crate::local_image::Registry,
    window: &str,
    prepare: impl FnOnce(&str) -> Result<crate::local_image::Prepared, &'static str>,
) -> Result<Content, &'static str> {
    let scope = registry.create_scope(window)?;
    match prepare(&scope) {
        Ok(image) => Ok(Content::Image {
            url: image.token,
            width: image.width,
            height: image.height,
            resource: Some(ImageResource {
                scope,
                byte_length: image.byte_length,
                display_pixels: image.display_pixels,
            }),
        }),
        Err(reason) => {
            registry.release_scope(window, &scope);
            Err(reason)
        }
    }
}

/// Keep full-size display images out of JSON; only list thumbnails still use data URLs.
pub fn load_url(path: &str, registry: &crate::local_image::Registry, window: &str) -> Content {
    let source = Path::new(path);
    let extension = ext(source);
    if !image_extension(&extension) {
        return load_with(path, &data_image, true);
    }
    let converts = (cfg!(target_os = "macos")
        && (system_image_extension(&extension) || extension == "ico"))
        || matches!(
            extension.as_str(),
            "ico" | "tga" | "pnm" | "ppm" | "pgm" | "pbm" | "pam"
        );
    if !converts {
        return url_image(registry, window, |scope| {
            registry.prepare(window, scope, source)
        })
        .unwrap_or_else(unavailable);
    }
    let stamp = match crate::local_image::Stamp::read(source) {
        Ok(stamp) => stamp,
        Err(reason) => return unavailable(reason),
    };
    load_with(
        path,
        &|bytes, _| {
            url_image(registry, window, |scope| {
                registry.prepare_generated(window, scope, source, stamp, &bytes)
            })
        },
        true,
    )
}

impl Content {
    pub fn release_image(&self, registry: &crate::local_image::Registry, window: &str) {
        if let Self::Image {
            resource: Some(resource),
            ..
        } = self
        {
            registry.release_scope(window, &resource.scope);
        }
    }
}
pub fn thumbnail(path: &str) -> Option<String> {
    if !image_extension(&ext(Path::new(path))) {
        return None;
    }
    let bytes = read(Path::new(path), THUMBNAIL_SOURCE_BYTES).ok()?;
    #[cfg(target_os = "macos")]
    if system_image_extension(&ext(Path::new(path))) || ext(Path::new(path)) == "ico" {
        return match crate::macos_attachment_preview::decode_image(&bytes, true).ok()? {
            crate::macos_attachment_preview::DecodedImage::Png {
                bytes,
                width,
                height,
            } => match render_png(bytes, width, height, &data_image).ok()? {
                Content::Image { url, .. } => Some(url),
                _ => None,
            },
            _ => None,
        };
    }
    match image_content(bytes, &ext(Path::new(path))).ok()? {
        Content::Image {
            url, width, height, ..
        } if u64::from(width) * u64::from(height) <= 4_000_000 => Some(url),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ViewRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl ViewRect {
    pub fn clipped(&self, main_width: f64, width: f64, height: f64) -> Option<Self> {
        if ![
            self.x,
            self.y,
            self.width,
            self.height,
            main_width,
            width,
            height,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return None;
        }
        // Never let a frontend-provided frame cover the answering area or fixed toolbar.
        let x = self.x.max(main_width + 6.0).min(width);
        let y = self.y.max(48.0).min(height);
        let right = (self.x + self.width).min(width);
        let bottom = (self.y + self.height).min(height);
        (right > x && bottom > y).then_some(Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }

    /// The frame to give the native view for this clipped rect, with what the window around it adds. `width`
    /// and `height` are the bounds the rect was clipped to: the window's content, whose edges a card insets it
    /// from. `radius` is what the page measured of that card's corner.
    pub fn framed(self, width: f64, height: f64, radius: Option<f64>) -> ViewFrame {
        // Under half a point is rounding in the page's measure, not an inset.
        let gap = |bound: f64, edge: f64| {
            if bound - edge >= 0.5 {
                bound - edge
            } else {
                0.0
            }
        };
        let radius = radius
            .filter(|r| r.is_finite() && *r > 0.0)
            .map_or(0.0, |r| {
                r.min(MAX_CORNER_RADIUS)
                    .min(self.width.min(self.height) / 2.0)
            });
        ViewFrame {
            inset_right: gap(width, self.x + self.width),
            inset_bottom: gap(height, self.y + self.height),
            radius,
            rect: self,
        }
    }
}

/// The largest corner a native view is rounded to: a card's corner is a few points, and the page's number is
/// only trusted as far as that.
const MAX_CORNER_RADIUS: f64 = 40.0;

/// A native preview view's frame, and how it sits in the window around it.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewFrame {
    pub rect: ViewRect,
    /// How far the view's right and bottom edges stay from the window's while the window is resized and the
    /// page has not measured again: nothing for a preview that fills its side of the window, the inset of a card
    /// for a drawer.
    pub inset_right: f64,
    pub inset_bottom: f64,
    /// The radius of the view's bottom right corner, where a rounded card clips it; 0 when it is not in a card.
    pub radius: f64,
}

#[derive(Default)]
pub struct NativeGeneration(pub ReadGeneration);
type NativeStamp = (u64, Option<std::time::SystemTime>);
type NativePermitMap = (String, std::collections::HashMap<usize, NativeStamp>);
#[derive(Default)]
pub struct NativePermits(std::sync::Mutex<[NativePermitMap; 2]>);
impl NativePermits {
    pub fn allow(&self, request: &str, index: usize, path: &str) {
        let Ok(metadata) = std::fs::metadata(path) else {
            return;
        };
        let mut state = self.0.lock().unwrap();
        let state = &mut state[slot(request)];
        if state.0 != request {
            *state = (request.to_owned(), Default::default());
        }
        state
            .1
            .insert(index, (metadata.len(), metadata.modified().ok()));
    }
    pub fn check(&self, request: &str, index: usize, path: &str) -> bool {
        let Ok(metadata) = std::fs::metadata(path) else {
            return false;
        };
        let state = self.0.lock().unwrap();
        let state = &state[slot(request)];
        metadata.is_file()
            && metadata.len() <= NATIVE_BYTES
            && state.0 == request
            && state.1.get(&index) == Some(&(metadata.len(), metadata.modified().ok()))
    }
    pub fn forget_history(&self) {
        self.0.lock().unwrap()[HISTORY_SLOT] = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_resource::{animation_budget, svg_dimensions};
    #[test]
    #[ignore = "manual resource benchmark"]
    fn preview_resource_benchmark() {
        let dir = tempfile::tempdir().unwrap();
        let dense = format!(
            "--- a/x\n+++ b/x\n@@ -1,19000 +1,19000 @@\n{}",
            (0..19000)
                .map(|i| format!(" {} {i}\n", "x".repeat(85)))
                .collect::<String>()
        );
        let table = format!(
            "| a | b |\n|---|---|\n{}",
            "| value | value |\n".repeat(19000)
        );
        let cases = [
            ("dense.patch", dense),
            ("long.json", "x".repeat(limits::RENDER_BYTES)),
            ("tables.md", table),
            (
                "large.md",
                "# Heading\n\n".to_owned() + &"text ".repeat(400000),
            ),
        ];
        for (name, source) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, source.as_bytes()).unwrap();
            let start = std::time::Instant::now();
            let content = load(path.to_str().unwrap());
            let elapsed = start.elapsed();
            let encoded = serde_json::to_vec(&content).unwrap();
            println!(
                "{name}: input={} bytes, result={} bytes, elapsed={:.2}ms, unavailable={}",
                source.len(),
                encoded.len(),
                elapsed.as_secs_f64() * 1000.0,
                matches!(content, Content::Unavailable { .. })
            );
        }
        let start = std::time::Instant::now();
        let image = load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../assets/overview.webp"
        ));
        assert!(matches!(image, Content::Image { .. }));
        println!(
            "overview.webp: elapsed={:.2}ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    #[test]
    fn queued_generation_invalidates_and_resets_for_new_requests() {
        let epoch = ReadGeneration::default();
        epoch.invalidate("first", 4);
        epoch.invalidate("first", 3);
        assert!(epoch.current("first", 4));
        assert!(!epoch.current("first", 3));
        epoch.invalidate("second", 1);
        assert!(epoch.current("second", 1));
        assert!(!epoch.current("first", 4));
    }

    #[test]
    fn popup_and_history_generations_do_not_invalidate_each_other() {
        let epoch = ReadGeneration::default();
        epoch.invalidate("request", 5);
        epoch.invalidate("history:entry", 2);
        assert!(epoch.current("request", 5));
        assert!(epoch.current("history:entry", 2));
        // A newer owner replaces only its own window's slot.
        epoch.invalidate("history:other", 1);
        assert!(!epoch.current("history:entry", 2));
        assert!(epoch.current("request", 5));
    }

    #[test]
    fn a_recreated_history_window_restarts_its_generation() {
        let epoch = ReadGeneration::default();
        epoch.invalidate("history:entry", 9);
        epoch.invalidate("request", 5);
        epoch.forget_history();
        assert!(!epoch.current("history:entry", 9));
        // The new window counts from zero again and must be accepted.
        epoch.invalidate("history:entry", 1);
        assert!(epoch.current("history:entry", 1));
        assert!(epoch.current("request", 5));
    }
    #[test]
    fn animations_keep_the_original_bytes_and_enforce_canvas_budget() {
        use image::{Frame, RgbaImage};
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            encoder
                .encode_frame(Frame::new(RgbaImage::new(20, 10)))
                .unwrap();
            encoder
                .encode_frame(Frame::new(RgbaImage::new(20, 10)))
                .unwrap();
        }
        assert!(animation_budget(&bytes, image::ImageFormat::Gif, 200).is_ok());
        assert_eq!(
            animation_budget(&bytes, image::ImageFormat::Gif, 50_000_000),
            Err("limit")
        );
        match image_content(bytes.clone(), "gif").unwrap() {
            Content::Image {
                url, width, height, ..
            } => {
                assert_eq!((width, height), (20, 10));
                assert_eq!(
                    base64::engine::general_purpose::STANDARD
                        .decode(url.split_once(',').unwrap().1)
                        .unwrap(),
                    bytes
                );
            }
            _ => panic!("expected image"),
        }
    }
    #[test]
    fn full_image_urls_preserve_original_animation_bytes_without_json_payloads() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("animated.gif");
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for _ in 0..2 {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::new(20, 10)))
                    .unwrap();
            }
        }
        std::fs::write(&path, &bytes).unwrap();
        let registry = crate::local_image::Registry::default();
        let content = load_url(path.to_str().unwrap(), &registry, "popup");
        let json = serde_json::to_string(&content).unwrap();
        assert!(!json.contains("base64"));
        assert!(json.len() < 512);
        let Content::Image {
            url,
            resource: Some(resource),
            ..
        } = &content
        else {
            panic!("expected URL image");
        };
        assert_eq!(resource.display_pixels, 400);
        let request = tauri::http::Request::builder()
            .uri(format!("askhuman-image://localhost/{url}"))
            .body(Vec::new())
            .unwrap();
        assert_eq!(registry.respond("popup", &request).body(), &bytes);
        content.release_image(&registry, "popup");
        assert_eq!(
            registry.respond("popup", &request).status(),
            tauri::http::StatusCode::NOT_FOUND
        );
    }
    #[test]
    fn converted_full_images_use_url_pngs_and_keep_thumbnails_separate() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source.tga");
        image::RgbaImage::new(4, 3).save(&path).unwrap();
        let registry = crate::local_image::Registry::default();
        let content = load_url(path.to_str().unwrap(), &registry, "popup");
        let Content::Image {
            url,
            width,
            height,
            resource: Some(resource),
        } = &content
        else {
            panic!("expected converted URL image");
        };
        assert_eq!((*width, *height), (4, 3));
        assert!(resource.byte_length > 0);
        assert!(!url.starts_with("data:"));
        let request = tauri::http::Request::builder()
            .uri(format!("askhuman-image://localhost/{url}"))
            .body(Vec::new())
            .unwrap();
        assert!(registry
            .respond("popup", &request)
            .body()
            .starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(thumbnail(path.to_str().unwrap())
            .unwrap()
            .starts_with("data:image/png;base64,"));
        content.release_image(&registry, "popup");
    }
    #[test]
    fn reliable_text_encoding_and_binary_detection() {
        use limits::Kind;
        let plain = |bytes: &[u8]| decode_text(bytes, true);
        assert_eq!(plain(b"\xef\xbb\xbfhello").unwrap(), "hello");
        assert_eq!(plain(&[0xff, 0xfe, 0x2d, 0x4e]).unwrap(), "中");
        assert_eq!(plain(&[0xfe, 0xff, 0x4e, 0x2d]).unwrap(), "中");
        assert!(plain(&[0xff, 0xfe, 0x00, 0xd8]).is_err());
        assert_eq!(plain(&[0xff, 0, 1]).unwrap_err(), "unsupported");
        assert!(plain(&[0xff, 0xfe, 1]).is_err());
        assert!(decode_text(&[0xff, 0xfe, 1, 0], false).is_err());
        for kind in [Kind::Text, Kind::Markdown, Kind::Diff] {
            for bytes in [&b"a\0b"[..], b"<i>\x15</i>", b"<i>\xc2\x85</i>"] {
                assert!(matches!(
                    text_content(kind, bytes, true),
                    Err("unsupported")
                ));
            }
        }
    }
    #[test]
    fn bounded_reads_and_shared_diff_model() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("review.PATCH");
        std::fs::write(
            &p,
            include_str!("../tests/fixtures/attachment-preview.patch"),
        )
        .unwrap();
        assert!(matches!(load(p.to_str().unwrap()), Content::Diff { .. }));
        std::fs::write(&p, vec![b'x'; limits::RENDER_BYTES + 1]).unwrap();
        assert!(matches!(
            load(p.to_str().unwrap()),
            Content::Unavailable { reason: "limit" }
        ));
        assert!(matches!(
            load(dir.path().to_str().unwrap()),
            Content::Unavailable {
                reason: "unsupported"
            }
        ));
    }
    fn panel(path: &std::path::Path) -> Content {
        load_with(path.to_str().unwrap(), &data_image, true)
    }

    #[test]
    fn html_preserves_control_characters_in_bundled_scripts() {
        let dir = tempfile::tempdir().unwrap();
        for code in ['\u{15}', '\u{7f}', '\u{85}'] {
            let source = format!("<script>const table = `a{code}b`;</script>");
            let path = dir.path().join("bundle.html");
            std::fs::write(&path, &source).unwrap();
            assert!(matches!(panel(&path), Content::Html { text } if text == source));

            let path = dir.path().join("bundle.HTM");
            let bytes: Vec<_> = std::iter::once(0xfeff)
                .chain(source.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect();
            std::fs::write(&path, bytes).unwrap();
            assert!(matches!(panel(&path), Content::Html { text } if text == source));
        }
    }

    #[test]
    fn html_still_rejects_binary_and_invalid_encoding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invalid.html");
        for (bytes, expected) in [
            (&b"<script>\0</script>"[..], "unsupported"),
            (b"\x01\x02\x03", "unsupported"),
            (b"<html>\xff</html>", "encoding"),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert!(matches!(panel(&path), Content::Unavailable { reason } if reason == expected));
        }
    }

    #[test]
    fn html_renders_far_beyond_the_old_text_limits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.html");
        // About 5 MiB over 48,000 lines: past the old 2 MiB and 20,000-line gates, well inside the
        // element budget that actually drives layout cost.
        let source = format!("<p>{}</p>\n", "x".repeat(100)).repeat(48_000);
        assert!(source.len() > 4 * 1024 * 1024);
        std::fs::write(&path, &source).unwrap();
        for content in [load(path.to_str().unwrap()), panel(&path)] {
            match content {
                Content::Html { text } => assert_eq!(text, source),
                _ => panic!("a deliverable HTML file must render"),
            }
        }
    }

    #[test]
    fn html_with_too_many_elements_falls_back_to_its_complete_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dense.html");
        let source = "<i>a</i>".repeat(limits::HTML_ELEMENTS + 1);
        std::fs::write(&path, &source).unwrap();
        match panel(&path) {
            Content::Text { text, degraded } => {
                assert!(degraded);
                assert_eq!(text, source, "the source is complete, never a prefix");
            }
            _ => panic!("expected the source fallback"),
        }
        assert!(matches!(
            load(path.to_str().unwrap()),
            Content::Unavailable { reason: "limit" }
        ));
    }

    #[test]
    fn oversized_markdown_and_diff_fall_back_to_complete_source() {
        let dir = tempfile::tempdir().unwrap();
        let markdown = dir.path().join("big.md");
        let source = "word ".repeat(limits::RENDER_BYTES / 5 + 1);
        std::fs::write(&markdown, &source).unwrap();
        match panel(&markdown) {
            Content::Text { text, degraded } => {
                assert!(degraded);
                assert_eq!(text, source);
            }
            _ => panic!("expected the source fallback"),
        }
        assert!(matches!(
            load(markdown.to_str().unwrap()),
            Content::Unavailable { reason: "limit" }
        ));
        let patch = dir.path().join("wide.patch");
        let source = format!(
            "--- a/x\n+++ b/x\n@@ -1 +1 @@\n+{}\n",
            "x".repeat(limits::DIFF_LINE_BYTES + 1)
        );
        std::fs::write(&patch, &source).unwrap();
        match panel(&patch) {
            Content::Text { text, degraded } => {
                assert!(degraded);
                assert_eq!(text, source);
            }
            _ => panic!("expected the source fallback"),
        }
    }

    #[test]
    fn plain_text_is_complete_up_to_the_delivery_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let line = format!("{}\n", "x".repeat(99));
        let source = line.repeat(limits::SOURCE_BYTES / line.len() - 1);
        assert!(source.len() > limits::SOURCE_BYTES - 1024);
        std::fs::write(&path, &source).unwrap();
        match panel(&path) {
            Content::Text { text, degraded } => {
                assert!(!degraded, "plain text is not a degraded format");
                assert_eq!(text.len(), source.len());
            }
            _ => panic!("a deliverable text file must be shown"),
        }
        std::fs::write(&path, vec![b'a'; limits::SOURCE_BYTES + 1]).unwrap();
        assert!(matches!(
            panel(&path),
            Content::Unavailable { reason: "limit" }
        ));
    }

    #[test]
    fn text_with_too_many_lines_is_opened_externally_not_cut() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lines.txt");
        std::fs::write(&path, "a\n".repeat(limits::SOURCE_LINES)).unwrap();
        assert!(matches!(
            panel(&path),
            Content::Text {
                degraded: false,
                ..
            }
        ));
        std::fs::write(&path, "a\n".repeat(limits::SOURCE_LINES + 1)).unwrap();
        assert!(matches!(
            panel(&path),
            Content::Unavailable { reason: "limit" }
        ));
    }

    #[test]
    fn degraded_flag_is_only_serialized_when_set() {
        let plain = serde_json::to_value(Content::Text {
            text: "a".into(),
            degraded: false,
        })
        .unwrap();
        assert_eq!(plain, serde_json::json!({ "kind": "text", "text": "a" }));
        let degraded = serde_json::to_value(Content::Text {
            text: "a".into(),
            degraded: true,
        })
        .unwrap();
        assert_eq!(
            degraded,
            serde_json::json!({ "kind": "text", "text": "a", "degraded": true })
        );
    }

    #[test]
    fn image_header_limits_and_svg_structure() {
        assert!(checked_pixels(10000, 10000).is_err());
        assert_eq!(
            svg_dimensions(b"<svg viewBox='0 0 640 480'/>").unwrap(),
            (640, 480)
        );
        assert!(svg_dimensions(b"<svg width='100000' height='100000'/>").is_err());
        assert!(svg_dimensions(b"<!DOCTYPE svg [<!ENTITY x 'hi'>]><svg>&x;</svg>").is_err());
    }
    #[test]
    fn lightweight_formats_are_png_previews_without_changing_transport_classification() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image.ppm");
        std::fs::write(&path, b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00").unwrap();
        match load(path.to_str().unwrap()) {
            Content::Image {
                url, width, height, ..
            } => {
                assert_eq!((width, height), (2, 1));
                assert!(url.starts_with("data:image/png;base64,"));
            }
            _ => panic!("PNM must be decoded into a browser-supported format"),
        }
        for name in ["image.ico", "image.icns", "image.psd", "image.tiff"] {
            assert!(!crate::cli::file_attachment::is_image_ext(name));
        }
    }
    #[test]
    fn native_permits_cannot_be_reused_for_a_different_request_or_changed_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("document.pdf");
        std::fs::write(&path, b"original").unwrap();
        let path = path.to_str().unwrap();
        let permits = NativePermits::default();
        assert!(!permits.check("r", 0, path));
        permits.allow("r", 0, path);
        assert!(permits.check("r", 0, path));
        assert!(!permits.check("other", 0, path));
        assert!(!permits.check("r", 1, path));
        std::fs::write(path, b"changed document").unwrap();
        assert!(!permits.check("r", 0, path));
    }

    #[test]
    fn native_permits_are_kept_per_window_and_forgotten_with_the_history_window() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("document.pdf");
        std::fs::write(&path, b"original").unwrap();
        let path = path.to_str().unwrap();
        let permits = NativePermits::default();
        permits.allow("history:entry", 0, path);
        // A Popup permit does not evict the history window's, nor the other way around.
        permits.allow("request", 0, path);
        assert!(permits.check("history:entry", 0, path));
        assert!(permits.check("request", 0, path));
        permits.forget_history();
        assert!(!permits.check("history:entry", 0, path));
        assert!(permits.check("request", 0, path));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn system_formats_preserve_native_documents_and_multipage_images() {
        let directory = tempfile::tempdir().unwrap();
        let registry = crate::local_image::Registry::default();
        let load = |path: &str| load_url(path, &registry, "popup");
        for name in ["icon.icns", "icon.ico"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("icons")
                .join(name);
            let content = load(path.to_str().unwrap());
            assert!(matches!(
                content,
                Content::Image {
                    resource: Some(_),
                    ..
                }
            ));
            content.release_image(&registry, "popup");
        }
        for name in ["document.PDF", "rich.rtf", "office.docx", "audio.wav"] {
            let path = directory.path().join(name);
            std::fs::write(&path, b"test content").unwrap();
            assert!(matches!(
                load(path.to_str().unwrap()),
                Content::Native { .. }
            ));
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(NATIVE_BYTES + 1)
                .unwrap();
            assert!(matches!(
                load(path.to_str().unwrap()),
                Content::Unavailable { reason: "limit" }
            ));
        }
        assert!(matches!(
            load(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/preview-multipage.tiff"
            )),
            Content::Native {
                image_count: Some(2)
            }
        ));
        // Missing Image I/O codecs can still delegate to a system preview extension;
        // recognized but corrupt image containers must retain their failure message.
        let path = directory.path().join("provider.pict");
        std::fs::write(&path, b"opaque preview provider payload").unwrap();
        assert!(matches!(
            load(path.to_str().unwrap()),
            Content::Native { .. }
        ));
        let path = directory.path().join("corrupt.icns");
        std::fs::write(&path, b"icns\x00\x00\x00\x20broken").unwrap();
        assert!(matches!(
            load(path.to_str().unwrap()),
            Content::Unavailable {
                reason: "imageFailed"
            }
        ));
        // HTML files return Content::Html so the UI renders them in an offline sandbox iframe
        // (with a source toggle) rather than invoking native Quick Look.
        let path = directory.path().join("page.html");
        std::fs::write(&path, b"<script>active()</script>").unwrap();
        assert!(matches!(load(path.to_str().unwrap()), Content::Html { .. }));
        let htm_path = directory.path().join("demo.htm");
        std::fs::write(&htm_path, b"<div>preview</div>").unwrap();
        assert!(matches!(
            load(htm_path.to_str().unwrap()),
            Content::Html { .. }
        ));
        let binary_html = directory.path().join("binary.html");
        std::fs::write(&binary_html, b"\x00\x01\x02").unwrap();
        assert!(matches!(
            load(binary_html.to_str().unwrap()),
            Content::Unavailable {
                reason: "unsupported"
            }
        ));
    }

    #[test]
    fn a_native_view_keeps_the_gap_a_card_leaves_around_it() {
        // A drawer's card sits 8 points inside a 1206 by 620 window; its body, clipped to the drawer, is what the view takes.
        let body = ViewRect {
            x: 526.0,
            y: 53.0,
            width: 672.0,
            height: 559.0,
        };
        let frame = body.clone().framed(1206.0, 620.0, Some(9.5));
        assert_eq!(frame.rect, body);
        assert_eq!((frame.inset_right, frame.inset_bottom), (8.0, 8.0));
        assert_eq!(frame.radius, 9.5);
        // A preview beside the answer fills its side of the window: no inset, and a rounding in the page's measure is not one.
        let flush = ViewRect {
            x: 566.0,
            y: 48.0,
            width: 640.2,
            height: 572.0,
        };
        let frame = flush.framed(1206.0, 620.0, None);
        assert_eq!(
            (frame.inset_right, frame.inset_bottom, frame.radius),
            (0.0, 0.0, 0.0)
        );
    }

    #[test]
    fn the_corner_radius_the_page_reports_is_bounded() {
        let body = ViewRect {
            x: 0.0,
            y: 0.0,
            width: 300.0,
            height: 30.0,
        };
        let radius = |value: Option<f64>| body.clone().framed(300.0, 30.0, value).radius;
        assert_eq!(radius(Some(12.0)), 12.0);
        // Never more than half of the view's short side, nor a number a page could use to hide the view.
        assert_eq!(radius(Some(500.0)), 15.0);
        assert_eq!(radius(Some(f64::NAN)), 0.0);
        assert_eq!(radius(Some(f64::INFINITY)), 0.0);
        assert_eq!(radius(Some(-3.0)), 0.0);
        assert_eq!(radius(None), 0.0);
        let tall = ViewRect {
            height: 3000.0,
            ..body
        };
        assert_eq!(tall.framed(300.0, 3000.0, Some(500.0)).radius, 40.0);
    }
}
