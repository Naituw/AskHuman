//! System image decoding and an owner-scoped Quick Look view inside a preview panel: the Popup's
//! or the History window's. Each window has at most one native preview; the owner id (request id
//! or `history:<entry id>`) tells their callbacks apart.
use serde::Serialize;
use std::{cell::RefCell, collections::HashMap, ffi::CString};
use tauri::Emitter;

mod decoder;
pub use decoder::{decode_image, decode_thumbnail, DecodedImage};

unsafe extern "C" {
    fn ah_preview_update_view(
        window: *mut std::ffi::c_void,
        request: *const std::ffi::c_char,
        path: *const std::ffi::c_char,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        inset_right: f64,
        inset_bottom: f64,
        radius: f64,
        bare_enter: bool,
        callback: extern "C" fn(*const std::ffi::c_char, u16, u64, *const std::ffi::c_char),
    ) -> bool;
    fn ah_preview_release_window(window: *mut std::ffi::c_void);
    fn ah_preview_find(
        request: *const std::ffi::c_char,
        index: usize,
        generation: u64,
        action: *const std::ffi::c_char,
        query: *const std::ffi::c_char,
        sensitive: bool,
        navigate: bool,
        delta: isize,
        callback: extern "C" fn(*const std::ffi::c_char, usize, u64, usize, isize, i32),
    ) -> bool;
}
thread_local! {
    /// The attachment each window's native view currently shows, by owner id. Native callbacks
    /// carry only the owner id, so this is how they find their window.
    static TARGETS: RefCell<HashMap<String, (tauri::Window, usize)>> = RefCell::new(HashMap::new());
}

fn target_of(owner_id: &str) -> Option<(tauri::Window, usize)> {
    TARGETS.with(|targets| targets.borrow().get(owner_id).cloned())
}
use crate::attachment_preview::{ViewFrame, ViewRect};
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PreviewKey {
    request_id: String,
    index: usize,
    key: &'static str,
    meta_key: bool,
    shift_key: bool,
    ctrl_key: bool,
    alt_key: bool,
    selection: String,
}
extern "C" fn native_key(
    request: *const std::ffi::c_char,
    code: u16,
    flags: u64,
    selection: *const std::ffi::c_char,
) {
    if request.is_null() {
        return;
    }
    let key = match code {
        0 => "interaction",
        3 => "f",
        5 => "g",
        53 => "Escape",
        13 => "w",
        36 | 76 => "Enter",
        _ => return,
    };
    let request_id = unsafe { std::ffi::CStr::from_ptr(request) }
        .to_string_lossy()
        .into_owned();
    let Some((window, index)) = target_of(&request_id) else {
        return;
    };
    // The owner must still be valid: the Popup's request is active, the history entry exists.
    if crate::app::attachment_owner::files(&window, &request_id, true).is_ok() {
        let _ = window.emit(
            "popup-preview-native-key",
            PreviewKey {
                request_id,
                index,
                key,
                meta_key: flags & (1 << 20) != 0,
                shift_key: flags & (1 << 17) != 0,
                ctrl_key: flags & (1 << 18) != 0,
                alt_key: flags & (1 << 19) != 0,
                selection: if selection.is_null() {
                    String::new()
                } else {
                    unsafe { std::ffi::CStr::from_ptr(selection) }
                        .to_string_lossy()
                        .into_owned()
                },
            },
        );
    }
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PreviewFind {
    request_id: String,
    index: usize,
    generation: u64,
    total: usize,
    current: isize,
    status: &'static str,
}
extern "C" fn native_find(
    request: *const std::ffi::c_char,
    index: usize,
    generation: u64,
    total: usize,
    current: isize,
    status: i32,
) {
    if request.is_null() {
        return;
    }
    let request_id = unsafe { std::ffi::CStr::from_ptr(request) }
        .to_string_lossy()
        .into_owned();
    let status = match status {
        0 => "ready",
        1 => "loading",
        2 => "searching",
        3 => "unsupported",
        4 => "noText",
        6 => "limit",
        _ => "error",
    };
    if let Some((window, active_index)) = target_of(&request_id) {
        if active_index == index
            && crate::app::attachment_owner::files(&window, &request_id, true).is_ok()
        {
            let _ = window.emit(
                "popup-preview-find",
                PreviewFind {
                    request_id,
                    index,
                    generation,
                    total,
                    current,
                    status,
                },
            );
        }
    }
}
pub fn find_in_view(
    window: &tauri::Window,
    search: &crate::commands::PreviewFindRequest,
) -> Result<(), String> {
    let matches = target_of(&search.request_id).is_some_and(|(target_window, target_index)| {
        target_window.label() == window.label() && target_index == search.index
    });
    if !matches {
        return Err("stale system preview target".into());
    }
    let request = CString::new(search.request_id.as_str()).map_err(|_| "invalid request id")?;
    let action = CString::new(search.action.as_str()).map_err(|_| "invalid search action")?;
    let query = CString::new(search.query.as_str()).map_err(|_| "invalid search query")?;
    if unsafe {
        ah_preview_find(
            request.as_ptr(),
            search.index,
            search.generation,
            action.as_ptr(),
            query.as_ptr(),
            search.case_sensitive,
            search.navigate,
            search.delta,
            native_find,
        )
    } {
        Ok(())
    } else {
        Err("system preview unavailable".into())
    }
}
pub fn update_view(
    window: &tauri::Window,
    request_id: &str,
    index: Option<usize>,
    path: Option<&str>,
    frame: Option<ViewFrame>,
    bare_enter: bool,
) -> Result<(), String> {
    let pointer = window.ns_window().map_err(|e| e.to_string())?;
    let request = CString::new(request_id).map_err(|_| "invalid request id")?;
    let path = path
        .map(CString::new)
        .transpose()
        .map_err(|_| "invalid attachment path")?;
    let zero = ViewFrame {
        rect: ViewRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        },
        inset_right: 0.0,
        inset_bottom: 0.0,
        radius: 0.0,
    };
    let frame = frame.as_ref().unwrap_or(&zero);
    TARGETS.with(|targets| {
        let mut targets = targets.borrow_mut();
        // One native preview per window: its new target (or none) replaces the old one.
        targets.retain(|_, (target, _)| target.label() != window.label());
        if let Some(index) = index {
            targets.insert(request_id.to_owned(), (window.clone(), index));
        }
    });
    let result = unsafe {
        ah_preview_update_view(
            pointer,
            request.as_ptr(),
            path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            frame.rect.x,
            frame.rect.y,
            frame.rect.width,
            frame.rect.height,
            frame.inset_right,
            frame.inset_bottom,
            frame.radius,
            bare_enter,
            native_key,
        )
    };
    if result {
        Ok(())
    } else {
        Err("system preview unavailable".into())
    }
}
/// Remove a closing window's native preview: its views, key monitors and callback target.
pub fn release_window(window: &tauri::Window) {
    TARGETS.with(|targets| {
        targets
            .borrow_mut()
            .retain(|_, (target, _)| target.label() != window.label())
    });
    if let Ok(pointer) = window.ns_window() {
        unsafe { ah_preview_release_window(pointer) };
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_body_is_clamped_away_from_answer_and_toolbar() {
        let rect = ViewRect {
            x: 0.0,
            y: 0.0,
            width: 2000.0,
            height: 2000.0,
        };
        let body = rect.clipped(560.0, 1266.0, 620.0).unwrap();
        assert_eq!(
            (body.x, body.y, body.width, body.height),
            (566.0, 48.0, 700.0, 572.0)
        );
        assert!(ViewRect {
            x: f64::NAN,
            ..rect.clone()
        }
        .clipped(560.0, 1266.0, 620.0)
        .is_none());
        assert!(ViewRect {
            width: -1.0,
            ..rect
        }
        .clipped(560.0, 1266.0, 620.0)
        .is_none());
    }
    #[test]
    fn multipage_tiff_keeps_full_preview_and_renders_one_thumbnail() {
        let tiff = include_bytes!("../tests/fixtures/preview-multipage.tiff");
        assert!(matches!(
            decode_image(tiff),
            Ok(DecodedImage::Multipage { count: 2 })
        ));
        let DecodedImage::Png {
            bytes,
            width,
            height,
        } = decode_thumbnail(tiff, 1).unwrap()
        else {
            panic!("expected a thumbnail");
        };
        assert_eq!((width, height), (1, 1));
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Png
        );
    }

    #[test]
    fn animation_thumbnail_uses_only_the_first_frame_even_above_the_frame_limit() {
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for i in 0..501 {
                let pixel = if i == 0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                };
                encoder
                    .encode(&pixel, 1, 1, image::ExtendedColorType::Rgba8)
                    .unwrap();
            }
        }
        assert!(matches!(decode_image(&gif), Err("limit")));
        let DecodedImage::Png { bytes, .. } = decode_thumbnail(&gif, 512).unwrap() else {
            panic!("expected a thumbnail");
        };
        let frame = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(frame.get_pixel(0, 0).0, [255, 0, 0]);
    }

    #[test]
    fn native_decoder_rejects_invalid_bytes_and_decodes_real_icons() {
        assert!(decode_image(b"not an image").is_err());
        assert!(matches!(
            decode_image(b"icns\x00\x00\x00\x20broken"),
            Err("imageFailed")
        ));
        for name in ["icon.icns", "icon.ico"] {
            let bytes = std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("icons")
                    .join(name),
            )
            .unwrap();
            match decode_image(&bytes).unwrap() {
                DecodedImage::Png {
                    bytes,
                    width,
                    height,
                } => {
                    assert!(bytes.starts_with(b"\x89PNG"));
                    assert!(width >= 256 && height >= 256);
                }
                _ => panic!("icons are representations, not separate pages"),
            }
            assert!(matches!(
                decode_thumbnail(&bytes, 224),
                Ok(DecodedImage::Png {
                    width: 224,
                    height: 224,
                    ..
                })
            ));
        }
    }
}
