//! The workspace and its compact notification share one Popup Host and one request ledger.
use super::{inbox_flight, popup_inbox::Inbox};
use crate::config::InboxMiniStyle;
use crate::ipc::ClientMsg;
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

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
    closing: AtomicBool,
    transition: tokio::sync::Mutex<()>,
    requested: AtomicBool,
    placed: Mutex<Option<PhysicalPosition<i32>>>,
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

fn position_file() -> std::path::PathBuf {
    crate::paths::state_dir().join("inbox-mini.json")
}

fn position(app: &AppHandle) -> Option<PhysicalPosition<i32>> {
    if let Some(mini) = app.get_webview_window(LABEL) {
        let current = mini.outer_position().ok()?;
        let state = app.state::<Mini>();
        let mut placed = state.placed.lock().unwrap();
        if placed.is_none() || !mini.is_visible().unwrap_or(false) {
            return serde_json::from_slice(&std::fs::read(position_file()).ok()?).ok();
        }
        if placed.is_some_and(|p| p != current) {
            // Save a drag at the next transition, without writing during every mouse move.
            let _ = std::fs::create_dir_all(crate::paths::state_dir());
            if let Ok(bytes) = serde_json::to_vec(&current) {
                let _ = std::fs::write(position_file(), bytes);
            }
            *placed = Some(current);
        }
        return Some(current);
    }
    serde_json::from_slice(&std::fs::read(position_file()).ok()?).ok()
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
struct Row {
    id: String,
    members: Vec<String>,
    title: String,
    sequence: u64,
    arrived: u64,
    agent: String,
    body: String,
    question: String,
    answers: Vec<String>,
    badge: String,
    /// The mark of the session (docs/specs/session-marks.md) as the main window drew it; the small
    /// window has no store of its own and only passes it on to its rows.
    #[serde(default)]
    mark: Option<serde_json::Value>,
    kind: String,
    session: Option<String>,
    project: Option<String>,
    host: Option<String>,
    draft: bool,
    unread: bool,
    droppable: bool,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    #[default]
    Normal,
    Quiet,
    Raise,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    Read,
    Present,
    Fly {
        targets: Vec<inbox_flight::Target>,
    },
    FlightReady,
    FlightEnded {
        id: String,
        landed: bool,
    },
    Update {
        list: List,
        arrival: Option<String>,
        #[serde(default)]
        delivery: Delivery,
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
        self.flight.retain(app, &[]);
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
        let _ = position(app);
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
    let mut url = format!("index.html?view=popup-mini&lang={}", lang.code());
    append_theme(&mut url, config.general.theme);
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(url.into()))
        .title("AskHuman")
        .initialization_script(include_str!("popup_navigation.js"))
        .decorations(false)
        .visible(false)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .skip_taskbar(true)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .theme(super::window_theme(&config))
        .inner_size(322., 110.);
    #[cfg(target_os = "macos")]
    let builder = builder.transparent(true).shadow(true);
    let mini = builder.build()?;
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

#[cfg(target_os = "macos")]
fn avoid_capsule(monitor: &tauri::Monitor, x: i32, y: i32, width: i32, height: i32) -> i32 {
    use super::away_capsule::{load_anchor, Anchor};
    let scale = monitor.scale_factor();
    let work = monitor.work_area();
    let points = |v: f64| (v * scale).round() as i32;
    let anchor = load_anchor().unwrap_or(Anchor {
        cx: ((work.position.x + work.size.width as i32 / 2) as f64 / scale) as i32,
        top: (work.position.y as f64 / scale) as i32 + 8,
    });
    let center = points(anchor.cx as f64);
    let top = points(anchor.top as f64);
    let below = top + points(56.);
    if y < below
        && y + height > top
        && x < center + points(130.)
        && x + width > center - points(130.)
        && crate::daemon::away::read_state_file_at(&crate::paths::away_file()).any_away()
        && crate::config::AppConfig::load_without_secrets()
            .general
            .away
            .capsule
    {
        return below.min(work.position.y + work.size.height as i32 - height);
    }
    y
}

#[cfg(target_os = "linux")]
fn notify_desktop(app: &AppHandle, list: &List, arrival: &str, quiet: bool) {
    let Some(row) = list
        .rows
        .iter()
        .find(|row| row.members.iter().any(|id| id == arrival))
    else {
        return;
    };
    let id = row.id.clone();
    let title = row.title.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut command = tokio::process::Command::new("notify-send");
        if quiet {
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
        if result.is_ok_and(|out| out.status.success() && out.stdout.starts_with(b"default")) {
            let inbox = app.state::<Inbox>();
            if inbox.persistent() && inbox.request(&id).is_ok() {
                inbox.request_focus(&app, id);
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
    let previous = position(app).or_else(|| {
        if closing {
            main.outer_position().ok()
        } else {
            None
        }
    });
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
    if let Some(m) = monitor {
        let work = m.work_area();
        let scale = m.scale_factor();
        let margin = (12. * scale) as i32;
        let (w, h) = mini_size(
            *state.style.lock().unwrap(),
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
        #[cfg(target_os = "macos")]
        let y = if mini.is_visible()? {
            y
        } else {
            avoid_capsule(&m, x, y, width, height)
        };
        let target = PhysicalPosition::new(x, y);
        let size = tauri::PhysicalSize::new(width as u32, height as u32);
        if mini.outer_size()? != size {
            mini.set_size(size)?;
        }
        if mini.outer_position()? != target || !mini.is_visible()? {
            #[cfg(target_os = "linux")]
            if super::popup_preview::can_position(&mini.as_ref().window()) {
                mini.set_position(target)?;
            }
            #[cfg(not(target_os = "linux"))]
            mini.set_position(target)?;
            *app.state::<Mini>().placed.lock().unwrap() = Some(target);
        }
    }
    if closing {
        #[cfg(target_os = "macos")]
        if !mini.is_visible()? && state.requested.load(Ordering::SeqCst) {
            animate(main, mini, true).await?;
        }
        main.hide()?;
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
    // An empty FocusRequest only records workspace_open in the daemon.
    let _ = inbox.send(ClientMsg::FocusRequest {
        request_id: String::new(),
        settings_tab: None,
    });
    Ok(())
}

async fn restore(app: &AppHandle, main: &WebviewWindow) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    if !main.is_visible()? && !main.is_minimized()? {
        if let Some(mini) = app
            .get_webview_window(LABEL)
            .filter(|w| w.is_visible().unwrap_or(false))
        {
            let _ = position(app);
            animate(main, &mini, false).await?;
        }
    }
    return_to_main(app, main)?;
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Regular)?;
    main.set_always_on_top(false)
}

fn return_to_main(app: &AppHandle, main: &WebviewWindow) -> tauri::Result<()> {
    let state = app.state::<Mini>();
    if state.requested.load(Ordering::SeqCst) {
        let monitor = |w: &WebviewWindow| w.current_monitor().ok().flatten().map(|m| *m.position());
        if app.get_webview_window(LABEL).and_then(|w| monitor(&w)) != monitor(main) {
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
        Action::Fly { targets } if matches!(window.label(), LABEL | "popup") => {
            let _guard = mini.transition.lock().await;
            if (window.label() == LABEL) != mini.requested.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let paths = {
                let current = mini.list.lock().unwrap();
                let Some(list) = current.as_ref() else {
                    return Ok(None);
                };
                targets
                    .into_iter()
                    .filter_map(|target| {
                        if !list.arrivals.contains(&target.id) {
                            return None;
                        }
                        let row = list.rows.iter().find(|r| r.members.contains(&target.id))?;
                        Some((target, row.badge.clone()))
                    })
                    .collect()
            };
            mini.flight.aim(&window, paths)
        }
        Action::FlightReady if window.label() == inbox_flight::LABEL => mini.flight.sync(app),
        Action::FlightEnded { id, landed } if window.label() == inbox_flight::LABEL => {
            let _guard = mini.transition.lock().await;
            if let Some(list) = mini.list.lock().unwrap().as_mut() {
                list.arrivals.retain(|current| *current != id);
            }
            mini.flight.retain(app, &mini.arrivals());
            app.emit_to("popup", "popup-flight-settled", (id, landed))
        }
        Action::Fly { .. } | Action::FlightReady | Action::FlightEnded { .. } => {
            return Err("Unexpected flight window".to_owned());
        }
        Action::Select { id } => {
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
            if main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(true) {
                super::macos_notify::clear_all(app);
                return_to_main(app, &main).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        Action::Reveal => {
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
                let _ = inbox.send(ClientMsg::FocusRequest {
                    request_id: String::new(),
                    settings_tab: None,
                });
            }
            if mini && (!open || minimized) {
                request_list(app)
            } else {
                Ok(())
            }
        }
        Action::Peek => {
            if main.is_minimized().unwrap_or(false) {
                main.unminimize().map_err(|e| e.to_string())?;
            }
            super::popup_transition::front(&main).await?;
            Ok(())
        }
        Action::EndPeek { minimized } => {
            if minimized {
                main.minimize()
            } else {
                main.hide()
            }
        }
        Action::Close => {
            if !inbox.pending() {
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
            if arrival.is_some() && delivery != Delivery::Quiet {
                inbox.notify_arrival(&main);
            }
            // Activation controls raising and reading. Only the open window owns notifications.
            let raise = delivery == Delivery::Raise;
            if raise {
                if !arrival.as_ref().is_some_and(|id| inbox.request(id).is_ok()) {
                    return Ok(None);
                }
                open(app, &main, &inbox, false).await?;
            }
            let to_main = raise || (expanded && !main.is_minimized().unwrap_or(false));
            let visible = mini.requested.load(Ordering::SeqCst);
            #[cfg(target_os = "macos")]
            {
                let live_ids: std::collections::HashSet<String> = list
                    .rows
                    .iter()
                    .flat_map(|row| row.members.iter().cloned())
                    .collect();
                super::macos_notify::retain_pending(app, &live_ids);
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
                                &row.title,
                                &row.body,
                                &row.question,
                                &row.agent,
                                row.session.as_deref(),
                                row.project.as_deref(),
                                row.host.as_deref(),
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
                    notify_desktop(app, &list, id, delivery == Delivery::Quiet);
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
    fn style_controls_size_independently_of_the_number_of_messages() {
        for rows in [1, 2, 8] {
            assert_eq!(mini_size(InboxMiniStyle::Card, rows, 390.), (304., 88.));
            assert_eq!(mini_size(InboxMiniStyle::Line, rows, 1024.), (270., 46.));
        }
        assert_eq!(mini_size(InboxMiniStyle::List, 1, 1024.), (322., 110.));
        assert_eq!(mini_size(InboxMiniStyle::List, 5, 390.), (322., 176.));
        assert_eq!(mini_size(InboxMiniStyle::List, 5, 1024.), (322., 242.));
    }
}
