//! Popup geometry recovery, filtering, and debounced persistence in `state/uistate.json`.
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

/// Persisted popup dimensions stored under `state/uistate.json`.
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

fn save_revisioned_patch_at(path: &Path, patch: &RevisionedPatch) -> Result<u64, String> {
    if patch.is_empty() {
        return Ok(0);
    }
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

fn save_and_observe(patch: &RevisionedPatch) -> Result<(), String> {
    let rev = save_revisioned_patch_at(&geometry_state_path(), patch)?;
    observe_rev(rev);
    Ok(())
}

struct PendingPersist {
    patch: RevisionedPatch,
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
                    patch: RevisionedPatch::default(),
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
                if crate::config::AppConfig::load_without_secrets()
                    .channels
                    .popup
                    .remember_size
                {
                    let _ = save_and_observe(patch);
                }
            });
        }
    }

    fn commit_due(&self, write: impl FnOnce(&RevisionedPatch)) {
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

    fn schedule(&self, patch: RevisionedPatch) {
        if patch.is_empty() {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        guard.patch.merge_from(patch);
        guard.deadline = Some(Instant::now() + RESIZE_DEBOUNCE);
        self.cv.notify_one();
    }

    fn commit_sync(
        &self,
        patch: RevisionedPatch,
        write: impl FnOnce(&RevisionedPatch) -> Result<(), String>,
    ) -> Result<(), String> {
        let _io = self.io_lock.lock().unwrap_or_else(|err| err.into_inner());
        let mut merged = {
            let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
            guard.deadline = None;
            std::mem::take(&mut guard.patch)
        };
        merged.merge_from(patch);
        if merged.is_empty() {
            return Ok(());
        }
        write(&merged)
    }
}

/// Queue a debounced off-UI-thread geometry write during live window drags.
pub(super) fn schedule_remembered_geometry(main: Option<(f64, f64)>, preview_width: Option<f64>) {
    GeometryDebouncer::new().schedule(RevisionedPatch::from_patch(
        PopupGeometryPatch {
            width: main.map(|(w, _)| w),
            height: main.map(|(_, h)| h),
            preview_width,
            sidebar_width: None,
        },
        Some(OBSERVED_REV.load(Ordering::SeqCst)),
    ));
}

/// Synchronously flush any pending debounced resize patch before hide, close, submit, or exit,
/// waiting for any in-flight worker commit to finish before returning.
pub(crate) fn flush_pending_geometry() {
    let _ = GeometryDebouncer::new().commit_sync(RevisionedPatch::default(), |pending| {
        if crate::config::AppConfig::load_without_secrets()
            .channels
            .popup
            .remember_size
        {
            save_and_observe(pending)?;
        }
        Ok(())
    });
}

/// Immediately merge any pending resize patch with `patch` and persist to `state/uistate.json`
/// when `remember_size` is enabled (used at divider drag end where the user may submit at once).
pub(super) fn save_remembered_geometry_now(patch: PopupGeometryPatch) -> Result<(), String> {
    GeometryDebouncer::new().commit_sync(
        RevisionedPatch::from_patch(patch, Some(OBSERVED_REV.load(Ordering::SeqCst))),
        |merged| {
            if !crate::config::AppConfig::load_without_secrets()
                .channels
                .popup
                .remember_size
            {
                return Ok(());
            }
            save_and_observe(merged)
        },
    )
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
    let revisioned = RevisionedPatch::from_patch(patch, None);
    if revisioned.is_empty() {
        return;
    }
    let _ = GeometryDebouncer::new().commit_sync(revisioned, save_and_observe);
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

pub(super) fn restored_size_with_state(
    config: &PopupChannelConfig,
    state: &PopupGeometryState,
) -> (f64, f64) {
    fn dimension(value: f64, minimum: f64, fallback: f64) -> f64 {
        if value.is_finite() && value > 0.0 && value <= i32::MAX as f64 {
            value.max(minimum)
        } else {
            fallback
        }
    }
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
        if !eligible || !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let size = (physical.0 as f64 / scale, physical.1 as f64 / scale);
        if !size.0.is_finite()
            || !size.1.is_finite()
            || size.0 < MIN_WIDTH
            || size.1 < MIN_HEIGHT
            || size.0 > i32::MAX as f64
            || size.1 > i32::MAX as f64
        {
            return None;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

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
                patch: RevisionedPatch::from_patch(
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
                save_revisioned_patch_at(&p_worker, patch).unwrap();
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
                    RevisionedPatch::from_patch(
                        PopupGeometryPatch {
                            width: Some(820.0),
                            height: None,
                            preview_width: None,
                            sidebar_width: Some(300.0),
                        },
                        None,
                    ),
                    |patch| save_revisioned_patch_at(&p_sync, patch).map(|_| ()),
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
