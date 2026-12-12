//! The workspace and its compact notification share one Popup Host and one request ledger.
use super::popup_inbox::Inbox;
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
    requested: AtomicBool,
    placed: Mutex<Option<PhysicalPosition<i32>>>,
}

fn position_file() -> std::path::PathBuf {
    crate::paths::state_dir().join("inbox-mini.json")
}

fn position(app: &AppHandle) -> Option<PhysicalPosition<i32>> {
    if let Some(mini) = app.get_webview_window(LABEL) {
        let current = mini.outer_position().ok()?;
        let state = app.state::<Mini>();
        let mut placed = state.placed.lock().unwrap();
        if placed.is_none() {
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

#[derive(Deserialize, Serialize, Clone)]
pub struct List {
    pending: usize,
    notes: usize,
    rows: Vec<Row>,
    // The WebView can subscribe after its first event. Consume each flight only once.
    #[serde(default)]
    arrivals: Vec<String>,
}

#[derive(Deserialize, Serialize, Clone)]
struct Row {
    id: String,
    members: Vec<String>,
    title: String,
    badge: String,
    kind: String,
    session: Option<String>,
    project: Option<String>,
    host: Option<String>,
    draft: bool,
    unread: bool,
    droppable: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    Read,
    Present,
    Update {
        list: List,
        arrival: Option<String>,
        foreground: bool,
    },
    Reveal,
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

fn hide(app: &AppHandle) {
    let state = app.state::<Mini>();
    state.requested.store(false, Ordering::SeqCst);
    if let Some(list) = state.list.lock().unwrap().as_mut() {
        list.arrivals.clear();
    }
    if let Some(mini) = app.get_webview_window(LABEL) {
        let _ = position(app);
        let _ = mini.hide();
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
    *app.state::<Mini>().list.lock().unwrap() = None;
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
fn notify_desktop(app: &AppHandle, list: &List, arrival: &str) {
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
        let result = tokio::process::Command::new("notify-send")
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

// Show only after Vue has rendered the clickable rows, including on a cold WebView.
fn display(app: &AppHandle, mini: &WebviewWindow) -> tauri::Result<()> {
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
    let previous = position(app);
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
        let width = (322. * scale)
            .round()
            .min((work.size.width as i32 - margin * 2).max(1) as f64) as i32;
        let count = rows.min(if work.size.width as f64 / scale < 620. {
            2
        } else {
            3
        });
        let height = ((44. + 66. * count as f64) * scale)
            .round()
            .min(work.size.height as f64) as i32;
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
        if previous != Some(target) || !mini.is_visible()? {
            #[cfg(target_os = "linux")]
            if super::popup_preview::can_position(&mini.as_ref().window()) {
                mini.set_position(target)?;
            }
            #[cfg(not(target_os = "linux"))]
            mini.set_position(target)?;
            *app.state::<Mini>().placed.lock().unwrap() = Some(target);
        }
    }
    if !mini.is_visible()? && state.requested.load(Ordering::SeqCst) {
        mini.show()?;
    }
    Ok(())
}

fn open(app: &AppHandle, main: &WebviewWindow, inbox: &Inbox) -> tauri::Result<()> {
    hide(app);
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Regular)?;
    main.set_always_on_top(false)?;
    if main.is_minimized()? {
        main.unminimize()?;
    }
    if !main.is_visible()? {
        main.show()?;
    }
    main.set_focus()?;
    let _ = inbox.send(ClientMsg::FocusRequest {
        request_id: String::new(),
    });
    Ok(())
}

#[tauri::command]
pub async fn popup_workspace(
    window: WebviewWindow,
    action: Action,
) -> Result<Option<List>, String> {
    let app = window.app_handle();
    let inbox = app.state::<Inbox>();
    if !inbox.persistent() {
        return Ok(None);
    }
    let main = app.get_webview_window("popup").ok_or("inbox unavailable")?;
    let mini = app.state::<Mini>();
    let result = match action {
        Action::Read => {
            let mut current = mini.list.lock().unwrap();
            let snapshot = current.clone();
            if let Some(list) = current.as_mut() {
                list.arrivals.clear();
            }
            return Ok(snapshot);
        }
        Action::Present if window.label() == LABEL => display(app, &window),
        Action::Present => return Err("Expected the notification window".to_owned()),
        Action::Select { id } => {
            if id.is_empty() || inbox.request(&id).is_ok() {
                inbox.request_focus(app, id);
            }
            Ok(())
        }
        Action::Hide => {
            hide(app);
            Ok(())
        }
        Action::Foreground => {
            if main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(true) {
                hide(app);
            }
            Ok(())
        }
        Action::Reveal => open(app, &main, &inbox),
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
                });
            }
            if mini {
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
            request_list(app).and_then(|()| main.hide())
        }
        Action::Update {
            mut list,
            arrival,
            foreground,
        } => {
            if list.rows.is_empty() || !inbox.pending() {
                clear(app);
                return Ok(None);
            }
            #[cfg(target_os = "macos")]
            let _ = main.set_badge_count(Some((list.pending + list.notes) as i64));
            let background = !foreground
                || !main.is_visible().unwrap_or(false)
                || main.is_minimized().unwrap_or(false);
            if arrival.is_some() {
                inbox.notify_arrival(&main);
            }
            let visible = mini.requested.load(Ordering::SeqCst);
            #[cfg(target_os = "linux")]
            if background
                && !visible
                && !super::popup_preview::can_position(&main.as_ref().window())
            {
                if let Some(id) = arrival.as_ref() {
                    notify_desktop(app, &list, id);
                }
                *mini.list.lock().unwrap() = Some(list);
                return Ok(None);
            }
            let show = background && arrival.is_some();
            {
                let mut current = mini.list.lock().unwrap();
                if let Some(previous) = current.take() {
                    list.arrivals = previous.arrivals;
                }
                if show {
                    list.arrivals.extend(arrival);
                }
                *current = Some(list);
            }
            if show || visible {
                request_list(app)
            } else {
                Ok(())
            }
        }
    };
    result.map_err(|err| err.to_string())?;
    Ok(None)
}
