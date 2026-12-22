//! The workspace and its compact notification share one Popup Host and one request ledger.
use super::{
    away_capsule::Area, inbox_flight, inbox_mini_geometry::Screen, inbox_peek, inbox_zorder,
    popup_inbox::Inbox,
};
use crate::config::InboxMiniStyle;
use crate::ipc::ClientMsg;
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
#[cfg(not(target_os = "macos"))]
use tauri::PhysicalPosition;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub(super) const LABEL: &str = "popup-mini";

pub(super) fn append_theme(url: &mut String, theme: crate::config::ThemeMode) {
    use crate::config::ThemeMode;
    match theme {
        ThemeMode::Light => url.push_str("&theme=light"),
        ThemeMode::Dark => url.push_str("&theme=dark"),
        ThemeMode::System => {}
    }
}

#[derive(Default)]
pub struct Mini {
    list: Mutex<Option<List>>,
    style: Mutex<InboxMiniStyle>,
    pub(super) flight: inbox_flight::Flight,
    pub(super) peek: inbox_peek::Peek,
    closing: AtomicBool,
    transition: tokio::sync::Mutex<()>,
    requested: AtomicBool,
    placed: Mutex<Option<Spot>>,
}

/// A window position in the unit this platform places it in: logical points on macOS,
/// where one desktop space serves displays of every scale (`inbox_mini_geometry`), and physical
/// pixels elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Spot {
    x: i32,
    y: i32,
}

pub(super) fn update_style(app: &AppHandle, style: InboxMiniStyle) {
    let state = app.state::<Mini>();
    let mut previous = state.style.lock().unwrap();
    if *previous != style {
        *previous = style;
        drop(previous);
        if state.requested.load(Ordering::SeqCst) {
            state.cancel_flights(app);
            let _ = app.emit("popup-mini-changed", ());
        }
    }
}

/// Where the window was last left, in physical pixels. Every platform kept it here before macOS
/// moved to points, and the others still do.
fn position_file() -> std::path::PathBuf {
    crate::paths::state_dir().join("inbox-mini.json")
}

/// Where the window was last left on macOS, in logical points.
#[cfg(target_os = "macos")]
fn points_file() -> std::path::PathBuf {
    crate::paths::state_dir().join("inbox-mini-points.json")
}

fn read_spot(path: &std::path::Path) -> Option<Spot> {
    match std::fs::read(path).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?)) {
        Ok(spot) => Some(spot),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            super::stderr_redirect::eprintln_real(&format!(
                "Failed to read {}: {e}",
                path.display()
            ));
            None
        }
    }
}

/// Where the user left the window, as saved.
fn saved(app: &AppHandle) -> Option<Spot> {
    #[cfg(target_os = "macos")]
    {
        if let Some(spot) = read_spot(&points_file()) {
            return Some(spot);
        }
        // Nothing in points yet: take over what an earlier version saved in pixels.
        let old = read_spot(&position_file())?;
        let scale = app.primary_monitor().ok().flatten()?.scale_factor();
        let (x, y) = super::inbox_mini_geometry::legacy_in_points((old.x, old.y), scale);
        Some(Spot { x, y })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        read_spot(&position_file())
    }
}

fn remember_mini(spot: Spot) {
    #[cfg(target_os = "macos")]
    let file = points_file();
    #[cfg(not(target_os = "macos"))]
    let file = position_file();
    write_spot(file, spot);
}

fn write_spot(file: std::path::PathBuf, spot: Spot) {
    let save = || -> std::io::Result<()> {
        let dir = file.parent().unwrap();
        std::fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, &spot)?;
        temp.persist(&file)?;
        Ok(())
    };
    if let Err(e) = save() {
        super::stderr_redirect::eprintln_real(&format!("Failed to save {}: {e}", file.display()));
    }
}

/// The top-left corner of a window, in the unit of `Spot`. On macOS tao reports the frame origin
/// multiplied by the window's own scale, so dividing by that same scale gives back the points
/// AppKit holds, on any display.
fn spot_of(window: &tauri::Window) -> tauri::Result<Spot> {
    let position = window.outer_position()?;
    #[cfg(target_os = "macos")]
    {
        let points = position.to_logical::<f64>(window.scale_factor()?);
        Ok(Spot {
            x: points.x.round() as i32,
            y: points.y.round() as i32,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(Spot {
            x: position.x,
            y: position.y,
        })
    }
}

fn position(app: &AppHandle) -> tauri::Result<Option<Spot>> {
    if let Some(mini) = app.get_webview_window(LABEL) {
        let current = spot_of(&mini.as_ref().window())?;
        let state = app.state::<Mini>();
        let mut placed = state.placed.lock().unwrap();
        if placed.is_none() || !mini.is_visible()? {
            return Ok(saved(app));
        }
        if placed.is_some_and(|p| p != current) {
            // Save a drag at the next transition, without writing during every mouse move.
            remember_mini(current);
            *placed = Some(current);
        }
        return Ok(Some(current));
    }
    Ok(saved(app))
}

fn main_position_file() -> std::path::PathBuf {
    crate::paths::state_dir().join(if cfg!(target_os = "macos") {
        "inbox-window-points.json"
    } else {
        "inbox-window-pos.json"
    })
}

// Moves during a drag stay in memory. A close, destruction or host exit commits the last one.
static PENDING_POSITION: Mutex<Option<Spot>> = Mutex::new(None);

pub(super) fn main_moved(window: &tauri::Window) -> tauri::Result<()> {
    if window.try_state::<Inbox>().is_some_and(|i| i.persistent())
        && window.is_visible()?
        && !window.is_minimized()?
    {
        let spot = spot_of(window)?;
        *PENDING_POSITION.lock().unwrap() = Some(spot);
    }
    Ok(())
}

pub(super) fn flush_main_position() {
    let pending = PENDING_POSITION.lock().unwrap().take();
    if let Some(spot) = pending {
        write_spot(main_position_file(), spot);
    }
}

fn screen(m: &tauri::Monitor) -> Screen {
    let work = m.work_area();
    // Only AppKit needs conversion. Elsewhere both the spot and monitor use physical pixels.
    let scale = if cfg!(target_os = "macos") {
        m.scale_factor()
    } else {
        1.0
    };
    Screen::in_points(*m.position(), *m.size(), work.position, work.size, scale)
}

fn clamp_main(spot: Spot, work: Area, width: i32, height: i32) -> Spot {
    Spot {
        x: spot.x.clamp(work.x, work.x + (work.w - width).max(0)),
        y: spot.y.clamp(work.y, work.y + (work.h - height).max(0)),
    }
}

pub(super) fn restore_main_position(main: &WebviewWindow) -> tauri::Result<()> {
    let Some(spot) = read_spot(&main_position_file()) else {
        return main.center();
    };
    #[cfg(target_os = "linux")]
    if !super::popup_preview::can_position(&main.as_ref().window()) {
        return Ok(());
    }
    let monitor = main
        .available_monitors()?
        .into_iter()
        .find(|m| screen(m).frame.contains(spot.x, spot.y))
        .or(main.primary_monitor()?);
    let Some(monitor) = monitor else {
        return Ok(());
    };
    let size = main.outer_size()?.to_logical::<f64>(main.scale_factor()?);
    #[cfg(target_os = "macos")]
    let size = size.cast::<i32>();
    #[cfg(not(target_os = "macos"))]
    let size = size.to_physical::<i32>(monitor.scale_factor());
    let Spot { x, y } = clamp_main(spot, screen(&monitor).work, size.width, size.height);
    #[cfg(target_os = "macos")]
    return main.set_position(tauri::LogicalPosition::new(x, y));
    #[cfg(not(target_os = "macos"))]
    main.set_position(PhysicalPosition::new(x, y))
}

#[derive(Serialize)]
pub struct Snapshot {
    style: InboxMiniStyle,
    #[serde(flatten)]
    list: List,
}

#[derive(Deserialize, Serialize, Clone)]
pub struct List {
    pending: usize,
    notes: usize,
    rows: Vec<Row>,
    // Pending and flying requests survive changes of destination until each badge lands.
    #[serde(default)]
    arrivals: Vec<String>,
}

#[derive(Deserialize, Serialize, Clone)]
pub(super) struct Row {
    #[serde(flatten)]
    pub(super) display: inbox_peek::PeekRow,
    pub(super) members: Vec<String>,
    sequence: u64,
    body: String,
    question: String,
    answers: Vec<String>,
    project: Option<String>,
    droppable: bool,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    #[default]
    Normal,
    Quiet,
    Raise,
}

fn should_alert(arrival: Option<&str>, delivery: Delivery) -> bool {
    arrival.is_some() && delivery != Delivery::Quiet
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    Read,
    Present,
    Fly {
        targets: Vec<inbox_flight::Target>,
        #[serde(default)]
        sidebar: Option<inbox_flight::Region>,
    },
    FlightReady,
    PeekReady {
        slot: usize,
    },
    PeekShow {
        id: String,
    },
    PeekEnded {
        id: String,
    },
    FlightEnded {
        id: String,
        landed: bool,
    },
    Update {
        list: List,
        arrival: Option<String>,
        #[serde(default)]
        delivery: Delivery,
        #[serde(default, rename = "reopenInPlace")]
        reopen_in_place: bool,
        expanded: bool,
        animate: bool,
    },
    Reveal,
    SettingsClosed,
    Resume {
        open: bool,
        minimized: bool,
        mini: bool,
    },
    Peek,
    EndPeek {
        minimized: bool,
    },
    Close,
    Hide,
    Foreground,
    Select {
        id: String,
    },
}

impl Mini {
    fn arrivals(&self) -> Vec<String> {
        self.list
            .lock()
            .unwrap()
            .as_ref()
            .map(|list| list.arrivals.clone())
            .unwrap_or_default()
    }

    pub(super) fn cancel_flights(&self, app: &AppHandle) {
        let ids = self
            .list
            .lock()
            .unwrap()
            .as_mut()
            .map(|list| std::mem::take(&mut list.arrivals))
            .unwrap_or_default();
        self.flight.cancel(app);
        self.peek.clear(app);
        for id in ids {
            let _ = app.emit_to("popup", "popup-flight-settled", (id, false));
        }
    }

    fn aim_main(&self, app: &AppHandle) -> tauri::Result<()> {
        let ids = self.arrivals();
        if !ids.is_empty() {
            app.emit_to("popup", "popup-flight-targets", ids)?;
        }
        Ok(())
    }
}

fn hide(app: &AppHandle) {
    let state = app.state::<Mini>();
    state.closing.store(false, Ordering::SeqCst);
    state.requested.store(false, Ordering::SeqCst);
    if let Some(mini) = app.get_webview_window(LABEL) {
        if let Err(e) = position(app) {
            super::stderr_redirect::eprintln_real(&format!("Failed to read mini position: {e}"));
        }
        let _ = mini.hide();
        let _ = mini.emit_to(LABEL, "popup-mini-hidden", ());
    }
}

pub fn capture(app: &AppHandle, view: &mut super::popup_reload::WorkspaceView) {
    view.mini = app.state::<Mini>().requested.load(Ordering::SeqCst);
    if let Some(main) = app.get_webview_window("popup") {
        view.minimized = main.is_minimized().unwrap_or(view.minimized);
    }
}

pub(super) fn dismiss_peeks(app: &AppHandle) {
    if let Some(mini) = app.try_state::<Mini>() {
        mini.peek.clear(app);
    }
}

pub fn clear(app: &AppHandle) {
    hide(app);
    app.state::<Mini>().cancel_flights(app);
    *app.state::<Mini>().list.lock().unwrap() = None;
    super::macos_notify::clear_all(app);
    #[cfg(target_os = "macos")]
    if let Some(main) = app.get_webview_window("popup") {
        let _ = main.set_badge_count(None);
    }
}

fn mini_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(mini) = app.get_webview_window(LABEL) {
        return Ok(mini);
    }
    let config = crate::config::AppConfig::load_without_secrets();
    *app.state::<Mini>().style.lock().unwrap() = config.experimental.inbox_mini_style;
    let lang = crate::i18n::Lang::resolve(&config.general.language);
    let mut url = format!("secondary.html?view=popup-mini&lang={}", lang.code());
    append_theme(&mut url, config.general.theme);
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(url.as_str().into()))
        .title("AskHuman")
        .decorations(false)
        .visible(false)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .skip_taskbar(true)
        // A non-resizable GTK window with WebKit snaps to 200px tall when shown, and a later
        // resize cannot shrink it. Linux keeps the mini resizable and pins min=max after place.
        .resizable(cfg!(target_os = "linux"))
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .theme(super::window_theme(&config))
        .inner_size(322., 110.);
    #[cfg(target_os = "macos")]
    let builder = builder.transparent(true).shadow(true);
    let mini = super::lock_window_navigation(builder, app.config(), &url)?.build()?;
    #[cfg(target_os = "macos")]
    {
        let w = mini.clone();
        mini.run_on_main_thread(move || {
            super::popup_activation::observe_mini(&w);
            if let Ok(ptr) = w.ns_window() {
                // SAFETY: the window belongs to the running UI thread.
                let native = unsafe { &*ptr.cast::<objc2_app_kit::NSWindow>() };
                native.setCollectionBehavior(
                    native.collectionBehavior()
                        | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary,
                );
            }
        })?;
    }
    Ok(mini)
}

/// The top edge for a window at `at`, in points, moved below the capsule of away mode when the
/// capsule is up and the two would overlap.
#[cfg(target_os = "macos")]
fn avoid_capsule(work: super::away_capsule::Area, at: (i32, i32), size: (i32, i32)) -> i32 {
    use super::away_capsule::{load_anchor, Anchor};
    let anchor = load_anchor().unwrap_or(Anchor {
        cx: work.x + work.w / 2,
        top: work.y + 8,
    });
    let y = super::inbox_mini_geometry::clear_of_capsule(anchor, work, at, size);
    if y != at.1
        && crate::daemon::away::read_state_file_at(&crate::paths::away_file()).any_away()
        && crate::config::AppConfig::load_without_secrets()
            .general
            .away
            .capsule
    {
        return y;
    }
    at.1
}

#[cfg(any(target_os = "linux", all(test, unix)))]
#[derive(Debug, PartialEq)]
enum NotificationAction {
    Focus,
    Reveal,
    None,
}

#[cfg(any(target_os = "linux", all(test, unix)))]
fn notification_action(
    result: std::io::Result<std::process::Output>,
    delivery: Delivery,
) -> NotificationAction {
    match result {
        Ok(out) if out.status.success() => {
            if out.stdout.starts_with(b"default") {
                NotificationAction::Focus
            } else {
                NotificationAction::None
            }
        }
        _ if delivery == Delivery::Normal => NotificationAction::Reveal,
        _ => NotificationAction::None,
    }
}

#[cfg(target_os = "linux")]
fn notify_desktop(app: &AppHandle, list: &List, arrival: &str, delivery: Delivery) {
    let Some(row) = list
        .rows
        .iter()
        .find(|row| row.members.iter().any(|id| id == arrival))
    else {
        return;
    };
    let id = row.display.id.clone();
    let title = row.display.title.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut command = tokio::process::Command::new("notify-send");
        if delivery == Delivery::Quiet {
            command.arg("--hint=boolean:suppress-sound:true");
        }
        let result = command
            .args([
                "--app-name=AskHuman",
                "--action=default=AskHuman",
                "--",
                &title,
            ])
            .kill_on_drop(true)
            .output()
            .await;
        let action = notification_action(result, delivery);
        if action == NotificationAction::None {
            return;
        }
        let inbox = app.state::<Inbox>();
        if !inbox.persistent() || inbox.request(&id).is_err() {
            return;
        }
        if action == NotificationAction::Focus {
            inbox.request_focus(&app, id);
        } else if let Some(main) = app.get_webview_window("popup") {
            // Keep the current editor, including embedded Settings.
            let mini = app.state::<Mini>();
            let _guard = mini.transition.lock().await;
            if open(&app, &main, &inbox, false).await.is_ok() {
                let _ = main.emit("popup-inbox-raised", ());
            }
        }
    });
}

fn request_list(app: &AppHandle) -> tauri::Result<()> {
    app.state::<Mini>().requested.store(true, Ordering::SeqCst);
    mini_window(app)?;
    app.emit("popup-mini-changed", ())
}

fn mini_size(style: InboxMiniStyle, rows: usize, available: f64) -> (f64, f64) {
    match style {
        InboxMiniStyle::List => {
            let count = rows.min(if available < 620. { 2 } else { 3 });
            (322., 44. + 66. * count as f64)
        }
        InboxMiniStyle::Card => (304., 88.),
        InboxMiniStyle::Line => (270., 46.),
    }
}

/// Sizes the window for the display it is meant for and puts it there, all in logical points. The
/// scale of the display the window sits on now says nothing about the display it is going to, so
/// handing tao pixels worked out for the latter made the window twice as large or half as large.
#[cfg(target_os = "macos")]
fn place(
    app: &AppHandle,
    mini: &WebviewWindow,
    previous: Option<Spot>,
    rows: usize,
) -> tauri::Result<()> {
    use super::inbox_mini_geometry::{fit, pick, spot};
    use tauri::{LogicalPosition, LogicalSize};
    let Some(primary) = app.primary_monitor()? else {
        return Ok(());
    };
    let screens: Vec<Screen> = app.available_monitors()?.iter().map(screen).collect();
    // tao multiplies the pointer's points by the main display's scale, whichever display it is on.
    let pointer = app.cursor_position().ok().map(|at| {
        let scale = primary.scale_factor();
        ((at.x / scale).round() as i32, (at.y / scale).round() as i32)
    });
    let remembered = previous.map(|p| (p.x, p.y));
    let screen = pick(&screens, screen(&primary), remembered, pointer);
    let style = *app.state::<Mini>().style.lock().unwrap();
    let size = fit(
        screen.work,
        mini_size(style, rows, f64::from(screen.work.w)),
    );
    let (x, y) = spot(screen.work, size, remembered);
    let y = if mini.is_visible()? {
        y
    } else {
        avoid_capsule(screen.work, (x, y), size)
    };
    let current = mini.outer_size()?.to_logical::<f64>(mini.scale_factor()?);
    if (current.width - f64::from(size.0)).abs() >= 0.5
        || (current.height - f64::from(size.1)).abs() >= 0.5
    {
        mini.set_size(LogicalSize::new(f64::from(size.0), f64::from(size.1)))?;
    }
    let target = Spot { x, y };
    if spot_of(&mini.as_ref().window())? != target || !mini.is_visible()? {
        mini.set_position(LogicalPosition::new(f64::from(x), f64::from(y)))?;
        *app.state::<Mini>().placed.lock().unwrap() = Some(target);
    }
    Ok(())
}

/// Windows and Linux keep placing the window in physical pixels, as before. On Windows one pixel
/// space covers every monitor, so a monitor's pixels and the window's agree; Linux has not been
/// checked with displays of different scales.
#[cfg(not(target_os = "macos"))]
fn place(
    app: &AppHandle,
    mini: &WebviewWindow,
    previous: Option<Spot>,
    rows: usize,
) -> tauri::Result<()> {
    let monitor = previous
        .and_then(|p| {
            app.monitor_from_point(p.x as f64, p.y as f64)
                .ok()
                .flatten()
        })
        .or_else(|| {
            app.cursor_position()
                .ok()
                .and_then(|cursor| app.monitor_from_point(cursor.x, cursor.y).ok().flatten())
        })
        .or(app.primary_monitor()?);
    let Some(m) = monitor else {
        return Ok(());
    };
    let work = m.work_area();
    let scale = m.scale_factor();
    let margin = (12. * scale) as i32;
    let (w, h) = mini_size(
        *app.state::<Mini>().style.lock().unwrap(),
        rows,
        work.size.width as f64 / scale,
    );
    let width = (w * scale)
        .round()
        .min((work.size.width as i32 - margin * 2).max(1) as f64) as i32;
    let height = (h * scale).round().min(work.size.height as f64) as i32;
    let left = work.position.x + margin;
    let right = (work.position.x + work.size.width as i32 - width - margin).max(left);
    let top = work.position.y + margin;
    let bottom = (work.position.y + work.size.height as i32 - height - margin).max(top);
    let (x, y) = previous
        .map(|p| (p.x.clamp(left, right), p.y.clamp(top, bottom)))
        .unwrap_or((
            right,
            if cfg!(target_os = "windows") {
                bottom
            } else {
                top
            },
        ));
    let target = PhysicalPosition::new(x, y);
    let size = tauri::PhysicalSize::new(width as u32, height as u32);
    if mini.outer_size()? != size {
        mini.set_size(size)?;
    }
    #[cfg(target_os = "linux")]
    {
        mini.set_min_size(Some(size))?;
        mini.set_max_size(Some(size))?;
    }
    if mini.outer_position()? != target || !mini.is_visible()? {
        #[cfg(target_os = "linux")]
        if super::popup_preview::can_position(&mini.as_ref().window()) {
            mini.set_position(target)?;
        }
        #[cfg(not(target_os = "linux"))]
        mini.set_position(target)?;
        *app.state::<Mini>().placed.lock().unwrap() = Some(Spot { x, y });
    }
    Ok(())
}

// Show only after Vue has rendered the clickable rows, including on a cold WebView.
async fn display(app: &AppHandle, mini: &WebviewWindow, main: &WebviewWindow) -> tauri::Result<()> {
    let state = app.state::<Mini>();
    if !state.requested.load(Ordering::SeqCst) {
        return Ok(());
    }
    let Some(rows) = state
        .list
        .lock()
        .unwrap()
        .as_ref()
        .map(|list| list.rows.len())
    else {
        return Ok(());
    };
    let closing = state.closing.swap(false, Ordering::SeqCst);
    let mut previous = position(app)?;
    if closing && previous.is_none() {
        previous = Some(spot_of(&main.as_ref().window())?);
    }
    place(app, mini, previous, rows)?;
    if closing {
        // The native collapse already orders the main window out when the animation starts.
        #[cfg(not(target_os = "linux"))]
        inbox_zorder::capture(main).await?;
        #[cfg(target_os = "macos")]
        if !mini.is_visible()? && state.requested.load(Ordering::SeqCst) {
            animate(main, mini, true).await?;
        }
        main.hide()?;
        app.state::<Inbox>().set_inbox_visible(false);
    }
    if !mini.is_visible()? && state.requested.load(Ordering::SeqCst) {
        mini.show()?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
async fn animate(
    main: &WebviewWindow,
    mini: &WebviewWindow,
    collapsing: bool,
) -> tauri::Result<()> {
    use std::ffi::c_void;
    use tokio::sync::oneshot;
    unsafe extern "C" {
        fn ah_inbox_transition(
            web: *mut c_void,
            mini: *mut c_void,
            collapsing: bool,
            done: extern "C" fn(*mut c_void),
            user: *mut c_void,
        );
    }
    extern "C" fn done(user: *mut c_void) {
        // SAFETY: Swift calls this exactly once, including the reduced-motion path.
        let sender = unsafe { Box::from_raw(user.cast::<oneshot::Sender<()>>()) };
        let _ = sender.send(());
    }
    let (tx, rx) = oneshot::channel::<()>();
    let w = mini.clone();
    main.with_webview(move |platform| {
        if let Ok(native) = w.ns_window() {
            // SAFETY: both views are owned by the GUI thread. Swift retains them during motion.
            unsafe {
                ah_inbox_transition(
                    platform.inner(),
                    native,
                    collapsing,
                    done,
                    Box::into_raw(Box::new(tx)).cast(),
                );
            }
        }
    })?;
    let _ = rx.await;
    Ok(())
}

async fn open(
    app: &AppHandle,
    main: &WebviewWindow,
    inbox: &Inbox,
    activate: bool,
) -> Result<(), String> {
    restore(app, main).await.map_err(|err| err.to_string())?;
    if activate {
        focus(main).map_err(|err| err.to_string())?;
    } else {
        #[cfg(target_os = "macos")]
        if main.is_minimized().map_err(|err| err.to_string())? {
            super::popup_activation::restore_minimized(main).await?;
        }
        super::popup_transition::front(main).await?;
    }
    record_open(inbox, true);
    Ok(())
}

fn record_open(inbox: &Inbox, visible: bool) {
    inbox_zorder::clear();
    inbox.set_inbox_visible(visible);
    // An empty FocusRequest only records workspace_open in the daemon.
    let _ = inbox.send(ClientMsg::FocusRequest {
        request_id: String::new(),
        settings_tab: None,
    });
}

async fn reopen_in_place(
    app: &AppHandle,
    main: &WebviewWindow,
    inbox: &Inbox,
) -> Result<(), String> {
    prepare_main(app, main).map_err(|e| e.to_string())?;
    inbox_zorder::reopen(main)
        .await
        .map_err(|e| e.to_string())?;
    record_open(inbox, true);
    Ok(())
}

async fn restore(app: &AppHandle, main: &WebviewWindow) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    if !main.is_visible()? && !main.is_minimized()? {
        if let Some(mini) = app
            .get_webview_window(LABEL)
            .filter(|w| w.is_visible().unwrap_or(false))
        {
            position(app)?;
            animate(main, &mini, false).await?;
        }
    }
    return_to_main(app, main)?;
    prepare_main(app, main)
}

fn prepare_main(app: &AppHandle, main: &WebviewWindow) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    crate::macos_dock_icon::set_activation_policy(app, tauri::ActivationPolicy::Regular);
    main.set_always_on_top(app.state::<Inbox>().inbox_pinned())
}

/// What tells one display from another: its position, size and scale together. The position alone
/// is in the display's own pixels, so a 2x display at 1280 points and a 1x display at 2560 points
/// both report 2560.
#[derive(Debug, PartialEq, Eq)]
struct DisplayId {
    position: (i32, i32),
    size: (u32, u32),
    scale: u64,
}

impl DisplayId {
    fn new(position: (i32, i32), size: (u32, u32), scale: f64) -> Self {
        Self {
            position,
            size,
            scale: scale.to_bits(),
        }
    }

    /// The display the window is on, if it is on one.
    fn of(window: &WebviewWindow) -> Option<Self> {
        let monitor = window.current_monitor().ok().flatten()?;
        let (position, size) = (monitor.position(), monitor.size());
        Some(Self::new(
            (position.x, position.y),
            (size.width, size.height),
            monitor.scale_factor(),
        ))
    }
}

fn return_to_main(app: &AppHandle, main: &WebviewWindow) -> tauri::Result<()> {
    let state = app.state::<Mini>();
    if state.requested.load(Ordering::SeqCst) {
        if app
            .get_webview_window(LABEL)
            .and_then(|w| DisplayId::of(&w))
            != DisplayId::of(main)
        {
            state.cancel_flights(app);
        }
        hide(app);
        state.aim_main(app)?;
    }
    Ok(())
}

fn focus(main: &WebviewWindow) -> tauri::Result<()> {
    if main.is_minimized()? {
        main.unminimize()?;
    }
    if !main.is_visible()? {
        main.show()?;
    }
    main.set_focus()
}

#[tauri::command]
pub async fn popup_workspace(
    window: WebviewWindow,
    action: Action,
) -> Result<Option<Snapshot>, String> {
    let app = window.app_handle();
    let inbox = app.state::<Inbox>();
    if !inbox.persistent() {
        return Ok(None);
    }
    let main = app.get_webview_window("popup").ok_or("inbox unavailable")?;
    let mini = app.state::<Mini>();
    let result = match action {
        Action::Read => {
            let snapshot = mini.list.lock().unwrap().clone();
            let style = *mini.style.lock().unwrap();
            return Ok(snapshot.map(|list| Snapshot { style, list }));
        }
        Action::Present if window.label() == LABEL => {
            let _guard = mini.transition.lock().await;
            display(app, &window, &main).await
        }
        Action::Present => return Err("Expected the notification window".to_owned()),
        Action::Fly { targets, sidebar } if matches!(window.label(), LABEL | "popup") => {
            let _guard = mini.transition.lock().await;
            if (window.label() == LABEL) != mini.requested.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let (paths, stale) = {
                let current = mini.list.lock().unwrap();
                let Some(list) = current.as_ref() else {
                    return Ok(None);
                };
                let mut paths = Vec::new();
                let mut stale = Vec::new();
                for target in targets {
                    if !list.arrivals.contains(&target.id) {
                        stale.push(target.id);
                        continue;
                    }
                    if let Some(row) = list.rows.iter().find(|r| r.members.contains(&target.id)) {
                        paths.push((target, row.display.badge.clone()));
                    } else {
                        stale.push(target.id);
                    }
                }
                (paths, stale)
            };
            let peek_epoch = mini.peek.epoch();
            let (mut skipped, peeks) = mini
                .flight
                .aim(&window, paths, sidebar)
                .await
                .map_err(|e| e.to_string())?;
            if !peeks.is_empty() {
                let requests = {
                    let current = mini.list.lock().unwrap();
                    peeks
                        .into_iter()
                        .filter_map(|(id, rect, clip_top)| {
                            let row = current
                                .as_ref()?
                                .rows
                                .iter()
                                .find(|r| r.members.contains(&id))?;
                            Some(inbox_peek::PeekRequest {
                                clip_top,
                                id,
                                row: row.display.clone(),
                                x: rect.x,
                                y: rect.y,
                                width: rect.width,
                                height: rect.height,
                            })
                        })
                        .collect()
                };
                mini.peek
                    .prepare(app, peek_epoch, requests)
                    .map_err(|e| e.to_string())?;
            }
            if !skipped.is_empty() {
                if let Some(list) = mini.list.lock().unwrap().as_mut() {
                    list.arrivals.retain(|id| !skipped.contains(id));
                }
                for id in &skipped {
                    mini.peek.dismiss(app, id);
                }
            }
            for id in stale {
                if !skipped.contains(&id) {
                    skipped.push(id);
                }
            }
            skipped
                .into_iter()
                .try_for_each(|id| app.emit_to("popup", "popup-flight-settled", (id, false)))
        }
        Action::PeekReady { slot } if window.label() == inbox_peek::label(slot) => {
            mini.peek.sync(app, slot)
        }
        Action::PeekShow { id } if window.label() == inbox_flight::LABEL => {
            let _guard = mini.transition.lock().await;
            mini.peek.show(app, &id)
        }
        Action::PeekEnded { id } if inbox_peek::is_label(window.label()) => {
            mini.peek.dismiss(app, &id);
            Ok(())
        }
        Action::FlightReady if window.label() == inbox_flight::LABEL => mini.flight.sync(app),
        Action::FlightEnded { id, landed } if window.label() == inbox_flight::LABEL => {
            let _guard = mini.transition.lock().await;
            if let Some(list) = mini.list.lock().unwrap().as_mut() {
                list.arrivals.retain(|current| *current != id);
            }
            mini.flight.retain(app, &mini.arrivals());
            if landed {
                mini.peek.caught(app, &id).map_err(|e| e.to_string())?;
            } else {
                mini.peek.dismiss(app, &id);
            }
            app.emit_to("popup", "popup-flight-settled", (id, landed))
        }
        Action::PeekReady { .. }
        | Action::PeekShow { .. }
        | Action::PeekEnded { .. }
        | Action::Fly { .. }
        | Action::FlightReady
        | Action::FlightEnded { .. } => {
            return Err("Unexpected flight window".to_owned());
        }
        Action::Select { id } => {
            mini.peek.clear(app);
            if id.is_empty() || inbox.request(&id).is_ok() {
                inbox.request_focus(app, id);
            }
            Ok(())
        }
        Action::Hide => {
            mini.cancel_flights(app);
            hide(app);
            Ok(())
        }
        Action::Foreground => {
            mini.peek.clear(app);
            if main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(true) {
                super::macos_notify::clear_all(app);
                return_to_main(app, &main).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        Action::Reveal => {
            mini.peek.clear(app);
            let _guard = mini.transition.lock().await;
            super::macos_notify::clear_all(app);
            open(app, &main, &inbox, true).await?;
            Ok(())
        }
        Action::SettingsClosed => {
            inbox.settings_closed(app);
            Ok(())
        }
        Action::Resume {
            open,
            minimized,
            mini,
        } => {
            // Foreground reloads use Reveal. A background handoff must not activate the app.
            if open {
                main.set_always_on_top(inbox.inbox_pinned())
                    .map_err(|e| e.to_string())?;
                #[cfg(target_os = "macos")]
                {
                    let w = main.clone();
                    main.run_on_main_thread(move || {
                        if let Ok(ptr) = w.ns_window() {
                            // SAFETY: the window belongs to the running UI thread.
                            let native = unsafe { &*ptr.cast::<objc2_app_kit::NSWindow>() };
                            native.orderBack(None);
                        }
                    })
                    .map_err(|e| e.to_string())?;
                }
                #[cfg(not(target_os = "macos"))]
                main.show().map_err(|e| e.to_string())?;
                if minimized {
                    main.minimize().map_err(|e| e.to_string())?;
                }
                record_open(&inbox, !minimized);
            }
            if mini && (!open || minimized) {
                request_list(app)
            } else {
                Ok(())
            }
        }
        Action::Peek => {
            main.set_always_on_top(inbox.inbox_pinned())
                .map_err(|e| e.to_string())?;
            if main.is_minimized().unwrap_or(false) {
                main.unminimize().map_err(|e| e.to_string())?;
            }
            super::popup_transition::front(&main).await?;
            Ok(())
        }
        Action::EndPeek { minimized } => {
            mini.peek.clear(app);
            if minimized {
                main.minimize()
            } else {
                main.hide()
            }
        }
        Action::Close => {
            mini.peek.clear(app);
            let _guard = mini.transition.lock().await;
            main_moved(&main.as_ref().window()).map_err(|e| e.to_string())?;
            flush_main_position();
            if !inbox.pending() {
                #[cfg(not(target_os = "linux"))]
                if main.is_visible().unwrap_or(false) {
                    inbox_zorder::capture(&main)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                inbox.idle(app);
                return Ok(None);
            }
            mini.cancel_flights(app);
            mini.closing.store(true, Ordering::SeqCst);
            request_list(app)
        }
        Action::Update {
            mut list,
            arrival,
            delivery,
            reopen_in_place: reopen,
            expanded,
            animate,
        } => {
            let _guard = mini.transition.lock().await;
            if list.rows.is_empty() || !inbox.pending() {
                clear(app);
                return Ok(None);
            }
            #[cfg(target_os = "macos")]
            let _ = main.set_badge_count(Some(list.rows.len() as i64));
            let alert = should_alert(arrival.as_deref(), delivery);
            if alert {
                inbox.notify_arrival(&main);
            }
            // Activation controls raising and reading. Only the open window owns notifications.
            let raise = delivery == Delivery::Raise;
            if raise {
                if !arrival.as_ref().is_some_and(|id| inbox.request(id).is_ok()) {
                    return Ok(None);
                }
                open(app, &main, &inbox, false).await?;
            } else if reopen {
                if !arrival.as_ref().is_some_and(|id| inbox.request(id).is_ok()) {
                    return Ok(None);
                }
                reopen_in_place(app, &main, &inbox).await?;
            }
            let to_main = raise || reopen || (expanded && !main.is_minimized().unwrap_or(false));
            let visible = mini.requested.load(Ordering::SeqCst);
            #[cfg(target_os = "macos")]
            {
                let live_ids: std::collections::HashSet<String> = list
                    .rows
                    .iter()
                    .flat_map(|row| row.members.iter().cloned())
                    .collect();
                super::macos_notify::retain_pending(app, &live_ids);
                if alert {
                    let _ = app.run_on_main_thread(crate::macos_dock_icon::bounce_once);
                }
                if let Some(arrival_id) = arrival.as_deref() {
                    let config = crate::config::AppConfig::load_without_secrets();
                    let main_foreground = super::popup_activation::is_app_active()
                        && main.is_visible().unwrap_or(false)
                        && !main.is_minimized().unwrap_or(false);
                    let mini_handles_arrival = !to_main;
                    if super::macos_notify::should_post_notification(
                        config.experimental.inbox_system_notifications,
                        delivery == Delivery::Quiet,
                        main_foreground,
                        mini_handles_arrival,
                    ) {
                        if let Some(row) = list
                            .rows
                            .iter()
                            .find(|r| r.members.iter().any(|id| id == arrival_id))
                        {
                            let payload = super::macos_notify::build_payload(
                                arrival_id,
                                &row.display.title,
                                &row.body,
                                &row.question,
                                &row.display.agent,
                                row.display.session.as_deref(),
                                row.project.as_deref(),
                                row.display.host.as_deref(),
                            );
                            let play_system_sound = super::macos_notify::should_use_system_sound(
                                &config.general.popup_sound,
                            );
                            super::macos_notify::post(app, payload, play_system_sound);
                        }
                    }
                }
            }
            #[cfg(target_os = "linux")]
            if !visible && !super::popup_preview::can_position(&main.as_ref().window()) {
                if let Some(id) = arrival.as_ref().filter(|_| !to_main) {
                    notify_desktop(app, &list, id, delivery);
                }
                *mini.list.lock().unwrap() = Some(list);
                return Ok(None);
            }
            let new_arrival = arrival.is_some();
            {
                let mut current = mini.list.lock().unwrap();
                if let Some(previous) = current.take() {
                    list.arrivals = previous.arrivals;
                    list.arrivals
                        .retain(|id| list.rows.iter().any(|row| row.members.contains(id)));
                }
                if animate {
                    list.arrivals.extend(arrival);
                }
                mini.peek.retain(app, &list.rows, &list.arrivals);
                *current = Some(list);
            }
            mini.flight.retain(app, &mini.arrivals());
            if to_main {
                if visible {
                    return_to_main(app, &main).map_err(|e| e.to_string())?;
                }
                if new_arrival {
                    mini.aim_main(app)
                } else {
                    Ok(())
                }
            } else if new_arrival || visible {
                request_list(app)
            } else {
                Ok(())
            }
        }
    };
    result.map_err(|err| err.to_string())?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_and_dock_attention_include_auto_raised_arrivals() {
        assert!(should_alert(Some("a"), Delivery::Normal));
        assert!(should_alert(Some("a"), Delivery::Raise));
        assert!(!should_alert(Some("a"), Delivery::Quiet));
        assert!(!should_alert(None, Delivery::Normal));
    }

    #[test]
    fn fly_accepts_an_optional_sidebar() {
        let mut action = serde_json::json!({"kind": "fly", "targets": []});
        assert!(matches!(
            serde_json::from_value(action.clone()).unwrap(),
            Action::Fly { sidebar: None, .. }
        ));
        action["sidebar"] = serde_json::json!({"x": 1, "y": 2, "width": 240, "height": 620});
        let Action::Fly {
            sidebar: Some(region),
            ..
        } = serde_json::from_value(action).unwrap()
        else {
            panic!("expected sidebar");
        };
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (1., 2., 240., 620.)
        );
    }

    #[test]
    fn fly_accepts_a_clipped_row_and_a_target_without_one() {
        let action = serde_json::json!({"kind": "fly", "targets": [
            {"id": "a", "x": 23, "y": 91, "clipTop": 2, "row": {"x": 2.5, "y": 70, "width": 224, "height": 72}},
            {"id": "b", "x": 28, "y": 47}
        ]});
        let Action::Fly { targets, .. } = serde_json::from_value(action).unwrap() else {
            panic!("expected fly");
        };
        let row = targets[0].row.unwrap();
        assert_eq!((row.x, row.y, row.width, row.height), (2.5, 70., 224., 72.));
        assert_eq!(targets[0].clip_top, 2.);
        assert!(targets[1].row.is_none());
    }

    #[test]
    fn peek_actions_use_the_slot_for_ready_and_the_arrival_id_for_show_and_end() {
        let parse = |value| serde_json::from_value::<Action>(value).unwrap();
        assert!(matches!(
            parse(serde_json::json!({"kind":"peekReady", "slot":2})),
            Action::PeekReady { slot: 2 }
        ));
        assert!(
            matches!(parse(serde_json::json!({"kind":"peekShow", "id":"a"})), Action::PeekShow { id } if id == "a")
        );
        assert!(
            matches!(parse(serde_json::json!({"kind":"peekEnded", "id":"b"})), Action::PeekEnded { id } if id == "b")
        );
    }

    #[test]
    fn compact_rows_share_camel_case_preview_fields_and_accept_older_pages() {
        let mut row = serde_json::json!({
            "id":"a", "members":["a"], "title":"Title", "sequence":1, "arrived":3, "agent":"Agent",
            "body":"Message", "question":"", "answers":[], "badge":"askhuman", "kind":"ask",
            "draft":false, "unread":true, "droppable":false
        });
        let old: Row = serde_json::from_value(row.clone()).unwrap();
        assert!(old.display.summary.is_empty());
        assert_eq!(old.display.note_count, 0);
        assert!(!old.display.show_host);
        assert!(old.display.host_icon.is_none());
        assert!(old.display.agent_kind.is_none());
        row["showHost"] = true.into();
        row["hostIcon"] = "macbook".into();
        row["agentKind"] = "codex".into();
        row["summary"] = "Preview".into();
        row["summaryClipped"] = true.into();
        row["noteCount"] = 2.into();
        row["reportCount"] = 1.into();
        let updated: Row = serde_json::from_value(row).unwrap();
        let event = serde_json::to_value(&updated.display).unwrap();
        assert_eq!(event["showHost"], true);
        assert_eq!(event["hostIcon"], "macbook");
        assert_eq!(event["agentKind"], "codex");
        assert_eq!(event["summary"], "Preview");
        assert_eq!(event["summaryClipped"], true);
        assert_eq!(event["noteCount"], 2);
        assert_eq!(event["reportCount"], 1);
        assert!(event.get("body").is_none());
    }

    #[test]
    fn updates_opt_into_reopening_and_older_pages_default_to_false() {
        let mut update = serde_json::json!({
            "kind": "update", "list": {"pending": 1, "notes": 0, "rows": []},
            "expanded": false, "animate": false,
        });
        let reopen = |update| {
            let Action::Update {
                reopen_in_place, ..
            } = serde_json::from_value(update).unwrap()
            else {
                panic!("expected an update")
            };
            reopen_in_place
        };
        assert!(!reopen(update.clone()));
        update["reopenInPlace"] = true.into();
        assert!(reopen(update));
    }

    #[test]
    fn a_later_close_replaces_the_saved_position() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state/inbox-window-points.json");
        assert_eq!(read_spot(&file), None);
        for spot in [Spot { x: -800, y: 40 }, Spot { x: 420, y: 200 }] {
            write_spot(file.clone(), spot);
            assert_eq!(read_spot(&file), Some(spot));
        }
    }

    #[test]
    fn main_position_keeps_negative_origins_and_clamps_to_the_work_area() {
        let work = Area {
            x: -1600,
            y: 32,
            w: 1600,
            h: 900,
        };
        let spot = Spot { x: -1300, y: 204 };
        assert_eq!(clamp_main(spot, work, 800, 600), spot);
        assert_eq!(
            clamp_main(Spot { x: 3000, y: 1000 }, work, 800, 600),
            Spot { x: -800, y: 332 }
        );
        assert_eq!(clamp_main(spot, work, 2000, 1200), Spot { x: -1600, y: 32 });
    }

    #[cfg(unix)]
    #[test]
    fn wayland_activates_only_for_clicks_and_keeps_quiet_failures_silent() {
        use std::os::unix::process::ExitStatusExt;
        let result = |code, stdout: &[u8]| {
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(code << 8),
                stdout: stdout.to_vec(),
                stderr: Vec::new(),
            })
        };
        use NotificationAction::*;
        for delivery in [Delivery::Normal, Delivery::Quiet] {
            assert_eq!(
                notification_action(result(0, b"default\n"), delivery),
                Focus
            );
            assert_eq!(notification_action(result(0, b""), delivery), None);
            let fallback = if delivery == Delivery::Quiet {
                None
            } else {
                Reveal
            };
            assert_eq!(notification_action(result(1, b""), delivery), fallback);
            let missing = Err(std::io::ErrorKind::NotFound.into());
            assert_eq!(notification_action(missing, delivery), fallback);
        }
    }

    #[test]
    fn style_controls_size_independently_of_the_number_of_messages() {
        for rows in [1, 2, 8] {
            assert_eq!(mini_size(InboxMiniStyle::Card, rows, 390.), (304., 88.));
            assert_eq!(mini_size(InboxMiniStyle::Line, rows, 1024.), (270., 46.));
        }
        assert_eq!(mini_size(InboxMiniStyle::List, 1, 1024.), (322., 110.));
        assert_eq!(mini_size(InboxMiniStyle::List, 5, 390.), (322., 176.));
        assert_eq!(mini_size(InboxMiniStyle::List, 5, 1024.), (322., 242.));
    }

    #[test]
    fn displays_of_different_scales_are_told_apart_even_when_they_report_one_position() {
        // A 2x display at 1280 points and a 1x display at 2560 points both start at pixel 2560.
        let retina = DisplayId::new((2560, 0), (2560, 1600), 2.0);
        let plain = DisplayId::new((2560, 0), (1920, 1080), 1.0);
        assert_ne!(retina, plain);
        // Even with the same size in pixels only the scale differs, and it still tells them apart.
        assert_ne!(retina, DisplayId::new((2560, 0), (2560, 1600), 1.0));
        assert_eq!(retina, DisplayId::new((2560, 0), (2560, 1600), 2.0));
    }

    #[test]
    fn a_remembered_spot_keeps_the_shape_older_versions_wrote() {
        // `inbox-mini.json` was a serialized `PhysicalPosition`; both versions must read each other's file.
        assert_eq!(
            serde_json::to_string(&Spot { x: 1202, y: 30 }).unwrap(),
            r#"{"x":1202,"y":30}"#
        );
        assert_eq!(
            serde_json::from_str::<Spot>(r#"{"x":-40,"y":96}"#).unwrap(),
            Spot { x: -40, y: 96 }
        );
        assert_eq!(
            serde_json::to_string(&tauri::PhysicalPosition::new(1202, 30)).unwrap(),
            serde_json::to_string(&Spot { x: 1202, y: 30 }).unwrap()
        );
    }
}
