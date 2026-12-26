//! Native geometry owner for the fixed right-side attachment panel, in the Popup and in the
//! History window. Each window has its own [`Controller`]; the rules are the same, only the
//! minimum main width, the size memory and the liveness check differ (see [`Policy`]).
use super::attachment_owner::HISTORY;
use super::popup_preview_geometry::{self as geometry, Rect, Side, DIVIDER};
use super::popup_size::{self, AuxWindow};
use serde::Serialize;
use std::sync::Mutex;
use tauri::{Emitter, Manager, PhysicalPosition, PhysicalSize, Window};

/// The History window's controller. A newtype, so it can sit beside the Popup's in managed state.
#[derive(Default)]
pub struct HistoryController(Mutex<Controller>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SizeStore {
    Popup,
    History,
}

/// The window-specific part of the layout rules.
struct Policy {
    /// Event that carries published layouts. Windows must not hear each other's layouts: a layout
    /// has no owner id, and revisions are per controller.
    event: &'static str,
    /// Smallest main region while the preview is a durable right-hand pane: the Popup's answer
    /// form, or the whole history UI.
    minimum: (f64, f64),
    store: SizeStore,
}
const POPUP_POLICY: Policy = Policy {
    event: "popup-preview-layout",
    minimum: (popup_size::MIN_WIDTH, popup_size::MIN_HEIGHT),
    store: SizeStore::Popup,
};
const HISTORY_POLICY: Policy = Policy {
    event: "history-preview-layout",
    minimum: AuxWindow::History.min_size(),
    store: SizeStore::History,
};
/// A readable preview (320) plus the divider.
const MIN_PANE: f64 = 320.0 + DIVIDER;

fn is_history(window: &Window) -> bool {
    window.label() == HISTORY
}
fn policy(window: &Window) -> &'static Policy {
    if is_history(window) {
        &HISTORY_POLICY
    } else {
        &POPUP_POLICY
    }
}
fn controller(window: &Window) -> &Mutex<Controller> {
    if is_history(window) {
        &window.state::<HistoryController>().inner().0
    } else {
        window.state::<Mutex<Controller>>().inner()
    }
}
/// Only the Popup window is laid out by the Inbox; the History window never is, even when the
/// process hosts an Inbox as well.
pub fn uses_inbox(window: &Window) -> bool {
    window.label() == super::attachment_owner::POPUP
        && window
            .app_handle()
            .try_state::<super::popup_inbox::Inbox>()
            .is_some()
}
/// Whether the window can still host a preview: the Popup until its request is done, the
/// History window until it is closed.
fn alive(window: &Window) -> bool {
    if is_history(window) {
        window.app_handle().get_webview_window(HISTORY).is_some()
    } else {
        window
            .app_handle()
            .try_state::<super::GuiBridge>()
            .is_some_and(|b| !b.is_done())
    }
}
/// A settling layout stops when its window has been finished with.
fn abandoned(window: &Window) -> bool {
    if is_history(window) {
        window.app_handle().get_webview_window(HISTORY).is_none()
    } else {
        window
            .app_handle()
            .try_state::<super::GuiBridge>()
            .is_some_and(|b| b.is_done())
    }
}
/// Forget the closed History window's layout; the next one starts from nothing.
pub fn reset_history(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<HistoryController>() {
        if let Ok(mut c) = state.0.lock() {
            *c = Controller::default();
        }
    }
}
/// A durable split needs room for the minimum main region beside a readable preview.
fn can_split(inner_width: f64, min_main: f64) -> bool {
    inner_width >= min_main + MIN_PANE
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    pub revision: u64,
    pub side: Side,
    pub main_width: f64,
    pub main_height: f64,
}
pub struct SizeProjection {
    pub main: (u32, u32),
    pub preview: Option<f64>,
}
#[derive(Default)]
pub struct Controller {
    pub(super) inbox: super::popup_inbox_geometry::Geometry,
    side: Side,
    main: (f64, f64),
    preferred_preview: Option<f64>,
    remember_size_on_open: Option<bool>,
    preview_baseline: Option<Target>,
    inside_fraction: Option<f64>,
    special_width: Option<f64>,
    origin: Option<Target>,
    user_moved: bool,
    native_width_changed: bool,
    pending: bool,
    intent_version: u64,
    revision: u64,
    published: Option<Layout>,
    normal: Option<Target>,
    restore_on_normal: Option<Target>,
    prepared: Option<Preparation>,
}
struct Native {
    outer: Rect,
    inner: (f64, f64),
    /// Native logical units used by Tao positions and monitor work areas.
    native_scale: f64,
    /// WebKit CSS pixels per native logical unit. These differ for fractional Linux DPI.
    page_scale: f64,
    positioning: bool,
    special: bool,
}
#[derive(Clone, Copy)]
struct Target {
    outer: Rect,
    inner: (f64, f64),
    native_scale: f64,
    page_scale: f64,
    positioning: bool,
}
struct Preparation {
    frame: Target,
    version: u64,
    open: bool,
    owner_side: Side,
}
impl Target {
    fn from_native(n: &Native) -> Self {
        Self {
            outer: n.outer,
            inner: (
                n.inner.0 * n.page_scale * n.native_scale,
                n.inner.1 * n.page_scale * n.native_scale,
            ),
            native_scale: n.native_scale,
            page_scale: n.page_scale,
            positioning: n.positioning,
        }
    }
    fn factor(self, native_scale: f64, page_scale: f64) -> f64 {
        #[cfg(target_os = "macos")]
        {
            let _ = page_scale;
            native_scale / self.native_scale
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (native_scale, page_scale);
            1.0
        }
    }
    fn position_matches(self, actual: &Native) -> bool {
        let factor = self.factor(actual.native_scale, actual.page_scale);
        !self.positioning
            || ((actual.outer.x - self.outer.x * factor).abs() <= 2.0
                && (actual.outer.y - self.outer.y * factor).abs() <= 2.0)
    }
    fn size_matches(self, actual: &Native) -> bool {
        let factor = self.factor(actual.native_scale, actual.page_scale);
        (actual.inner.0 * actual.page_scale * actual.native_scale - self.inner.0 * factor).abs()
            <= 2.0
            && (actual.inner.1 * actual.page_scale * actual.native_scale - self.inner.1 * factor)
                .abs()
                <= 2.0
    }
    fn matches(self, actual: &Native) -> bool {
        self.position_matches(actual) && self.size_matches(actual)
    }
    fn apply(self, window: &Window) -> Result<(), String> {
        let native_scale = window.scale_factor().map_err(|e| e.to_string())?;
        let page_scale = page_scale(window);
        let factor = self.factor(native_scale, page_scale);
        let width = self.inner.0 * factor / native_scale;
        let height = self.inner.1 * factor / native_scale;
        if !valid_css_size(width, height) {
            return Err("preview geometry has an invalid page scale".into());
        }
        #[cfg(target_os = "macos")]
        {
            window
                .set_size(PhysicalSize::new(
                    (self.inner.0 * factor).round().max(1.0) as u32,
                    (self.inner.1 * factor).round().max(1.0) as u32,
                ))
                .map_err(|e| e.to_string())?;
            if self.positioning {
                window
                    .set_position(PhysicalPosition::new(
                        (self.outer.x * factor).round() as i32,
                        (self.outer.y * factor).round() as i32,
                    ))
                    .map_err(|e| e.to_string())?;
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (factor, page_scale);
            window
                .set_size(tauri::LogicalSize::new(width, height))
                .map_err(|e| e.to_string())?;
            if self.positioning {
                window
                    .set_position(PhysicalPosition::new(
                        self.outer.x.round() as i32,
                        self.outer.y.round() as i32,
                    ))
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}
pub fn request(window: &Window, request_id: &str) -> Result<crate::models::AskRequest, String> {
    assigned_request(window, request_id, true)
}
pub fn assigned_request(
    window: &Window,
    request_id: &str,
    require_presented: bool,
) -> Result<crate::models::AskRequest, String> {
    if window.label() != "popup" {
        return Err("attachment preview requires a Popup".into());
    }
    let app = window.app_handle();
    if let Some(inbox) = app.try_state::<super::popup_inbox::Inbox>() {
        if require_presented && !inbox.active(request_id) {
            return Err("Popup request is not active".into());
        }
        return inbox
            .request(request_id)?
            .interaction
            .ask()
            .cloned()
            .ok_or("attachment preview requires a question".into());
    }
    let bridge = app
        .try_state::<super::GuiBridge>()
        .ok_or("Popup is not assigned")?;
    if bridge.is_done()
        || (require_presented && !bridge.presented.load(std::sync::atomic::Ordering::SeqCst))
    {
        return Err("Popup is not active".into());
    }
    let request = if let Some(warm) = app.try_state::<super::WarmPopup>() {
        warm.show
            .lock()
            .map_err(|_| "Popup unavailable")?
            .as_ref()
            .and_then(|show| show.interaction.ask())
            .cloned()
    } else {
        app.state::<super::AppState>().interaction.ask().cloned()
    }
    .ok_or("attachment preview requires a question")?;
    if request.id != request_id {
        return Err("Popup request changed".into());
    }
    Ok(request)
}

/// Session identity of an assigned Popup interaction (Ask, Note, or Confirm), used by inline
/// session history and popup-scoped historical attachment preview authorization.
#[derive(Debug, Clone)]
pub struct PopupSessionTarget {
    pub agent_kind: Option<String>,
    pub agent_session_id: Option<String>,
    pub mcp_instance_id: Option<String>,
    pub project: String,
    pub is_remote: bool,
}

impl PopupSessionTarget {
    fn from_show(show: &crate::ipc::ShowPayload) -> Self {
        Self {
            agent_kind: show.agent_kind.clone(),
            agent_session_id: show.agent_session_id.clone(),
            mcp_instance_id: show.mcp_instance_id.clone(),
            project: show.project.clone(),
            is_remote: show.remote_ref().is_some(),
        }
    }

    pub fn matches_history_entry(&self, entry: &crate::history::HistoryEntry) -> bool {
        if self.is_remote || !crate::history::is_own(entry) {
            return false;
        }
        if let (Some(kind), Some(sid)) = (
            self.agent_kind
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            self.agent_session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            return entry.agent_kind.as_deref() == Some(kind)
                && entry.agent_session_id.as_deref() == Some(sid);
        }
        if let Some(mcp_id) = self
            .mcp_instance_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return !self.project.is_empty()
                && entry.mcp_instance_id.as_deref() == Some(mcp_id)
                && entry.project == self.project;
        }
        false
    }
}

pub fn assigned_session_target(
    window: &Window,
    request_id: &str,
    require_presented: bool,
) -> Result<PopupSessionTarget, String> {
    if window.label() != "popup" {
        return Err("session history requires a Popup".into());
    }
    let app = window.app_handle();
    if let Some(inbox) = app.try_state::<super::popup_inbox::Inbox>() {
        if require_presented && !inbox.active(request_id) {
            return Err("Popup request is not active".into());
        }
        return Ok(PopupSessionTarget::from_show(&inbox.request(request_id)?));
    }
    let bridge = app
        .try_state::<super::GuiBridge>()
        .ok_or("Popup is not assigned")?;
    if bridge.is_done()
        || (require_presented && !bridge.presented.load(std::sync::atomic::Ordering::SeqCst))
    {
        return Err("Popup is not active".into());
    }
    if let Some(warm) = app.try_state::<super::WarmPopup>() {
        let show = warm
            .show
            .lock()
            .map_err(|_| "Popup unavailable")?
            .clone()
            .ok_or("Popup is not assigned")?;
        if show.request_id != request_id {
            return Err("Popup request changed".into());
        }
        return Ok(PopupSessionTarget::from_show(&show));
    }
    let app_state = app.state::<super::AppState>();
    let current_id = app_state
        .interaction
        .ask()
        .map(|a| a.id.as_str())
        .or_else(|| app_state.interaction.confirm().map(|c| c.id.as_str()))
        .ok_or("Popup is not assigned")?;
    if current_id != request_id {
        return Err("Popup request changed".into());
    }
    Ok(PopupSessionTarget {
        agent_kind: app_state.agent_kind.clone(),
        agent_session_id: app_state.agent_session_id.clone(),
        mcp_instance_id: app_state.mcp_instance_id.clone(),
        project: app_state.project.clone(),
        is_remote: false,
    })
}

fn sample(window: &Window) -> Result<Native, String> {
    let inner = window.inner_size().map_err(|e| e.to_string())?;
    let outer = window.outer_size().map_err(|e| e.to_string())?;
    let position = window.outer_position().ok();
    let native_scale = window.scale_factor().map_err(|e| e.to_string())?;
    let page_scale = page_scale(window);
    if !valid_css_size(inner.width as f64, inner.height as f64)
        || !page_scale.is_finite()
        || page_scale <= 0.0
    {
        return Err("Popup window has an invalid page scale".into());
    }
    Ok(Native {
        outer: Rect {
            x: position.map_or(0.0, |p| p.x as f64),
            y: position.map_or(0.0, |p| p.y as f64),
            width: outer.width as f64,
            height: outer.height as f64,
        },
        inner: (
            inner.width as f64 / native_scale / page_scale,
            inner.height as f64 / native_scale / page_scale,
        ),
        native_scale,
        page_scale,
        positioning: position.is_some() && can_position(window),
        special: window.is_maximized().unwrap_or(true) || window.is_fullscreen().unwrap_or(true),
    })
}
#[cfg(target_os = "linux")]
pub(super) fn page_scale(window: &Window) -> f64 {
    super::linux_dpi::page_scale(window).get()
}
#[cfg(not(target_os = "linux"))]
pub(super) fn page_scale(_: &Window) -> f64 {
    1.0
}
fn valid_css_size(width: f64, height: f64) -> bool {
    width.is_finite()
        && height.is_finite()
        && width > 0.0
        && height > 0.0
        && width <= u32::MAX as f64
        && height <= u32::MAX as f64
}
#[cfg(not(target_os = "linux"))]
fn can_position(_: &Window) -> bool {
    true
}
#[cfg(target_os = "linux")]
pub(super) fn can_position(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    window
        .window_handle()
        .is_ok_and(|h| !matches!(h.as_raw(), RawWindowHandle::Wayland(_)))
}
fn work_for(window: &Window, main: Rect, page_scale: f64) -> Option<Rect> {
    #[cfg(target_os = "macos")]
    let native_scale = window.scale_factor().ok()?;
    window
        .available_monitors()
        .ok()?
        .into_iter()
        .map(|m| {
            let work = m.work_area();
            #[cfg(target_os = "macos")]
            let factor = {
                let _ = page_scale;
                native_scale / m.scale_factor()
            };
            #[cfg(not(target_os = "macos"))]
            let factor = {
                let _ = (page_scale, m.scale_factor());
                1.0
            };
            Rect {
                x: work.position.x as f64 * factor,
                y: work.position.y as f64 * factor,
                width: work.size.width as f64 * factor,
                height: work.size.height as f64 * factor,
            }
        })
        .max_by(|a, b| main.intersection(*a).total_cmp(&main.intersection(*b)))
}
impl Controller {
    fn layout(&self, n: &Native) -> Layout {
        if self.pending {
            return self.published.clone().unwrap_or(Layout {
                revision: self.revision,
                side: Side::Closed,
                main_width: n.inner.0,
                main_height: n.inner.1,
            });
        }
        let side = if n.special && self.side != Side::Closed {
            Side::Inside
        } else {
            self.side
        };
        let width = if side == Side::Closed {
            n.inner.0
        } else {
            geometry::inside_main_width(
                n.inner.0,
                self.special_width
                    .filter(|_| n.special)
                    .unwrap_or(self.main.0),
                if side == Side::Inside {
                    self.inside_fraction
                } else {
                    None
                },
            )
        };
        Layout {
            revision: self.revision,
            side,
            main_width: width,
            main_height: n.inner.1,
        }
    }
    fn publish(&mut self, window: &Window, n: &Native) -> Layout {
        self.publish_with(window, n, true)
    }
    fn publish_with(&mut self, window: &Window, n: &Native, update_normal: bool) -> Layout {
        if !n.special && update_normal {
            self.normal = Some(Target::from_native(n));
        }
        self.revision += 1;
        let layout = self.layout(n);
        self.published = Some(layout.clone());
        let _ = window.emit(policy(window).event, &layout);
        layout
    }
    fn project(&mut self, n: &Native) {
        self.project_resize(n, true);
    }
    fn project_resize(&mut self, n: &Native, user_resize: bool) {
        if self.side == Side::Closed || n.special {
            return;
        }
        if user_resize {
            self.main.1 = n.inner.1;
        }
        self.special_width = None;
        self.native_width_changed =
            (n.inner.0 - self.main.0).abs() > 1.0 / (n.page_scale * n.native_scale);
        if n.inner.0 < self.main.0 + MIN_PANE || !n.positioning {
            self.side = Side::Inside;
        } else if self.inside_fraction.is_none() {
            self.side = Side::Right;
        }
    }
    fn notice_move(&mut self, n: &Native) {
        if self.side != Side::Closed
            && !n.special
            && self.normal.is_some_and(|old| !old.position_matches(n))
        {
            self.user_moved = true;
        }
    }
    fn open_preview_width(&mut self, remember_size: bool, load: impl FnOnce() -> f64) {
        if !remember_size || self.remember_size_on_open != Some(remember_size) {
            self.preferred_preview = None;
            self.remember_size_on_open = Some(remember_size);
        }
        self.preferred_preview.get_or_insert_with(load);
    }

    fn remember_preview(
        &mut self,
        n: &Native,
        work_constrained: bool,
        user_resize: bool,
    ) -> Option<f64> {
        if self.pending {
            return None;
        }
        let current = Target::from_native(n);
        let Some(previous) = self.preview_baseline.filter(|previous| {
            user_resize
                && self.side == Side::Right
                && !n.special
                && !work_constrained
                && (previous.native_scale - n.native_scale).abs() <= f64::EPSILON
                && (previous.page_scale - n.page_scale).abs() <= f64::EPSILON
        }) else {
            self.preview_baseline = Some(current);
            return None;
        };
        // Keep the last accepted width so small consecutive edge drags accumulate.
        if (previous.inner.0 - current.inner.0).abs() <= 2.0 {
            return None;
        }
        let width = n.inner.0 - self.main.0 - DIVIDER;
        if width < 320.0 || !width.is_finite() {
            return None;
        }
        self.preview_baseline = Some(current);
        self.preferred_preview = Some(width);
        Some(width)
    }
    fn close_target(&self, n: &Native) -> Target {
        let mut target = Target::from_native(n);
        target.inner = (
            self.main.0 * n.page_scale * n.native_scale,
            self.main.1 * n.page_scale * n.native_scale,
        );
        target.outer.width += target.inner.0 - n.inner.0 * n.page_scale * n.native_scale;
        target.outer.height += target.inner.1 - n.inner.1 * n.page_scale * n.native_scale;
        if !self.user_moved {
            if let Some(origin) = self.origin {
                let factor = origin.factor(n.native_scale, n.page_scale);
                target.outer.x = origin.outer.x * factor;
                target.outer.y = origin.outer.y * factor;
            }
        }
        target
    }
}
pub fn change(
    window: &Window,
    open: bool,
    main_extent: Option<f64>,
    version: u64,
    finished: bool,
) -> Result<Layout, String> {
    if main_extent.is_none() {
        let n = sample(window)?;
        let state = controller(window);
        let mut c = state.lock().map_err(|_| "preview layout unavailable")?;
        let prepared = c.prepared.take().ok_or("preview geometry changed")?;
        if prepared.version != version
            || prepared.open != open
            || prepared.owner_side != c.side
            || !prepared.frame.matches(&n)
        {
            return Err("preview geometry changed".into());
        }
    }
    change_impl(window, open, main_extent, version, finished)
}
/// Freeze the visible main region before native setters enqueue their work.
pub fn prepare(window: &Window, open: bool, version: u64) -> Result<Layout, String> {
    let n = sample(window)?;
    let state = controller(window);
    let mut c = state.lock().map_err(|_| "preview layout unavailable")?;
    if c.pending || version < c.intent_version {
        return Err("preview geometry changed".into());
    }
    let mut layout = c.layout(&n);
    if open && c.side == Side::Closed {
        layout.side = Side::Right;
    }
    c.prepared = Some(Preparation {
        frame: Target::from_native(&n),
        version,
        open,
        owner_side: c.side,
    });
    Ok(layout)
}
pub async fn wait_idle(window: &Window) -> Result<(), String> {
    if uses_inbox(window) {
        return super::popup_inbox_geometry::wait_idle(window).await;
    }
    loop {
        if !alive(window) {
            return Err(if is_history(window) {
                "History window is closed"
            } else {
                "Popup is no longer active"
            }
            .into());
        }
        if !controller(window)
            .lock()
            .map_err(|_| "preview layout unavailable")?
            .pending
        {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}
pub fn published(window: &Window) -> Option<Layout> {
    if uses_inbox(window) {
        return super::popup_inbox_geometry::published(window);
    }
    controller(window).lock().ok()?.published.clone()
}
fn change_impl(
    window: &Window,
    open: bool,
    main_extent: Option<f64>,
    version: u64,
    finished: bool,
) -> Result<Layout, String> {
    let n = sample(window)?;
    let state = controller(window);
    let rules = policy(window);
    let mut c = state.lock().map_err(|_| "preview layout unavailable")?;
    if version < c.intent_version {
        return Ok(c.layout(&n));
    }
    if c.pending {
        return Err("preview layout is still changing".into());
    }
    c.intent_version = version;
    let was_open = c.side != Side::Closed;
    if main_extent.is_some_and(|extent| !extent.is_finite() || !open || !was_open) {
        return Err("Preview resize is unavailable".into());
    }
    if open == was_open && main_extent.is_none() {
        return Ok(c.layout(&n));
    }
    if !was_open {
        c.preview_baseline = Some(Target::from_native(&n));
        let config = crate::config::AppConfig::load_without_secrets()
            .channels
            .popup;
        c.open_preview_width(config.remember_size, || {
            if rules.store == SizeStore::History {
                popup_size::restored_history_preview_width_live(&config)
            } else {
                popup_size::restored_preview_width_live(&config)
            }
        });
        c.main = if n.special {
            c.normal
                .map(|frame| {
                    (
                        frame.inner.0 / frame.native_scale / frame.page_scale,
                        frame.inner.1 / frame.native_scale / frame.page_scale,
                    )
                })
                .unwrap_or_else(|| {
                    if rules.store == SizeStore::History {
                        popup_size::restored_aux_size_live(AuxWindow::History, &config)
                    } else {
                        popup_size::restored_size_live(&config)
                    }
                })
        } else {
            n.inner
        };
        c.origin = if n.special {
            c.normal
        } else {
            Some(Target::from_native(&n))
        };
        c.user_moved = false;
        c.native_width_changed = false;
        c.inside_fraction = None;
        c.special_width = n.special.then_some(n.inner.0);
    }
    if let Some(extent) = main_extent.filter(|n| n.is_finite()) {
        let durable = c.side == Side::Right && !n.special && can_split(n.inner.0, rules.minimum.0);
        if durable {
            c.main.0 = extent.clamp(rules.minimum.0, n.inner.0 - MIN_PANE);
            c.preferred_preview = Some(n.inner.0 - c.main.0 - DIVIDER);
        } else {
            c.inside_fraction = Some(extent / (n.inner.0 - DIVIDER).max(1.0));
        }
        c.project(&n);
        let layout = c.publish(window, &n);
        let main = c.main;
        let preview = c.preferred_preview;
        let rounding =
            popup_size::min_rounding_scale(n.native_scale, n.page_scale, cfg!(target_os = "linux"))
                .unwrap_or(1.0);
        drop(c);
        remember_baseline(window, main);
        if durable && finished {
            if let Some(normalized) =
                popup_size::normalize_size_at_min(main, rules.minimum, rounding)
            {
                match rules.store {
                    SizeStore::Popup => save_dimensions(normalized, preview),
                    SizeStore::History => {
                        let _ = popup_size::save_aux_geometry_now(
                            AuxWindow::History,
                            Some(normalized),
                            preview,
                        );
                    }
                }
            }
        }
        return Ok(layout);
    }
    if n.special {
        if !open && c.native_width_changed {
            c.restore_on_normal = c.normal.map(|frame| {
                let normal = Native {
                    outer: frame.outer,
                    inner: (
                        frame.inner.0 / frame.native_scale / frame.page_scale,
                        frame.inner.1 / frame.native_scale / frame.page_scale,
                    ),
                    native_scale: frame.native_scale,
                    page_scale: frame.page_scale,
                    positioning: frame.positioning,
                    special: false,
                };
                c.close_target(&normal)
            });
        }
        c.side = if open { Side::Inside } else { Side::Closed };
        return Ok(c.publish(window, &n));
    }
    c.notice_move(&n);
    let fallback = if open {
        Target::from_native(&n)
    } else {
        c.close_target(&n)
    };
    let target = if open && n.positioning {
        let decoration = (
            n.outer.width - n.inner.0 * n.page_scale * n.native_scale,
            n.outer.height - n.inner.1 * n.page_scale * n.native_scale,
        );
        let main = Rect {
            width: c.main.0 * n.page_scale * n.native_scale + decoration.0,
            height: c.main.1 * n.page_scale * n.native_scale + decoration.1,
            ..n.outer
        };
        let (side, outer) =
            work_for(window, main, n.page_scale).map_or((Side::Inside, n.outer), |work| {
                geometry::place_right(
                    main,
                    work,
                    n.page_scale * n.native_scale,
                    c.preferred_preview.unwrap_or(700.0),
                )
            });
        c.side = side;
        Target {
            outer,
            inner: (outer.width - decoration.0, outer.height - decoration.1),
            native_scale: n.native_scale,
            page_scale: n.page_scale,
            positioning: true,
        }
    } else {
        c.side = if open { Side::Inside } else { Side::Closed };
        fallback
    };
    c.pending = true;
    let layout = c.layout(&n);
    drop(c);
    if target.apply(window).is_err() {
        state.lock().unwrap().side = if open { Side::Inside } else { Side::Closed };
        let _ = fallback.apply(window);
        settle(window, fallback, None, version);
    } else {
        settle(window, target, open.then_some(fallback), version);
    }
    Ok(layout)
}
// A successful setter is not an acknowledgement on macOS. Publish only after the frame settles.
fn settle(window: &Window, initial: Target, rollback: Option<Target>, version: u64) {
    let window = window.clone();
    tauri::async_runtime::spawn(async move {
        let mut target = initial;
        let mut fallback = rollback;
        let mut attempts = 0;
        let mut interrupted = false;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            let w = window.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            if window
                .app_handle()
                .run_on_main_thread(move || {
                    let mut c = controller(&w).lock().unwrap();
                    if c.intent_version != version || !c.pending || abandoned(&w) {
                        let _ = tx.send((false, false, None));
                        return;
                    }
                    let Ok(n) = sample(&w) else {
                        c.pending = false;
                        let _ = tx.send((false, false, None));
                        return;
                    };
                    // This closure runs on the main thread, as the press check needs. A press on this
                    // window means the user took the frame from us; where the platform can tell, a
                    // button held elsewhere does not.
                    if super::popup_gesture::pressed_on(&w) {
                        let _ = tx.send((true, true, None));
                        return;
                    }
                    if target.matches(&n) || interrupted || (attempts >= 20 && fallback.is_none()) {
                        c.pending = false;
                        if interrupted && !target.position_matches(&n) {
                            c.user_moved = true;
                        }
                        c.project(&n);
                        c.preview_baseline = Some(Target::from_native(&n));
                        remember_baseline(
                            &w,
                            if c.side == Side::Closed {
                                n.inner
                            } else {
                                c.main
                            },
                        );
                        c.publish(&w, &n);
                        let _ = tx.send((false, false, None));
                    } else if attempts >= 20 {
                        let backup = fallback.unwrap();
                        c.side = Side::Inside;
                        drop(c);
                        let _ = backup.apply(&w);
                        let _ = tx.send((true, false, Some(backup)));
                    } else {
                        let _ = tx.send((true, false, None));
                    }
                })
                .is_err()
            {
                break;
            }
            let Ok((again, held, backup)) = rx.await else {
                break;
            };
            if !again {
                break;
            }
            if held {
                interrupted = true;
            } else {
                attempts += 1;
            }
            if let Some(backup) = backup {
                target = backup;
                fallback = None;
                attempts = 0;
            }
        }
    });
}
fn remember_baseline(window: &Window, main: (f64, f64)) {
    if is_history(window) {
        window
            .state::<Mutex<popup_size::AuxSizeMemories>>()
            .lock()
            .unwrap()
            .restoring(AuxWindow::History, main);
    } else {
        window
            .state::<Mutex<popup_size::SizeMemory>>()
            .lock()
            .unwrap()
            .restoring(main);
    }
}

pub(super) fn save_dimensions(main: (f64, f64), preview: Option<f64>) {
    if main.0 < POPUP_POLICY.minimum.0 || main.1 < POPUP_POLICY.minimum.1 {
        return;
    }
    // Persist immediately into `state/uistate.json` before the layout command returns, including
    // when the user submits right after finishing a divider drag, without touching `config.json`.
    let _ =
        super::popup_size::save_remembered_geometry_now(super::popup_size::PopupGeometryPatch {
            width: Some(main.0),
            height: Some(main.1),
            preview_width: preview,
            sidebar_width: None,
        });
}
// AppKit reports intermediate Zoom and fullscreen frames before the final window state.
#[cfg(target_os = "macos")]
pub(super) fn is_live_resize(window: &Window) -> bool {
    window.ns_window().ok().is_some_and(|pointer| unsafe {
        use objc2::{msg_send, runtime::AnyObject};
        let native = pointer as *mut AnyObject;
        let live: bool = msg_send![native, inLiveResize];
        live
    })
}

#[cfg(not(target_os = "macos"))]
pub(super) fn is_live_resize(_: &Window) -> bool {
    true
}

pub fn resized(window: &Window, event: PhysicalSize<u32>) -> Option<SizeProjection> {
    if uses_inbox(window) {
        return super::popup_inbox_geometry::resized(window, event);
    }
    let n = sample(window).ok()?;
    if window.inner_size().ok()? != event {
        return None;
    }
    let state = controller(window);
    let mut c = state.lock().ok()?;
    if c.pending {
        return None;
    }
    if n.special {
        c.preview_baseline = Some(Target::from_native(&n));
        c.publish(window, &n);
        return None;
    }
    if let Some(target) = c.restore_on_normal.take() {
        c.pending = true;
        let version = c.intent_version;
        drop(c);
        let w = window.clone();
        let _ = window.app_handle().run_on_main_thread(move || {
            let _ = target.apply(&w);
            settle(&w, target, None, version);
        });
        return None;
    }
    let user_resize = is_live_resize(window);
    c.notice_move(&n);
    if c.side == Side::Closed {
        if user_resize || c.normal.is_none() {
            c.normal = Some(Target::from_native(&n));
        }
        c.preview_baseline = Some(Target::from_native(&n));
        return Some(SizeProjection {
            main: (event.width, event.height),
            preview: None,
        });
    }
    c.project_resize(&n, user_resize);
    // A monitor/work-area restriction is temporary, just like an opening transaction.
    let constrained = work_for(window, n.outer, n.page_scale).is_some_and(|work| {
        let decoration = n.outer.width - n.inner.0 * n.page_scale * n.native_scale;
        let wanted = (c.main.0 + c.preferred_preview.unwrap_or(700.0) + DIVIDER)
            * n.page_scale
            * n.native_scale
            + decoration;
        wanted > work.width + 2.0 && n.outer.width >= work.width - 2.0
    });
    let preview = c.remember_preview(&n, constrained, user_resize);
    let update_normal = user_resize || c.normal.is_none();
    c.publish_with(window, &n, update_normal);
    let projected = (
        (c.main.0 * n.page_scale * n.native_scale).round() as u32,
        (c.main.1 * n.page_scale * n.native_scale).round() as u32,
    );
    Some(SizeProjection {
        main: projected,
        preview,
    })
}
pub fn moved(window: &Window) {
    if uses_inbox(window) {
        super::popup_inbox_geometry::moved(window);
        return;
    }
    let Ok(n) = sample(window) else {
        return;
    };
    let mut c = controller(window).lock().unwrap();
    if c.pending {
        return;
    }
    c.notice_move(&n);
    let update_normal = c.normal.is_none_or(|old| old.size_matches(&n));
    c.publish_with(window, &n, update_normal);
}
/// The system-wide primary button state, for the platforms whose press check cannot be narrowed to a
/// window yet (`popup_gesture::pressed_on`). macOS asks the window itself.
#[cfg(target_os = "windows")]
pub(super) fn primary_button_down(_: &Window) -> bool {
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(1) < 0 }
}
#[cfg(target_os = "linux")]
pub(super) fn primary_button_down(window: &Window) -> bool {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    #[link(name = "X11")]
    unsafe extern "C" {
        fn XQueryPointer(
            display: *mut std::ffi::c_void,
            window: std::os::raw::c_ulong,
            root: *mut std::os::raw::c_ulong,
            child: *mut std::os::raw::c_ulong,
            rx: *mut i32,
            ry: *mut i32,
            wx: *mut i32,
            wy: *mut i32,
            mask: *mut u32,
        ) -> i32;
    }
    if let (Ok(display), Ok(handle)) = (window.display_handle(), window.window_handle()) {
        if let (RawDisplayHandle::Xlib(d), RawWindowHandle::Xlib(w)) =
            (display.as_raw(), handle.as_raw())
        {
            if let Some(d) = d.display {
                let (mut root, mut child, mut rx, mut ry, mut wx, mut wy, mut mask) =
                    (0, 0, 0, 0, 0, 0, 0);
                unsafe {
                    XQueryPointer(
                        d.as_ptr(),
                        w.window,
                        &mut root,
                        &mut child,
                        &mut rx,
                        &mut ry,
                        &mut wx,
                        &mut wy,
                        &mut mask,
                    );
                }
                return mask & (1 << 8) != 0;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn native(width: f64) -> Native {
        Native {
            outer: Rect {
                x: 100.0,
                y: 100.0,
                width,
                height: 652.0,
            },
            inner: (width, 620.0),
            native_scale: 1.0,
            page_scale: 1.0,
            positioning: true,
            special: false,
        }
    }
    #[test]
    fn queued_native_resize_does_not_acknowledge_or_publish_early() {
        let target = Target::from_native(&native(1126.0));
        assert!(!target.matches(&native(560.0)));
        assert!(target.matches(&native(1126.0)));
        let c = Controller {
            side: Side::Right,
            main: (560.0, 620.0),
            pending: true,
            ..Default::default()
        };
        assert_eq!(c.layout(&native(560.0)).side, Side::Closed);
    }
    #[test]
    fn narrowing_is_temporary_and_never_replaces_the_main_preference() {
        let mut c = Controller {
            side: Side::Right,
            main: (560.0, 620.0),
            ..Default::default()
        };
        c.project(&native(1300.0));
        assert_eq!(c.main, (560.0, 620.0));
        c.project(&native(700.0));
        assert_eq!(c.side, Side::Inside);
        assert_eq!(c.main, (560.0, 620.0));
        assert_eq!(c.layout(&native(700.0)).main_width, 374.0);
        assert_eq!(c.close_target(&native(700.0)).inner.0, 560.0);
        c.project(&native(1000.0));
        assert_eq!(c.layout(&native(1000.0)).main_width, 560.0);
    }
    #[test]
    fn preview_cache_reloads_on_each_remember_size_transition() {
        let mut c = Controller::default();
        c.open_preview_width(true, || 840.);
        assert_eq!(c.preferred_preview, Some(840.));
        c.preferred_preview = Some(880.);
        c.open_preview_width(true, || panic!("unchanged preference"));
        assert_eq!(c.preferred_preview, Some(880.));
        c.open_preview_width(false, || 700.);
        assert_eq!(c.preferred_preview, Some(700.));
        c.preferred_preview = Some(850.);
        // Repeated opens while remembering is disabled always reload the default.
        c.open_preview_width(false, || 700.);
        assert_eq!(c.preferred_preview, Some(700.));
        c.preferred_preview = Some(930.);
        c.open_preview_width(true, || 840.);
        assert_eq!(c.preferred_preview, Some(840.));
    }

    #[test]
    fn non_live_zoom_frames_keep_durable_main_height_and_normal_target() {
        let normal_frame = native(1526.);
        let mut c = Controller {
            side: Side::Right,
            main: (820., 620.),
            normal: Some(Target::from_native(&normal_frame)),
            ..Default::default()
        };
        let mut zoom_frame = native(1800.);
        zoom_frame.inner.1 = 980.;
        c.project_resize(&zoom_frame, false);
        assert_eq!(c.main, (820., 620.));
        assert_eq!(c.layout(&zoom_frame).main_height, 980.);
        assert!(!c.normal.unwrap().size_matches(&zoom_frame));
    }

    #[test]
    fn slow_preview_drags_accumulate_without_remembering_zoom_frames() {
        let mut c = Controller {
            side: Side::Right,
            main: (820., 620.),
            preferred_preview: Some(700.),
            preview_baseline: Some(Target::from_native(&native(1526.))),
            ..Default::default()
        };
        for width in 1527..=1586 {
            let preview = c.remember_preview(&native(width as f64), false, true);
            assert_eq!(
                preview,
                ((width - 1526) % 3 == 0).then_some(width as f64 - 826.)
            );
        }
        assert_eq!(c.preferred_preview, Some(760.));
        assert_eq!(c.remember_preview(&native(1800.), false, false), None);
        assert_eq!(c.remember_preview(&native(1801.), false, true), None);
        assert_eq!(c.preferred_preview, Some(760.));
    }

    #[test]
    fn preview_memory_tracks_user_width_but_ignores_temporary_geometry() {
        let previous = native(1266.0);
        let mut c = Controller {
            side: Side::Right,
            main: (560.0, 620.0),
            preferred_preview: Some(700.0),
            normal: Some(Target::from_native(&previous)),
            preview_baseline: Some(Target::from_native(&previous)),
            ..Default::default()
        };
        c.pending = true;
        assert_eq!(c.remember_preview(&native(1466.0), false, true), None);
        c.pending = false;
        assert_eq!(c.remember_preview(&native(1000.0), true, true), None);
        let mut scaled = native(1466.0);
        scaled.native_scale = 2.0;
        assert_eq!(c.remember_preview(&scaled, false, true), None);
        assert_eq!(c.preferred_preview, Some(700.0));
        assert_eq!(c.remember_preview(&native(1266.0), false, true), None);
        c.normal = Some(Target::from_native(&native(1466.0)));
        assert_eq!(
            c.remember_preview(&native(1466.0), false, true),
            Some(900.0)
        );
        c.project(&native(700.0));
        assert_eq!(c.remember_preview(&native(700.0), false, true), None);
        assert_eq!(c.preferred_preview, Some(900.0));
        assert_eq!(c.close_target(&native(700.0)).inner.0, 560.0);
    }
    #[test]
    fn closing_restores_original_position_unless_the_user_moved_the_window() {
        let original = native(560.0);
        let mut expanded = native(1126.0);
        expanded.outer.x = 0.0;
        let mut c = Controller {
            side: Side::Right,
            main: original.inner,
            origin: Some(Target::from_native(&original)),
            normal: Some(Target::from_native(&expanded)),
            ..Default::default()
        };
        c.notice_move(&expanded);
        assert!(!c.user_moved);
        assert_eq!(c.close_target(&expanded).outer.x, 100.0);
        expanded.outer.x = 200.0;
        c.notice_move(&expanded);
        assert!(c.user_moved);
        assert_eq!(c.close_target(&expanded).outer.x, 200.0);
        expanded.outer.x = 0.0;
        c.notice_move(&expanded);
        assert!(c.user_moved);
    }

    #[test]
    fn history_and_popup_have_independent_size_policies() {
        // A durable split needs the minimum main region plus a readable preview.
        assert!(!can_split(745.0, POPUP_POLICY.minimum.0));
        assert!(can_split(746.0, POPUP_POLICY.minimum.0));
        assert!(!can_split(925.0, HISTORY_POLICY.minimum.0));
        assert!(can_split(926.0, HISTORY_POLICY.minimum.0));
        // Divider drags are clamped inside that range, so `clamp` can never see min > max.
        for rules in [&POPUP_POLICY, &HISTORY_POLICY] {
            let inner = rules.minimum.0 + MIN_PANE;
            assert!(can_split(inner, rules.minimum.0));
            assert!(rules.minimum.0 <= inner - MIN_PANE);
        }
        assert_eq!(POPUP_POLICY.minimum, (420., 480.));
        assert_eq!(HISTORY_POLICY.minimum, (600., 440.));
        assert_eq!(POPUP_POLICY.store, SizeStore::Popup);
        assert_eq!(HISTORY_POLICY.store, SizeStore::History);
        assert_ne!(POPUP_POLICY.event, HISTORY_POLICY.event);
        assert!(AuxWindow::History.default_size().0 >= HISTORY_POLICY.minimum.0);
    }

    #[test]
    fn history_geometry_uses_the_same_split_rules_with_its_wider_main_region() {
        // An 820-wide history UI needs 1146 to sit beside a readable preview; below that the
        // preview is temporarily inside the window.
        let mut c = Controller {
            side: Side::Right,
            main: (820.0, 600.0),
            ..Default::default()
        };
        c.project(&native(1200.0));
        assert_eq!(c.side, Side::Right);
        c.project(&native(900.0));
        assert_eq!(c.side, Side::Inside);
        // Inside, the main region keeps the share the preview leaves it (not the wanted 820).
        assert_eq!(c.layout(&native(900.0)).main_width, 574.0);
        c.project(&native(1200.0));
        assert_eq!(c.layout(&native(1200.0)).main_width, 820.0);
    }
    #[test]
    fn linux_page_scale_converts_css_geometry_without_changing_native_scale() {
        for page_scale in [1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let mut n = native(0.0);
                n.native_scale = native_scale;
                n.page_scale = page_scale;
                n.inner = (1200.0 / page_scale, 900.0 / page_scale);
                n.outer = Rect {
                    x: 100.0,
                    y: 100.0,
                    width: 1200.0,
                    height: 930.0,
                };
                let target = Target::from_native(&n);
                assert_eq!(target.native_scale, native_scale);
                assert_eq!(target.inner.0, 1200.0 * native_scale);
                assert_eq!((target.outer.x, target.outer.y), (100.0, 100.0));
                let restored = target.inner.0 / native_scale / page_scale;
                assert!((restored - 1200.0 / page_scale).abs() < 0.001);
                let physical = target.inner.0.round() as u32;
                let resampled = physical as f64 / native_scale / page_scale;
                assert!((resampled - n.inner.0).abs() <= 1.0 / (native_scale * page_scale));
            }
        }
    }
    #[test]
    fn preview_and_history_share_css_scale_but_keep_independent_layouts() {
        for (page_scale, rules, expected_main) in [
            (1.25, &POPUP_POLICY, 420.0),
            (1.5, &POPUP_POLICY, 420.0),
            (1.25, &HISTORY_POLICY, 600.0),
            (1.5, &HISTORY_POLICY, 600.0),
        ] {
            let width = rules.minimum.0 + MIN_PANE;
            let mut n = native(0.0);
            n.inner = (width, 620.0);
            n.page_scale = page_scale;
            let mut c = Controller {
                side: Side::Right,
                main: (rules.minimum.0, 600.0),
                ..Default::default()
            };
            c.project(&n);
            assert_eq!(c.side, Side::Right);
            assert_eq!(c.layout(&n).main_width, expected_main);
        }
    }
    #[test]
    fn narrow_css_viewport_degrades_inside_without_overflow() {
        for page_scale in [1.25, 1.5] {
            let mut n = native(700.0);
            n.page_scale = page_scale;
            let mut c = Controller {
                side: Side::Right,
                main: (560.0, 620.0),
                ..Default::default()
            };
            c.project(&n);
            assert_eq!(c.side, Side::Inside);
            assert!(c.layout(&n).main_width < n.inner.0);
            assert!(n.inner.0 - DIVIDER - c.layout(&n).main_width > 0.0);
        }
    }
}
