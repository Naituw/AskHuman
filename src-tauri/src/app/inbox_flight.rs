//! One click-through surface for the active inbox window's independent arrivals.
use super::inbox_window::Mini;
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
#[cfg(any(target_os = "macos", test))]
use tauri::LogicalSize;
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

pub(super) const LABEL: &str = "popup-flight";
type Point = PhysicalPosition<i32>;
type Size = tauri::PhysicalSize<u32>;
type Position = LogicalPosition<f64>;

/// Logical points from the top left. Also matches the CGRect outputs of PopupFlight.swift.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Deserialize)]
pub struct Target {
    pub id: String,
    x: f64,
    y: f64,
    #[serde(default)]
    pub row: Option<Region>,
    #[serde(default, rename = "clipTop")]
    pub clip_top: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
enum FlightStyle {
    #[default]
    Window,
    Peek,
    FlyOut,
    InPlace,
}

impl FlightStyle {
    fn is_window(&self) -> bool {
        *self == Self::Window
    }
}

#[derive(Clone, Serialize, PartialEq)]
struct Plan {
    id: String,
    badge: String,
    origin: Position,
    target: Position,
    #[serde(skip_serializing_if = "FlightStyle::is_window")]
    style: FlightStyle,
    #[serde(skip)]
    slot: usize,
    #[serde(skip)]
    mini_anchor: Option<Point>,
    #[cfg(any(target_os = "macos", test))]
    #[serde(skip)]
    route: Option<routing::Route>,
}

#[derive(Default)]
pub(super) struct Flight {
    plans: Mutex<Vec<Plan>>,
    epoch: AtomicU64,
}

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
            .plans
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return Ok(false);
        };
        if plan.style != FlightStyle::Window {
            return Ok(false);
        }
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
                    !receiver.isOnActiveSpace()
                        || NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, 0, mtm)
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

fn slot_for(old: Option<&Plan>, slots: &mut Vec<usize>) -> usize {
    if let Some(plan) = old {
        return plan.slot;
    }
    let free = (0..).find(|i| !slots.contains(i)).unwrap();
    slots.push(free);
    free
}

#[cfg(any(target_os = "macos", test))]
mod routing {
    use super::*;
    pub(super) type Rect = Region;

    pub(super) fn clip_row_to_content(
        row: Region,
        content_width: f64,
        content_height: f64,
        clip_top: f64,
    ) -> Option<(Rect, f64)> {
        let Region {
            x,
            y,
            width,
            height,
        } = row;
        if ![x, y, width, height, content_width, content_height]
            .into_iter()
            .all(f64::is_finite)
        {
            return None;
        }
        let left = x.max(0.);
        let top = y.max(0.);
        let width = (x + width).min(content_width) - left;
        let height = (y + height).min(content_height) - top;
        (width >= 20. && height >= 20.).then_some((
            Rect {
                x: left,
                y: top,
                width,
                height,
            },
            clip_top + (-y).max(0.),
        ))
    }

    // Probe in content coordinates. AppKit's y-axis is inverted at the native boundary.
    pub(super) fn hits_owner(
        avatar: Position,
        row: Option<Rect>,
        mut visible: impl FnMut(f64, f64) -> bool,
    ) -> bool {
        if !visible(avatar.x, avatar.y) {
            return false;
        }
        let Some(row) = row else { return true };
        let y = row.y + row.height / 2.;
        let mid = row.width * 0.5;
        visible(row.x + mid, y) && visible(row.x + (row.width - 12.).max(mid), y)
    }

    fn inset(value: f64, start: f64, length: f64) -> f64 {
        let min = start + 64.;
        value.clamp(min, (start + length - 64.).max(min))
    }

    fn center(frame: Rect) -> Position {
        Position::new(frame.x + frame.width / 2., frame.y + frame.height / 2.)
    }

    pub(super) fn ray_to_edge(frame: Rect, target: Position) -> Position {
        let c = center(frame);
        let (dx, dy) = (target.x - c.x, target.y - c.y);
        // A zero component puts that pair of edges infinitely far along the ray.
        let tx = frame.width / (2. * dx.abs());
        let ty = frame.height / (2. * dy.abs());
        if !tx.is_finite() && !ty.is_finite() {
            return Position::new(frame.x + frame.width, c.y);
        }
        if tx <= ty {
            let x = if dx < 0. {
                frame.x
            } else {
                frame.x + frame.width
            };
            Position::new(x, inset(c.y + dy * tx, frame.y, frame.height))
        } else {
            let y = if dy < 0. {
                frame.y
            } else {
                frame.y + frame.height
            };
            Position::new(inset(c.x + dx * ty, frame.x, frame.width), y)
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(super) struct DisplayMetrics {
        pub display_id: u32,
        pub frame: Rect,
        pub work_area: Rect,
    }

    #[derive(Clone, Copy, Debug)]
    pub(super) struct ActiveScreen {
        pub screen: DisplayMetrics,
        pub space_dir: i32,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) struct Route {
        pub screen: DisplayMetrics,
        pub world_target: Position,
        pub style: FlightStyle,
        pub peek_row: Option<Rect>,
        pub peek_clip_top: f64,
    }

    pub(super) struct Measured {
        pub id: String,
        pub badge: String,
        pub point: Position,
        pub hit_owner: bool,
        pub world_row: Option<Rect>,
        pub clip_top: f64,
    }

    pub(super) struct Snapshot {
        pub owner_screen: DisplayMetrics,
        pub owner_on_active_space: bool,
        pub mini_anchor: Option<Point>,
        pub targets: Vec<Measured>,
    }

    fn launch(
        target: &Measured,
        owner: DisplayMetrics,
        on_space: bool,
        active: Option<ActiveScreen>,
    ) -> Route {
        if on_space {
            let window = Route {
                screen: owner,
                world_target: target.point,
                style: FlightStyle::Window,
                peek_row: None,
                peek_clip_top: 0.,
            };
            return if target.hit_owner {
                window
            } else if target.world_row.is_some() {
                Route {
                    style: FlightStyle::Peek,
                    peek_row: target.world_row,
                    peek_clip_top: target.clip_top,
                    ..window
                }
            } else {
                Route {
                    screen: owner,
                    world_target: center(owner.frame),
                    style: FlightStyle::InPlace,
                    peek_row: None,
                    peek_clip_top: 0.,
                }
            };
        }
        let screen = active.map_or(owner, |a| a.screen);
        let frame = screen.frame;
        let fallback = Route {
            screen,
            world_target: center(frame),
            style: FlightStyle::InPlace,
            peek_row: None,
            peek_clip_top: 0.,
        };
        if screen.display_id != owner.display_id {
            return Route {
                style: FlightStyle::FlyOut,
                world_target: ray_to_edge(frame, target.point),
                ..fallback
            };
        }
        let x = match active.map_or(0, |a| a.space_dir).signum() {
            -1 => frame.x,
            1 => frame.x + frame.width,
            _ => return fallback,
        };
        Route {
            style: FlightStyle::FlyOut,
            world_target: Position::new(x, center(frame).y),
            ..fallback
        }
    }

    pub(super) struct Batch {
        pub plans: Vec<Plan>,
        pub peeks: Vec<(String, Rect, f64)>,
        pub skipped: Vec<String>,
        pub corner: Position,
        pub size: LogicalSize<f64>,
    }

    pub(super) fn plan_mac_flights(
        snapshot: Snapshot,
        previous: &[Plan],
        active: Option<ActiveScreen>,
    ) -> Batch {
        let mut skipped = Vec::new();
        let mut paths = Vec::new();
        let mut new_display = None;
        for target in snapshot.targets {
            let old = previous.iter().find(|plan| plan.id == target.id);
            let route = match old.and_then(|plan| plan.route) {
                Some(route) if route.style == FlightStyle::Window => Route {
                    screen: snapshot.owner_screen,
                    world_target: target.point,
                    ..route
                },
                Some(route) if route.style == FlightStyle::Peek && target.world_row.is_some() => {
                    Route {
                        screen: snapshot.owner_screen,
                        world_target: target.point,
                        peek_row: target.world_row,
                        peek_clip_top: target.clip_top,
                        ..route
                    }
                }
                Some(route) => route,
                None => launch(
                    &target,
                    snapshot.owner_screen,
                    snapshot.owner_on_active_space,
                    active,
                ),
            };
            if old.is_none() {
                new_display = Some(route.screen.display_id);
            }
            paths.push((target, route, old));
        }

        // One surface can serve only one display. The last new launch wins, regardless
        // of where a retarget appears in the batch.
        let display = new_display.or_else(|| paths.first().map(|(_, r, _)| r.screen.display_id));
        paths.retain(|(target, route, old)| {
            let displaced = match (new_display, old.and_then(|p| p.route)) {
                (Some(id), Some(r)) => id != r.screen.display_id,
                _ => false,
            };
            let keep = Some(route.screen.display_id) == display && !displaced;
            if !keep && old.is_none() {
                skipped.push(target.id.clone());
            }
            keep
        });
        for plan in previous {
            if !paths.iter().any(|(t, _, _)| t.id == plan.id) {
                skipped.push(plan.id.clone());
            }
        }
        layout(paths, snapshot.mini_anchor, skipped)
    }

    fn layout(
        paths: Vec<(Measured, Route, Option<&Plan>)>,
        mini_anchor: Option<Point>,
        skipped: Vec<String>,
    ) -> Batch {
        let mut slots: Vec<_> = paths
            .iter()
            .filter_map(|(_, _, p)| p.map(|p| p.slot))
            .collect();
        let mut plans = Vec::new();
        let mut peeks = Vec::new();
        let mut corner = Position::default();
        let mut end = Position::default();
        for (target, route, old) in paths {
            let slot = slot_for(old, &mut slots);
            let frame = route.screen.frame;
            let work = route.screen.work_area;
            let mut origin = center(frame);
            origin.x += offset(slot);
            let mut point = route.world_target;
            let clip = match route.style {
                FlightStyle::Window | FlightStyle::Peek => {
                    origin.x = origin.x.clamp(work.x, work.x + work.width);
                    work
                }
                FlightStyle::FlyOut => {
                    origin.x = inset(origin.x, frame.x, frame.width);
                    let stagger = slot as f64 * 28.;
                    if point.x == frame.x || point.x == frame.x + frame.width {
                        point.y = inset(point.y + stagger, frame.y, frame.height);
                    } else {
                        point.x = inset(point.x + stagger, frame.x, frame.width);
                    }
                    frame
                }
                FlightStyle::InPlace => {
                    origin.x = inset(origin.x, work.x, work.width);
                    point = origin;
                    work
                }
            };
            if let Some(row) = route.peek_row {
                peeks.push((target.id.clone(), row, route.peek_clip_top));
            }
            let dip = (origin.y - point.y).max(0.) / 8.;
            let (left, right) = span(origin.x, point.x, clip.x, clip.width, 164., 0.);
            let (top, bottom) = span(origin.y, point.y, clip.y, clip.height, 164., dip);
            if plans.is_empty() {
                corner = Position::new(left, top);
                end = Position::new(right, bottom);
            } else {
                corner.x = corner.x.min(left);
                corner.y = corner.y.min(top);
                end.x = end.x.max(right);
                end.y = end.y.max(bottom);
            }
            plans.push(Plan {
                id: target.id,
                badge: target.badge,
                slot,
                origin,
                target: point,
                style: route.style,
                mini_anchor: mini_anchor
                    .filter(|_| matches!(route.style, FlightStyle::Window | FlightStyle::Peek)),
                route: Some(route),
            });
        }
        // Keep the route in desktop points while rebasing the WebView coordinates together.
        for plan in &mut plans {
            plan.origin.x -= corner.x;
            plan.origin.y -= corner.y;
            plan.target.x -= corner.x;
            plan.target.y -= corner.y;
        }
        Batch {
            plans,
            peeks,
            skipped,
            corner,
            size: LogicalSize::new(end.x - corner.x, end.y - corner.y),
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::routing::*;
    use super::*;
    use objc2_app_kit::NSWindow;
    use objc2_foundation::NSPoint;
    use std::ffi::c_void;

    unsafe extern "C" {
        fn ah_popup_flight_owner(
            native: *mut c_void,
            frame: *mut Rect,
            work: *mut Rect,
            top: *mut f64,
        ) -> u32;
        fn ah_popup_flight_active(
            owner: *mut c_void,
            frame: *mut Rect,
            work: *mut Rect,
            space_dir: *mut i32,
        ) -> u32;
    }

    fn active_screen(owner: *mut c_void) -> Option<ActiveScreen> {
        let mut screen = DisplayMetrics::default();
        let mut space_dir = 0;
        // SAFETY: Swift fills these outputs synchronously on the AppKit thread.
        screen.display_id = unsafe {
            ah_popup_flight_active(
                owner,
                &mut screen.frame,
                &mut screen.work_area,
                &mut space_dir,
            )
        };
        (screen.display_id != 0).then_some(ActiveScreen { screen, space_dir })
    }

    pub(super) async fn measure(
        owner: &WebviewWindow,
        targets: Vec<(Target, String)>,
        previous: Vec<Plan>,
    ) -> tauri::Result<(Snapshot, Option<ActiveScreen>, Vec<Plan>)> {
        let mini = owner.label() == super::super::inbox_window::LABEL;
        let (tx, rx) = tokio::sync::oneshot::channel();
        owner.with_webview(move |view| {
            let mtm =
                objc2::MainThreadMarker::new().expect("WebView callback runs on the main thread");
            let mut owner_screen = DisplayMetrics::default();
            let mut top = 0.;
            // SAFETY: the WebView owns a live NSWindow for the duration of this main-thread callback.
            let native = unsafe { &*view.ns_window().cast::<NSWindow>() };
            owner_screen.display_id = unsafe {
                ah_popup_flight_owner(
                    view.ns_window(),
                    &mut owner_screen.frame,
                    &mut owner_screen.work_area,
                    &mut top,
                )
            };
            let frame = native.frame();
            let content = native.contentRectForFrameRect(frame);
            let left = content.origin.x;
            let upper = content.origin.y + content.size.height;
            let owner_on_active_space = native.isOnActiveSpace();
            // Only the drag comparison uses physical pixels, matching tao's Moved event.
            let mini_anchor = mini.then(|| {
                Position::new(frame.origin.x, top - frame.origin.y - frame.size.height)
                    .to_physical(native.backingScaleFactor())
            });
            let new_launch = |id: &str| !previous.iter().any(|plan| plan.id == id);
            // Prefer the window's own display whenever its Space is visible; only query the
            // user's active screen/Space when the window is hidden on another Space.
            let active = if !owner_on_active_space
                && targets.iter().any(|(target, _)| new_launch(&target.id))
            {
                active_screen(view.ns_window())
            } else {
                None
            };
            let local = owner_on_active_space;
            let owner_num = native.windowNumber();
            let is_visible = |x, y| {
                NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
                    NSPoint::new(left + x, upper - y),
                    0,
                    mtm,
                ) == owner_num
            };
            let targets = targets
                .into_iter()
                .map(|(target, badge)| {
                    let (row, clip_top) = target
                        .row
                        .filter(|_| local)
                        .and_then(|row| {
                            clip_row_to_content(
                                row,
                                content.size.width,
                                content.size.height,
                                target.clip_top,
                            )
                        })
                        .map_or((None, 0.), |(row, top)| (Some(row), top));
                    let hit_owner = local
                        && new_launch(&target.id)
                        && hits_owner(Position::new(target.x, target.y), row, is_visible);
                    Measured {
                        id: target.id,
                        badge,
                        point: Position::new(left + target.x, top - (upper - target.y)),
                        hit_owner,
                        clip_top,
                        world_row: row.map(|r| Rect {
                            x: left + r.x,
                            y: top - upper + r.y,
                            ..r
                        }),
                    }
                })
                .collect();
            let snapshot = Snapshot {
                owner_screen,
                owner_on_active_space,
                mini_anchor,
                targets,
            };
            let _ = tx.send((snapshot, active, previous));
        })?;
        rx.await.map_err(|_| tauri::Error::FailedToReceiveMessage)
    }
}

// Each axis includes the halo and both hops. The upward hook in inboxArrival.ts dips
// below the origin by up to another 0.117 times the climb, so reserve one eighth.
fn span(a: f64, b: f64, start: f64, len: f64, margin: f64, dip: f64) -> (f64, f64) {
    let low = (a.min(b) - margin).floor().max(start);
    let high = (a.max(b) + margin + dip).ceil().min(start + len);
    (low, high)
}

#[cfg(any(not(target_os = "macos"), test))]
fn bounds(origin: Point, target: Point, top: Point, size: Size, scale: f64) -> (Point, Size) {
    let margin = (164. * scale).ceil();
    let axis = |a: i32, b: i32, start: i32, len: u32, extra: i32| {
        let (low, high) = span(
            a.into(),
            b.into(),
            start.into(),
            len.into(),
            margin,
            extra.into(),
        );
        (low as i32, (high - low) as u32)
    };
    let dip = (origin.y - target.y).max(0) / 8;
    let (x, width) = axis(origin.x, target.x, top.x, size.width, 0);
    let (y, height) = axis(origin.y, target.y, top.y, size.height, dip);
    (Point::new(x, y), Size::new(width, height))
}

/// Convert the current frame with the scale of the display it's on.
#[cfg(any(target_os = "macos", test))]
fn frame_in_points(
    corner: Point,
    extent: Size,
    scale: f64,
) -> (LogicalPosition<f64>, LogicalSize<f64>) {
    (corner.to_logical(scale), extent.to_logical(scale))
}

/// Logical values pass through tao unchanged even when the hidden surface and its
/// destination are on displays of different scales.
#[cfg(target_os = "macos")]
pub(super) fn cover(
    window: &WebviewWindow,
    origin: Position,
    size: LogicalSize<f64>,
) -> tauri::Result<()> {
    let (now_origin, now_size) = frame_in_points(
        window.outer_position()?,
        window.outer_size()?,
        window.scale_factor()?,
    );
    let same = |a: f64, b: f64| (a - b).abs() < 0.5;
    if !same(now_size.width, size.width) || !same(now_size.height, size.height) {
        window.set_size(size)?;
    }
    if !same(now_origin.x, origin.x) || !same(now_origin.y, origin.y) {
        window.set_position(origin)?;
    }
    Ok(())
}

/// Windows and Linux keep placing the surface in physical pixels, as before. On Windows one pixel
/// space covers every monitor, so a monitor's pixels and the window's agree; Linux has not been
/// checked with displays of different scales.
#[cfg(not(target_os = "macos"))]
fn cover(window: &WebviewWindow, corner: Point, extent: Size) -> tauri::Result<()> {
    if window.outer_size()? != extent {
        window.set_size(extent)?;
    }
    if window.outer_position()? != corner {
        window.set_position(corner)?;
    }
    Ok(())
}

fn surface(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    let route = "secondary.html?view=popup-flight";
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(route.into()))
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
        .visible_on_all_workspaces(true);
    let window = super::lock_window_navigation(builder, app.config(), route)?.build()?;
    window.set_ignore_cursor_events(true)?;
    #[cfg(target_os = "macos")]
    {
        let w = window.clone();
        window.run_on_main_thread(move || {
            if let Ok(ptr) = w.ns_window() {
                // SAFETY: this is the window's owning GUI thread.
                let native = unsafe { &*ptr.cast::<objc2_app_kit::NSWindow>() };
                // Keep the badge above the row waiting to catch it.
                native.setLevel(27);
                native.setCollectionBehavior(
                    native.collectionBehavior()
                        | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary,
                );
            }
        })?;
    }
    Ok(window)
}

type Aim = (Vec<String>, Vec<(String, Region, f64)>);

impl Flight {
    #[cfg(target_os = "macos")]
    pub(super) async fn aim(
        &self,
        owner: &WebviewWindow,
        targets: Vec<(Target, String)>,
        _sidebar: Option<Region>,
    ) -> tauri::Result<Aim> {
        if targets.is_empty() {
            return Ok(Aim::default());
        }
        let (epoch, previous) = {
            let guard = self.plans.lock().unwrap();
            (self.epoch.load(Ordering::SeqCst), guard.clone())
        };
        let (snapshot, active, previous) = macos::measure(owner, targets, previous).await?;
        if snapshot.owner_screen.display_id == 0 {
            return Ok(Aim::default());
        }
        if self.epoch.load(Ordering::SeqCst) != epoch {
            return Ok(Aim::default());
        }
        let mut batch = routing::plan_mac_flights(snapshot, &previous, active);
        let app = owner.app_handle();
        if batch.plans.is_empty() {
            {
                let mut guard = self.plans.lock().unwrap();
                if self.epoch.load(Ordering::SeqCst) != epoch {
                    return Ok(Aim::default());
                }
                guard.clear();
            }
            if let Some(window) = app.get_webview_window(LABEL) {
                window.hide()?;
            }
            self.sync(app)?;
        } else {
            let window = surface(app)?;
            cover(&window, batch.corner, batch.size)?;
            self.publish(&window, epoch, &previous, batch.plans)?;
        }
        // Scrolling can retarget a badge after activation, a move or slot eviction.
        // Only a new launch may allocate a socket that is no longer present.
        batch.peeks.retain(|(id, _, _)| {
            !previous.iter().any(|plan| &plan.id == id) || app.state::<Mini>().peek.contains(id)
        });
        Ok((batch.skipped, batch.peeks))
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) async fn aim(
        &self,
        owner: &WebviewWindow,
        targets: Vec<(Target, String)>,
        _sidebar: Option<Region>,
    ) -> tauri::Result<Aim> {
        if targets.is_empty() {
            return Ok(Aim::default());
        }
        let Some(screen) = owner.current_monitor()? else {
            return Ok(Aim::default());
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
        let (epoch, previous) = {
            let guard = self.plans.lock().unwrap();
            (self.epoch.load(Ordering::SeqCst), guard.clone())
        };
        let mut slots: Vec<usize> = previous.iter().map(|p| p.slot).collect();
        let mut plans = Vec::new();
        let mut corner = center;
        let mut end = center;
        for (target, badge) in targets {
            let slot = slot_for(previous.iter().find(|p| p.id == target.id), &mut slots);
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
                style: FlightStyle::Window,
                mini_anchor: (owner.label() == super::inbox_window::LABEL).then_some(anchor),
                #[cfg(test)]
                route: None,
            })
            .collect::<Vec<_>>();
        let app = owner.app_handle();
        let window = surface(app)?;
        let extent = Size::new((end.x - corner.x) as u32, (end.y - corner.y) as u32);
        cover(&window, corner, extent)?;
        self.publish(&window, epoch, &previous, plans)?;
        Ok(Aim::default())
    }

    fn publish(
        &self,
        window: &WebviewWindow,
        epoch: u64,
        previous: &[Plan],
        plans: Vec<Plan>,
    ) -> tauri::Result<()> {
        let was_empty = {
            let mut guard = self.plans.lock().unwrap();
            if self.epoch.load(Ordering::SeqCst) != epoch {
                return Ok(());
            }
            if *guard == plans && plans == previous {
                return Ok(());
            }
            let was_empty = guard.is_empty();
            *guard = plans;
            was_empty
        };
        if was_empty {
            window.show()?;
        }
        self.sync(window.app_handle())
    }

    pub(super) fn sync(&self, app: &AppHandle) -> tauri::Result<()> {
        let plans = self.plans.lock().unwrap().clone();
        app.emit_to(LABEL, "popup-flight-plan", plans)
    }

    pub(super) fn cancel(&self, app: &AppHandle) {
        {
            let mut plans = self.plans.lock().unwrap();
            self.epoch.fetch_add(1, Ordering::SeqCst);
            plans.clear();
        }
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.hide();
        }
        let _ = self.sync(app);
    }

    pub(super) fn retain(&self, app: &AppHandle, live: &[String]) {
        let empty = {
            let mut plans = self.plans.lock().unwrap();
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
        .plans
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.mini_anchor.is_some_and(|anchor| anchor != position));
    if moved {
        state.cancel_flights(app);
    }
}

#[cfg(test)]
mod routing_tests {
    use super::routing::*;
    use super::{FlightStyle, Point, Position, Region};

    fn display(id: u32, x: f64, y: f64, width: f64) -> DisplayMetrics {
        DisplayMetrics {
            display_id: id,
            frame: Rect {
                x,
                y,
                width,
                height: 900.,
            },
            work_area: Rect {
                x: x + 40.,
                y: y + 24.,
                width: width - 80.,
                height: 816.,
            },
        }
    }

    fn active(space_dir: i32) -> ActiveScreen {
        ActiveScreen {
            screen: display(1, 0., 0., 1600.),
            space_dir,
        }
    }

    const ROW: Rect = Rect {
        x: 48.,
        y: 30.,
        width: 224.,
        height: 72.,
    };

    fn target(id: &str, hit_owner: bool) -> Measured {
        Measured {
            id: id.into(),
            badge: "badge".into(),
            point: Position::new(70.5, 52.25),
            hit_owner,
            world_row: Some(ROW),
            clip_top: 3.,
        }
    }

    fn snapshot(on_space: bool, targets: Vec<Measured>) -> Snapshot {
        Snapshot {
            owner_screen: display(1, 0., 0., 1600.),
            owner_on_active_space: on_space,
            mini_anchor: Some(Point::new(100, 60)),
            targets,
        }
    }

    fn world(batch: &Batch, index: usize) -> Position {
        let point = batch.plans[index].target;
        Position::new(batch.corner.x + point.x, batch.corner.y + point.y)
    }

    #[test]
    fn row_is_clipped_to_content_before_sampling() {
        let row = || Region {
            x: 10.,
            y: 20.,
            width: 50.,
            height: 60.,
        };
        assert_eq!(
            clip_row_to_content(row(), 100., 100., 8.),
            Some((
                Rect {
                    x: 10.,
                    y: 20.,
                    width: 50.,
                    height: 60.
                },
                8.
            ))
        );
        assert_eq!(
            clip_row_to_content(
                Region {
                    x: -10.,
                    y: -5.,
                    ..row()
                },
                30.,
                40.,
                8.
            ),
            Some((
                Rect {
                    x: 0.,
                    y: 0.,
                    width: 30.,
                    height: 40.
                },
                13.
            ))
        );
        for invalid in [
            Region {
                x: f64::NAN,
                ..row()
            },
            Region {
                height: f64::INFINITY,
                ..row()
            },
            Region {
                width: 19.99,
                ..row()
            },
            Region {
                height: 19.,
                ..row()
            },
            Region { x: 99.5, ..row() },
            Region { y: -70., ..row() },
        ] {
            assert!(clip_row_to_content(invalid, 100., 100., 0.).is_none());
        }
        for extent in [0., -1., f64::INFINITY, f64::NAN] {
            assert!(clip_row_to_content(row(), extent, 100., 0.).is_none());
            assert!(clip_row_to_content(row(), 100., extent, 0.).is_none());
        }
    }

    #[test]
    fn any_covered_probe_requires_a_peek_even_when_the_avatar_is_exposed() {
        let avatar = Position::new(70.5, 52.25);
        let mut samples = Vec::new();
        assert!(hits_owner(avatar, Some(ROW), |x, y| {
            samples.push((x, y));
            true
        }));
        assert_eq!(samples, [(70.5, 52.25), (160., 66.), (260., 66.)]);
        for covered in samples {
            assert!(!hits_owner(avatar, Some(ROW), |x, y| (x, y) != covered));
        }
        assert!(hits_owner(avatar, None, |x, y| (x, y) == (70.5, 52.25)));
    }

    #[test]
    fn visible_covered_and_missing_rows_share_one_surface() {
        let mut mini = target("mini", false);
        mini.world_row = None;
        let batch = plan_mac_flights(
            snapshot(
                true,
                vec![target("visible", true), target("covered", false), mini],
            ),
            &[],
            Some(active(0)),
        );
        assert!(batch.skipped.is_empty());
        assert_eq!(batch.plans[0].style, FlightStyle::Window);
        assert_eq!(batch.plans[1].style, FlightStyle::Peek);
        assert_eq!(batch.plans[2].style, FlightStyle::InPlace);
        assert_eq!(batch.peeks, [("covered".to_owned(), ROW, 3.)]);
        assert_eq!(world(&batch, 0), Position::new(70.5, 52.25));
        assert_eq!(world(&batch, 0), world(&batch, 1));
        assert_eq!(world(&batch, 2), Position::new(720., 450.));
        assert_eq!(batch.plans[0].mini_anchor, Some(Point::new(100, 60)));
        assert_eq!(batch.plans[1].mini_anchor, batch.plans[0].mini_anchor);
        assert_eq!(batch.plans[2].mini_anchor, None);
        assert_eq!(batch.corner, Position::new(40., 24.));
        assert!(batch.corner.y + batch.size.height <= 840.);
        assert_eq!(
            serde_json::to_value(&batch.plans[0]).unwrap().get("style"),
            None
        );
        assert_eq!(
            serde_json::to_value(&batch.plans[1]).unwrap()["style"],
            "peek"
        );
    }

    #[test]
    fn visible_owner_space_starts_on_owner_display_even_when_another_display_is_active() {
        let other = ActiveScreen {
            screen: display(2, -1200., -200., 1200.),
            space_dir: -1,
        };
        let batch = plan_mac_flights(
            snapshot(
                true,
                vec![target("visible", true), target("covered", false)],
            ),
            &[],
            Some(other),
        );
        assert!(batch.skipped.is_empty());
        assert_eq!(batch.plans[0].style, FlightStyle::Window);
        assert_eq!(batch.plans[1].style, FlightStyle::Peek);
        assert_eq!(batch.plans[0].origin.x + batch.corner.x, 800.);
        assert_eq!(batch.plans[1].origin.x + batch.corner.x, 880.);
        assert_eq!(world(&batch, 0), Position::new(70.5, 52.25));
        assert_eq!(batch.peeks, [("covered".to_owned(), ROW, 3.)]);
    }

    #[test]
    fn off_space_on_another_display_uses_the_exact_ray_and_staggers_along_each_edge() {
        let screen = display(2, -1200., -200., 1200.);
        let other = ActiveScreen {
            screen,
            space_dir: -1,
        };
        // The active display center is (-600, 250).
        for (target_x, target_y, x, y, sx, sy) in [
            (-1800., 450., -1200., 350., 0., 28.),
            (600., 50., 0., 150., 0., 28.),
            (-800., -650., -700., -200., 28., 0.),
            (-400., 1150., -500., 700., 28., 0.),
        ] {
            let mut first = target("first", true);
            first.point = Position::new(target_x, target_y);
            let second = Measured {
                point: first.point,
                ..target("second", false)
            };
            let batch = plan_mac_flights(snapshot(false, vec![first, second]), &[], Some(other));
            assert!(batch.peeks.is_empty());
            assert!(batch
                .plans
                .iter()
                .all(|plan| plan.style == FlightStyle::FlyOut && plan.mini_anchor.is_none()));
            assert_eq!(batch.plans[0].origin.x + batch.corner.x, -600.);
            assert_eq!(batch.plans[1].origin.x + batch.corner.x, -520.);
            assert_eq!(world(&batch, 0), Position::new(x, y));
            assert_eq!(world(&batch, 1), Position::new(x + sx, y + sy));
            assert_eq!(
                serde_json::to_value(&batch.plans[0]).unwrap()["style"],
                "flyOut"
            );
        }
        for (point, edge) in [
            ((600., -640.), (0., -136.)),
            ((-1800., 1140.), (-1200., 636.)),
            ((590., -650.), (-64., -200.)),
            ((-1790., 1150.), (-1136., 700.)),
            ((-600., 1150.), (-600., 700.)),
            ((600., 250.), (0., 250.)),
            ((-600., 250.), (0., 250.)),
        ] {
            assert_eq!(
                ray_to_edge(screen.frame, Position::new(point.0, point.1)),
                Position::new(edge.0, edge.1)
            );
        }
    }

    #[test]
    fn window_and_peek_burst_origins_stay_inside_the_work_area() {
        let mut input = snapshot(
            true,
            vec![target("a", true), target("b", true), target("c", false)],
        );
        input.owner_screen = display(1, 0., 0., 200.);
        let batch = plan_mac_flights(input, &[], None);
        assert_eq!(batch.plans[1].origin.x + batch.corner.x, 160.);
        assert_eq!(batch.plans[2].origin.x + batch.corner.x, 40.);
    }

    #[test]
    fn other_space_exits_toward_owner_or_dissolves_at_center() {
        for (direction, x, style) in [
            (-1, 0., FlightStyle::FlyOut),
            (1, 1600., FlightStyle::FlyOut),
            (0, 800., FlightStyle::InPlace),
        ] {
            let batch = plan_mac_flights(
                snapshot(false, vec![target("a", true)]),
                &[],
                Some(active(direction)),
            );
            assert_eq!(batch.plans[0].style, style);
            assert_eq!(world(&batch, 0), Position::new(x, 450.));
            assert!(batch.peeks.is_empty());
            let retarget =
                plan_mac_flights(snapshot(true, vec![target("a", true)]), &batch.plans, None);
            assert_eq!(retarget.plans[0].route, batch.plans[0].route);
        }
        let unknown = plan_mac_flights(snapshot(false, vec![target("a", false)]), &[], None);
        assert_eq!(unknown.plans[0].style, FlightStyle::InPlace);
    }

    #[test]
    fn window_and_peek_follow_the_row_but_preserve_their_launch_decision() {
        let first = plan_mac_flights(
            snapshot(true, vec![target("a", true), target("b", false)]),
            &[],
            Some(active(0)),
        );
        let point = Position::new(700., 410.);
        let row = Rect {
            x: 680.,
            y: 388.,
            ..ROW
        };
        let targets = vec![
            Measured {
                point,
                ..target("a", false)
            },
            Measured {
                point,
                world_row: Some(row),
                clip_top: 8.,
                ..target("b", true)
            },
        ];
        let next = plan_mac_flights(snapshot(true, targets), &first.plans, None);
        assert_eq!(next.plans[0].style, FlightStyle::Window);
        assert_eq!(next.plans[1].style, FlightStyle::Peek);
        assert_eq!(world(&next, 0), point);
        assert_eq!(world(&next, 1), point);
        assert_eq!(next.peeks, [("b".to_owned(), row, 8.)]);
        let missing = Measured {
            world_row: None,
            ..target("b", false)
        };
        let last = plan_mac_flights(snapshot(true, vec![missing]), &next.plans, None);
        assert_eq!(world(&last, 0), point);
        assert_eq!(last.peeks, next.peeks);
        assert_eq!(last.plans[0].slot, 1);
        assert_eq!(last.skipped, ["a"]);
    }

    #[test]
    fn a_new_launch_displaces_the_previous_display_in_either_order() {
        let first = plan_mac_flights(
            snapshot(true, vec![target("old", false)]),
            &[],
            Some(active(0)),
        );
        let other = ActiveScreen {
            screen: display(2, 1600., 0., 1200.),
            space_dir: 0,
        };
        for ids in [["old", "new"], ["new", "old"]] {
            let targets = ids.into_iter().map(|id| target(id, true)).collect();
            let next = plan_mac_flights(snapshot(false, targets), &first.plans, Some(other));
            assert_eq!(next.skipped, ["old"]);
            assert!(next.peeks.is_empty());
            assert_eq!(next.plans.len(), 1);
            assert_eq!(next.plans[0].id, "new");
            assert_eq!(next.plans[0].style, FlightStyle::FlyOut);
            assert_eq!(next.plans[0].slot, 0);
        }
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

    #[test]
    fn a_1x_display_keeps_its_pixel_numbers_as_points() {
        let (origin, size) = frame_in_points(Point::new(3804, 60), Size::new(1002, 732), 1.);
        assert_eq!((origin.x, origin.y), (3804., 60.));
        assert_eq!((size.width, size.height), (1002., 732.));
    }

    #[test]
    fn a_2x_display_has_half_as_many_points_as_pixels() {
        // Measured with the small window on the 2x main display of a 3008 x 1692 point screen.
        let (origin, size) = frame_in_points(Point::new(2680, 60), Size::new(3092, 2154), 2.);
        assert_eq!((origin.x, origin.y), (1340., 30.));
        assert_eq!((size.width, size.height), (1546., 1077.));
    }

    #[test]
    fn the_surface_stays_on_its_owners_display_whatever_the_scale_of_its_neighbour() {
        // The small window is at the top right of its display, and the badge starts at the centre.
        // A 1x display of 1920 x 1080 points to the right of a 2x display of 3008 points ...
        let (corner, extent) = bounds(
            Point::new(3968, 540),
            Point::new(4642, 86),
            Point::new(3008, 0),
            Size::new(1920, 1080),
            1.,
        );
        let (origin, size) = frame_in_points(corner, extent, 1.);
        assert!(origin.x >= 3008. && origin.x + size.width <= 3008. + 1920.);
        assert!(origin.y >= 0. && origin.y + size.height <= 1080.);
        // ... and a 2x display of 3008 x 1692 points to the right of a 1x display of 1920 points.
        let (corner, extent) = bounds(
            Point::new(6848, 1692),
            Point::new(9284, 172),
            Point::new(3840, 60),
            Size::new(6016, 3324),
            2.,
        );
        let (origin, size) = frame_in_points(corner, extent, 2.);
        assert!(origin.x >= 1920. && origin.x + size.width <= 1920. + 3008.);
        assert!(origin.y >= 30. && origin.y + size.height <= 1692.);
    }
}
