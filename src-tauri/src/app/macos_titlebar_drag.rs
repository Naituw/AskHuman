//! Native macOS server-side titlebar drag region management for `TitleBarStyle::Overlay` windows.
//!
//! On macOS 27.2.1 (`26B131`), client-initiated `-[NSWindow performWindowDragWithEvent:]` RPCs
//! stall intermittently when WindowServer's server-side titlebar drag region is empty (as it is by
//! default when a `WKWebView` covers the titlebar). Enabling `mouseDownCanMoveWindow` on the
//! `WryWebView`, extending the titlebar band with an empty `NSTitlebarAccessoryViewController`,
//! and punching exact `NSControl` holes for every non-draggable rectangle in the top band lets
//! WindowServer own titlebar dragging directly at hardware `mouseDown` using only public AppKit
//! APIs.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub struct DragRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

const EPS: f64 = 1e-3;
const MIN_EXTENT: f64 = 0.25;

/// Map CSS viewport rectangles into top-down window point coordinates.
pub fn map_css_rects(rects: &[DragRect], webview_origin_x: f64, page_zoom: f64) -> Vec<DragRect> {
    let zoom = if page_zoom.is_finite() && page_zoom > 0.0 {
        page_zoom
    } else {
        1.0
    };
    let origin_x = if webview_origin_x.is_finite() {
        webview_origin_x
    } else {
        0.0
    };
    rects
        .iter()
        .filter(|r| {
            r.x.is_finite()
                && r.y.is_finite()
                && r.width.is_finite()
                && r.height.is_finite()
                && r.width > 0.0
                && r.height > 0.0
        })
        .map(|r| DragRect {
            x: origin_x + r.x * zoom,
            y: r.y * zoom,
            width: r.width * zoom,
            height: r.height * zoom,
        })
        .collect()
}

/// Compute the exact 2D complement of `allow` inside `[0, band_width] x [0, band_height]`.
///
/// The returned rectangles are disjoint, vertically coalesced non-draggable holes. An empty
/// `allow` slice produces one full-band hole so nothing drags accidentally by default.
pub fn complement_rects(band_width: f64, band_height: f64, allow: &[DragRect]) -> Vec<DragRect> {
    if !band_width.is_finite()
        || !band_height.is_finite()
        || band_width <= MIN_EXTENT
        || band_height <= MIN_EXTENT
    {
        return Vec::new();
    }

    let mut clipped: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(allow.len());
    let mut ys: Vec<f64> = Vec::with_capacity(allow.len() * 2 + 2);
    ys.push(0.0);
    ys.push(band_height);

    for r in allow {
        if !(r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite()) {
            continue;
        }
        let x0 = r.x.clamp(0.0, band_width);
        let x1 = (r.x + r.width).clamp(0.0, band_width);
        let y0 = r.y.clamp(0.0, band_height);
        let y1 = (r.y + r.height).clamp(0.0, band_height);
        if x1 - x0 <= MIN_EXTENT || y1 - y0 <= MIN_EXTENT {
            continue;
        }
        clipped.push((x0, y0, x1, y1));
        ys.push(y0);
        ys.push(y1);
    }

    if clipped.is_empty() {
        return vec![DragRect {
            x: 0.0,
            y: 0.0,
            width: band_width,
            height: band_height,
        }];
    }

    ys.sort_by(|a, b| a.total_cmp(b));
    let mut unique_ys: Vec<f64> = Vec::with_capacity(ys.len());
    for y in ys {
        if unique_ys.last().is_none_or(|prev| y - *prev > EPS) {
            unique_ys.push(y);
        }
    }

    struct HoleStrip {
        y0: f64,
        y1: f64,
        spans: Vec<(f64, f64)>,
    }

    let mut strips: Vec<HoleStrip> = Vec::new();
    let mut intervals: Vec<(f64, f64)> = Vec::new();

    for pair in unique_ys.windows(2) {
        let (y0, y1) = (pair[0], pair[1]);
        if y1 - y0 <= MIN_EXTENT {
            continue;
        }
        intervals.clear();
        for &(x0, ry0, x1, ry1) in &clipped {
            if ry0 <= y0 + EPS && ry1 >= y1 - EPS {
                intervals.push((x0, x1));
            }
        }
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

        let mut holes_x: Vec<(f64, f64)> = Vec::new();
        let mut cursor = 0.0;
        for &(x0, x1) in &intervals {
            if x0 > cursor + MIN_EXTENT {
                holes_x.push((cursor, x0));
            }
            if x1 > cursor {
                cursor = x1;
            }
        }
        if band_width > cursor + MIN_EXTENT {
            holes_x.push((cursor, band_width));
        }

        if !holes_x.is_empty() {
            strips.push(HoleStrip {
                y0,
                y1,
                spans: holes_x,
            });
        }
    }

    // Coalesce vertically adjacent holes that share the same horizontal span.
    let mut active: Vec<DragRect> = Vec::new();
    let mut finished: Vec<DragRect> = Vec::new();

    for HoleStrip {
        y0,
        y1,
        spans: holes_x,
    } in strips
    {
        let mut next_active: Vec<DragRect> = Vec::with_capacity(holes_x.len());
        let mut matched = vec![false; active.len()];

        for (x0, x1) in holes_x {
            let width = x1 - x0;
            let mut extended = false;
            for (idx, prev) in active.iter().enumerate() {
                if !matched[idx]
                    && (prev.x - x0).abs() <= MIN_EXTENT
                    && (prev.width - width).abs() <= MIN_EXTENT
                    && ((prev.y + prev.height) - y0).abs() <= MIN_EXTENT
                {
                    matched[idx] = true;
                    next_active.push(DragRect {
                        x: prev.x,
                        y: prev.y,
                        width: prev.width,
                        height: y1 - prev.y,
                    });
                    extended = true;
                    break;
                }
            }
            if !extended {
                next_active.push(DragRect {
                    x: x0,
                    y: y0,
                    width,
                    height: y1 - y0,
                });
            }
        }

        for (idx, prev) in active.into_iter().enumerate() {
            if !matched[idx] {
                finished.push(prev);
            }
        }
        active = next_active;
    }
    finished.extend(active);
    finished
}

/// Buffers frontend drag rects that arrive before `install()` attaches `MacTitlebarDragHost`
/// to the `NSWindow`, preventing early IPC syncs from being silently dropped.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Default)]
struct PendingRectStore {
    entries: HashMap<String, (usize, Vec<DragRect>)>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl PendingRectStore {
    fn store(&mut self, label: &str, window_id: usize, rects: Vec<DragRect>) {
        self.entries.insert(label.to_string(), (window_id, rects));
    }

    fn take_matching(&mut self, label: &str, window_id: usize) -> Option<Vec<DragRect>> {
        let matches = self
            .entries
            .get(label)
            .is_some_and(|(stored_id, _)| *stored_id == window_id);
        self.entries
            .remove(label)
            .filter(|_| matches)
            .map(|(_, rects)| rects)
    }

    fn forget(&mut self, label: &str) {
        self.entries.remove(label);
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use objc2::{
        msg_send,
        runtime::{AnyObject, Bool},
    };
    use std::ffi::c_void;
    use std::sync::{Mutex, Once, OnceLock};

    extern "C" {
        fn ah_titlebar_drag_install(window: *mut c_void, webview: *mut c_void) -> i32;
        fn ah_titlebar_drag_metrics(
            window: *mut c_void,
            width: *mut f64,
            band_height: *mut f64,
            webview_origin_x: *mut f64,
            page_zoom: *mut f64,
        ) -> i32;
        fn ah_titlebar_drag_set_holes(window: *mut c_void, coords: *const f64, count: i32) -> i32;
        fn ah_titlebar_drag_owns_point(window: *mut c_void, x: f64, y: f64) -> bool;
    }

    fn pending_store() -> &'static Mutex<PendingRectStore> {
        static STORE: OnceLock<Mutex<PendingRectStore>> = OnceLock::new();
        STORE.get_or_init(|| Mutex::new(PendingRectStore::default()))
    }

    fn owns_point_filter(ns_window: *mut c_void, x: f64, y: f64) -> bool {
        unsafe { ah_titlebar_drag_owns_point(ns_window, x, y) }
    }

    fn register_filter() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            tao::platform::macos::set_native_titlebar_drag_filter(Some(owns_point_filter));
        });
    }

    /// Apply CSS viewport drag rectangles to an already-installed native host.
    /// Returns `false` if the host has not been installed on `ns_window` yet.
    unsafe fn apply_rects_to_host(ns_window: *mut c_void, rects: &[DragRect]) -> bool {
        let mut width = 0.0;
        let mut band_height = 0.0;
        let mut origin_x = 0.0;
        let mut page_zoom = 1.0;
        if ah_titlebar_drag_metrics(
            ns_window,
            &mut width,
            &mut band_height,
            &mut origin_x,
            &mut page_zoom,
        ) == 0
        {
            return false;
        }
        let mapped = map_css_rects(rects, origin_x, page_zoom);
        let holes = complement_rects(width, band_height, &mapped);
        let mut flat: Vec<f64> = Vec::with_capacity(holes.len() * 4);
        for h in &holes {
            flat.push(h.x);
            flat.push(h.y);
            flat.push(h.width);
            flat.push(h.height);
        }
        let ptr = if flat.is_empty() {
            std::ptr::null()
        } else {
            flat.as_ptr()
        };
        ah_titlebar_drag_set_holes(ns_window, ptr, holes.len() as i32) != 0
    }

    pub fn install<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
        register_filter();
        let label = window.label().to_string();
        let _ = window.with_webview(move |platform| unsafe {
            let ns_window = platform.ns_window();
            let webview = platform.inner().cast::<AnyObject>();
            if !webview.is_null() {
                let _: () = msg_send![webview, ahSetTitlebarDragEnabled: Bool::YES];
            }
            if ah_titlebar_drag_install(ns_window, platform.inner()) != 0 {
                if let Some(pending) = pending_store()
                    .lock()
                    .unwrap()
                    .take_matching(&label, ns_window as usize)
                {
                    let _ = apply_rects_to_host(ns_window, &pending);
                }
            }
        });
    }

    pub fn update_rects(window: &tauri::WebviewWindow, rects: Vec<DragRect>) -> Result<(), String> {
        let label = window.label().to_string();
        window
            .with_webview(move |platform| unsafe {
                let ns_window = platform.ns_window();
                if apply_rects_to_host(ns_window, &rects) {
                    pending_store().lock().unwrap().forget(&label);
                } else if !ns_window.is_null() {
                    pending_store()
                        .lock()
                        .unwrap()
                        .store(&label, ns_window as usize, rects);
                }
            })
            .map_err(|e| e.to_string())
    }

    pub fn forget_window(label: &str) {
        pending_store().lock().unwrap().forget(label);
    }
}

#[cfg(target_os = "macos")]
pub fn install<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    mac::install(window);
}

#[cfg(not(target_os = "macos"))]
pub fn install<R: tauri::Runtime>(_window: &tauri::WebviewWindow<R>) {}

#[cfg(target_os = "macos")]
pub fn forget_window(label: &str) {
    mac::forget_window(label);
}

#[cfg(not(target_os = "macos"))]
pub fn forget_window(_label: &str) {}

/// Sync the frontend's allowed titlebar drag rectangles into native AppKit non-draggable holes.
#[tauri::command]
pub fn macos_titlebar_drag_rects(
    window: tauri::WebviewWindow,
    rects: Vec<DragRect>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        mac::update_rects(&window, rects)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, rects);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> DragRect {
        DragRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn empty_allowlist_covers_entire_band_as_safe_default() {
        let holes = complement_rects(800.0, 68.0, &[]);
        assert_eq!(holes, vec![rect(0.0, 0.0, 800.0, 68.0)]);
    }

    #[test]
    fn full_band_allowlist_produces_no_holes() {
        let holes = complement_rects(800.0, 68.0, &[rect(0.0, 0.0, 800.0, 68.0)]);
        assert!(holes.is_empty());
    }

    #[test]
    fn persistent_workspace_divider_and_below_navbar_cutout() {
        // Sidebar head spans 0..240 x 0..68; navbar spans 246..800 x 0..50.
        let allow = [rect(0.0, 0.0, 240.0, 68.0), rect(246.0, 0.0, 554.0, 50.0)];
        let holes = complement_rects(800.0, 68.0, &allow);
        assert_eq!(
            holes,
            vec![rect(240.0, 0.0, 6.0, 50.0), rect(240.0, 50.0, 560.0, 18.0),]
        );
    }

    #[test]
    fn standalone_settings_sidebar_search_and_body_cutouts() {
        // Left top strip 0..220 x 0..40; right bar 220..800 x 0..50.
        let allow = [rect(0.0, 0.0, 220.0, 40.0), rect(220.0, 0.0, 580.0, 50.0)];
        let holes = complement_rects(800.0, 68.0, &allow);
        assert_eq!(
            holes,
            vec![rect(0.0, 40.0, 220.0, 10.0), rect(0.0, 50.0, 800.0, 18.0),]
        );
    }

    #[test]
    fn coalesces_vertically_adjacent_holes_with_same_span() {
        // A middle popover hole at x=300..500 across y=0..50 splits y=0..50 into two allow strips.
        let allow = [
            rect(0.0, 0.0, 300.0, 25.0),
            rect(0.0, 25.0, 300.0, 25.0),
            rect(500.0, 0.0, 300.0, 50.0),
        ];
        let holes = complement_rects(800.0, 68.0, &allow);
        assert_eq!(
            holes,
            vec![rect(300.0, 0.0, 200.0, 50.0), rect(0.0, 50.0, 800.0, 18.0),]
        );
    }

    #[test]
    fn ignores_out_of_bounds_and_non_finite_rects() {
        let allow = [
            rect(f64::NAN, 0.0, 100.0, 50.0),
            rect(-50.0, -10.0, 250.0, 60.0),
            rect(900.0, 0.0, 100.0, 50.0),
        ];
        let holes = complement_rects(800.0, 68.0, &allow);
        assert_eq!(
            holes,
            vec![rect(200.0, 0.0, 600.0, 50.0), rect(0.0, 50.0, 800.0, 18.0),]
        );
    }

    #[test]
    fn maps_css_rects_with_origin_and_page_zoom() {
        let mapped = map_css_rects(&[rect(360.0, 0.0, 400.0, 40.0)], -360.0, 1.25);
        assert_eq!(mapped, vec![rect(90.0, 0.0, 500.0, 50.0)]);
    }

    #[test]
    fn history_default_full_band_header_produces_empty_holes() {
        // HistoryView's `.hist-header` spans the full 820px width and 71px height (>= 68pt band)
        // with `.hist-title` nested inside and zero blockers at default open.
        let allow = [rect(0.0, 0.0, 820.0, 71.0), rect(14.0, 38.0, 360.0, 18.0)];
        assert!(complement_rects(820.0, 68.0, &allow).is_empty());
    }

    #[test]
    fn pending_rect_store_buffers_flushes_matching_and_discards_stale_windows() {
        let mut store = PendingRectStore::default();
        let initial = vec![rect(0.0, 0.0, 820.0, 71.0)];
        let updated = vec![rect(0.0, 0.0, 820.0, 71.0), rect(14.0, 38.0, 360.0, 18.0)];

        store.store("history", 0x1000, initial);
        store.store("history", 0x1000, updated.clone());
        assert_eq!(store.take_matching("history", 0x1000), Some(updated));
        assert_eq!(store.take_matching("history", 0x1000), None);

        // Stale rects from a destroyed window must not be replayed onto a new window with the same label.
        store.store("history", 0x1000, vec![rect(0.0, 0.0, 820.0, 71.0)]);
        assert_eq!(store.take_matching("history", 0x2000), None);
        assert_eq!(store.take_matching("history", 0x1000), None);

        store.store("todos", 0x3000, vec![rect(0.0, 0.0, 760.0, 68.0)]);
        store.forget("todos");
        assert_eq!(store.take_matching("todos", 0x3000), None);
    }
}
