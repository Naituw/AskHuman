// Copyright 2020-2023 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  collections::HashSet,
  fs::{self, OpenOptions},
  io::Write,
  os::unix::fs::{DirBuilderExt, OpenOptionsExt},
  path::{Path, PathBuf},
  sync::atomic::{AtomicU64, Ordering},
  time::{Duration, SystemTime, UNIX_EPOCH},
};

use objc2::{
  rc::Retained,
  runtime::{Bool, ProtocolObject},
  DeclaredClass,
};
use objc2_app_kit::{
  NSBitmapImageFileType, NSBitmapImageRep, NSDragOperation, NSDraggingInfo, NSFilenamesPboardType,
  NSPasteboard, NSPasteboardItem, NSPasteboardType, NSPasteboardTypeFileURL, NSPasteboardTypePNG,
  NSPasteboardTypeTIFF,
};
use objc2_foundation::{
  ns_string, NSArray, NSCopying, NSData, NSDictionary, NSPoint, NSRect, NSString, NSURL,
};

use crate::DragDropEvent;

use super::WryWebView;

/// Maximum encoded image size written to disk for a materialized drag-and-drop image (32 MiB,
/// matching AskHuman's `MAX_IMAGE_DATA_URL_BYTES`).
const MAX_ENCODED_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum raw TIFF input accepted before decoding to PNG (64 MiB).
const MAX_RAW_TIFF_BYTES: usize = 64 * 1024 * 1024;
/// Subdirectory under `$TMPDIR` holding materialized in-memory drag images.
const DROP_IMAGE_DIR_NAME: &str = "askhuman-drag-images";
/// Age after which stale drop directories are opportunistically pruned.
const STALE_DROP_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Maximum number of top-level entries inspected during opportunistic cleanup.
const MAX_CLEANUP_ENTRIES: usize = 128;

static DROP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

const IMAGE_EXTENSIONS: &[&str] = &[
  "png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "heic", "heif", "bmp", "avif",
];

/// Ensure `WryWebView` accepts modern file URLs and standard image UTIs alongside `WKWebView`'s
/// built-in dragged types without dropping any existing registration.
pub(crate) fn register_extra_dragged_types(webview: &WryWebView) {
  let existing = webview.registeredDraggedTypes();
  let mut types: Vec<Retained<NSPasteboardType>> = Vec::with_capacity(existing.len() + 6);
  let mut seen: HashSet<String> = HashSet::with_capacity(existing.len() + 6);

  for pb_type in existing {
    let key = pb_type.to_string();
    if seen.insert(key) {
      types.push(pb_type);
    }
  }

  let extras: [&NSPasteboardType; 6] = unsafe {
    [
      NSPasteboardTypeFileURL,
      NSPasteboardTypePNG,
      NSPasteboardTypeTIFF,
      ns_string!("public.jpeg"),
      ns_string!("com.compuserve.gif"),
      ns_string!("org.webmproject.webp"),
    ]
  };
  let mut added = false;
  for extra in extras {
    let key = extra.to_string();
    if seen.insert(key) {
      types.push(extra.copy());
      added = true;
    }
  }

  if added {
    let refs: Vec<&NSPasteboardType> = types.iter().map(|t| &**t).collect();
    let combined = NSArray::from_slice(&refs);
    webview.registerForDraggedTypes(&combined);
  }
}

fn push_unique_path(paths: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: PathBuf) {
  if !path.as_os_str().is_empty() && seen.insert(path.clone()) {
    paths.push(path);
  }
}

fn file_url_string_to_path(raw: &NSString) -> Option<PathBuf> {
  let url = NSURL::URLWithString(raw)?;
  if !url.isFileURL() {
    return None;
  }
  // Resolve macOS file reference URLs (`file:///.file/id=...`) to standard POSIX paths.
  let resolved = url.filePathURL().unwrap_or(url);
  let path_str = resolved.path()?.to_string();
  if path_str.is_empty() {
    None
  } else {
    Some(PathBuf::from(path_str))
  }
}

/// Collect only existing on-disk file paths from the pasteboard without writing temporary files.
/// Safe to invoke on `draggingEntered:` while the pointer is merely hovering over the window.
pub(crate) unsafe fn collect_paths_from_pasteboard(pb: &NSPasteboard) -> Vec<PathBuf> {
  let mut drag_drop_paths = Vec::new();
  let mut seen = HashSet::new();

  let legacy_types = NSArray::arrayWithObject(NSFilenamesPboardType);
  if pb.availableTypeFromArray(&legacy_types).is_some() {
    if let Some(plist) = pb.propertyListForType(NSFilenamesPboardType) {
      if let Ok(paths) = plist.downcast::<NSArray>() {
        for item in paths {
          if let Ok(path) = item.downcast::<NSString>() {
            push_unique_path(&mut drag_drop_paths, &mut seen, PathBuf::from(path.to_string()));
          }
        }
      }
    }
  }

  if !drag_drop_paths.is_empty() {
    return drag_drop_paths;
  }

  if let Some(items) = pb.pasteboardItems() {
    for item in items {
      if let Some(raw_url) = item.stringForType(NSPasteboardTypeFileURL) {
        if let Some(path) = file_url_string_to_path(&raw_url) {
          push_unique_path(&mut drag_drop_paths, &mut seen, path);
        }
      }
    }
  }

  if drag_drop_paths.is_empty() {
    if let Some(raw_url) = pb.stringForType(NSPasteboardTypeFileURL) {
      if let Some(path) = file_url_string_to_path(&raw_url) {
        push_unique_path(&mut drag_drop_paths, &mut seen, path);
      }
    }
  }

  drag_drop_paths
}

pub(crate) unsafe fn collect_paths(drag_info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
  let pb = drag_info.draggingPasteboard();
  collect_paths_from_pasteboard(&pb)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EncodedFormat {
  Png,
  Jpeg,
  Gif,
  Webp,
}

impl EncodedFormat {
  fn ext(self) -> &'static str {
    match self {
      Self::Png => "png",
      Self::Jpeg => "jpg",
      Self::Gif => "gif",
      Self::Webp => "webp",
    }
  }

  fn matches_magic(self, bytes: &[u8]) -> bool {
    match self {
      Self::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
      Self::Jpeg => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
      Self::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
      Self::Webp => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
    }
  }
}

struct MaterializedImage {
  bytes: Vec<u8>,
  ext: &'static str,
  suggested_name: Option<String>,
}

fn tiff_to_png(tiff_data: &NSData) -> Option<Vec<u8>> {
  let len = tiff_data.len();
  if len == 0 || len > MAX_RAW_TIFF_BYTES {
    return None;
  }

  // Multi-representation TIFFs (for example Retina assets) can carry several bitmaps; pick the
  // largest pixel representation so downscaled thumbnails do not shadow the full image.
  let reps = NSBitmapImageRep::imageRepsWithData(tiff_data);
  let mut best: Option<(i64, Retained<NSBitmapImageRep>)> = None;
  for rep in reps {
    if let Ok(bitmap) = rep.downcast::<NSBitmapImageRep>() {
      let area = (bitmap.pixelsWide() as i64).saturating_mul(bitmap.pixelsHigh() as i64);
      if best.as_ref().map_or(true, |(best_area, _)| area > *best_area) {
        best = Some((area, bitmap));
      }
    }
  }

  let bitmap = match best {
    Some((_, bitmap)) => bitmap,
    None => NSBitmapImageRep::imageRepWithData(tiff_data)?,
  };

  let empty_props = NSDictionary::new();
  let png_data = unsafe {
    bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty_props)?
  };
  let bytes = png_data.to_vec();
  if bytes.is_empty() || bytes.len() > MAX_ENCODED_IMAGE_BYTES || !EncodedFormat::Png.matches_magic(&bytes) {
    return None;
  }
  Some(bytes)
}

unsafe fn extract_encoded_image(
  get_data: impl Fn(&NSPasteboardType) -> Option<Retained<NSData>>,
) -> Option<(Vec<u8>, &'static str)> {
  // Prefer already-encoded compact formats (e.g. Safari puts both `public.png` and a much larger
  // uncompressed `public.tiff` on the same drag item).
  let direct_candidates: [(&NSPasteboardType, EncodedFormat); 4] = [
    (NSPasteboardTypePNG, EncodedFormat::Png),
    (ns_string!("public.jpeg"), EncodedFormat::Jpeg),
    (ns_string!("com.compuserve.gif"), EncodedFormat::Gif),
    (ns_string!("org.webmproject.webp"), EncodedFormat::Webp),
  ];

  for (pb_type, fmt) in direct_candidates {
    if let Some(data) = get_data(pb_type) {
      let len = data.len();
      if len > 0 && len <= MAX_ENCODED_IMAGE_BYTES {
        let bytes = data.to_vec();
        if fmt.matches_magic(&bytes) {
          return Some((bytes, fmt.ext()));
        }
      }
    }
  }

  // Fallback for apps like DingTalk that place only raw TIFF bitmaps on the drag pasteboard.
  // `NSPasteboardTypeTIFF` (`public.tiff`) is a valid UTI and automatically bridges legacy
  // `NeXT TIFF v4.0 pasteboard type` without triggering AppKit's invalid-UTI warning on items.
  if let Some(data) = get_data(NSPasteboardTypeTIFF) {
    if let Some(png_bytes) = tiff_to_png(&data) {
      return Some((png_bytes, "png"));
    }
  }

  None
}

unsafe fn suggested_name_from_item(item: &NSPasteboardItem) -> Option<String> {
  for key in [
    ns_string!("com.apple.pasteboard.promised-suggested-file-name"),
    ns_string!("public.url-name"),
  ] {
    if let Some(val) = item.stringForType(key) {
      let s = val.to_string();
      if !s.trim().is_empty() {
        return Some(s);
      }
    }
  }
  None
}

unsafe fn suggested_name_from_pasteboard(pb: &NSPasteboard) -> Option<String> {
  for key in [
    ns_string!("com.apple.pasteboard.promised-suggested-file-name"),
    ns_string!("public.url-name"),
  ] {
    if let Some(val) = pb.stringForType(key) {
      let s = val.to_string();
      if !s.trim().is_empty() {
        return Some(s);
      }
    }
  }
  None
}

/// Derive a safe single-component filename matching the actual image extension `ext`.
fn sanitize_image_filename(suggested: Option<&str>, ext: &str, index: usize) -> String {
  let raw = suggested.unwrap_or("").trim();
  let mut segment = if raw.contains("://") {
    let without_query = raw.split(['?', '#']).next().unwrap_or("");
    without_query.rsplit(['/', '\\']).next().unwrap_or("")
  } else {
    raw.rsplit(['/', '\\']).next().unwrap_or("")
  };

  segment = segment.trim();
  if segment == "." || segment == ".." {
    segment = "";
  }

  // Strip a trailing known image extension so the saved filename always matches the real bytes.
  let stem_raw = if let Some((head, tail)) = segment.rsplit_once('.') {
    if !head.is_empty() && IMAGE_EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(tail)) {
      head
    } else {
      segment
    }
  } else {
    segment
  };

  let mut stem = String::new();
  for ch in stem_raw.chars() {
    if stem.chars().count() >= 64 {
      break;
    }
    if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
      stem.push('_');
    } else {
      stem.push(ch);
    }
  }
  let stem = stem.trim_matches(|c: char| c.is_whitespace() || c == '.');
  if stem.is_empty() {
    format!("dragged-image-{index}.{ext}")
  } else {
    format!("{stem}.{ext}")
  }
}

fn disambiguate_filename(candidate: String, ext: &str, used: &mut HashSet<String>) -> String {
  let key = candidate.to_ascii_lowercase();
  if used.insert(key) {
    return candidate;
  }
  let suffix = format!(".{ext}");
  let stem = candidate.strip_suffix(&suffix).unwrap_or(&candidate);
  for n in 2..=1000 {
    let next = format!("{stem}-{n}.{ext}");
    if used.insert(next.to_ascii_lowercase()) {
      return next;
    }
  }
  let seq = DROP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
  format!("{stem}-{seq}.{ext}")
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
  if let Ok(meta) = fs::symlink_metadata(dir) {
    if meta.file_type().is_symlink() || !meta.is_dir() {
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "drop staging directory is not a regular directory",
      ));
    }
    return Ok(());
  }
  fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

fn cleanup_stale_drop_dirs(root: &Path, now: SystemTime, ttl: Duration) {
  let Ok(entries) = fs::read_dir(root) else {
    return;
  };
  for entry in entries.take(MAX_CLEANUP_ENTRIES).flatten() {
    let path = entry.path();
    let Ok(meta) = fs::symlink_metadata(&path) else {
      continue;
    };
    if meta.file_type().is_symlink() {
      continue;
    }
    let Ok(modified) = meta.modified() else {
      continue;
    };
    let Ok(age) = now.duration_since(modified) else {
      continue;
    };
    if age >= ttl {
      if meta.is_dir() {
        let _ = fs::remove_dir_all(&path);
      } else {
        let _ = fs::remove_file(&path);
      }
    }
  }
}

fn write_materialized_images_to(root: &Path, images: &[MaterializedImage]) -> Vec<PathBuf> {
  if images.is_empty() {
    return Vec::new();
  }
  if ensure_private_dir(root).is_err() {
    return Vec::new();
  }
  cleanup_stale_drop_dirs(root, SystemTime::now(), STALE_DROP_TTL);

  let now_ms = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis())
    .unwrap_or(0);
  let pid = std::process::id();
  let seq = DROP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
  let batch_dir = root.join(format!("{now_ms}-{pid}-{seq}"));
  if fs::DirBuilder::new().mode(0o700).create(&batch_dir).is_err() {
    return Vec::new();
  }

  let mut written = Vec::with_capacity(images.len());
  let mut used_names = HashSet::new();
  for (i, img) in images.iter().enumerate() {
    let base = sanitize_image_filename(img.suggested_name.as_deref(), img.ext, i + 1);
    let name = disambiguate_filename(base, img.ext, &mut used_names);
    let dest = batch_dir.join(name);
    let write_res = OpenOptions::new()
      .write(true)
      .create_new(true)
      .mode(0o600)
      .open(&dest)
      .and_then(|mut f| f.write_all(&img.bytes));
    if write_res.is_ok() {
      written.push(dest);
    }
  }

  if written.is_empty() {
    let _ = fs::remove_dir_all(&batch_dir);
  }
  written
}

/// Collect disk file paths first; if the pasteboard holds no file paths, materialize any in-memory
/// image items (PNG/JPEG/GIF/WebP directly, TIFF transcoded to PNG) into `staging_root`.
pub(crate) unsafe fn collect_drop_paths_from_pasteboard(
  pb: &NSPasteboard,
  staging_root: &Path,
) -> Vec<PathBuf> {
  let paths = collect_paths_from_pasteboard(pb);
  if !paths.is_empty() {
    return paths;
  }

  let mut images = Vec::new();
  if let Some(items) = pb.pasteboardItems() {
    for item in items {
      if let Some((bytes, ext)) = extract_encoded_image(|pb_type| item.dataForType(pb_type)) {
        let suggested_name = suggested_name_from_item(&item);
        images.push(MaterializedImage {
          bytes,
          ext,
          suggested_name,
        });
      }
    }
  }

  if images.is_empty() {
    if let Some((bytes, ext)) = extract_encoded_image(|pb_type| pb.dataForType(pb_type)) {
      let suggested_name = suggested_name_from_pasteboard(pb);
      images.push(MaterializedImage {
        bytes,
        ext,
        suggested_name,
      });
    }
  }

  write_materialized_images_to(staging_root, &images)
}

unsafe fn collect_drop_paths(drag_info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
  let pb = drag_info.draggingPasteboard();
  let staging_root = std::env::temp_dir().join(DROP_IMAGE_DIR_NAME);
  collect_drop_paths_from_pasteboard(&pb, &staging_root)
}

pub(crate) fn dragging_entered(
  this: &WryWebView,
  drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> NSDragOperation {
  let paths = unsafe { collect_paths(drag_info) };
  let dl: NSPoint = unsafe { drag_info.draggingLocation() };
  let frame: NSRect = this.frame();
  let position = (dl.x as i32, (frame.size.height - dl.y) as i32);

  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Enter { paths, position }) {
    // Reject the Wry file drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), draggingEntered: drag_info] }
  } else {
    NSDragOperation::Copy
  }
}

pub(crate) fn dragging_updated(
  this: &WryWebView,
  drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> NSDragOperation {
  let dl: NSPoint = unsafe { drag_info.draggingLocation() };
  let frame: NSRect = this.frame();
  let position = (dl.x as i32, (frame.size.height - dl.y) as i32);

  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Over { position }) {
    unsafe {
      let os_operation = objc2::msg_send![super(this), draggingUpdated: drag_info];
      if os_operation == NSDragOperation::None {
        // 0 will be returned for a drop on any arbitrary location on the webview.
        // We'll override that with NSDragOperationCopy.
        NSDragOperation::Copy
      } else {
        // A different NSDragOperation is returned when a file is hovered over something like
        // a <input type="file">, so we'll make sure to preserve that behaviour.
        os_operation
      }
    }
  } else {
    NSDragOperation::Copy
  }
}

pub(crate) fn perform_drag_operation(
  this: &WryWebView,
  drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> Bool {
  let paths = unsafe { collect_drop_paths(drag_info) };
  let dl: NSPoint = unsafe { drag_info.draggingLocation() };
  let frame: NSRect = this.frame();
  let position = (dl.x as i32, (frame.size.height - dl.y) as i32);

  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Drop { paths, position }) {
    // Reject the Wry drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), performDragOperation: drag_info] }
  } else {
    Bool::YES
  }
}

pub(crate) fn dragging_exited(this: &WryWebView, drag_info: &ProtocolObject<dyn NSDraggingInfo>) {
  let listener = &this.ivars().drag_drop_handler;
  if !listener(DragDropEvent::Leave) {
    // Reject the Wry drop (invoke the OS default behaviour)
    unsafe { objc2::msg_send![super(this), draggingExited: drag_info] }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use objc2::runtime::ProtocolObject;
  use objc2_app_kit::NSPasteboardWriting;
  use objc2_foundation::NSDictionary;

  /// Build a valid 2x2 RGBA TIFF in memory via AppKit so tests exercise the exact same
  /// `NSBitmapImageRep` decoder/encoder path used at runtime for DingTalk drags.
  fn make_sample_tiff() -> Vec<u8> {
    // Minimal valid 1x1 PNG (standard RGBA), converted to TIFF via NSBitmapImageRep.
    let sample_png = make_sample_png();
    let png_data = NSData::with_bytes(&sample_png);
    let rep = NSBitmapImageRep::imageRepWithData(&png_data).expect("valid sample PNG");
    let props = NSDictionary::new();
    let tiff = unsafe {
      rep
        .representationUsingType_properties(NSBitmapImageFileType::TIFF, &props)
        .expect("TIFF encoding")
    };
    tiff.to_vec()
  }

  /// Minimal valid 1x1 red PNG.
  fn make_sample_png() -> Vec<u8> {
    vec![
      0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
      0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
      0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
      0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
      0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
  }

  fn fresh_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
      "wry-drag-drop-test-{label}-{}-{}",
      std::process::id(),
      DROP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
  }

  #[test]
  fn sanitize_filename_handles_safari_names_traversal_and_fallbacks() {
    assert_eq!(
      sanitize_image_filename(Some("213316tg3hl95w8r39ryt1.png"), "png", 1),
      "213316tg3hl95w8r39ryt1.png"
    );
    assert_eq!(
      sanitize_image_filename(Some("../../secret/photo.tiff"), "png", 1),
      "photo.png"
    );
    assert_eq!(
      sanitize_image_filename(Some("https://cdn.example.invalid/img/banner.webp?v=1"), "png", 1),
      "banner.png"
    );
    assert_eq!(sanitize_image_filename(None, "png", 1), "dragged-image-1.png");
    assert_eq!(sanitize_image_filename(Some("   ...  "), "jpg", 2), "dragged-image-2.jpg");
    assert_eq!(
      sanitize_image_filename(Some("bad:name*with?chars.png"), "png", 1),
      "bad_name_with_chars.png"
    );

    let mut used = HashSet::new();
    assert_eq!(
      disambiguate_filename("shot.png".into(), "png", &mut used),
      "shot.png"
    );
    assert_eq!(
      disambiguate_filename("shot.png".into(), "png", &mut used),
      "shot-2.png"
    );
  }

  #[test]
  fn dingtalk_tiff_only_pasteboard_stays_empty_on_hover_and_transcodes_to_png_on_drop() {
    let staging = fresh_temp_dir("dingtalk-tiff");
    let tiff_bytes = make_sample_tiff();
    let pb = NSPasteboard::pasteboardWithUniqueName();
    pb.clearContents();
    let item = NSPasteboardItem::new();
    let tiff_data = NSData::with_bytes(&tiff_bytes);
    unsafe {
      assert!(item.setData_forType(&tiff_data, NSPasteboardTypeTIFF));
      let writable = ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*item);
      assert!(pb.writeObjects(&NSArray::from_slice(&[writable])));

      // Hover path must not write any temporary files.
      assert!(collect_paths_from_pasteboard(&pb).is_empty());
      assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);

      // Drop path transcodes TIFF to PNG and writes a readable `.png` file.
      let dropped = collect_drop_paths_from_pasteboard(&pb, &staging);
      assert_eq!(dropped.len(), 1);
      assert_eq!(dropped[0].file_name().unwrap(), "dragged-image-1.png");
      let png_bytes = fs::read(&dropped[0]).unwrap();
      assert!(EncodedFormat::Png.matches_magic(&png_bytes));
      let decoded = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png_bytes))
        .expect("transcoded PNG must decode");
      assert_eq!(decoded.pixelsWide(), 1);
      assert_eq!(decoded.pixelsHigh(), 1);
    }
    let _ = fs::remove_dir_all(&staging);
  }

  #[test]
  fn safari_png_and_tiff_pasteboard_prefers_direct_png_and_keeps_suggested_filename() {
    let staging = fresh_temp_dir("safari-png");
    let png_bytes = make_sample_png();
    let tiff_bytes = make_sample_tiff();
    let pb = NSPasteboard::pasteboardWithUniqueName();
    pb.clearContents();
    let item = NSPasteboardItem::new();
    unsafe {
      assert!(item.setData_forType(&NSData::with_bytes(&tiff_bytes), NSPasteboardTypeTIFF));
      assert!(item.setData_forType(&NSData::with_bytes(&png_bytes), NSPasteboardTypePNG));
      assert!(item.setString_forType(
        ns_string!("safari-shot.png"),
        ns_string!("com.apple.pasteboard.promised-suggested-file-name"),
      ));
      let writable = ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*item);
      assert!(pb.writeObjects(&NSArray::from_slice(&[writable])));

      let dropped = collect_drop_paths_from_pasteboard(&pb, &staging);
      assert_eq!(dropped.len(), 1);
      assert_eq!(dropped[0].file_name().unwrap(), "safari-shot.png");
      assert_eq!(fs::read(&dropped[0]).unwrap(), png_bytes);
    }
    let _ = fs::remove_dir_all(&staging);
  }

  #[test]
  fn modern_file_url_resolves_without_creating_temp_files() {
    let staging = fresh_temp_dir("file-url-staging");
    let source_dir = fresh_temp_dir("file-url-src");
    let file_path = source_dir.join("real image.png");
    fs::write(&file_path, make_sample_png()).unwrap();

    let pb = NSPasteboard::pasteboardWithUniqueName();
    pb.clearContents();
    let item = NSPasteboardItem::new();
    let ns_path = NSString::from_str(file_path.to_str().unwrap());
    let file_url = NSURL::fileURLWithPath(&ns_path);
    let url_str = file_url.absoluteString().unwrap();
    unsafe {
      assert!(item.setString_forType(&url_str, NSPasteboardTypeFileURL));
      let writable = ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*item);
      assert!(pb.writeObjects(&NSArray::from_slice(&[writable])));

      let hover_paths = collect_paths_from_pasteboard(&pb);
      assert_eq!(hover_paths, vec![file_path.clone()]);
      let drop_paths = collect_drop_paths_from_pasteboard(&pb, &staging);
      assert_eq!(drop_paths, vec![file_path]);
      assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
    }
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_dir_all(&source_dir);
  }

  #[test]
  fn plain_text_and_url_pasteboard_produces_no_paths_and_no_temp_files() {
    let staging = fresh_temp_dir("plain-text");
    let pb = NSPasteboard::pasteboardWithUniqueName();
    pb.clearContents();
    let item = NSPasteboardItem::new();
    unsafe {
      assert!(item.setString_forType(
        ns_string!("https://example.invalid/page"),
        ns_string!("public.url"),
      ));
      assert!(item.setString_forType(
        ns_string!("just text"),
        ns_string!("public.utf8-plain-text"),
      ));
      let writable = ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*item);
      assert!(pb.writeObjects(&NSArray::from_slice(&[writable])));

      assert!(collect_drop_paths_from_pasteboard(&pb, &staging).is_empty());
      assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
    }
    let _ = fs::remove_dir_all(&staging);
  }

  #[test]
  fn stale_cleanup_removes_only_expired_entries() {
    let staging = fresh_temp_dir("cleanup");
    let fresh = staging.join("fresh");
    fs::create_dir(&fresh).unwrap();
    let now = SystemTime::now();
    // With a 0s TTL everything created at or before `now` expires; with a 24h TTL fresh stays.
    cleanup_stale_drop_dirs(&staging, now, STALE_DROP_TTL);
    assert!(fresh.exists());
    cleanup_stale_drop_dirs(&staging, now + Duration::from_secs(1), Duration::from_secs(0));
    assert!(!fresh.exists());
    let _ = fs::remove_dir_all(&staging);
  }
}
