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
    origin: Position,
    target: Position,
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
        if plan
            .route
            .is_some_and(|r| r.landing == routing::Landing::FadeOut)
        {
            return Ok(true);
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
    use crate::gui_host::TrayIconRect;

    // Matches the CGRect outputs of PopupFlight.swift on 64-bit macOS.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(super) struct Rect {
        pub x: f64,
        pub y: f64,
        pub width: f64,
        pub height: f64,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(super) struct DisplayMetrics {
        pub display_id: u32,
        pub frame: Rect,
        pub work_area: Rect,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum DockEdge {
        Bottom,
        Left,
        Right,
    }

    #[derive(Clone, Copy, Debug)]
    pub(super) struct ActiveScreen {
        pub screen: DisplayMetrics,
        pub hidden_dock: Option<DockEdge>,
        pub screens_have_separate_spaces: bool,
        pub rtl: bool,
        pub notch_areas: Option<[Rect; 2]>,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum Landing {
        Window,
        FadeOut,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) struct Route {
        pub screen: DisplayMetrics,
        pub world_target: Position,
        pub landing: Landing,
        pub clamp_full_frame: bool,
    }

    pub(super) struct Measured {
        pub id: String,
        pub badge: String,
        pub point: Position,
        pub hit_owner: bool,
    }

    pub(super) struct Snapshot {
        pub owner_screen: DisplayMetrics,
        pub owner_on_active_space: bool,
        pub mini_anchor: Option<Point>,
        pub targets: Vec<Measured>,
    }

    impl Snapshot {
        pub fn needs_active_screen(&self, previous: &[Plan]) -> bool {
            self.targets.iter().any(|target| {
                (!self.owner_on_active_space || !target.hit_owner)
                    && !previous.iter().any(|plan| plan.id == target.id)
            })
        }
    }

    pub(super) fn dock_edge_target(frame: Rect, edge: DockEdge) -> Position {
        let x = frame.x + frame.width / 2.;
        let y = frame.y + frame.height / 2.;
        match edge {
            DockEdge::Bottom => Position::new(x, frame.y + frame.height - 2.),
            DockEdge::Left => Position::new(frame.x + 2., y),
            DockEdge::Right => Position::new(frame.x + frame.width - 2., y),
        }
    }

    pub(super) fn resolve_tray_target(
        active: ActiveScreen,
        tray: TrayIconRect,
    ) -> Option<Position> {
        let frame = active.screen.frame;
        let cx = tray.x + tray.width / 2.;
        let close = |a: f64, b: f64| (a - b).abs() <= 1.5;
        if close(tray.screen_x, frame.x)
            && close(tray.screen_y, frame.y)
            && close(tray.screen_width, frame.width)
            && close(tray.screen_height, frame.height)
        {
            return Some(Position::new(cx, tray.y + tray.height / 2.));
        }
        let menu_bar_height = active.screen.work_area.y - frame.y;
        if !active.screens_have_separate_spaces || menu_bar_height < 16. {
            return None;
        }
        let right_side = !active.rtl;
        let x = if right_side {
            let dx_right = tray.screen_x + tray.screen_width - cx;
            frame.x + frame.width - dx_right
        } else {
            let dx_left = cx - tray.screen_x;
            frame.x + dx_left
        };
        let visible = match active.notch_areas {
            // Keep right-aligned status items on the right side of the notch and RTL left-aligned
            // items on the left side, so wide-screen offsets never cross into application menus.
            Some([left, right]) => {
                let area = if right_side { right } else { left };
                area.width > 0. && (area.x..=area.x + area.width).contains(&x)
            }
            // Without a notch, keep projected status items in the same half of the menu bar.
            None if right_side => {
                (frame.x + frame.width / 2.0..=frame.x + frame.width - 8.0).contains(&x)
            }
            None => (frame.x + 8.0..=frame.x + frame.width / 2.0).contains(&x),
        };
        visible.then(|| Position::new(x, frame.y + menu_bar_height / 2.))
    }

    fn alternate(active: ActiveScreen, tray: Option<TrayIconRect>) -> Option<Route> {
        let world_target = match active.hidden_dock {
            Some(edge) => dock_edge_target(active.screen.frame, edge),
            None => resolve_tray_target(active, tray?)?,
        };
        Some(Route {
            screen: active.screen,
            world_target,
            landing: Landing::FadeOut,
            clamp_full_frame: true,
        })
    }

    pub(super) struct Batch {
        pub plans: Vec<Plan>,
        pub skipped: Vec<String>,
        pub corner: Position,
        pub size: LogicalSize<f64>,
    }

    pub(super) fn plan_mac_flights(
        snapshot: Snapshot,
        previous: &[Plan],
        active: Option<ActiveScreen>,
        tray: Option<TrayIconRect>,
    ) -> Batch {
        let fallback = active.and_then(|screen| alternate(screen, tray));
        let mut skipped = Vec::new();
        let mut paths = Vec::new();
        let mut new_display = None;
        for target in snapshot.targets {
            let old = previous.iter().find(|plan| plan.id == target.id);
            let window = Route {
                screen: snapshot.owner_screen,
                world_target: target.point,
                landing: Landing::Window,
                clamp_full_frame: false,
            };
            let route = match (old.and_then(|plan| plan.route), fallback) {
                // Only a window landing follows changes to the receiving layout.
                (Some(route), _) if route.landing == Landing::FadeOut => route,
                (Some(_), _) => window,
                _ if snapshot.owner_on_active_space && target.hit_owner => window,
                (_, Some(route)) => route,
                _ if snapshot.owner_on_active_space => Route {
                    landing: Landing::FadeOut,
                    ..window
                },
                _ => {
                    skipped.push(target.id);
                    continue;
                }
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
        let mut corner = Position::default();
        let mut end = Position::default();
        for (target, route, old) in paths {
            let slot = slot_for(old, &mut slots);
            let frame = route.screen.frame;
            let clip = if route.clamp_full_frame {
                frame
            } else {
                route.screen.work_area
            };
            let origin = Position::new(
                (frame.x + frame.width / 2. + offset(slot)).clamp(clip.x, clip.x + clip.width),
                frame.y + frame.height / 2.,
            );
            let point = route.world_target;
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
                mini_anchor: mini_anchor.filter(|_| route.landing == Landing::Window),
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
            frame: *mut Rect,
            work: *mut Rect,
            dock: *mut i32,
            separate_spaces: *mut bool,
            rtl: *mut bool,
            has_notch: *mut bool,
            left: *mut Rect,
            right: *mut Rect,
        ) -> u32;
    }

    fn active_screen() -> Option<ActiveScreen> {
        let mut screen = DisplayMetrics::default();
        let (mut dock, mut separate, mut rtl, mut notch) = (0, false, false, false);
        let (mut left, mut right) = (Rect::default(), Rect::default());
        // SAFETY: Swift fills these outputs synchronously on the AppKit thread.
        screen.display_id = unsafe {
            ah_popup_flight_active(
                &mut screen.frame,
                &mut screen.work_area,
                &mut dock,
                &mut separate,
                &mut rtl,
                &mut notch,
                &mut left,
                &mut right,
            )
        };
        if screen.display_id == 0 {
            return None;
        }
        Some(ActiveScreen {
            screen,
            hidden_dock: match dock {
                1 => Some(DockEdge::Bottom),
                2 => Some(DockEdge::Left),
                3 => Some(DockEdge::Right),
                _ => None,
            },
            screens_have_separate_spaces: separate,
            rtl,
            notch_areas: notch.then_some([left, right]),
        })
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
            let targets = targets
                .into_iter()
                .map(|(target, badge)| {
                    let point = NSPoint::new(left + target.x, upper - target.y);
                    let hit_owner = owner_on_active_space
                        && !previous.iter().any(|p| p.id == target.id)
                        && NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, 0, mtm)
                            == native.windowNumber();
                    Measured {
                        id: target.id,
                        badge,
                        point: Position::new(point.x, top - point.y),
                        hit_owner,
                    }
                })
                .collect();
            let snapshot = Snapshot {
                owner_screen,
                owner_on_active_space,
                mini_anchor,
                targets,
            };
            let active = snapshot
                .needs_active_screen(&previous)
                .then(active_screen)
                .flatten();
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
fn cover(window: &WebviewWindow, origin: Position, size: LogicalSize<f64>) -> tauri::Result<()> {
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
                // One level above the status bar, so the surface can reach both screen edges.
                native.setLevel(26);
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
    #[cfg(target_os = "macos")]
    pub(super) async fn aim(
        &self,
        owner: &WebviewWindow,
        targets: Vec<(Target, String)>,
    ) -> tauri::Result<Vec<String>> {
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let (epoch, previous) = {
            let guard = self.plans.lock().unwrap();
            (self.epoch.load(Ordering::SeqCst), guard.clone())
        };
        let (snapshot, active, previous) = macos::measure(owner, targets, previous).await?;
        if snapshot.owner_screen.display_id == 0 {
            return Ok(Vec::new());
        }
        let tray = if active.is_some_and(|s| s.hidden_dock.is_none()) {
            crate::gui_host::query_tray_rect_if_running().await
        } else {
            None
        };
        if self.epoch.load(Ordering::SeqCst) != epoch {
            return Ok(Vec::new());
        }
        let batch = routing::plan_mac_flights(snapshot, &previous, active, tray);
        let app = owner.app_handle();
        if batch.plans.is_empty() {
            {
                let mut guard = self.plans.lock().unwrap();
                if self.epoch.load(Ordering::SeqCst) != epoch {
                    return Ok(Vec::new());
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
        Ok(batch.skipped)
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) async fn aim(
        &self,
        owner: &WebviewWindow,
        targets: Vec<(Target, String)>,
    ) -> tauri::Result<Vec<String>> {
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let Some(screen) = owner.current_monitor()? else {
            return Ok(Vec::new());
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
        Ok(Vec::new())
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
    use super::{Point, Position};
    use crate::gui_host::TrayIconRect;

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

    fn active(hidden_dock: Option<DockEdge>) -> ActiveScreen {
        ActiveScreen {
            screen: display(2, -1200., -200., 1200.),
            hidden_dock,
            screens_have_separate_spaces: true,
            rtl: false,
            notch_areas: None,
        }
    }

    fn target(id: &str, hit_owner: bool) -> Measured {
        Measured {
            id: id.into(),
            badge: "badge".into(),
            point: Position::new(70.5, 52.25),
            hit_owner,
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

    fn tray(screen: DisplayMetrics, dx_right: f64) -> TrayIconRect {
        let f = screen.frame;
        TrayIconRect {
            x: f.x + f.width - dx_right - 10.,
            y: f.y + 2.,
            width: 20.,
            height: 18.,
            screen_x: f.x,
            screen_y: f.y,
            screen_width: f.width,
            screen_height: f.height,
        }
    }

    fn world(batch: &Batch, index: usize) -> Position {
        let point = batch.plans[index].target;
        Position::new(batch.corner.x + point.x, batch.corner.y + point.y)
    }

    #[test]
    fn visible_icon_uses_owner_work_area_without_active_screen_lookup() {
        let input = snapshot(true, vec![target("visible", true)]);
        assert!(!input.needs_active_screen(&[]));
        let batch = plan_mac_flights(input, &[], None, None);
        let plan = &batch.plans[0];
        let route = plan.route.unwrap();
        assert_eq!(route.landing, Landing::Window);
        assert_eq!(route.screen.display_id, 1);
        assert!(!route.clamp_full_frame);
        assert_eq!(batch.corner, Position::new(40., 24.));
        assert_eq!(world(&batch, 0), Position::new(70.5, 52.25));
        assert_eq!(plan.mini_anchor, Some(Point::new(100, 60)));
        assert!(batch.skipped.is_empty());
    }

    #[test]
    fn hidden_dock_beats_tray_on_each_edge_of_the_active_display() {
        for (edge, point) in [
            (DockEdge::Bottom, Position::new(-600., 698.)),
            (DockEdge::Left, Position::new(-1198., 250.)),
            (DockEdge::Right, Position::new(-2., 250.)),
        ] {
            let input = snapshot(false, vec![target("off-space", true)]);
            assert!(input.needs_active_screen(&[]));
            let screen = active(Some(edge));
            let batch = plan_mac_flights(input, &[], Some(screen), Some(tray(screen.screen, 100.)));
            let plan = &batch.plans[0];
            let route = plan.route.unwrap();
            assert_eq!(route.landing, Landing::FadeOut);
            assert_eq!(route.screen, screen.screen);
            assert!(route.clamp_full_frame);
            assert_eq!(plan.mini_anchor, None);
            assert_eq!(world(&batch, 0), point);
            assert_eq!(batch.corner.x + plan.origin.x, -600.);
            assert_eq!(batch.corner.y + plan.origin.y, 250.);
            match edge {
                DockEdge::Bottom => assert_eq!(batch.corner.y + batch.size.height, 700.),
                DockEdge::Left => assert_eq!(batch.corner.x, -1200.),
                DockEdge::Right => assert_eq!(batch.corner.x + batch.size.width, 0.),
            }
        }
    }

    #[test]
    fn visible_dock_uses_the_actual_tray_center_even_without_separate_spaces() {
        let mut screen = active(None);
        screen.screens_have_separate_spaces = false;
        let mut icon = tray(screen.screen, 99.5);
        icon.screen_x += 1.5;
        icon.screen_height -= 1.;
        let input = snapshot(true, vec![target("covered", false)]);
        assert!(input.needs_active_screen(&[]));
        let batch = plan_mac_flights(input, &[], Some(screen), Some(icon));
        let route = batch.plans[0].route.unwrap();
        assert_eq!(route.landing, Landing::FadeOut);
        assert!(route.clamp_full_frame);
        assert_eq!(route.screen, screen.screen);
        assert_eq!(world(&batch, 0), Position::new(-99.5, -189.));
        assert_eq!(batch.corner.y, -200.);
    }

    #[test]
    fn mapped_tray_keeps_right_inset_and_requires_a_visible_menu_bar() {
        let mut screen = active(None);
        let input = snapshot(false, vec![target("away", false)]);
        let icon = tray(input.owner_screen, 95.5);
        let batch = plan_mac_flights(input, &[], Some(screen), Some(icon));
        assert_eq!(world(&batch, 0), Position::new(-95.5, -188.));
        assert_eq!(batch.plans[0].route.unwrap().screen, screen.screen);
        // Crowded LTR icons projecting past the right half of the menu bar are rejected.
        for dx in [700., 1000., 1193.] {
            assert_eq!(
                resolve_tray_target(screen, tray(display(1, 0., 0., 1600.), dx)),
                None
            );
        }
        // Under RTL layout, left-aligned status items project from the left edge instead.
        let mut rtl_screen = screen;
        rtl_screen.rtl = true;
        assert_eq!(
            resolve_tray_target(rtl_screen, tray(display(1, 0., 0., 1600.), 1500.)),
            Some(Position::new(-1100., -188.))
        );
        screen.screens_have_separate_spaces = false;
        assert_eq!(resolve_tray_target(screen, icon), None);
        screen.screens_have_separate_spaces = true;
        screen.screen.work_area.y = screen.screen.frame.y + 15.;
        assert_eq!(resolve_tray_target(screen, icon), None);
    }

    #[test]
    fn mapped_tray_must_fit_on_its_own_side_of_the_notch() {
        let mut screen = active(None);
        screen.notch_areas = Some([
            Rect {
                x: -1200.,
                width: 530.,
                ..Rect::default()
            },
            Rect {
                x: -530.,
                width: 530.,
                ..Rect::default()
            },
        ]);
        let input = snapshot(false, vec![target("clipped", false)]);
        let icon = |dx| tray(input.owner_screen, dx);
        assert_eq!(
            resolve_tray_target(screen, icon(530.)),
            Some(Position::new(-530., -188.))
        );
        // Inside the notch gap: rejected.
        let clipped = icon(600.);
        assert_eq!(resolve_tray_target(screen, clipped), None);
        // Under LTR, even a crowded 1000-pt-from-right icon never projects into the left menu area.
        for dx in [700., 1000.] {
            assert_eq!(resolve_tray_target(screen, icon(dx)), None);
        }
        // Under RTL, a left-aligned status item (200 pt from left) stays in the left auxiliary area.
        let mut rtl_screen = screen;
        rtl_screen.rtl = true;
        assert_eq!(
            resolve_tray_target(rtl_screen, icon(1400.)),
            Some(Position::new(-1000., -188.))
        );
        let batch = plan_mac_flights(input, &[], Some(screen), Some(clipped));
        assert!(batch.plans.is_empty());
        assert_eq!(batch.skipped, ["clipped"]);
    }

    #[test]
    fn unavailable_tray_fades_at_the_covered_icon_only_on_the_same_space() {
        let screen = active(None);
        let same = snapshot(true, vec![target("covered", false)]);
        let owner = same.owner_screen;
        let batch = plan_mac_flights(same, &[], Some(screen), None);
        let route = batch.plans[0].route.unwrap();
        assert_eq!(route.landing, Landing::FadeOut);
        assert_eq!(route.screen, owner);
        assert!(!route.clamp_full_frame);
        assert_eq!(batch.corner, Position::new(40., 24.));
        assert_eq!(world(&batch, 0), Position::new(70.5, 52.25));
        assert_eq!(batch.plans[0].mini_anchor, None);
        let away = snapshot(false, vec![target("first", false), target("second", true)]);
        let empty = plan_mac_flights(away, &batch.plans, Some(screen), None);
        assert!(empty.plans.is_empty());
        assert_eq!(empty.skipped, ["first", "second", "covered"]);
    }

    #[test]
    fn retargeting_keeps_all_fade_routes_locked_when_the_icon_becomes_visible() {
        let screen = active(None);
        for (active, icon) in [
            (active(Some(DockEdge::Bottom)), None),
            (screen, Some(tray(screen.screen, 104.))),
            (screen, None),
        ] {
            let old = snapshot(true, vec![target("moving", false)]);
            let first = plan_mac_flights(old, &[], Some(active), icon);
            let mut next = snapshot(true, vec![target("moving", true)]);
            next.targets[0].point = Position::new(850., 400.);
            assert!(!next.needs_active_screen(&first.plans));
            let second = plan_mac_flights(next, &first.plans, None, None);
            assert_eq!(first.plans[0].route, second.plans[0].route);
            assert_eq!(world(&first, 0), world(&second, 0));
        }
    }

    #[test]
    fn window_retargets_even_after_a_space_change_without_querying_the_tray() {
        let first = plan_mac_flights(
            snapshot(true, vec![target("moving", true)]),
            &[],
            None,
            None,
        );
        let mut next = snapshot(false, vec![target("moving", false)]);
        next.targets[0].point = Position::new(750., 350.);
        next.mini_anchor = None;
        assert!(!next.needs_active_screen(&first.plans));
        let second = plan_mac_flights(next, &first.plans, None, None);
        assert_eq!(second.plans[0].route.unwrap().landing, Landing::Window);
        assert_eq!(second.plans[0].mini_anchor, None);
        assert_eq!(world(&second, 0), Position::new(750., 350.));
    }

    #[test]
    fn a_new_launch_displaces_an_old_display_even_when_retargeted_last() {
        let screen = active(Some(DockEdge::Right));
        let first = plan_mac_flights(
            snapshot(true, vec![target("old", false)]),
            &[],
            Some(screen),
            None,
        );
        let next = snapshot(true, vec![target("new", true), target("old", false)]);
        assert!(!next.needs_active_screen(&first.plans));
        let second = plan_mac_flights(next, &first.plans, None, None);
        assert_eq!(second.skipped, ["old"]);
        assert_eq!(second.plans.len(), 1);
        assert_eq!(second.plans[0].id, "new");
        assert_eq!(second.plans[0].slot, 0);
        assert_eq!(second.plans[0].route.unwrap().screen.display_id, 1);
        assert!(second.corner.x >= 0.);
    }

    #[test]
    fn a_batch_checks_visibility_per_icon_and_keeps_only_one_display() {
        let input = || {
            snapshot(
                true,
                vec![target("visible", true), target("covered", false)],
            )
        };
        let mut screen = active(Some(DockEdge::Left));
        let split = plan_mac_flights(input(), &[], Some(screen), None);
        assert_eq!(split.skipped, ["visible"]);
        assert_eq!(split.plans.len(), 1);
        assert_eq!(world(&split, 0), Position::new(-1198., 250.));

        screen.screen = input().owner_screen;
        let shared = plan_mac_flights(input(), &[], Some(screen), None);
        assert!(shared.skipped.is_empty());
        assert_eq!(shared.plans[0].route.unwrap().landing, Landing::Window);
        assert_eq!(shared.plans[1].route.unwrap().landing, Landing::FadeOut);
        assert_eq!(world(&shared, 0), Position::new(70.5, 52.25));
        assert_eq!(world(&shared, 1), Position::new(2., 450.));
    }

    #[test]
    fn one_surface_rebases_a_locked_target_and_a_new_window_landing_together() {
        let mut screen = active(Some(DockEdge::Right));
        let input = snapshot(true, vec![target("edge", false)]);
        screen.screen = input.owner_screen;
        let first = plan_mac_flights(input, &[], Some(screen), None);
        let next = snapshot(true, vec![target("edge", false), target("icon", true)]);
        let second = plan_mac_flights(next, &first.plans, None, None);
        assert_eq!(world(&first, 0), world(&second, 0));
        assert_ne!(first.corner, second.corner);
        assert_eq!(world(&second, 1), Position::new(70.5, 52.25));
        assert_eq!(second.plans[1].slot, 1);
        assert!(second.skipped.is_empty());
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
