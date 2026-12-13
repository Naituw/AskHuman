//! A click-through surface for the existing arrival animator, in the mini's display space.
use super::inbox_window::Mini;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

pub(super) const LABEL: &str = "popup-flight";
type Point = PhysicalPosition<i32>;
type Size = PhysicalSize<u32>;

#[derive(Clone, Serialize)]
struct Plan {
    id: String,
    badge: String,
    origin: tauri::LogicalPosition<f64>,
    target: tauri::LogicalPosition<f64>,
    #[serde(skip)]
    anchor: Point,
}

#[derive(Default)]
pub(super) struct Flight(Mutex<Option<Plan>>);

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
    pub(super) fn start(
        &self,
        mini: &WebviewWindow,
        id: String,
        badge: String,
        x: f64,
        y: f64,
    ) -> tauri::Result<()> {
        let Some(screen) = mini.current_monitor()? else {
            return Ok(());
        };
        let top = *screen.position();
        let size = *screen.size();
        let scale = screen.scale_factor();
        let anchor = mini.inner_position()?;
        let target = Point::new(
            anchor.x + (x * scale).round() as i32,
            anchor.y + (y * scale).round() as i32,
        );
        let origin = Point::new(
            top.x + size.width as i32 / 2,
            top.y + size.height as i32 / 2,
        );
        // AppKit moves a window out from under the menu bar. Fit the surface to the work
        // area, but keep the bounce at the center of the entire display.
        let work = screen.work_area();
        let (corner, extent) = bounds(origin, target, work.position, work.size, scale);
        let local = |p: Point| Point::new(p.x - corner.x, p.y - corner.y).to_logical(scale);
        let app = mini.app_handle();
        let window = surface(app)?;
        window.set_size(extent)?;
        window.set_position(corner)?;
        *self.0.lock().unwrap() = Some(Plan {
            id,
            badge,
            origin: local(origin),
            target: local(target),
            anchor,
        });
        window.show()?;
        self.sync(app)
    }

    // The first show can precede subscription. A ready event replays only a live flight.
    pub(super) fn sync(&self, app: &AppHandle) -> tauri::Result<()> {
        let plan = self.0.lock().unwrap().clone();
        app.emit_to(LABEL, "popup-flight-plan", plan)
    }

    pub(super) fn active(&self) -> Option<String> {
        self.0.lock().unwrap().as_ref().map(|plan| plan.id.clone())
    }

    pub(super) fn stop(&self, app: &AppHandle, id: Option<&str>) {
        {
            let mut plan = self.0.lock().unwrap();
            if plan
                .as_ref()
                .is_none_or(|p| id.is_some_and(|id| p.id != id))
            {
                return;
            }
            *plan = None;
        }
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.hide();
            let _ = self.sync(app);
        }
    }
}

pub(super) fn moved(app: &AppHandle, position: Point) {
    let state = app.state::<Mini>();
    let flight = &state.flight;
    if flight
        .0
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|p| p.anchor != position)
    {
        flight.stop(app, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
