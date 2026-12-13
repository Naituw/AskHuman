//! One click-through surface for the active inbox window's independent arrivals.
use super::inbox_window::Mini;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

pub(super) const LABEL: &str = "popup-flight";
type Point = PhysicalPosition<i32>;
type Size = PhysicalSize<u32>;

#[derive(Deserialize)]
pub struct Target {
    pub id: String,
    x: f64,
    y: f64,
}

#[derive(Clone, Serialize, PartialEq)]
struct Plan {
    id: String,
    badge: String,
    origin: tauri::LogicalPosition<f64>,
    target: tauri::LogicalPosition<f64>,
    #[serde(skip)]
    slot: usize,
    #[serde(skip)]
    mini_anchor: Option<Point>,
}

#[derive(Default)]
pub(super) struct Flight(Mutex<Vec<Plan>>);

// Only the animation surface may ask about the landing point of a live badge.
#[tauri::command]
pub async fn popup_flight_covered(window: WebviewWindow, id: String) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWindow;
        use objc2_foundation::NSPoint;
        if window.label() != LABEL {
            return Ok(false);
        }
        let state = window.state::<Mini>();
        let Some(plan) = state
            .flight
            .0
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return Ok(false);
        };
        let owner = if plan.mini_anchor.is_some() {
            super::inbox_window::LABEL
        } else {
            "popup"
        };
        let Some(owner) = window.get_webview_window(owner) else {
            return Ok(false);
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |view| {
                let mtm = objc2::MainThreadMarker::new()
                    .expect("WebView callback runs on the main thread");
                let covered = owner.ns_window().is_ok_and(|ptr| {
                    // SAFETY: both windows belong to this AppKit thread and are live during the callback.
                    let overlay = unsafe { &*view.ns_window().cast::<NSWindow>() };
                    let receiver = unsafe { &*ptr.cast::<NSWindow>() };
                    // The borderless overlay's local CSS coordinates start at its top left.
                    let point = overlay.convertPointToScreen(NSPoint::new(
                        plan.target.x,
                        overlay.frame().size.height - plan.target.y,
                    ));
                    NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, 0, mtm)
                        != receiver.windowNumber()
                });
                let _ = tx.send(covered);
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, id);
        Ok(false)
    }
}

// The middle slot is first, then alternate right and left without moving a live badge.
fn offset(slot: usize) -> f64 {
    let distance = slot.div_ceil(2) as f64 * 80.;
    if slot % 2 == 1 {
        distance
    } else {
        -distance
    }
}

// Leave room for the halo, both hops and the hook, without a display-sized backing store.
fn bounds(origin: Point, target: Point, top: Point, size: Size, scale: f64) -> (Point, Size) {
    let margin = (164. * scale).ceil() as i32;
    let axis = |a: i32, b: i32, start: i32, len: u32, extra: i32| {
        let low = (a.min(b) - margin).max(start);
        let high = (a.max(b) + margin + extra).min(start + len as i32);
        (low, (high - low) as u32)
    };
    // On long upward flights the cubic hook in inboxArrival.ts dips below the origin
    // by up to another 0.117 times the climb. Reserve one eighth for that excursion.
    let dip = (origin.y - target.y).max(0) / 8;
    let (x, width) = axis(origin.x, target.x, top.x, size.width, 0);
    let (y, height) = axis(origin.y, target.y, top.y, size.height, dip);
    (Point::new(x, y), Size::new(width, height))
}

fn surface(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    let window = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App("index.html?view=popup-flight".into()),
    )
    .title("AskHuman")
    .decorations(false)
    .visible(false)
    .focused(false)
    .focusable(false)
    .transparent(true)
    .shadow(false)
    .skip_taskbar(true)
    .disable_drag_drop_handler()
    .resizable(false)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .build()?;
    window.set_ignore_cursor_events(true)?;
    #[cfg(target_os = "macos")]
    {
        let w = window.clone();
        window.run_on_main_thread(move || {
            if let Ok(ptr) = w.ns_window() {
                // SAFETY: this is the window's owning GUI thread.
                let native = unsafe { &*ptr.cast::<objc2_app_kit::NSWindow>() };
                native.setCollectionBehavior(
                    native.collectionBehavior()
                        | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary,
                );
            }
        })?;
    }
    Ok(window)
}

impl Flight {
    pub(super) fn aim(
        &self,
        owner: &WebviewWindow,
        targets: Vec<(Target, String)>,
    ) -> tauri::Result<()> {
        if targets.is_empty() {
            return Ok(());
        }
        let Some(screen) = owner.current_monitor()? else {
            return Ok(());
        };
        let top = *screen.position();
        let size = *screen.size();
        let scale = screen.scale_factor();
        let anchor = owner.inner_position()?;
        let center = Point::new(
            top.x + size.width as i32 / 2,
            top.y + size.height as i32 / 2,
        );
        let work = screen.work_area();
        let previous = self.0.lock().unwrap().clone();
        let mut slots: Vec<usize> = previous.iter().map(|p| p.slot).collect();
        let mut plans = Vec::new();
        let mut corner = center;
        let mut end = center;
        for (target, badge) in targets {
            let slot = previous
                .iter()
                .find(|p| p.id == target.id)
                .map(|p| p.slot)
                .unwrap_or_else(|| {
                    let free = (0..).find(|i| !slots.contains(i)).unwrap();
                    slots.push(free);
                    free
                });
            let origin = Point::new(
                (center.x + (offset(slot) * scale).round() as i32)
                    .clamp(work.position.x, work.position.x + work.size.width as i32),
                center.y,
            );
            let point = Point::new(
                anchor.x + (target.x * scale).round() as i32,
                anchor.y + (target.y * scale).round() as i32,
            );
            let (start, extent) = bounds(origin, point, work.position, work.size, scale);
            corner.x = corner.x.min(start.x);
            corner.y = corner.y.min(start.y);
            end.x = end.x.max(start.x + extent.width as i32);
            end.y = end.y.max(start.y + extent.height as i32);
            plans.push((target.id, badge, slot, origin, point));
        }
        // Rebase every live path together when the surface grows or the landing window changes.
        let local = |p: Point| Point::new(p.x - corner.x, p.y - corner.y).to_logical(scale);
        let plans = plans
            .into_iter()
            .map(|(id, badge, slot, origin, target)| Plan {
                id,
                badge,
                slot,
                origin: local(origin),
                target: local(target),
                mini_anchor: (owner.label() == super::inbox_window::LABEL).then_some(anchor),
            })
            .collect::<Vec<_>>();
        let app = owner.app_handle();
        let window = surface(app)?;
        let extent = Size::new((end.x - corner.x) as u32, (end.y - corner.y) as u32);
        if window.outer_size()? != extent {
            window.set_size(extent)?;
        }
        if window.outer_position()? != corner {
            window.set_position(corner)?;
        }
        if plans == previous {
            return Ok(());
        }
        *self.0.lock().unwrap() = plans;
        if previous.is_empty() {
            window.show()?;
        }
        self.sync(app)
    }

    pub(super) fn sync(&self, app: &AppHandle) -> tauri::Result<()> {
        let plans = self.0.lock().unwrap().clone();
        app.emit_to(LABEL, "popup-flight-plan", plans)
    }

    pub(super) fn retain(&self, app: &AppHandle, live: &[String]) {
        let empty = {
            let mut plans = self.0.lock().unwrap();
            let count = plans.len();
            plans.retain(|plan| live.contains(&plan.id));
            if count == plans.len() {
                return;
            }
            plans.is_empty()
        };
        if empty {
            if let Some(window) = app.get_webview_window(LABEL) {
                let _ = window.hide();
            }
        }
        let _ = self.sync(app);
    }
}

pub(super) fn moved(app: &AppHandle, position: Point) {
    let state = app.state::<Mini>();
    let moved = state
        .flight
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.mini_anchor.is_some_and(|anchor| anchor != position));
    if moved {
        state.cancel_flights(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_badges_start_in_independent_lanes() {
        assert_eq!([0, 1, 2, 3, 4].map(offset), [0., 80., -80., 160., -160.]);
    }

    #[test]
    fn menu_bar_does_not_offset_the_screen_center_or_the_badge() {
        let center = Point::new(3008, 1692);
        let target = Point::new(5300, 178);
        let (corner, size) = bounds(center, target, Point::new(0, 60), Size::new(6016, 3144), 2.);
        assert_eq!(corner.y, 60);
        assert_eq!((center.y - corner.y) / 2, 816);
        assert_eq!((target.y - corner.y) / 2, 59);
        assert!(corner.y + size.height as i32 <= 3204);
    }

    #[test]
    fn upper_corner_on_a_4k_screen_leaves_room_for_the_downward_hook() {
        let (top, size) = bounds(
            Point::new(1920, 1080),
            Point::new(3700, 50),
            Point::new(0, 0),
            Size::new(3840, 2160),
            1.,
        );
        assert!(top.y + size.height as i32 >= 1080 + 236);
    }

    #[test]
    fn bounds_keep_the_center_and_landing_on_the_minis_retina_display() {
        let top = Point::new(-3200, -200);
        let size = Size::new(3200, 1800);
        let center = Point::new(-1600, 700);
        for target in [Point::new(-3140, -132), Point::new(-84, 1530), center] {
            let (corner, extent) = bounds(center, target, top, size, 2.);
            assert!(corner.x >= top.x && corner.y >= top.y);
            assert!(corner.x + extent.width as i32 <= 0 && corner.y + extent.height as i32 <= 1600);
            for p in [center, target] {
                assert!((0..extent.width as i32).contains(&(p.x - corner.x)));
                assert!((0..extent.height as i32).contains(&(p.y - corner.y)));
            }
        }
    }
}
