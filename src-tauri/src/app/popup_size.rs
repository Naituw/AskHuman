//! Popup and auxiliary window geometry recovery, filtering, and debounced persistence in `state/uistate.json`.
//!
//! Remembered popup dimensions live in `paths::state_dir()/uistate.json` rather than `config.json`
//! so interactive window/divider drags never trigger `config_watch`, Keychain credential reloads,
//! or daemon-wide `ConfigChanged` broadcasts. Explicit Settings defaults stay in `config.json`.

use crate::config::PopupChannelConfig;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(super) const MIN_WIDTH: f64 = 420.0;
pub(super) const MIN_HEIGHT: f64 = 480.0;
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(200);

/// Latest persisted logical revision observed by this process (wall-clock independent).
static OBSERVED_REV: AtomicU64 = AtomicU64::new(0);

fn observe_rev(rev: u64) {
    OBSERVED_REV.fetch_max(rev, Ordering::SeqCst);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuxWindow {
    History,
    Agents,
    Todos,
    Settings,
}

impl AuxWindow {
    const ALL: [Self; 4] = [Self::History, Self::Agents, Self::Todos, Self::Settings];

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label {
            "history" => Some(Self::History),
            "agents" => Some(Self::Agents),
            "todos" => Some(Self::Todos),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }

    pub(crate) fn default_size(self) -> (f64, f64) {
        match self {
            Self::History => (820., 600.),
            Self::Agents => (980., 640.),
            Self::Todos => (760., 580.),
            Self::Settings => (920., 650.),
        }
    }

    pub(crate) const fn min_size(self) -> (f64, f64) {
        match self {
            Self::History => (600., 440.),
            Self::Agents => (760., 480.),
            Self::Todos => (560., 360.),
            Self::Settings => (680., 480.),
        }
    }

    pub(crate) const fn has_preview_width(self) -> bool {
        matches!(self, Self::History)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct WindowGeometryState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_width: Option<f64>,
}

impl WindowGeometryState {
    fn is_empty(&self) -> bool {
        self.width.is_none() && self.height.is_none() && self.preview_width.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AuxiliaryWindowsState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<WindowGeometryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<WindowGeometryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todos: Option<WindowGeometryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<WindowGeometryState>,
}

impl AuxiliaryWindowsState {
    fn is_empty(&self) -> bool {
        AuxWindow::ALL
            .into_iter()
            .all(|kind| self.get(kind).is_none_or(WindowGeometryState::is_empty))
    }

    fn get(&self, kind: AuxWindow) -> Option<&WindowGeometryState> {
        match kind {
            AuxWindow::History => &self.history,
            AuxWindow::Agents => &self.agents,
            AuxWindow::Todos => &self.todos,
            AuxWindow::Settings => &self.settings,
        }
        .as_ref()
    }

    fn get_or_insert_mut(&mut self, kind: AuxWindow) -> &mut WindowGeometryState {
        match kind {
            AuxWindow::History => &mut self.history,
            AuxWindow::Agents => &mut self.agents,
            AuxWindow::Todos => &mut self.todos,
            AuxWindow::Settings => &mut self.settings,
        }
        .get_or_insert_default()
    }
}

/// Persisted window dimensions stored under `state/uistate.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct PopupGeometryState {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub preview_width: Option<f64>,
    pub sidebar_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_always_on_top: Option<bool>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub width_rev: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height_rev: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub preview_width_rev: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sidebar_width_rev: u64,
    #[serde(default, skip_serializing_if = "AuxiliaryWindowsState::is_empty")]
    pub windows: AuxiliaryWindowsState,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// Partial update merged atomically into `state/uistate.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PopupGeometryPatch {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub preview_width: Option<f64>,
    pub sidebar_width: Option<f64>,
}

/// Per-axis revision-checked patch so cross-process writers (Popup vs GUI Host Settings) reject
/// stale patches under `uistate.lock` without depending on the system wall clock.
/// `base_rev == None` means an unconditional authoritative edit (e.g. explicit Settings save).
#[derive(Debug, Clone, Default, PartialEq)]
struct RevisionedPatch {
    width: Option<(f64, Option<u64>)>,
    height: Option<(f64, Option<u64>)>,
    preview_width: Option<(f64, Option<u64>)>,
    sidebar_width: Option<(f64, Option<u64>)>,
}

impl RevisionedPatch {
    fn from_patch(patch: PopupGeometryPatch, base_rev: Option<u64>) -> Self {
        Self {
            width: patch.width.map(|v| (v, base_rev)),
            height: patch.height.map(|v| (v, base_rev)),
            preview_width: patch.preview_width.map(|v| (v, base_rev)),
            sidebar_width: patch.sidebar_width.map(|v| (v, base_rev)),
        }
    }

    fn is_empty(&self) -> bool {
        self.width.is_none()
            && self.height.is_none()
            && self.preview_width.is_none()
            && self.sidebar_width.is_none()
    }

    fn merge_from(&mut self, next: RevisionedPatch) {
        if next.width.is_some() {
            self.width = next.width;
        }
        if next.height.is_some() {
            self.height = next.height;
        }
        if next.preview_width.is_some() {
            self.preview_width = next.preview_width;
        }
        if next.sidebar_width.is_some() {
            self.sidebar_width = next.sidebar_width;
        }
    }

    fn apply_to(&self, state: &mut PopupGeometryState) -> bool {
        let mut changed = false;
        let next_rev = state.rev.saturating_add(1);
        if let Some((width, base_rev)) = self.width {
            let allowed = base_rev.is_none_or(|base| base >= state.width_rev);
            if allowed && width.is_finite() && width >= MIN_WIDTH && width <= i32::MAX as f64 {
                state.width = Some(width);
                state.width_rev = next_rev;
                changed = true;
            }
        }
        if let Some((height, base_rev)) = self.height {
            let allowed = base_rev.is_none_or(|base| base >= state.height_rev);
            if allowed && height.is_finite() && height >= MIN_HEIGHT && height <= i32::MAX as f64 {
                state.height = Some(height);
                state.height_rev = next_rev;
                changed = true;
            }
        }
        if let Some((width, base_rev)) = self.preview_width {
            let allowed = base_rev.is_none_or(|base| base >= state.preview_width_rev);
            if allowed && width.is_finite() && width > 0.0 && width <= i32::MAX as f64 {
                state.preview_width = Some(width.max(320.0));
                state.preview_width_rev = next_rev;
                changed = true;
            }
        }
        if let Some((width, base_rev)) = self.sidebar_width {
            let allowed = base_rev.is_none_or(|base| base >= state.sidebar_width_rev);
            if allowed && width.is_finite() && width > 0.0 && width <= i32::MAX as f64 {
                state.sidebar_width = Some(width.clamp(180.0, 600.0));
                state.sidebar_width_rev = next_rev;
                changed = true;
            }
        }
        if changed {
            state.rev = next_rev;
        }
        changed
    }
}

fn geometry_state_path() -> PathBuf {
    crate::paths::state_dir().join("uistate.json")
}

pub(crate) fn load_geometry_state() -> PopupGeometryState {
    let state = load_geometry_state_at(&geometry_state_path());
    observe_rev(state.rev);
    state
}

fn load_geometry_state_at(path: &Path) -> PopupGeometryState {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[derive(Default)]
struct AuxWindowPatch {
    main: Option<(f64, f64)>,
    preview_width: Option<f64>,
}

#[derive(Default)]
struct AuxWindowsPatch([AuxWindowPatch; AuxWindow::ALL.len()]);

impl AuxWindowsPatch {
    fn is_empty(&self) -> bool {
        self.0
            .iter()
            .all(|p| p.main.is_none() && p.preview_width.is_none())
    }

    fn merge_from(&mut self, next: Self) {
        for (slot, patch) in self.0.iter_mut().zip(next.0) {
            slot.main = patch.main.or(slot.main);
            slot.preview_width = patch.preview_width.or(slot.preview_width);
        }
    }

    fn apply_to(&self, state: &mut PopupGeometryState) -> bool {
        let mut changed = false;
        for kind in AuxWindow::ALL {
            let patch = &self.0[kind as usize];
            if let Some((width, height)) = patch.main {
                let (min_w, min_h) = kind.min_size();
                if (min_w..=i32::MAX as f64).contains(&width)
                    && (min_h..=i32::MAX as f64).contains(&height)
                {
                    let window = state.windows.get_or_insert_mut(kind);
                    window.width = Some(width);
                    window.height = Some(height);
                    changed = true;
                }
            }
            if let Some(width) = patch.preview_width {
                if kind.has_preview_width() && width > 0. && width <= i32::MAX as f64 {
                    state.windows.get_or_insert_mut(kind).preview_width = Some(width.max(320.));
                    changed = true;
                }
            }
        }
        changed
    }
}

#[derive(Default)]
struct PendingPatch {
    popup: RevisionedPatch,
    windows: AuxWindowsPatch,
}

impl PendingPatch {
    fn from_patch(patch: PopupGeometryPatch, base_rev: Option<u64>) -> Self {
        Self {
            popup: RevisionedPatch::from_patch(patch, base_rev),
            ..Self::default()
        }
    }

    fn aux(kind: AuxWindow, main: Option<(f64, f64)>, preview_width: Option<f64>) -> Self {
        let mut patch = Self::default();
        patch.windows.0[kind as usize] = AuxWindowPatch {
            main,
            preview_width,
        };
        patch
    }

    fn is_empty(&self) -> bool {
        self.popup.is_empty() && self.windows.is_empty()
    }

    fn merge_from(&mut self, next: Self) {
        self.popup.merge_from(next.popup);
        self.windows.merge_from(next.windows);
    }
}

fn save_pending_patch_at(
    path: &Path,
    patch: &PendingPatch,
    remember_windows: bool,
) -> Result<u64, String> {
    update_ui_state_at(path, |state| {
        let popup_changed = patch.popup.apply_to(state);
        let windows_changed = remember_windows && patch.windows.apply_to(state);
        popup_changed | windows_changed
    })
}

#[cfg(test)]
fn save_revisioned_patch_at(path: &Path, patch: &RevisionedPatch) -> Result<u64, String> {
    update_ui_state_at(path, |state| patch.apply_to(state))
}

pub(crate) fn read_inbox_always_on_top() -> bool {
    load_geometry_state_at(&geometry_state_path())
        .inbox_always_on_top
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub(crate) fn save_inbox_always_on_top(pinned: bool) {
    let _ = save_inbox_pin_at(&geometry_state_path(), pinned);
}

#[cfg(any(target_os = "macos", test))]
fn save_inbox_pin_at(path: &Path, pinned: bool) -> Result<u64, String> {
    update_ui_state_at(path, |state| {
        state.inbox_always_on_top = Some(pinned);
        true
    })
}

// Pin changes share the geometry writer's lock and atomic rename, but never advance its revisions.
fn update_ui_state_at(
    path: &Path,
    update: impl FnOnce(&mut PopupGeometryState) -> bool,
) -> Result<u64, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let lock_path = path.with_extension("lock");
    let _lock = crate::file_lock::FileLock::exclusive(&lock_path).map_err(|e| e.to_string())?;
    let mut state = load_geometry_state_at(path);
    if !update(&mut state) {
        return Ok(state.rev);
    }
    let data = serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())?;
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    Ok(state.rev)
}

fn save_and_observe(patch: &PendingPatch, settings_override: bool) -> Result<(), String> {
    let remember = crate::config::AppConfig::load_without_secrets()
        .channels
        .popup
        .remember_size;
    if remember || settings_override {
        let rev = save_pending_patch_at(&geometry_state_path(), patch, remember)?;
        if !patch.popup.is_empty() {
            observe_rev(rev);
        }
    }
    Ok(())
}

struct PendingPersist {
    patch: PendingPatch,
    deadline: Option<Instant>,
}

struct GeometryDebouncer {
    /// Serializes dequeue + disk commit across the background worker and synchronous saves/flushes.
    /// Lock order is strictly `config.lock` (when called from Settings) -> `io_lock` -> `state` / `uistate.lock`;
    /// `schedule()` never acquires `io_lock`.
    io_lock: Mutex<()>,
    state: Mutex<PendingPersist>,
    cv: Condvar,
}

impl GeometryDebouncer {
    fn new() -> &'static Self {
        static INSTANCE: OnceLock<GeometryDebouncer> = OnceLock::new();
        INSTANCE.get_or_init(|| {
            let debouncer = GeometryDebouncer {
                io_lock: Mutex::new(()),
                state: Mutex::new(PendingPersist {
                    patch: PendingPatch::default(),
                    deadline: None,
                }),
                cv: Condvar::new(),
            };
            let _ = std::thread::Builder::new()
                .name("popup-geometry-persist".into())
                .spawn(Self::worker_loop);
            debouncer
        })
    }

    fn worker_loop() {
        let debouncer = Self::new();
        loop {
            {
                let mut guard = debouncer
                    .state
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                loop {
                    let Some(deadline) = guard.deadline else {
                        guard = debouncer
                            .cv
                            .wait(guard)
                            .unwrap_or_else(|err| err.into_inner());
                        continue;
                    };
                    let now = Instant::now();
                    if now < deadline {
                        let (next, _) = debouncer
                            .cv
                            .wait_timeout(guard, deadline - now)
                            .unwrap_or_else(|err| err.into_inner());
                        guard = next;
                        continue;
                    }
                    break;
                }
            }
            debouncer.commit_due(|patch| {
                let _ = save_and_observe(patch, false);
            });
        }
    }

    fn commit_due(&self, write: impl FnOnce(&PendingPatch)) {
        let _io = self.io_lock.lock().unwrap_or_else(|err| err.into_inner());
        let patch = {
            let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
            let Some(deadline) = guard.deadline else {
                return;
            };
            if Instant::now() < deadline {
                return;
            }
            guard.deadline = None;
            std::mem::take(&mut guard.patch)
        };
        if !patch.is_empty() {
            write(&patch);
        }
    }

    fn schedule(&self, patch: PendingPatch) {
        if patch.is_empty() {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        guard.patch.merge_from(patch);
        guard.deadline = Some(Instant::now() + RESIZE_DEBOUNCE);
        self.cv.notify_one();
    }

    fn take_pending(&self) -> PendingPatch {
        let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        guard.deadline = None;
        std::mem::take(&mut guard.patch)
    }

    fn discard(&self) {
        let _io = self.io_lock.lock().unwrap_or_else(|err| err.into_inner());
        self.take_pending();
    }

    fn commit_sync(
        &self,
        patch: PendingPatch,
        write: impl FnOnce(&PendingPatch) -> Result<(), String>,
    ) -> Result<(), String> {
        let _io = self.io_lock.lock().unwrap_or_else(|err| err.into_inner());
        let mut merged = self.take_pending();
        merged.merge_from(patch);
        if merged.is_empty() {
            return Ok(());
        }
        write(&merged)
    }
}

/// Queue a debounced off-UI-thread geometry write during live window drags.
pub(super) fn schedule_remembered_geometry(main: Option<(f64, f64)>, preview_width: Option<f64>) {
    GeometryDebouncer::new().schedule(PendingPatch::from_patch(
        PopupGeometryPatch {
            width: main.map(|(w, _)| w),
            height: main.map(|(_, h)| h),
            preview_width,
            sidebar_width: None,
        },
        Some(OBSERVED_REV.load(Ordering::SeqCst)),
    ));
}

pub(crate) fn discard_pending_geometry() {
    GeometryDebouncer::new().discard();
}

/// Synchronously flush any pending debounced resize patch before hide, close, submit, or exit,
/// waiting for any in-flight worker commit to finish before returning.
pub(crate) fn flush_pending_geometry() {
    let _ = GeometryDebouncer::new().commit_sync(PendingPatch::default(), |patch| {
        save_and_observe(patch, false)
    });
}

pub(super) fn save_remembered_geometry_now(patch: PopupGeometryPatch) -> Result<(), String> {
    GeometryDebouncer::new().commit_sync(
        PendingPatch::from_patch(patch, Some(OBSERVED_REV.load(Ordering::SeqCst))),
        |merged| save_and_observe(merged, false),
    )
}

pub(super) fn schedule_aux_geometry(
    kind: AuxWindow,
    main: Option<(f64, f64)>,
    preview_width: Option<f64>,
) {
    GeometryDebouncer::new().schedule(PendingPatch::aux(kind, main, preview_width));
}

pub(super) fn save_aux_geometry_now(
    kind: AuxWindow,
    main: Option<(f64, f64)>,
    preview_width: Option<f64>,
) -> Result<(), String> {
    GeometryDebouncer::new().commit_sync(PendingPatch::aux(kind, main, preview_width), |merged| {
        save_and_observe(merged, false)
    })
}

fn normalize_settings_override(width: Option<f64>, height: Option<f64>) -> PopupGeometryPatch {
    PopupGeometryPatch {
        width: width
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(MIN_WIDTH, i32::MAX as f64)),
        height: height
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(MIN_HEIGHT, i32::MAX as f64)),
        preview_width: None,
        sidebar_width: None,
    }
}

/// Called while holding `config.lock` when the user deliberately edits popup width and/or height
/// in Settings so only the edited axis(es) unconditionally override the previously remembered size.
pub(crate) fn override_remembered_main_size(width: Option<f64>, height: Option<f64>) {
    let patch = normalize_settings_override(width, height);
    let revisioned = PendingPatch::from_patch(patch, None);
    if revisioned.is_empty() {
        return;
    }
    let _ =
        GeometryDebouncer::new().commit_sync(revisioned, |merged| save_and_observe(merged, true));
}

pub(super) fn restored_sidebar_width_with_state(
    config: &PopupChannelConfig,
    state: &PopupGeometryState,
) -> f64 {
    if !config.remember_size {
        return PopupChannelConfig::default().sidebar_width;
    }
    let candidate = state.sidebar_width.unwrap_or(config.sidebar_width);
    if candidate.is_finite() && candidate > 0.0 && candidate <= i32::MAX as f64 {
        candidate.clamp(180.0, 600.0)
    } else {
        PopupChannelConfig::default().sidebar_width
    }
}

pub(super) fn restored_preview_width_with_state(
    config: &PopupChannelConfig,
    state: &PopupGeometryState,
) -> f64 {
    if !config.remember_size {
        return PopupChannelConfig::default().preview_width;
    }
    let candidate = state.preview_width.unwrap_or(config.preview_width);
    if candidate.is_finite() && candidate > 0.0 && candidate <= i32::MAX as f64 {
        candidate.max(320.0)
    } else {
        PopupChannelConfig::default().preview_width
    }
}

fn dimension(value: f64, minimum: f64, fallback: f64) -> f64 {
    if value.is_finite() && value > 0.0 && value <= i32::MAX as f64 {
        value.max(minimum)
    } else {
        fallback
    }
}

pub(crate) fn restored_aux_size_with_state(
    kind: AuxWindow,
    config: &PopupChannelConfig,
    state: &PopupGeometryState,
) -> (f64, f64) {
    let defaults = kind.default_size();
    let Some(saved) = state.windows.get(kind).filter(|_| config.remember_size) else {
        return defaults;
    };
    let min = kind.min_size();
    (
        dimension(saved.width.unwrap_or(defaults.0), min.0, defaults.0),
        dimension(saved.height.unwrap_or(defaults.1), min.1, defaults.1),
    )
}

pub(crate) fn restored_aux_size_live(kind: AuxWindow, config: &PopupChannelConfig) -> (f64, f64) {
    // Reading auxiliary geometry must not acknowledge a newer Popup revision.
    restored_aux_size_with_state(
        kind,
        config,
        &load_geometry_state_at(&geometry_state_path()),
    )
}

pub(crate) fn restored_history_preview_width_with_state(
    config: &PopupChannelConfig,
    state: &PopupGeometryState,
) -> f64 {
    let default = PopupChannelConfig::default().preview_width;
    let saved = state
        .windows
        .history
        .as_ref()
        .filter(|_| config.remember_size)
        .and_then(|w| w.preview_width);
    dimension(saved.unwrap_or(default), 320., default)
}

pub(crate) fn restored_history_preview_width_live(config: &PopupChannelConfig) -> f64 {
    restored_history_preview_width_with_state(
        config,
        &load_geometry_state_at(&geometry_state_path()),
    )
}

pub(super) fn restored_size_with_state(
    config: &PopupChannelConfig,
    state: &PopupGeometryState,
) -> (f64, f64) {
    let defaults = PopupChannelConfig::default();
    let width = if config.remember_size {
        state.width.unwrap_or(config.width)
    } else {
        config.width
    };
    let height = if config.remember_size {
        state.height.unwrap_or(config.height)
    } else {
        config.height
    };
    (
        dimension(width, MIN_WIDTH, defaults.width),
        dimension(height, MIN_HEIGHT, defaults.height),
    )
}

pub(super) fn workspace_size(config: &PopupChannelConfig) -> (f64, f64) {
    let state = load_geometry_state();
    let (width, height) = restored_size_with_state(config, &state);
    (
        width + restored_sidebar_width_with_state(config, &state) + 6.,
        height,
    )
}

pub(super) fn restored_size_live(config: &PopupChannelConfig) -> (f64, f64) {
    restored_size_with_state(config, &load_geometry_state())
}

pub(super) fn restored_preview_width_live(config: &PopupChannelConfig) -> f64 {
    restored_preview_width_with_state(config, &load_geometry_state())
}

#[cfg(test)]
pub(super) fn restored_sidebar_width(config: &PopupChannelConfig) -> f64 {
    restored_sidebar_width_with_state(config, &PopupGeometryState::default())
}

#[cfg(test)]
pub(super) fn restored_preview_width(config: &PopupChannelConfig) -> f64 {
    restored_preview_width_with_state(config, &PopupGeometryState::default())
}

#[cfg(test)]
pub(super) fn restored_size(config: &PopupChannelConfig) -> (f64, f64) {
    restored_size_with_state(config, &PopupGeometryState::default())
}

pub(super) fn fit_size_to_work_area(
    size: (f64, f64),
    min: (f64, f64),
    work: (f64, f64),
) -> (f64, f64) {
    (size.0.min(work.0.max(min.0)), size.1.min(work.1.max(min.1)))
}

pub(super) fn platform_window_size(
    css: (f64, f64),
    page_scale: f64,
    uses_page_scale: bool,
) -> Option<(f64, f64)> {
    let scale = if uses_page_scale {
        if !page_scale.is_finite() || page_scale <= 0.0 {
            return None;
        }
        page_scale
    } else {
        1.0
    };
    let width = css.0 * scale;
    let height = css.1 * scale;
    (css.0.is_finite()
        && css.1.is_finite()
        && css.0 > 0.0
        && css.1 > 0.0
        && width.is_finite()
        && height.is_finite()
        && width <= i32::MAX as f64
        && height <= i32::MAX as f64)
        .then_some((width, height))
}

pub(super) fn persistence_scale(
    native_scale: f64,
    page_scale: f64,
    uses_page_scale: bool,
) -> Option<f64> {
    if !native_scale.is_finite() || native_scale <= 0.0 {
        return None;
    }
    let scale = if uses_page_scale {
        if !page_scale.is_finite() || page_scale <= 0.0 {
            return None;
        }
        native_scale * page_scale
    } else {
        native_scale
    };
    (scale.is_finite() && scale > 0.0).then_some(scale)
}

pub(super) fn min_rounding_scale(
    native_scale: f64,
    page_scale: f64,
    uses_page_scale: bool,
) -> Option<f64> {
    if !native_scale.is_finite() || native_scale <= 0.0 {
        return None;
    }
    if uses_page_scale {
        (page_scale.is_finite() && page_scale > 0.0).then_some(page_scale)
    } else {
        Some(native_scale)
    }
}

/// Normalize a CSS size near `min_size` against half-unit native rounding error.
/// On Linux GTK rounds minimum sizes in logical pixels (`0.5 / page_scale` in CSS units);
/// on macOS/Windows rounding happens in physical pixels (`0.5 / native_scale`).
pub(super) fn normalize_size_at_min(
    size: (f64, f64),
    min_size: (f64, f64),
    rounding_scale: f64,
) -> Option<(f64, f64)> {
    if !rounding_scale.is_finite() || rounding_scale <= 0.0 {
        return None;
    }
    let tolerance = 0.5 / rounding_scale;
    if !size.0.is_finite()
        || !size.1.is_finite()
        || size.0 + tolerance < min_size.0
        || size.1 + tolerance < min_size.1
        || size.0 > i32::MAX as f64
        || size.1 > i32::MAX as f64
    {
        return None;
    }
    Some((size.0.max(min_size.0), size.1.max(min_size.1)))
}

#[derive(Default)]
pub(super) struct SizeMemory {
    last_size: Option<(f64, f64)>,
}

impl SizeMemory {
    pub(super) fn restoring(&mut self, size: (f64, f64)) {
        self.last_size = Some(size);
    }

    pub(super) fn observe(
        &mut self,
        physical: (u32, u32),
        scale: f64,
        eligible: bool,
    ) -> Option<(f64, f64)> {
        self.observe_with_min(physical, scale, scale, eligible, (MIN_WIDTH, MIN_HEIGHT))
    }

    pub(super) fn observe_with_min(
        &mut self,
        physical: (u32, u32),
        scale: f64,
        rounding_scale: f64,
        eligible: bool,
        min_size: (f64, f64),
    ) -> Option<(f64, f64)> {
        if !eligible || !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let raw = (physical.0 as f64 / scale, physical.1 as f64 / scale);
        let size = normalize_size_at_min(raw, min_size, rounding_scale)?;
        // Native DPI conversion rounds to physical pixels. A restore acknowledgement must
        // not rewrite shared preferences, even when another helper has since saved a size.
        let Some(previous) = self.last_size else {
            self.last_size = Some(size);
            return None;
        };
        let tolerance = 1.0 / scale;
        if (size.0 - previous.0).abs() <= tolerance && (size.1 - previous.1).abs() <= tolerance {
            return None;
        }
        self.last_size = Some(size);
        Some(size)
    }
}

#[derive(Default)]
pub(super) struct AuxSizeMemories([SizeMemory; AuxWindow::ALL.len()]);

impl AuxSizeMemories {
    pub(super) fn restoring(&mut self, kind: AuxWindow, size: (f64, f64)) {
        self.0[kind as usize].restoring(size);
    }

    pub(super) fn forget(&mut self, kind: AuxWindow) {
        self.0[kind as usize] = SizeMemory::default();
    }

    pub(super) fn observe(
        &mut self,
        kind: AuxWindow,
        physical: (u32, u32),
        scale: f64,
        rounding_scale: f64,
        eligible: bool,
    ) -> Option<(f64, f64)> {
        self.0[kind as usize].observe_with_min(
            physical,
            scale,
            rounding_scale,
            eligible,
            kind.min_size(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auxiliary_sizes_restore_per_axis_and_follow_remember_size() {
        let mut config = PopupChannelConfig {
            remember_size: true,
            ..Default::default()
        };
        for (label, kind, default, min, saved) in [
            (
                "history",
                AuxWindow::History,
                (820., 600.),
                (600., 440.),
                (710., 450.),
            ),
            (
                "agents",
                AuxWindow::Agents,
                (980., 640.),
                (760., 480.),
                (900., 500.),
            ),
            (
                "todos",
                AuxWindow::Todos,
                (760., 580.),
                (560., 360.),
                (610., 400.),
            ),
            (
                "settings",
                AuxWindow::Settings,
                (920., 650.),
                (680., 480.),
                (800., 510.),
            ),
        ] {
            assert_eq!(AuxWindow::from_label(label), Some(kind));
            let mut state = PopupGeometryState::default();
            assert_eq!(restored_aux_size_with_state(kind, &config, &state), default);
            assert!(PendingPatch::aux(kind, Some(saved), None)
                .windows
                .apply_to(&mut state));
            assert_eq!(restored_aux_size_with_state(kind, &config, &state), saved);
            config.remember_size = false;
            assert_eq!(restored_aux_size_with_state(kind, &config, &state), default);
            config.remember_size = true;
            for bad in [0., -1., f64::NAN, f64::INFINITY, i32::MAX as f64 + 1.] {
                let window = state.windows.get_or_insert_mut(kind);
                window.width = Some(bad);
                window.height = Some(saved.1);
                assert_eq!(
                    restored_aux_size_with_state(kind, &config, &state),
                    (default.0, saved.1)
                );
                let window = state.windows.get_or_insert_mut(kind);
                window.width = Some(1.);
                window.height = Some(bad);
                assert_eq!(
                    restored_aux_size_with_state(kind, &config, &state),
                    (min.0, default.1)
                );
                assert!(!PendingPatch::aux(kind, Some((saved.0, bad)), Some(bad))
                    .windows
                    .apply_to(&mut state));
            }
            state.windows.get_or_insert_mut(kind).height = Some(1.);
            assert_eq!(restored_aux_size_with_state(kind, &config, &state), min);
            assert!(!PendingPatch::aux(kind, Some((min.0 - 1., min.1)), None)
                .windows
                .apply_to(&mut state));
        }
        assert_eq!(AuxWindow::from_label("popup"), None);
    }

    #[test]
    fn auxiliary_state_reads_legacy_and_future_window_keys() {
        let legacy: PopupGeometryState =
            serde_json::from_str(r#"{"width":720,"previewWidth":812}"#).unwrap();
        assert!(legacy.windows.is_empty());
        assert!(serde_json::to_value(&legacy)
            .unwrap()
            .get("windows")
            .is_none());
        let future: PopupGeometryState = serde_json::from_str(r#"{"width":720,"windows":{"future":{"width":333},"history":{"width":900,"future":true,"previewWidth":830}}}"#).unwrap();
        assert_eq!(future.width, Some(720.));
        assert_eq!(
            serde_json::to_value(future).unwrap()["windows"],
            serde_json::json!({"history":{"width":900.0,"previewWidth":830.0}})
        );
    }

    #[test]
    fn window_writes_preserve_popup_fields_and_revisions_in_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("uistate.json");
        let popup = PendingPatch::from_patch(
            PopupGeometryPatch {
                width: Some(640.),
                height: Some(710.),
                preview_width: Some(880.),
                sidebar_width: Some(280.),
            },
            None,
        );
        save_pending_patch_at(&path, &popup, true).unwrap();
        save_inbox_pin_at(&path, true).unwrap();
        let original = load_geometry_state_at(&path);
        let mut config = PopupChannelConfig {
            remember_size: true,
            preview_width: 990.,
            ..Default::default()
        };
        assert_eq!(
            restored_history_preview_width_with_state(&config, &original),
            700.
        );
        for kind in AuxWindow::ALL {
            let patch = PendingPatch::aux(kind, Some(kind.default_size()), Some(820.));
            assert_eq!(
                save_pending_patch_at(&path, &patch, true).unwrap(),
                original.rev
            );
        }
        let mut state = load_geometry_state_at(&path);
        for kind in AuxWindow::ALL {
            let window = state.windows.get(kind).unwrap();
            assert_eq!(
                window.preview_width,
                (kind == AuxWindow::History).then_some(820.)
            );
            assert_eq!(
                (window.width.unwrap(), window.height.unwrap()),
                kind.default_size()
            );
        }
        assert_eq!(
            restored_history_preview_width_with_state(&config, &state),
            820.
        );
        assert_eq!(restored_preview_width_with_state(&config, &state), 880.);
        config.remember_size = false;
        assert_eq!(
            restored_history_preview_width_with_state(&config, &state),
            700.
        );
        assert_eq!(restored_preview_width_with_state(&config, &state), 700.);
        let windows = std::mem::take(&mut state.windows);
        assert_eq!(state, original);

        let edit = PendingPatch::from_patch(
            PopupGeometryPatch {
                preview_width: Some(910.),
                ..Default::default()
            },
            Some(original.rev),
        );
        save_pending_patch_at(&path, &edit, true).unwrap();
        assert_eq!(load_geometry_state_at(&path).windows, windows);
        let mut settings =
            PendingPatch::from_patch(normalize_settings_override(Some(730.), None), None);
        settings.merge_from(PendingPatch::aux(AuxWindow::History, None, Some(200.)));
        save_pending_patch_at(&path, &settings, false).unwrap();
        let state = load_geometry_state_at(&path);
        assert_eq!(state.width, Some(730.));
        assert_eq!(state.preview_width, Some(910.));
        assert_eq!(state.windows, windows);
        save_pending_patch_at(&path, &settings, true).unwrap();
        assert_eq!(
            load_geometry_state_at(&path)
                .windows
                .history
                .unwrap()
                .preview_width,
            Some(320.)
        );
    }

    #[test]
    fn auxiliary_memories_filter_restores_and_forget_only_one_window() {
        let mut memories = AuxSizeMemories::default();
        for kind in AuxWindow::ALL {
            memories.restoring(kind, kind.default_size());
        }
        for kind in AuxWindow::ALL {
            let (w, h) = kind.default_size();
            assert_eq!(
                memories.observe(
                    kind,
                    ((w * 2.) as u32 + 1, (h * 2.) as u32 - 1),
                    2.,
                    2.,
                    true
                ),
                None
            );
            let (w, h) = kind.min_size();
            let physical = (w as u32, h as u32);
            assert_eq!(memories.observe(kind, physical, 1., 1., false), None);
            assert_eq!(
                memories.observe(kind, (physical.0 - 1, physical.1), 1., 1., true),
                None
            );
            assert_eq!(
                memories.observe(kind, (physical.0, physical.1 - 1), 1., 1., true),
                None
            );
            assert_eq!(memories.observe(kind, physical, 1., 1., true), Some((w, h)));
            memories.forget(kind);
            assert_eq!(memories.observe(kind, (1100, 700), 1., 1., true), None);
        }
    }

    #[test]
    fn fit_to_work_area_preserves_smaller_axes_and_window_minimums() {
        let min = AuxWindow::Agents.min_size();
        let fit = |size, work| fit_size_to_work_area(size, min, work);
        assert_eq!(fit((2500., 1600.), (1280., 760.)), (1280., 760.));
        assert_eq!(fit((950.5, 1100.), (1280., 760.5)), (950.5, 760.5));
        assert_eq!(fit((980., 640.), (500., 350.)), min);
        assert_eq!(fit((980., 640.), (1500., 900.)), (980., 640.));
    }

    #[test]
    fn fractional_dpi_rounding_at_minimum_allows_height_drags() {
        let mut memory = SizeMemory::default();
        memory.restoring((760., 640.));
        assert_eq!(memory.observe((419, 479), 1., true), None);
        let page = 128. / 96.;
        assert_eq!(
            memory.observe_with_min(
                (1013, 960),
                persistence_scale(1., page, true).unwrap(),
                min_rounding_scale(1., page, true).unwrap(),
                true,
                AuxWindow::Agents.min_size(),
            ),
            Some((760., 720.))
        );
        // At Linux native scale 2, GTK still rounds in logical units (1013 * 2 = 2026 physical px).
        let mut hidpi = SizeMemory::default();
        hidpi.restoring((760., 640.));
        assert_eq!(
            hidpi.observe_with_min(
                (2026, 1920),
                persistence_scale(2., page, true).unwrap(),
                min_rounding_scale(2., page, true).unwrap(),
                true,
                AuxWindow::Agents.min_size(),
            ),
            Some((760., 720.))
        );
        // History 440px minimum at 100 DPI rounds to 458 GTK logical px (439.68 CSS px).
        let dpi100 = 100. / 96.;
        assert_eq!(
            normalize_size_at_min(
                (820., 458. / dpi100),
                AuxWindow::History.min_size(),
                min_rounding_scale(1., dpi100, true).unwrap(),
            ),
            Some((820., 440.))
        );
    }

    #[test]
    fn discard_drops_pending_resizes_but_allows_future_flushes() {
        let d = GeometryDebouncer {
            io_lock: Mutex::new(()),
            state: Mutex::new(PendingPersist {
                patch: PendingPatch::default(),
                deadline: None,
            }),
            cv: Condvar::new(),
        };
        d.schedule(PendingPatch::aux(AuxWindow::History, None, Some(820.)));
        d.schedule(PendingPatch::from_patch(
            normalize_settings_override(Some(720.), None),
            Some(0),
        ));
        d.discard();
        assert!(d.state.lock().unwrap().deadline.is_none());
        d.commit_sync(PendingPatch::default(), |_| {
            panic!("discarded patch was flushed")
        })
        .unwrap();
        d.schedule(PendingPatch::aux(
            AuxWindow::Todos,
            Some((740., 400.)),
            None,
        ));
        let mut state = PopupGeometryState::default();
        d.commit_sync(PendingPatch::default(), |patch| {
            assert!(patch.windows.apply_to(&mut state));
            Ok(())
        })
        .unwrap();
        assert_eq!(state.windows.todos.unwrap().height, Some(400.));
    }

    #[test]
    fn flush_coalesces_popup_history_and_other_windows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("uistate.json");
        let d = GeometryDebouncer {
            io_lock: Mutex::new(()),
            state: Mutex::new(PendingPersist {
                patch: PendingPatch::default(),
                deadline: None,
            }),
            cv: Condvar::new(),
        };
        d.schedule(PendingPatch::aux(
            AuxWindow::History,
            Some((800., 450.)),
            Some(650.),
        ));
        d.schedule(PendingPatch::from_patch(
            PopupGeometryPatch {
                preview_width: Some(810.),
                ..Default::default()
            },
            Some(0),
        ));
        d.schedule(PendingPatch::aux(
            AuxWindow::Todos,
            Some((730., 400.)),
            None,
        ));
        d.schedule(PendingPatch::aux(AuxWindow::History, None, Some(920.)));
        d.commit_sync(PendingPatch::default(), |patch| {
            save_pending_patch_at(&path, patch, true).map(|_| ())
        })
        .unwrap();
        d.commit_sync(PendingPatch::default(), |_| panic!("already flushed"))
            .unwrap();
        let state = load_geometry_state_at(&path);
        assert_eq!(state.rev, 1);
        assert_eq!(state.preview_width, Some(810.));
        assert_eq!(
            state.windows.history.unwrap(),
            WindowGeometryState {
                width: Some(800.),
                height: Some(450.),
                preview_width: Some(920.)
            }
        );
        assert_eq!(state.windows.todos.unwrap().height, Some(400.));
    }

    #[test]
    fn polluted_preferences_recover_and_valid_dimensions_survive() {
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            let mut config = PopupChannelConfig {
                width: invalid,
                height: 800.0,
                ..Default::default()
            };
            assert_eq!(restored_size(&config), (560.0, 800.0));
            config.width = 700.0;
            config.height = invalid;
            assert_eq!(restored_size(&config), (700.0, 620.0));
        }
        let config = PopupChannelConfig {
            width: 360.0,
            height: 360.0,
            ..Default::default()
        };
        assert_eq!(restored_size(&config), (MIN_WIDTH, MIN_HEIGHT));
    }

    #[test]
    fn preview_width_recovers_old_configs_and_obeys_the_shared_switch() {
        let mut config: PopupChannelConfig = serde_json::from_str(
            r#"{"enabled":true,"width":560,"height":620,"rememberSize":true}"#,
        )
        .unwrap();
        assert_eq!(restored_preview_width(&config), 700.0);
        config.preview_width = 920.0;
        assert_eq!(restored_preview_width(&config), 920.0);
        config.remember_size = false;
        assert_eq!(restored_preview_width(&config), 700.0);
        config.remember_size = true;
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            config.preview_width = invalid;
            assert_eq!(restored_preview_width(&config), 700.0);
        }
    }
    #[test]
    fn sidebar_width_recovers_old_configs_and_survives_serialization() {
        let mut config: PopupChannelConfig =
            serde_json::from_str(r#"{"enabled":true,"rememberSize":true}"#).unwrap();
        assert_eq!(restored_sidebar_width(&config), 240.0);
        config.sidebar_width = 330.0;
        let saved = serde_json::to_string(&config).unwrap();
        assert!(saved.contains("\"sidebarWidth\":330.0"));
        let restored = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored_sidebar_width(&restored), 330.0);
        config.remember_size = false;
        assert_eq!(restored_sidebar_width(&config), 240.0);
        config.remember_size = true;
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            config.sidebar_width = invalid;
            assert_eq!(restored_sidebar_width(&config), 240.0);
        }
        config.sidebar_width = 20.0;
        assert_eq!(restored_sidebar_width(&config), 180.0);
        config.sidebar_width = 900.0;
        assert_eq!(restored_sidebar_width(&config), 600.0);
    }

    #[test]
    fn warm_restore_does_not_overwrite_another_helpers_preference() {
        let mut warm = SizeMemory::default();
        warm.restoring((560.0, 620.0));
        assert_eq!(warm.observe((0, 0), 1.0, false), None);
        assert_eq!(warm.observe((560, 620), 1.0, false), None);
        // The active helper saved a different size while this helper was hidden.
        warm.restoring((701.0, 801.0));
        // A delayed construction event is ineligible when it differs from the live size.
        assert_eq!(warm.observe((560, 620), 1.0, false), None);
        assert_eq!(warm.observe((876, 1001), 1.25, true), None);
        assert_eq!(warm.observe((1000, 1125), 1.25, true), Some((800.0, 900.0)));
        assert_eq!(warm.observe((1000, 1125), 1.25, true), None);
    }

    #[test]
    fn minimize_maximize_and_invalid_events_preserve_normal_size() {
        let mut memory = SizeMemory::default();
        memory.restoring((560.0, 620.0));
        for physical in [(0, 0), (560, 0), (1, 620), (419, 479)] {
            assert_eq!(memory.observe(physical, 1.0, true), None);
        }
        for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(memory.observe((800, 900), scale, true), None);
        }
        assert_eq!(memory.observe((1920, 1080), 1.0, false), None);
        assert_eq!(memory.observe((560, 620), 1.0, true), None);
        assert_eq!(memory.observe((700, 800), 1.0, true), Some((700.0, 800.0)));
    }

    #[test]
    fn slow_single_pixel_drag_eventually_updates_preferences() {
        let mut memory = SizeMemory::default();
        memory.restoring((560.0, 620.0));
        assert_eq!(memory.observe((561, 620), 1.0, true), None);
        assert_eq!(memory.observe((562, 620), 1.0, true), Some((562.0, 620.0)));
    }
    #[test]
    fn fractional_page_scale_saves_css_sizes_without_compounding() {
        for page_scale in [1.25_f64, 1.5] {
            let mut memory = SizeMemory::default();
            memory.restoring((560.0, 620.0));
            let physical = (
                (560.0 * page_scale * 2.0).round() as u32,
                (620.0 * page_scale * 2.0).round() as u32,
            );
            assert_eq!(memory.observe(physical, page_scale * 2.0, true), None);
            let resized = (
                (700.0 * page_scale * 2.0).round() as u32,
                (800.0 * page_scale * 2.0).round() as u32,
            );
            assert_eq!(
                memory.observe(resized, page_scale * 2.0, true),
                Some((700.0, 800.0))
            );
            assert_eq!(memory.observe(resized, page_scale * 2.0, true), None);
        }
    }

    #[test]
    fn non_linux_window_and_persistence_sizes_remain_native() {
        assert_eq!(
            platform_window_size((560.0, 620.0), 1.5, false),
            Some((560.0, 620.0))
        );
        assert_eq!(
            platform_window_size((560.0, 620.0), 1.5, true),
            Some((840.0, 930.0))
        );
        assert_eq!(persistence_scale(2.0, 1.5, false), Some(2.0));
        assert_eq!(persistence_scale(2.0, 1.5, true), Some(3.0));
    }

    #[test]
    fn inbox_pin_and_geometry_writes_preserve_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("uistate.json");
        let patch = RevisionedPatch::from_patch(
            PopupGeometryPatch {
                width: Some(600.0),
                height: Some(700.0),
                preview_width: Some(800.0),
                sidebar_width: Some(250.0),
            },
            None,
        );
        save_revisioned_patch_at(&path, &patch).unwrap();
        let mut expected = load_geometry_state_at(&path);
        assert_eq!(expected.inbox_always_on_top, None);
        for pinned in [true, false] {
            save_inbox_pin_at(&path, pinned).unwrap();
            expected.inbox_always_on_top = Some(pinned);
            assert_eq!(load_geometry_state_at(&path), expected);
        }
        let resize = normalize_settings_override(Some(640.0), None);
        save_revisioned_patch_at(&path, &RevisionedPatch::from_patch(resize, None)).unwrap();
        let resized = load_geometry_state_at(&path);
        assert_eq!(resized.width, Some(640.0));
        assert_eq!(resized.inbox_always_on_top, Some(false));
    }

    #[test]
    fn geometry_state_merges_fields_falls_back_to_config_and_respects_remember_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("uistate.json");
        let legacy = PopupChannelConfig {
            width: 600.0,
            height: 700.0,
            preview_width: 820.0,
            sidebar_width: 280.0,
            remember_size: true,
            ..Default::default()
        };
        // Missing file falls back to legacy config.json values.
        let empty = load_geometry_state_at(&path);
        assert_eq!(restored_size_with_state(&legacy, &empty), (600.0, 700.0));
        assert_eq!(restored_preview_width_with_state(&legacy, &empty), 820.0);
        assert_eq!(restored_sidebar_width_with_state(&legacy, &empty), 280.0);

        // Corrupt file degrades cleanly to defaults/fallback.
        std::fs::write(&path, b"{not valid json").unwrap();
        let corrupt = load_geometry_state_at(&path);
        assert_eq!(corrupt, PopupGeometryState::default());

        // Independent patches merge without clobbering unrelated fields.
        let r1 = save_revisioned_patch_at(
            &path,
            &RevisionedPatch::from_patch(
                PopupGeometryPatch {
                    width: Some(740.0),
                    height: Some(860.0),
                    preview_width: None,
                    sidebar_width: None,
                },
                Some(0),
            ),
        )
        .unwrap();
        let r2 = save_revisioned_patch_at(
            &path,
            &RevisionedPatch::from_patch(
                PopupGeometryPatch {
                    width: None,
                    height: None,
                    preview_width: Some(910.0),
                    sidebar_width: Some(310.0),
                },
                Some(r1),
            ),
        )
        .unwrap();
        let merged = load_geometry_state_at(&path);
        assert_eq!(restored_size_with_state(&legacy, &merged), (740.0, 860.0));
        assert_eq!(restored_preview_width_with_state(&legacy, &merged), 910.0);
        assert_eq!(restored_sidebar_width_with_state(&legacy, &merged), 310.0);

        // Single-axis authoritative Settings override updates only the edited axis, clamps below
        // minimum, and advances revision independently of wall clock.
        let edit = normalize_settings_override(Some(400.0), None);
        save_revisioned_patch_at(&path, &RevisionedPatch::from_patch(edit, None)).unwrap();
        let after_edit = load_geometry_state_at(&path);
        assert_eq!(
            restored_size_with_state(&legacy, &after_edit),
            (MIN_WIDTH, 860.0)
        );

        // Stale cross-process drag patch based on r2 (queued before Settings edit) cannot overwrite
        // width, while its height update on the untouched axis still applies.
        save_revisioned_patch_at(
            &path,
            &RevisionedPatch::from_patch(
                PopupGeometryPatch {
                    width: Some(777.0),
                    height: Some(888.0),
                    preview_width: None,
                    sidebar_width: None,
                },
                Some(r2),
            ),
        )
        .unwrap();
        let after_stale = load_geometry_state_at(&path);
        assert_eq!(
            restored_size_with_state(&legacy, &after_stale),
            (MIN_WIDTH, 888.0)
        );

        // Remember Size off uses explicit Settings width/height and default divider widths.
        let mut no_remember = legacy.clone();
        no_remember.remember_size = false;
        assert_eq!(
            restored_size_with_state(&no_remember, &after_stale),
            (600.0, 700.0)
        );
        assert_eq!(
            restored_preview_width_with_state(&no_remember, &after_stale),
            PopupChannelConfig::default().preview_width
        );
        assert_eq!(
            restored_sidebar_width_with_state(&no_remember, &after_stale),
            PopupChannelConfig::default().sidebar_width
        );
    }

    #[test]
    fn debouncer_serializes_in_flight_commit_with_sync_save_and_flush() {
        use std::sync::{Arc, Barrier};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("uistate.json");
        let debouncer = Arc::new(GeometryDebouncer {
            io_lock: Mutex::new(()),
            state: Mutex::new(PendingPersist {
                patch: PendingPatch::from_patch(
                    PopupGeometryPatch {
                        width: Some(650.0),
                        height: Some(700.0),
                        preview_width: None,
                        sidebar_width: None,
                    },
                    Some(0),
                ),
                deadline: Some(Instant::now() - Duration::from_millis(10)),
            }),
            cv: Condvar::new(),
        });

        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let d_worker = Arc::clone(&debouncer);
        let p_worker = path.clone();
        let entered_w = Arc::clone(&entered);
        let release_w = Arc::clone(&release);
        let worker = std::thread::spawn(move || {
            d_worker.commit_due(|patch| {
                entered_w.wait();
                release_w.wait();
                save_pending_patch_at(&p_worker, patch, true).unwrap();
            });
        });

        entered.wait();
        let d_sync = Arc::clone(&debouncer);
        let p_sync = path.clone();
        let sync_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sync_done_t = Arc::clone(&sync_done);
        let sync_thread = std::thread::spawn(move || {
            d_sync
                .commit_sync(
                    PendingPatch::from_patch(
                        PopupGeometryPatch {
                            width: Some(820.0),
                            height: None,
                            preview_width: None,
                            sidebar_width: Some(300.0),
                        },
                        None,
                    ),
                    |patch| save_pending_patch_at(&p_sync, patch, true).map(|_| ()),
                )
                .unwrap();
            sync_done_t.store(true, Ordering::SeqCst);
        });

        // Synchronous save/flush must wait while the debounced commit is in flight.
        std::thread::sleep(Duration::from_millis(20));
        assert!(!sync_done.load(Ordering::SeqCst));

        release.wait();
        worker.join().unwrap();
        sync_thread.join().unwrap();

        let final_state = load_geometry_state_at(&path);
        assert_eq!(final_state.width, Some(820.0));
        assert_eq!(final_state.height, Some(700.0));
        assert_eq!(final_state.sidebar_width, Some(300.0));
    }
}
