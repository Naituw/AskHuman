//! Pure, testable Rex single-Tab Master-List-Detail layout operations.
//! Callers serialize mutations per Rex window.

use crate::integrations::rex;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

#[cfg(target_os = "macos")]
const RPC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Master pane width ratio when the right detail column is expanded (54% Master / 46% Right).
pub const MASTER_RATIO_EXPANDED: f64 = 0.54;
/// Master pane width ratio when detail is collapsed and only the slim dock remains (72% / 28%).
pub const MASTER_RATIO_COLLAPSED: f64 = 0.72;
/// Baseline top dock height ratio inside the right column when detail is expanded (28% / 72%).
pub const DOCK_HEIGHT_RATIO: f64 = 0.28;
/// Minimum dock height in terminal rows; on shorter windows the ratio rises above 28% to preserve
/// this floor (clamped to `DOCK_HEIGHT_MAX_RATIO`).
pub const DOCK_MIN_ROWS: usize = 12;
/// Lower bound for computed vertical dock ratio.
pub const DOCK_HEIGHT_MIN_RATIO: f64 = 0.12;
/// Upper bound for computed vertical dock ratio so the detail pane always keeps >= 55% height.
pub const DOCK_HEIGHT_MAX_RATIO: f64 = 0.45;
/// Default vertical pane titlebar/border overhead in terminal rows (`master - (dock + detail)`).
pub const DEFAULT_CHROME_ROWS: usize = 3;
/// Right-aligned bounds used for explicit `--placement float` and unexpected dock-close fallback so
/// floating layers never cover the left Master pane.
pub const RIGHT_FLOAT_BOUNDS: [f64; 4] = [0.54, 0.0, 0.46, 1.0];

/// Compute the target top-dock vertical split ratio for a window whose full-height Master terminal
/// has `master_rows` rows and vertical pane chrome overhead `chrome_rows`:
/// `max(28% baseline, minimum 12 rows)`, clamped to `[0.12, 0.45]`.
pub fn compute_dock_height_ratio(master_rows: usize, chrome_rows: usize) -> f64 {
    let h = master_rows.max(12) as f64;
    let c = chrome_rows.min(8) as f64;
    let min_for_rows = (DOCK_MIN_ROWS as f64 + c) / (h + c);
    let raw = DOCK_HEIGHT_RATIO
        .max(min_for_rows)
        .clamp(DOCK_HEIGHT_MIN_RATIO, DOCK_HEIGHT_MAX_RATIO);
    (raw * 10_000.0).round() / 10_000.0
}

fn pool_bounds(dock_ratio: f64) -> [f64; 4] {
    let y = dock_ratio.clamp(DOCK_HEIGHT_MIN_RATIO, DOCK_HEIGHT_MAX_RATIO);
    [0.54, y, 0.46, ((1.0 - y) * 10_000.0).round() / 10_000.0]
}

/// Terminal dimensions returned by `com.superlogical.terminal.size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub columns: u32,
    pub rows: u32,
    pub cell_width_px: Option<u32>,
    pub cell_height_px: Option<u32>,
    /// True when a GUI client owns the block (its dimensions reflect an actual rendered window).
    pub owned: bool,
}

impl TerminalSize {
    fn from_json(value: &Value) -> Option<Self> {
        let columns = u32::try_from(value["columns"].as_u64()?).ok()?;
        let rows = u32::try_from(value["rows"].as_u64()?).ok()?;
        if columns == 0 || rows == 0 {
            return None;
        }
        let cell_width_px = value["cell_width_px"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&v| v > 0);
        let cell_height_px = value["cell_height_px"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&v| v > 0);
        let owned = value["owner"].as_str().is_some_and(|s| !s.is_empty());
        Some(Self {
            columns,
            rows,
            cell_width_px,
            cell_height_px,
            owned,
        })
    }

    fn to_options_json(self) -> Value {
        let mut obj = json!({
            "columns": self.columns,
            "rows": self.rows,
        });
        if let (Some(cw), Some(ch)) = (self.cell_width_px, self.cell_height_px) {
            obj["cell_width_px"] = json!(cw);
            obj["cell_height_px"] = json!(ch);
        }
        obj
    }
}

/// A floating block observed inside the target Rex window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatingBlock {
    pub block_id: String,
    pub layer_id: String,
    pub minimized: bool,
}

/// Complete live layout state for one Rex window, joining `session.view` (tiled + floating) and
/// `session.list_blocks` (detached blocks belonging to tracked children of this window).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RexWindowState {
    pub master_present: bool,
    pub dock_present: bool,
    pub focused_block_id: Option<String>,
    /// Tracked child blocks currently placed in the window's tiled layer (excluding master & dock).
    pub tiled_children: Vec<String>,
    /// Tracked child blocks currently placed in floating layers of this window.
    pub floating_children: Vec<FloatingBlock>,
    /// Tracked child blocks currently detached in the same Rex session.
    pub detached_children: Vec<String>,
    /// All block IDs in the tiled layer (including user-created untracked panes).
    pub all_tiled_blocks: Vec<String>,
    /// All live block IDs in the session (placed + detached).
    pub all_session_blocks: Vec<String>,
    /// Vertical split ID separating `dock` (`before`) from the tiled detail pane (`after`), if any.
    pub vertical_split_id: Option<String>,
    /// Current ratio of `vertical_split_id`, if present.
    pub vertical_split_ratio: Option<f64>,
}

impl RexWindowState {
    fn placed_children(&self) -> impl Iterator<Item = &String> {
        self.tiled_children
            .iter()
            .chain(self.floating_children.iter().map(|f| &f.block_id))
    }

    fn live_ids(&self) -> impl Iterator<Item = &str> {
        let mut seen = std::collections::HashSet::new();
        self.placed_children()
            .chain(&self.detached_children)
            .map(String::as_str)
            .filter(move |id| seen.insert(*id))
    }

    /// Return unique live child IDs in tiled, floating, then detached order.
    pub fn all_live_children(&self) -> Vec<String> {
        self.live_ids().map(str::to_owned).collect()
    }

    pub fn live_child_count(&self) -> usize {
        self.live_ids().count()
    }

    fn tiled_anchor(&self, child: &str) -> Option<&str> {
        self.all_tiled_blocks
            .iter()
            .map(String::as_str)
            .find(|id| *id != child)
    }

    fn tiled_detail(&self, current: Option<&str>) -> Option<&str> {
        member(&self.tiled_children, current)
            .or_else(|| self.tiled_children.first().map(String::as_str))
    }

    fn preferred_child(&self, current: Option<&str>) -> Option<&str> {
        self.tiled_children
            .first()
            .map(String::as_str)
            .or_else(|| self.live_ids().find(|id| Some(*id) == current))
            .or_else(|| self.live_ids().next())
    }

    fn minimized_pool_block(&self) -> Option<&FloatingBlock> {
        self.floating_children.iter().find(|f| f.minimized)
    }

    fn floating_block(&self, id: &str) -> Option<&FloatingBlock> {
        self.floating_children.iter().find(|f| f.block_id == id)
    }

    fn layer_block_count(&self, layer_id: &str) -> usize {
        self.floating_children
            .iter()
            .filter(|f| f.layer_id == layer_id)
            .count()
    }
}

/// Parameters required to launch the built-in `AskHuman __rex-child-dock` pane inside a Rex window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockLaunchSpec {
    pub command: Vec<String>,
    pub cwd: String,
    pub label: String,
}

/// Outcome of selecting/expanding or collapsing a child in the dock.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectOutcome {
    pub active_block_id: Option<String>,
    pub detail_open: bool,
    /// Newly created vertical split ID when expanding from collapsed, used to guard against
    /// Rex.app 1.0.2's upstream 0.5 reset on newly mounted `move_block` splits.
    pub created_vertical_split_id: Option<String>,
    /// Target or observed vertical split ratio.
    pub vertical_ratio: Option<f64>,
}

/// Outcome of reconciling a window after a child exits or closes.
#[derive(Debug, Clone, PartialEq)]
pub struct ReconcileOutcome {
    /// Absent from the whole session, not just moved out of this window.
    pub closed_children: Vec<String>,
    pub live_children: Vec<String>,
    pub active_block_id: Option<String>,
    pub detail_open: bool,
    pub close_dock: bool,
    pub toast: Option<String>,
    pub vertical_split_id: Option<String>,
    pub vertical_split_ratio: Option<f64>,
}

/// Outcome of ensuring the dock is open (e.g. `agents dock`, Console focus, or spawn recovery).
#[derive(Debug, Clone, PartialEq)]
pub struct EnsureDockOutcome {
    pub dock_block_id: Option<String>,
    pub active_block_id: Option<String>,
    pub detail_open: bool,
    pub live_children: usize,
    pub created_vertical_split_id: Option<String>,
    pub vertical_ratio: Option<f64>,
}

/// Outcome of placing a new child under `RexPlacementMode::Auto`.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoPlaceOutcome {
    pub placement: &'static str,
    pub created_block_id: Option<String>,
    pub dock_block_id: Option<String>,
    pub active_block_id: Option<String>,
    pub detail_open: bool,
    pub created_vertical_split_id: Option<String>,
    pub vertical_ratio: Option<f64>,
}

/// Outcome of recomputing adaptive dock height after an outer window height change.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightSyncOutcome {
    pub master_rows: Option<usize>,
    pub chrome_rows: usize,
    pub applied_ratio: Option<f64>,
    pub manual_override_detected: bool,
}

/// Child creation spec passed into `place_auto_with`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoChildSpec<'a> {
    pub command: &'a [&'a str],
    pub cwd: &'a str,
    pub label: &'a str,
    pub keep_open: bool,
}

/// Start the dock in the same isolated instance as the spawning daemon.
#[cfg(any(target_os = "macos", test))]
pub fn dock_launch_spec(
    executable: &str,
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    cwd: &str,
) -> DockLaunchSpec {
    let mut command = vec![executable.to_string()];
    if let Ok(target) = crate::development::routing::diagnostic() {
        if target.kind == crate::development::routing::TargetKind::Isolated {
            command.extend([
                "--instance".into(),
                "isolated".into(),
                "--home".into(),
                target.home.to_string_lossy().into_owned(),
            ]);
        }
    }
    command.push("__rex-child-dock".into());
    if let Some(srv) = server {
        command.push("--server".into());
        command.push(srv.into());
    }
    command.push(session_id.into());
    command.push(window_id.into());
    command.push(master_block_id.into());
    DockLaunchSpec {
        command,
        cwd: cwd.into(),
        label: "子会话".into(),
    }
}

/// Inspect `session.view` and `session.list_blocks` for `window_id`.
#[cfg(target_os = "macos")]
pub fn inspect_window_state(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: Option<&str>,
    tracked_children: &[String],
) -> Result<RexWindowState> {
    inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        tracked_children,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Place a spawned child under the single-Tab Master-List-Detail strategy.
#[cfg(target_os = "macos")]
#[allow(dead_code, clippy::too_many_arguments)] // The spawn path injects its existing Rex runner.
pub fn place_auto(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: Option<&str>,
    active_detail_block_id: Option<&str>,
    detail_open: bool,
    tracked_children: &[String],
    child: &AutoChildSpec<'_>,
    dock_spec: &DockLaunchSpec,
) -> Result<AutoPlaceOutcome> {
    place_auto_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        active_detail_block_id,
        detail_open,
        tracked_children,
        child,
        dock_spec,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Handle a user row selection in the dock: strictly idempotent when already active and expanded
/// (never collapses), expands from collapsed without narrow flash, or atomically swaps another
/// child into the detail slot via `session.swap_blocks` and the single minimized swap pool.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub fn select_child(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    target_block_id: &str,
    preferred_ratio: Option<f64>,
    chrome_rows: usize,
    tracked_children: &[String],
) -> Result<SelectOutcome> {
    select_child_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        current_active_block_id,
        detail_open,
        target_block_id,
        preferred_ratio,
        chrome_rows,
        tracked_children,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Explicitly collapse the detail pane and widen Master to 72%.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub fn collapse_detail(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    tracked_children: &[String],
) -> Result<SelectOutcome> {
    collapse_detail_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        current_active_block_id,
        detail_open,
        tracked_children,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Reconcile layout after one or more children exit or are manually closed (`Cmd+W`).
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub fn reconcile_after_child_exit(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: Option<&str>,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    tracked_children: &[String],
) -> Result<ReconcileOutcome> {
    reconcile_after_child_exit_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        current_active_block_id,
        detail_open,
        tracked_children,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Event-driven one-shot guard against Rex.app 1.0.2 overwriting a newly created `move_block`
/// vertical split to `0.5` ~15-50ms after expansion. Returns `Ok(true)` if repaired.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub fn guard_new_split_ratio(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    expected_split_id: &str,
    expected_ratio: f64,
    tracked_children: &[String],
) -> Result<bool> {
    guard_new_split_ratio_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        current_active_block_id,
        expected_split_id,
        expected_ratio,
        tracked_children,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Recompute and apply adaptive `28% + min 12 rows` height after an outer Rex window height
/// change, while respecting manual user divider drags.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub fn sync_dock_height(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    last_applied_ratio: Option<f64>,
    manual_override: bool,
    chrome_rows: usize,
    tracked_children: &[String],
) -> Result<HeightSyncOutcome> {
    sync_dock_height_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        current_active_block_id,
        last_applied_ratio,
        manual_override,
        chrome_rows,
        tracked_children,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Strategy 1 recovery when the dock disconnects unexpectedly: surface every hidden detached child
/// as a right-aligned minimized floating layer so zero children ever vanish from Rex UI.
#[cfg(target_os = "macos")]
pub fn recover_on_dock_disconnect(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    tracked_children: &[String],
) -> Result<usize> {
    recover_on_dock_disconnect_with(
        session_id,
        window_id,
        master_block_id,
        tracked_children,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

/// Reopen the dock (or ensure `target_block_id` is visible in the detail slot), re-absorbing any
/// excess minimized/floating children of this window cleanly back into the dock pool.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub fn ensure_dock_open(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    existing_dock_block_id: Option<&str>,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    focus_target_block_id: Option<&str>,
    preferred_ratio: Option<f64>,
    chrome_rows: usize,
    tracked_children: &[String],
    dock_spec: &DockLaunchSpec,
) -> Result<EnsureDockOutcome> {
    ensure_dock_open_with(
        session_id,
        window_id,
        master_block_id,
        existing_dock_block_id,
        current_active_block_id,
        detail_open,
        focus_target_block_id,
        preferred_ratio,
        chrome_rows,
        tracked_children,
        dock_spec,
        |args| rex::run_rex_bounded(server, args, RPC_TIMEOUT),
    )
}

impl<'a> AutoChildSpec<'a> {
    pub(crate) fn split_args(&self, session_id: &'a str, master: &'a str) -> Vec<&'a str> {
        let mut args = vec![
            "split",
            "-s",
            session_id,
            "-b",
            master,
            "--split=right",
            "--ratio",
            "46",
            "--cwd",
            self.cwd,
            "--interactive",
        ];
        if self.keep_open {
            args.push("--keep-open");
        }
        args.extend(["--label", self.label, "--focus=false", "--json", "--"]);
        args.extend_from_slice(self.command);
        args
    }

    pub(crate) fn shell_block(&self) -> Value {
        self.shell_block_with_size(None)
    }

    pub(crate) fn shell_block_with_size(&self, size: Option<TerminalSize>) -> Value {
        let mut options = json!({
            "command": self.command,
            "cwd": self.cwd,
            "interactive": true,
            "exit": {"on_completion": !self.keep_open}
        });
        if let Some(sz) = size.filter(|s| s.owned) {
            options["size"] = sz.to_options_json();
        }
        json!({
            "flavor": "com.superlogical.terminal.shell",
            "label": self.label,
            "options": options
        })
    }
}

fn layout_contains(node: &Value, block_id: &str) -> bool {
    if node["block_id"].as_str() == Some(block_id) {
        return true;
    }
    let Some(split) = node.get("split").filter(|v| v.is_object()) else {
        return false;
    };
    layout_contains(&split["before"], block_id) || layout_contains(&split["after"], block_id)
}

fn find_vertical_split(node: &Value, dock_id: &str, detail_id: &str) -> Option<(String, f64)> {
    let split = node.get("split").filter(|v| v.is_object())?;
    if split["direction"].as_str() == Some("vertical")
        && layout_contains(&split["before"], dock_id)
        && layout_contains(&split["after"], detail_id)
    {
        let id = split["split_id"].as_str()?.to_owned();
        let ratio = split["ratio"].as_f64()?;
        return Some((id, ratio));
    }
    find_vertical_split(&split["before"], dock_id, detail_id)
        .or_else(|| find_vertical_split(&split["after"], dock_id, detail_id))
}

pub fn inspect_window_state_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: Option<&str>,
    tracked_children: &[String],
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<RexWindowState> {
    let payload = json!({"session_id": session_id}).to_string();
    let mut read = |method: &str| -> Result<Value> {
        Ok(serde_json::from_slice(&run(&[
            "api", "call", method, &payload,
        ])?)?)
    };
    let view = read("session.view")?;
    let list = read("session.list_blocks")?;
    let window = view["windows"]
        .as_array()
        .and_then(|windows| windows.iter().find(|w| w["window_id"] == window_id))
        .context("missing parent window")?;
    let mut state = RexWindowState {
        focused_block_id: window["focused_block_id"].as_str().map(str::to_owned),
        ..Default::default()
    };
    let tracked = |id: &str| {
        id != master_block_id
            && Some(id) != dock_block_id
            && tracked_children.iter().any(|child| child == id)
    };
    let mut tiled_layout = None;
    for layer in window["layers"]
        .as_array()
        .context("missing window layers")?
    {
        if layer["kind"] == "tiled" {
            tiled_layout = layer.get("layout");
        }
        if layer.get("blocks") == Some(&Value::Null) {
            continue;
        }
        for block in layer["blocks"].as_array().context("missing layer blocks")? {
            let id = block["block_id"].as_str().context("missing block_id")?;
            state.master_present |= id == master_block_id;
            state.dock_present |= Some(id) == dock_block_id;
            if layer["kind"] == "tiled" {
                state.all_tiled_blocks.push(id.into());
                if tracked(id) {
                    state.tiled_children.push(id.into());
                }
            } else if tracked(id) {
                state.floating_children.push(FloatingBlock {
                    block_id: id.into(),
                    layer_id: layer["layer_id"]
                        .as_str()
                        .context("missing layer_id")?
                        .into(),
                    minimized: layer["state"] == "minimized",
                });
            }
        }
    }
    if let (Some(layout), Some(dock), Some(detail)) = (
        tiled_layout,
        dock_block_id.filter(|_| state.dock_present),
        state.tiled_children.first().map(String::as_str),
    ) {
        if let Some((split_id, ratio)) = find_vertical_split(layout, dock, detail) {
            state.vertical_split_id = Some(split_id);
            state.vertical_split_ratio = Some(ratio);
        }
    }
    for block in list["blocks"]
        .as_array()
        .context("missing session blocks")?
    {
        let id = block["block_id"].as_str().context("missing block_id")?;
        state.all_session_blocks.push(id.into());
        if block["placement"] == "detached" && tracked(id) {
            state.detached_children.push(id.into());
        }
    }
    Ok(state)
}

fn member<'a>(ids: &'a [String], id: Option<&str>) -> Option<&'a str> {
    ids.iter()
        .find(|candidate| Some(candidate.as_str()) == id)
        .map(String::as_str)
}

struct Session<'a, F> {
    id: &'a str,
    window_id: &'a str,
    master: Option<&'a str>,
    run: F,
}

impl<'a, F: FnMut(&[&str]) -> Result<Vec<u8>>> Session<'a, F> {
    fn new(
        id: &'a str,
        window_id: &'a str,
        master: &'a str,
        state: &RexWindowState,
        run: F,
    ) -> Self {
        Self {
            id,
            window_id,
            master: state.master_present.then_some(master),
            run,
        }
    }

    fn call(&mut self, method: &str, mut payload: Value) -> Result<Vec<u8>> {
        payload["session_id"] = json!(self.id);
        (self.run)(&["api", "call", method, &payload.to_string()])
    }

    fn terminal_size(&mut self, block_id: &str) -> Option<TerminalSize> {
        let raw = self
            .call(
                "com.superlogical.terminal.size",
                json!({"block_id": block_id, "args": {}}),
            )
            .ok()?;
        let val: Value = serde_json::from_slice(&raw).ok()?;
        TerminalSize::from_json(&val)
    }

    fn presize_if_unowned(&mut self, target_block_id: &str, desired: TerminalSize) {
        if !desired.owned {
            return;
        }
        let Some(current) = self.terminal_size(target_block_id) else {
            return;
        };
        if current.owned {
            return;
        }
        let _ = self.call(
            "com.superlogical.terminal.resize",
            json!({
                "block_id": target_block_id,
                "args": desired.to_options_json()
            }),
        );
    }

    fn adaptive_ratio(&mut self, preferred_ratio: Option<f64>, chrome_rows: usize) -> f64 {
        if let Some(r) = preferred_ratio {
            return r.clamp(DOCK_HEIGHT_MIN_RATIO, DOCK_HEIGHT_MAX_RATIO);
        }
        let Some(master) = self.master else {
            return DOCK_HEIGHT_RATIO;
        };
        let Some(sz) = self.terminal_size(master).filter(|s| s.owned) else {
            return DOCK_HEIGHT_RATIO;
        };
        compute_dock_height_ratio(sz.rows as usize, chrome_rows)
    }

    fn estimated_detail_size(
        &mut self,
        detail: Option<&str>,
        dock: Option<&str>,
        ratio: f64,
        chrome_rows: usize,
    ) -> Option<TerminalSize> {
        if let Some(d) = detail {
            if let Some(sz) = self.terminal_size(d).filter(|s| s.owned) {
                return Some(sz);
            }
        }
        let master = self.master?;
        let m_sz = self.terminal_size(master).filter(|s| s.owned)?;
        let cols = dock
            .and_then(|d| self.terminal_size(d))
            .filter(|s| s.owned)
            .map(|s| s.columns)
            .unwrap_or_else(|| {
                ((m_sz.columns as f64) * (1.0 - MASTER_RATIO_EXPANDED) / MASTER_RATIO_EXPANDED)
                    .round()
                    .max(40.0) as u32
            });
        let total = m_sz.rows as f64 + chrome_rows as f64;
        let est_rows = ((1.0 - ratio) * total - chrome_rows as f64)
            .round()
            .max(8.0) as u32;
        Some(TerminalSize {
            columns: cols,
            rows: est_rows,
            cell_width_px: m_sz.cell_width_px,
            cell_height_px: m_sz.cell_height_px,
            owned: true,
        })
    }

    fn move_after(
        &mut self,
        block: &str,
        anchor: &str,
        direction: &str,
        ratio: f64,
    ) -> Result<Option<String>> {
        let raw = self.call(
            "session.move_block",
            json!({
                "block_id": block, "anchor_block_id": anchor,
                "direction": direction, "side": "after", "ratio": ratio
            }),
        )?;
        let val = serde_json::from_slice::<Value>(&raw).unwrap_or_default();
        Ok(val["created_split_id"].as_str().map(str::to_owned))
    }

    fn swap_blocks(&mut self, block: &str, other: &str) -> Result<()> {
        self.call(
            "session.swap_blocks",
            json!({"block_id": block, "other_block_id": other}),
        )?;
        Ok(())
    }

    fn detach(&mut self, block: &str) -> Result<()> {
        self.call("session.detach_block", json!({"block_id": block}))?;
        Ok(())
    }

    fn set_layer_minimized(&mut self, layer_id: &str) -> Result<()> {
        self.call(
            "session.set_layer_state",
            json!({"layer_id": layer_id, "state": "minimized"}),
        )?;
        Ok(())
    }

    fn float_minimized(&mut self, block: &str, bounds: [f64; 4]) -> Result<()> {
        let raw = self.call(
            "session.float_block",
            json!({"block_id": block, "bounds": bounds}),
        )?;
        let layer: Value = serde_json::from_slice(&raw)?;
        let layer_id = layer["layer_id"]
            .as_str()
            .context("Rex returned no floating layer_id")?;
        self.set_layer_minimized(layer_id)
    }

    fn resize_master(&mut self, dock: &str, ratio: f64) -> Result<()> {
        let Some(master) = self.master else {
            return Ok(());
        };
        self.call(
            "session.resize_pane",
            json!({
                "before_block_id": master, "after_block_id": dock,
                "direction": "horizontal", "ratio": ratio
            }),
        )?;
        Ok(())
    }

    fn resize_vertical(&mut self, dock: &str, detail: &str, ratio: f64) -> Result<()> {
        self.call(
            "session.resize_pane",
            json!({
                "before_block_id": dock, "after_block_id": detail,
                "direction": "vertical", "ratio": ratio
            }),
        )?;
        Ok(())
    }

    fn create_detached_child(
        &mut self,
        child: &AutoChildSpec<'_>,
        size: Option<TerminalSize>,
    ) -> Result<Option<String>> {
        let raw = self.call("session.new_block", child.shell_block_with_size(size))?;
        Ok(rex::parse_created_target(&raw).block_id)
    }

    /// Create a hidden child directly inside a single minimized floating layer so subsequent
    /// switches can swap atomically via `session.swap_blocks` with zero visible split churn.
    fn create_pooled_child(
        &mut self,
        child: &AutoChildSpec<'_>,
        size: Option<TerminalSize>,
        dock_ratio: f64,
    ) -> Result<Option<String>> {
        let raw = self.call(
            "session.new_layer",
            json!({
                "window_id": self.window_id,
                "bounds": pool_bounds(dock_ratio),
                "focus": false,
                "layout": {"block": child.shell_block_with_size(size)}
            }),
        )?;
        let val: Value = serde_json::from_slice(&raw).unwrap_or_default();
        let block_id = rex::parse_created_target(&raw).block_id;
        if let Some(layer_id) = val["layer_id"].as_str() {
            if let Err(err) = self.set_layer_minimized(layer_id) {
                if let Some(bid) = block_id.as_deref() {
                    let _ = self.detach(bid);
                }
                return Err(err);
            }
        }
        Ok(block_id)
    }

    fn create_dock_above(
        &mut self,
        anchor: &str,
        spec: &DockLaunchSpec,
        ratio: f64,
    ) -> Result<(String, Option<String>)> {
        let raw = self.call(
            "session.new_split",
            json!({
                "anchor_id": anchor, "direction": "vertical", "side": "before",
                "ratio": ratio, "focus": false,
                "layout": {"block": {
                    "flavor": "com.superlogical.terminal.shell", "label": spec.label,
                    "options": {
                        "command": spec.command, "cwd": spec.cwd, "shell": "none",
                        "exit": {"on_completion": true}
                    }
                }}
            }),
        )?;
        let dock_id = rex::parse_created_target(&raw)
            .block_id
            .context("Rex returned no dock block_id")?;
        let split_id = serde_json::from_slice::<Value>(&raw).ok().and_then(|v| {
            v["split_ids"]
                .as_array()?
                .first()?
                .as_str()
                .map(str::to_owned)
        });
        Ok((dock_id, split_id))
    }

    fn ensure_tiled(
        &mut self,
        state: &RexWindowState,
        dock: Option<&str>,
        child: &str,
    ) -> Result<()> {
        if !state.tiled_children.iter().any(|id| id == child) {
            let anchor = self
                .master
                .or(dock)
                .or_else(|| state.tiled_anchor(child))
                .context("missing Rex anchor for child")?;
            self.move_after(child, anchor, "horizontal", MASTER_RATIO_EXPANDED)?;
        }
        Ok(())
    }

    /// Open the dock above `chosen`, keeping at most one existing minimized floating child as the
    /// swap pool and detaching any excess placed children. Returns `(dock_id, has_minimized_pool,
    /// created_vertical_split_id)`.
    fn open_dock(
        &mut self,
        state: &RexWindowState,
        chosen: &str,
        spec: &DockLaunchSpec,
        dock_ratio: f64,
    ) -> Result<(String, bool, Option<String>)> {
        self.ensure_tiled(state, None, chosen)?;
        let (dock, created_split_id) = self.create_dock_above(chosen, spec, dock_ratio)?;
        let mut kept_pool: Option<&str> = None;
        for floating in &state.floating_children {
            if floating.block_id == chosen {
                continue;
            }
            if floating.minimized && kept_pool.is_none() {
                kept_pool = Some(&floating.block_id);
            } else {
                self.detach(&floating.block_id)?;
            }
        }
        for id in &state.tiled_children {
            if id != chosen {
                self.detach(id)?;
            }
        }
        // A user-edited split tree may not have a shared horizontal border.
        if let Err(error) = self.resize_master(&dock, MASTER_RATIO_EXPANDED) {
            eprintln!("Cannot resize Rex master after opening dock: {error:#}");
        }
        Ok((dock, kept_pool.is_some(), created_split_id))
    }

    /// Switch or expand `target` into the detail slot.
    /// - When switching (`current = Some(old)`): uses atomic `session.swap_blocks` through the
    ///   single minimized swap pool so ZERO splits are created in the visible tiled layer.
    /// - When expanding (`current = None`): widens Master to 54% FIRST, then places `target`
    ///   directly at full width below `dock` using the adaptive height ratio.
    fn show_detail(
        &mut self,
        state: &RexWindowState,
        dock: &str,
        current: Option<&str>,
        target: &str,
        preferred_ratio: Option<f64>,
        chrome_rows: usize,
    ) -> Result<(Option<String>, Option<f64>)> {
        if let Some(old) = current {
            if old == target {
                return Ok((None, state.vertical_split_ratio));
            }
            if let Some(old_sz) = self.terminal_size(old).filter(|s| s.owned) {
                self.presize_if_unowned(target, old_sz);
            }
            if let Some(floating) = state.floating_block(target) {
                // 1-RPC atomic swap with block already in a floating layer!
                self.swap_blocks(old, target)?;
                if !floating.minimized {
                    let _ = self.set_layer_minimized(&floating.layer_id);
                }
            } else if let Some(parked) = state.minimized_pool_block() {
                // Stage detached `target` inside the hidden minimized pool, atomically swap in the
                // visible tiled layer, then detach `old` out of the hidden pool.
                self.move_after(target, &parked.block_id, "vertical", 0.5)?;
                self.swap_blocks(old, target)?;
                self.detach(old)?;
            } else {
                // Pool missing (e.g. parked block closed): preserve outer v_split_id via vertical
                // inner split, then float `old` into a fresh minimized pool for future atomic swaps.
                let ratio = state
                    .vertical_split_ratio
                    .unwrap_or_else(|| self.adaptive_ratio(preferred_ratio, chrome_rows));
                self.move_after(target, old, "vertical", 0.05)?;
                if self.float_minimized(old, pool_bounds(ratio)).is_err() {
                    self.detach(old)?;
                }
            }
            return Ok((None, state.vertical_split_ratio));
        }

        // Expanding from collapsed: widen right column FIRST so `target` never sees 28% width!
        let ratio = self.adaptive_ratio(preferred_ratio, chrome_rows);
        self.resize_master(dock, MASTER_RATIO_EXPANDED)?;
        // If `target` is the sole block inside the minimized pool and another detached child
        // exists, park that detached child into the pool first so the pool stays alive.
        if let Some(floating) = state.floating_block(target) {
            if floating.minimized && state.layer_block_count(&floating.layer_id) == 1 {
                if let Some(other) = state
                    .detached_children
                    .iter()
                    .find(|id| id.as_str() != target)
                {
                    let _ = self.move_after(other, target, "vertical", 0.5);
                }
            }
        }
        if let Some(est) = self.estimated_detail_size(None, Some(dock), ratio, chrome_rows) {
            self.presize_if_unowned(target, est);
        }
        let created_split = self.move_after(target, dock, "vertical", ratio)?;
        Ok((created_split, Some(ratio)))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn place_auto_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: Option<&str>,
    active_detail_block_id: Option<&str>,
    detail_open: bool,
    tracked_children: &[String],
    child: &AutoChildSpec<'_>,
    dock_spec: &DockLaunchSpec,
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<AutoPlaceOutcome> {
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        tracked_children,
        &mut run,
    )?;
    ensure!(state.master_present, "missing Rex master block");
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    let (
        dock_block_id,
        active_block_id,
        detail_open,
        has_pool,
        created_vertical_split_id,
        dock_ratio,
    ) = if state.dock_present {
        let ratio = state
            .vertical_split_ratio
            .unwrap_or_else(|| session.adaptive_ratio(None, DEFAULT_CHROME_ROWS));
        (
            dock_block_id.map(str::to_owned),
            active_detail_block_id.map(str::to_owned),
            detail_open,
            state.minimized_pool_block().is_some(),
            None,
            ratio,
        )
    } else if let Some(chosen) = state.preferred_child(active_detail_block_id) {
        let ratio = session.adaptive_ratio(None, DEFAULT_CHROME_ROWS);
        let (dock, has_pool, created_split) =
            session.open_dock(&state, chosen, dock_spec, ratio)?;
        (
            Some(dock),
            Some(chosen.into()),
            true,
            has_pool,
            created_split,
            ratio,
        )
    } else {
        let raw = (session.run)(&child.split_args(session_id, master_block_id))?;
        let created_block_id = rex::parse_created_target(&raw).block_id;
        return Ok(AutoPlaceOutcome {
            placement: "split",
            active_block_id: created_block_id.clone(),
            created_block_id,
            dock_block_id: None,
            detail_open: true,
            created_vertical_split_id: None,
            vertical_ratio: None,
        });
    };
    let detail_size = session.estimated_detail_size(
        detail_open
            .then_some(active_block_id.as_deref())
            .flatten()
            .filter(|id| state.tiled_children.iter().any(|t| t == id)),
        dock_block_id.as_deref(),
        dock_ratio,
        DEFAULT_CHROME_ROWS,
    );
    let created_block_id = if has_pool {
        session.create_detached_child(child, detail_size)?
    } else {
        session.create_pooled_child(child, detail_size, dock_ratio)?
    };
    Ok(AutoPlaceOutcome {
        placement: "dock",
        created_block_id,
        dock_block_id,
        active_block_id,
        detail_open,
        created_vertical_split_id,
        vertical_ratio: Some(dock_ratio),
    })
}

/// Strictly idempotent selection/expansion: clicking/double-clicking the active expanded row
/// never collapses the detail slot.
#[allow(clippy::too_many_arguments)]
pub fn select_child_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    target_block_id: &str,
    preferred_ratio: Option<f64>,
    chrome_rows: usize,
    tracked_children: &[String],
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<SelectOutcome> {
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        Some(dock_block_id),
        tracked_children,
        &mut run,
    )?;
    ensure!(
        state.live_ids().any(|id| id == target_block_id),
        "missing Rex child block"
    );
    let anchor = if state.dock_present {
        dock_block_id
    } else {
        ensure!(!state.master_present, "missing Rex dock");
        state
            .tiled_anchor(target_block_id)
            .context("missing Rex detail anchor")?
    };
    let shown = state
        .tiled_detail(current_active_block_id)
        .filter(|_| detail_open);
    if shown == Some(target_block_id) {
        return Ok(SelectOutcome {
            active_block_id: Some(target_block_id.into()),
            detail_open: true,
            created_vertical_split_id: None,
            vertical_ratio: state.vertical_split_ratio,
        });
    }
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    let (created_vertical_split_id, vertical_ratio) = session.show_detail(
        &state,
        anchor,
        shown,
        target_block_id,
        preferred_ratio,
        chrome_rows,
    )?;
    Ok(SelectOutcome {
        active_block_id: Some(target_block_id.into()),
        detail_open: true,
        created_vertical_split_id,
        vertical_ratio,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn collapse_detail_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    tracked_children: &[String],
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<SelectOutcome> {
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        Some(dock_block_id),
        tracked_children,
        &mut run,
    )?;
    let anchor = if state.dock_present {
        dock_block_id
    } else {
        ensure!(!state.master_present, "missing Rex dock");
        state
            .tiled_anchor(current_active_block_id.unwrap_or_default())
            .context("missing Rex detail anchor")?
    };
    let shown = state
        .tiled_detail(current_active_block_id)
        .filter(|_| detail_open);
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    if let Some(old) = shown {
        session.detach(old)?;
        session.resize_master(anchor, MASTER_RATIO_COLLAPSED)?;
    }
    Ok(SelectOutcome {
        active_block_id: shown
            .map(str::to_owned)
            .or_else(|| current_active_block_id.map(str::to_owned))
            .or_else(|| state.all_live_children().into_iter().next()),
        detail_open: false,
        created_vertical_split_id: None,
        vertical_ratio: None,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn reconcile_after_child_exit_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: Option<&str>,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    tracked_children: &[String],
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<ReconcileOutcome> {
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        tracked_children,
        &mut run,
    )?;
    let live = state.all_live_children();
    let closed_children = tracked_children
        .iter()
        .filter(|id| !state.all_session_blocks.contains(id) && !live.contains(id))
        .cloned()
        .collect();
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    let dock = dock_block_id.filter(|_| state.dock_present);
    if live.len() <= 1 {
        if let Some(sole) = live.first() {
            session.ensure_tiled(&state, dock, sole)?;
        }
        return Ok(ReconcileOutcome {
            active_block_id: live.first().cloned(),
            detail_open: !live.is_empty(),
            close_dock: state.dock_present,
            toast: None,
            closed_children,
            live_children: live,
            vertical_split_id: None,
            vertical_split_ratio: None,
        });
    }
    if let Some(dock) = dock {
        if detail_open && member(&state.tiled_children, current_active_block_id).is_none() {
            session.resize_master(dock, MASTER_RATIO_COLLAPSED)?;
            return Ok(ReconcileOutcome {
                active_block_id: live.first().cloned(),
                detail_open: false,
                close_dock: false,
                toast: Some("子会话已关闭".into()),
                closed_children,
                live_children: live,
                vertical_split_id: None,
                vertical_split_ratio: None,
            });
        }
    }
    Ok(ReconcileOutcome {
        active_block_id: Some(
            member(&live, current_active_block_id)
                .unwrap_or(&live[0])
                .into(),
        ),
        detail_open,
        close_dock: false,
        toast: None,
        closed_children,
        live_children: live,
        vertical_split_id: state.vertical_split_id,
        vertical_split_ratio: state.vertical_split_ratio,
    })
}

/// Repair Rex.app 1.0.2's upstream 0.5 reset on a newly created `move_block` vertical split.
#[allow(clippy::too_many_arguments)]
pub fn guard_new_split_ratio_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    expected_split_id: &str,
    expected_ratio: f64,
    tracked_children: &[String],
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<bool> {
    if (expected_ratio - 0.5).abs() <= 0.015 {
        return Ok(false);
    }
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        Some(dock_block_id),
        tracked_children,
        &mut run,
    )?;
    if !state.dock_present || state.vertical_split_id.as_deref() != Some(expected_split_id) {
        return Ok(false);
    }
    let Some(actual) = state.vertical_split_ratio else {
        return Ok(false);
    };
    if (actual - 0.5).abs() >= 1e-6 {
        return Ok(false);
    }
    let Some(detail) = state.tiled_detail(current_active_block_id) else {
        return Ok(false);
    };
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    session.resize_vertical(dock_block_id, detail, expected_ratio)?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
pub fn sync_dock_height_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    last_applied_ratio: Option<f64>,
    manual_override: bool,
    chrome_rows: usize,
    tracked_children: &[String],
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<HeightSyncOutcome> {
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        Some(dock_block_id),
        tracked_children,
        &mut run,
    )?;
    let Some(detail) = state
        .tiled_detail(current_active_block_id)
        .filter(|_| state.dock_present)
    else {
        return Ok(HeightSyncOutcome {
            master_rows: None,
            chrome_rows,
            applied_ratio: last_applied_ratio,
            manual_override_detected: false,
        });
    };
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    let Some(m_sz) = session.terminal_size(master_block_id).filter(|s| s.owned) else {
        return Ok(HeightSyncOutcome {
            master_rows: None,
            chrome_rows,
            applied_ratio: last_applied_ratio,
            manual_override_detected: false,
        });
    };
    let d_sz = session.terminal_size(dock_block_id).filter(|s| s.owned);
    let dt_sz = session.terminal_size(detail).filter(|s| s.owned);
    let observed_chrome = match (d_sz, dt_sz) {
        (Some(d), Some(dt)) => {
            let sum = d.rows.saturating_add(dt.rows);
            m_sz.rows
                .checked_sub(sum)
                .map(|diff| diff as usize)
                .filter(|&diff| diff <= 8)
                .unwrap_or(chrome_rows)
        }
        _ => chrome_rows,
    };
    let actual_ratio = state.vertical_split_ratio;
    if !manual_override {
        if let (Some(actual), Some(last)) = (actual_ratio, last_applied_ratio) {
            if (actual - last).abs() > 0.015 {
                return Ok(HeightSyncOutcome {
                    master_rows: Some(m_sz.rows as usize),
                    chrome_rows: observed_chrome,
                    applied_ratio: Some(actual),
                    manual_override_detected: true,
                });
            }
        }
    }
    if manual_override {
        return Ok(HeightSyncOutcome {
            master_rows: Some(m_sz.rows as usize),
            chrome_rows: observed_chrome,
            applied_ratio: actual_ratio.or(last_applied_ratio),
            manual_override_detected: false,
        });
    }
    let target = compute_dock_height_ratio(m_sz.rows as usize, observed_chrome);
    if actual_ratio.is_none_or(|actual| (actual - target).abs() > 0.008) {
        session.resize_vertical(dock_block_id, detail, target)?;
        return Ok(HeightSyncOutcome {
            master_rows: Some(m_sz.rows as usize),
            chrome_rows: observed_chrome,
            applied_ratio: Some(target),
            manual_override_detected: false,
        });
    }
    Ok(HeightSyncOutcome {
        master_rows: Some(m_sz.rows as usize),
        chrome_rows: observed_chrome,
        applied_ratio: actual_ratio.or(Some(target)),
        manual_override_detected: false,
    })
}

pub fn recover_on_dock_disconnect_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    tracked_children: &[String],
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<usize> {
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        None,
        tracked_children,
        &mut run,
    )?;
    if state.all_tiled_blocks.is_empty() {
        return Ok(0);
    }
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    for id in &state.detached_children {
        let anchor = session
            .master
            .or_else(|| state.tiled_anchor(id))
            .context("missing Rex recovery anchor")?;
        session.move_after(id, anchor, "horizontal", MASTER_RATIO_EXPANDED)?;
        session.float_minimized(id, RIGHT_FLOAT_BOUNDS)?;
    }
    Ok(state.detached_children.len())
}

#[allow(clippy::too_many_arguments)]
pub fn ensure_dock_open_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    existing_dock_block_id: Option<&str>,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    focus_target_block_id: Option<&str>,
    preferred_ratio: Option<f64>,
    chrome_rows: usize,
    tracked_children: &[String],
    dock_spec: &DockLaunchSpec,
    mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<EnsureDockOutcome> {
    let state = inspect_window_state_with(
        session_id,
        window_id,
        master_block_id,
        existing_dock_block_id,
        tracked_children,
        &mut run,
    )?;
    let mut session = Session::new(session_id, window_id, master_block_id, &state, run);
    let live_children = state.live_child_count();
    let target = focus_target_block_id.filter(|target| state.live_ids().any(|id| id == *target));
    let Some(chosen) = target.or_else(|| state.preferred_child(current_active_block_id)) else {
        return Ok(EnsureDockOutcome {
            dock_block_id: None,
            active_block_id: None,
            detail_open: false,
            live_children: 0,
            created_vertical_split_id: None,
            vertical_ratio: None,
        });
    };
    let dock = existing_dock_block_id.filter(|_| state.dock_present);
    if live_children == 1 {
        session.ensure_tiled(&state, dock, chosen)?;
        return Ok(EnsureDockOutcome {
            dock_block_id: None,
            active_block_id: Some(chosen.into()),
            detail_open: true,
            live_children,
            created_vertical_split_id: None,
            vertical_ratio: None,
        });
    }
    let (dock, detail_open, created_vertical_split_id, vertical_ratio) = if let Some(dock) = dock {
        // Keep at most 1 minimized floating child as the swap pool (if `target` will swap with
        // the tiled detail pane, `target`'s layer becomes the pool) and detach extra floats.
        let mut kept_pool = false;
        let shown = state
            .tiled_detail(current_active_block_id)
            .filter(|_| detail_open);
        let target_replaces_pool =
            shown.is_some() && target.is_some_and(|t| state.floating_block(t).is_some());
        for floating in &state.floating_children {
            if Some(floating.block_id.as_str()) == target {
                continue;
            }
            if floating.minimized && !kept_pool && !target_replaces_pool {
                kept_pool = true;
            } else {
                session.detach(&floating.block_id)?;
            }
        }
        let (created_split, v_ratio) = if let Some(target) = target {
            session.show_detail(&state, dock, shown, target, preferred_ratio, chrome_rows)?
        } else {
            (None, state.vertical_split_ratio)
        };
        (
            dock.to_owned(),
            target.is_some() || detail_open,
            created_split,
            v_ratio,
        )
    } else {
        let ratio = session.adaptive_ratio(preferred_ratio, chrome_rows);
        let (dock, _, created_split) = session.open_dock(&state, chosen, dock_spec, ratio)?;
        (dock, true, created_split, Some(ratio))
    };
    Ok(EnsureDockOutcome {
        dock_block_id: Some(dock),
        active_block_id: Some(chosen.into()),
        detail_open,
        live_children,
        created_vertical_split_id,
        vertical_ratio,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn children() -> Vec<String> {
        vec!["a".into(), "b".into(), "c".into()]
    }

    fn runner<'a>(
        tiled: &[&str],
        floating: &[&str],
        detached: &[&str],
        calls: &'a mut Vec<(String, Value)>,
    ) -> impl FnMut(&[&str]) -> Result<Vec<u8>> + 'a {
        runner_with_layout(tiled, floating, detached, None, None, calls)
    }

    fn runner_with_layout<'a>(
        tiled: &[&str],
        floating: &[&str],
        detached: &[&str],
        v_split: Option<(&str, f64, &str, &str)>,
        sizes: Option<Vec<(String, Value)>>,
        calls: &'a mut Vec<(String, Value)>,
    ) -> impl FnMut(&[&str]) -> Result<Vec<u8>> + 'a {
        let blocks = |ids: &[&str]| {
            ids.iter()
                .map(|id| json!({"block_id":id}))
                .collect::<Vec<_>>()
        };
        let tiled_layout = match v_split {
            Some((split_id, ratio, dock_id, detail_id)) => json!({
                "rect": [0, 0, 1, 1],
                "split": {
                    "split_id": "h-split", "direction": "horizontal", "ratio": 0.54,
                    "before": {"rect": [0, 0, 0.54, 1], "block_id": "m"},
                    "after": {
                        "rect": [0.54, 0, 0.46, 1],
                        "split": {
                            "split_id": split_id, "direction": "vertical", "ratio": ratio,
                            "before": {"rect": [0.54, 0, 0.46, ratio], "block_id": dock_id},
                            "after": {"rect": [0.54, ratio, 0.46, 1.0 - ratio], "block_id": detail_id}
                        }
                    }
                }
            }),
            None => Value::Null,
        };
        let mut layers = vec![json!({"kind":"tiled","layout":tiled_layout,"blocks":blocks(tiled)})];
        for id in floating {
            layers.push(json!({
                "kind":"floating", "layer_id":format!("layer:{id}"), "state":"minimized",
                "blocks":[{"block_id":id}]
            }));
        }
        let view = json!({"windows":[{"window_id":"w","focused_block_id":"m","layers":layers}]});
        let mut list: Vec<_> = tiled
            .iter()
            .chain(floating)
            .map(|id| json!({"block_id":id,"placement":"placed"}))
            .collect();
        list.extend(
            detached
                .iter()
                .map(|id| json!({"block_id":id,"placement":"detached"})),
        );
        let size_map: std::collections::HashMap<String, Value> =
            sizes.unwrap_or_default().into_iter().collect();
        move |args| {
            assert_eq!(&args[..2], ["api", "call"]);
            let payload: Value = serde_json::from_str(args[3])?;
            assert_eq!(payload["session_id"], "s");
            let response = match args[2] {
                "session.view" => return Ok(serde_json::to_vec(&view)?),
                "session.list_blocks" => json!({"blocks":list}),
                "com.superlogical.terminal.size" => {
                    let bid = payload["block_id"].as_str().unwrap_or("");
                    size_map.get(bid).cloned().unwrap_or_else(|| {
                        json!({"columns":80,"rows":24,"cell_width_px":0,"cell_height_px":0,"owner":null,"desired":[]})
                    })
                }
                method => {
                    let response = match method {
                        "session.new_split" => {
                            json!({"block_ids":["new-dock"],"split_ids":["new-dock-v-split"]})
                        }
                        "session.new_layer" => {
                            json!({"layer_id":"layer:new-pool","block_ids":["new-child"]})
                        }
                        "session.new_block" => json!({"block_id":"new-child"}),
                        "session.float_block" => {
                            json!({"layer_id":format!("layer:{}",payload["block_id"].as_str().unwrap())})
                        }
                        "session.move_block" => json!({"created_split_id":"created-v-split"}),
                        "session.detach_block"
                        | "session.swap_blocks"
                        | "session.resize_pane"
                        | "session.set_layer_state"
                        | "com.superlogical.terminal.resize" => json!({}),
                        _ => panic!("unexpected call {method}"),
                    };
                    calls.push((method.into(), payload));
                    response
                }
            };
            Ok(serde_json::to_vec(&response)?)
        }
    }

    #[test]
    fn adaptive_height_uses_28_percent_baseline_and_12_row_floor() {
        assert_eq!(compute_dock_height_ratio(76, 3), 0.28);
        assert_eq!(compute_dock_height_ratio(61, 3), 0.28);
        assert_eq!(compute_dock_height_ratio(50, 3), 0.283);
        assert_eq!(compute_dock_height_ratio(40, 3), 0.3488);
        assert_eq!(compute_dock_height_ratio(30, 3), 0.45);
        assert_eq!(compute_dock_height_ratio(20, 3), 0.45);
    }

    #[cfg(unix)]
    #[test]
    fn isolated_dock_forwards_the_target_before_its_subcommand() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "isolated_dock_forwards_the_target_before_its_subcommand",
            );
        }
        let home = testutil::throwaway_home().join("state");
        let dock = dock_launch_spec("AskHuman", None, "s", "w", "m", "/");
        assert_eq!(
            dock.command,
            [
                "AskHuman",
                "--instance",
                "isolated",
                "--home",
                home.to_str().unwrap(),
                "__rex-child-dock",
                "s",
                "w",
                "m"
            ]
        );
    }

    #[test]
    fn inspection_tracks_only_children_and_extracts_vertical_split_metadata() {
        let mut tracked = children();
        tracked.extend(["m", "d"].map(str::to_owned));
        let state = inspect_window_state_with(
            "s",
            "w",
            "m",
            Some("d"),
            &tracked,
            runner_with_layout(
                &["m", "user", "a"],
                &["d", "b"],
                &["c", "other"],
                Some(("v1", 0.28, "d", "a")),
                None,
                &mut vec![],
            ),
        )
        .unwrap();
        assert!(state.master_present && state.dock_present);
        assert_eq!(state.focused_block_id.as_deref(), Some("m"));
        assert_eq!(state.vertical_split_id.as_deref(), Some("v1"));
        assert_eq!(state.vertical_split_ratio, Some(0.28));
        assert_eq!(state.all_tiled_blocks, ["m", "user", "a"]);
        assert_eq!(
            state.all_session_blocks,
            ["m", "user", "a", "d", "b", "c", "other"]
        );
        assert_eq!(state.tiled_children, ["a"]);
        assert_eq!(
            state.floating_children,
            [FloatingBlock {
                layer_id: "layer:b".into(),
                block_id: "b".into(),
                minimized: true
            }]
        );
        assert_eq!(state.detached_children, ["c"]);
        assert_eq!(state.all_live_children(), children());
    }

    #[test]
    fn selecting_active_expanded_row_is_idempotent_and_explicit_collapse_widens_master() {
        let mut calls = vec![];
        let noop = select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            true,
            "a",
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            runner(&["m", "d", "a"], &["b"], &["c"], &mut calls),
        )
        .unwrap();
        assert_eq!(noop.active_block_id.as_deref(), Some("a"));
        assert!(noop.detail_open);
        assert!(calls.is_empty());

        let collapsed = collapse_detail_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            true,
            &children(),
            runner(&["m", "d", "a"], &["b"], &["c"], &mut calls),
        )
        .unwrap();
        assert_eq!(collapsed.active_block_id.as_deref(), Some("a"));
        assert!(!collapsed.detail_open);
        assert_eq!(
            calls,
            [
                (
                    "session.detach_block".into(),
                    json!({"session_id":"s","block_id":"a"})
                ),
                (
                    "session.resize_pane".into(),
                    json!({"session_id":"s","before_block_id":"m","after_block_id":"d","direction":"horizontal","ratio":0.72})
                ),
            ]
        );
    }

    #[test]
    fn expanding_widens_master_first_preserves_pool_and_returns_created_split_id() {
        let mut calls = vec![];
        let expanded = select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            false,
            "b",
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            runner(&["m", "d"], &["b"], &["a", "c"], &mut calls),
        )
        .unwrap();
        assert_eq!(expanded.active_block_id.as_deref(), Some("b"));
        assert!(expanded.detail_open);
        assert_eq!(
            expanded.created_vertical_split_id.as_deref(),
            Some("created-v-split")
        );
        assert_eq!(expanded.vertical_ratio, Some(0.28));
        // 1. Widen Master 72% -> 54% FIRST, 2. keep pool alive with detached "a", 3. place "b"!
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "session.resize_pane");
        assert_eq!(calls[0].1["ratio"], 0.54);
        assert_eq!(calls[1].0, "session.move_block");
        assert_eq!(calls[1].1["block_id"], "a");
        assert_eq!(calls[1].1["anchor_block_id"], "b");
        assert_eq!(calls[2].0, "session.move_block");
        assert_eq!(calls[2].1["block_id"], "b");
        assert_eq!(calls[2].1["anchor_block_id"], "d");
        assert_eq!(calls[2].1["ratio"], 0.28);
    }

    #[test]
    fn switch_uses_one_rpc_atomic_swap_with_pooled_child_and_stages_detached_children() {
        // Target "b" is already in the minimized swap pool -> 1-RPC atomic swap!
        let mut calls = vec![];
        let selected = select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            true,
            "b",
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            runner(&["m", "d", "a"], &["b"], &["c"], &mut calls),
        )
        .unwrap();
        assert_eq!(selected.active_block_id.as_deref(), Some("b"));
        assert!(selected.detail_open);
        assert_eq!(
            calls,
            [(
                "session.swap_blocks".into(),
                json!({"session_id":"s","block_id":"a","other_block_id":"b"})
            )]
        );

        // Target "c" is detached while "b" is in the minimized pool -> stage in pool, atomic swap, detach old!
        calls.clear();
        let staged = select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            true,
            "c",
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            runner(&["m", "d", "a"], &["b"], &["c"], &mut calls),
        )
        .unwrap();
        assert_eq!(staged.active_block_id.as_deref(), Some("c"));
        assert!(staged.detail_open);
        assert_eq!(
            calls,
            [
                (
                    "session.move_block".into(),
                    json!({"session_id":"s","block_id":"c","anchor_block_id":"b","direction":"vertical","side":"after","ratio":0.5})
                ),
                (
                    "session.swap_blocks".into(),
                    json!({"session_id":"s","block_id":"a","other_block_id":"c"})
                ),
                (
                    "session.detach_block".into(),
                    json!({"session_id":"s","block_id":"a"})
                ),
            ]
        );

        // Untracked block is rejected cleanly.
        calls.clear();
        assert!(select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            true,
            "user",
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            runner(&["m", "d", "a", "user"], &["b"], &["c"], &mut calls),
        )
        .is_err());
        assert!(calls.is_empty());
    }

    #[test]
    fn guard_repairs_only_exact_0_5_override_on_matching_newly_created_split() {
        let mut calls = vec![];
        let repaired = guard_new_split_ratio_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            "v-new",
            0.28,
            &children(),
            runner_with_layout(
                &["m", "d", "a"],
                &["b"],
                &[],
                Some(("v-new", 0.5, "d", "a")),
                None,
                &mut calls,
            ),
        )
        .unwrap();
        assert!(repaired);
        assert_eq!(
            calls,
            [(
                "session.resize_pane".into(),
                json!({"session_id":"s","before_block_id":"d","after_block_id":"a","direction":"vertical","ratio":0.28})
            )]
        );

        // Different split ID or non-0.5 ratio is never touched.
        calls.clear();
        assert!(!guard_new_split_ratio_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            "other-split",
            0.28,
            &children(),
            runner_with_layout(
                &["m", "d", "a"],
                &["b"],
                &[],
                Some(("v-new", 0.5, "d", "a")),
                None,
                &mut calls,
            ),
        )
        .unwrap());
        assert!(calls.is_empty());
    }

    #[test]
    fn height_sync_applies_min_12_rows_on_short_windows_and_respects_manual_drag() {
        let short_sizes = vec![
            (
                "m".into(),
                json!({"columns":81,"rows":36,"cell_width_px":17,"cell_height_px":33,"owner":"app","desired":[]}),
            ),
            (
                "d".into(),
                json!({"columns":69,"rows":8,"cell_width_px":17,"cell_height_px":33,"owner":"app","desired":[]}),
            ),
            (
                "a".into(),
                json!({"columns":69,"rows":25,"cell_width_px":17,"cell_height_px":33,"owner":"app","desired":[]}),
            ),
        ];
        let mut calls = vec![];
        let synced = sync_dock_height_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            Some(0.28),
            false,
            DEFAULT_CHROME_ROWS,
            &children(),
            runner_with_layout(
                &["m", "d", "a"],
                &[],
                &[],
                Some(("v1", 0.28, "d", "a")),
                Some(short_sizes.clone()),
                &mut calls,
            ),
        )
        .unwrap();
        assert!(!synced.manual_override_detected);
        assert_eq!(synced.chrome_rows, 3);
        assert_eq!(synced.applied_ratio, Some(0.3846));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "session.resize_pane");
        assert_eq!(calls[0].1["ratio"], 0.3846);

        // If the user manually dragged the divider to 0.35 (away from last_applied 0.28), detect it!
        calls.clear();
        let dragged = sync_dock_height_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            Some(0.28),
            false,
            DEFAULT_CHROME_ROWS,
            &children(),
            runner_with_layout(
                &["m", "d", "a"],
                &[],
                &[],
                Some(("v1", 0.35, "d", "a")),
                Some(short_sizes),
                &mut calls,
            ),
        )
        .unwrap();
        assert!(dragged.manual_override_detected);
        assert!(calls.is_empty());
    }

    #[test]
    fn selection_without_master_uses_the_surviving_dock_or_tile_without_resizing() {
        for anchor in ["d", "user"] {
            let mut calls = vec![];
            let expanded = select_child_with(
                "s",
                "w",
                "m",
                "d",
                Some("a"),
                false,
                "b",
                None,
                DEFAULT_CHROME_ROWS,
                &children(),
                runner(&[anchor], &[], &["a", "b"], &mut calls),
            )
            .unwrap();
            assert!(expanded.detail_open);
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "session.move_block");
            assert_eq!(calls[0].1["anchor_block_id"], anchor);

            calls.clear();
            let collapsed = collapse_detail_with(
                "s",
                "w",
                "m",
                "d",
                Some("b"),
                true,
                &children(),
                runner(&[anchor, "b"], &[], &["a"], &mut calls),
            )
            .unwrap();
            assert!(!collapsed.detail_open);
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "session.detach_block");
        }
    }

    #[test]
    fn reconciliation_returns_live_children_from_one_inspection() {
        let mut calls = vec![];
        let mut run = runner(&["m", "d", "a"], &["b"], &["c"], &mut calls);
        let mut reads = vec![];
        let outcome = reconcile_after_child_exit_with(
            "s",
            "w",
            "m",
            Some("d"),
            Some("a"),
            true,
            &children(),
            |args| {
                reads.push(args[2].to_owned());
                run(args)
            },
        )
        .unwrap();
        assert_eq!(reads, ["session.view", "session.list_blocks"]);
        assert_eq!(outcome.live_children, children());
        assert!(outcome.detail_open);
    }

    #[test]
    fn closed_detail_widens_master_and_a_sole_survivor_replaces_the_dock() {
        for remaining in [vec!["b", "c"], vec!["b"], vec![]] {
            let mut calls = vec![];
            let outcome = reconcile_after_child_exit_with(
                "s",
                "w",
                "m",
                Some("d"),
                Some("a"),
                true,
                &children(),
                runner(&["m", "d"], &[], &remaining, &mut calls),
            )
            .unwrap();
            assert_eq!(outcome.live_children, remaining);
            assert!(outcome.closed_children.iter().any(|id| id == "a"));
            assert_eq!(outcome.closed_children.len(), 3 - remaining.len());
            assert_eq!(
                outcome.active_block_id.as_deref(),
                remaining.first().copied()
            );
            assert_eq!(outcome.close_dock, remaining.len() <= 1);
            assert_eq!(outcome.detail_open, remaining.len() == 1);
            if remaining.len() == 2 {
                assert_eq!(outcome.toast.as_deref(), Some("子会话已关闭"));
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].0, "session.resize_pane");
                assert_eq!(calls[0].1["ratio"], 0.72);
            } else if remaining.len() == 1 {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].0, "session.move_block");
                assert_eq!(calls[0].1["block_id"], "b");
                assert_eq!(calls[0].1["anchor_block_id"], "m");
            } else {
                assert!(calls.is_empty());
            }
        }
    }

    #[test]
    fn disconnect_surfaces_only_detached_children() {
        let mut calls = vec![];
        let surfaced = recover_on_dock_disconnect_with(
            "s",
            "w",
            "m",
            &children(),
            runner(&["m", "a"], &[], &["b", "c", "other"], &mut calls),
        )
        .unwrap();
        assert_eq!(surfaced, 2);
        assert_eq!(calls.len(), 6);
        for (batch, id) in calls.as_chunks::<3>().0.iter().zip(["b", "c"]) {
            assert_eq!(batch[0].0, "session.move_block");
            assert_eq!(batch[0].1["block_id"], id);
            assert_eq!(batch[0].1["anchor_block_id"], "m");
            assert_eq!(batch[1].0, "session.float_block");
            assert_eq!(batch[1].1["bounds"], json!([0.54, 0.0, 0.46, 1.0]));
            assert_eq!(batch[2].0, "session.set_layer_state");
            assert_eq!(batch[2].1["layer_id"], format!("layer:{id}"));
            assert_eq!(batch[2].1["state"], "minimized");
        }
    }

    #[test]
    fn disconnect_without_master_uses_the_first_surviving_tile() {
        let mut calls = vec![];
        let surfaced = recover_on_dock_disconnect_with(
            "s",
            "w",
            "m",
            &children(),
            runner(&["user", "b"], &[], &["a"], &mut calls),
        )
        .unwrap();
        assert_eq!(surfaced, 1);
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "session.move_block");
        assert_eq!(calls[0].1["anchor_block_id"], "user");
        assert_eq!(calls[1].0, "session.float_block");
        assert_eq!(calls[2].0, "session.set_layer_state");
        assert_eq!(calls[2].1["state"], "minimized");

        calls.clear();
        assert_eq!(
            recover_on_dock_disconnect_with(
                "s",
                "w",
                "m",
                &children(),
                runner(&[], &[], &["a"], &mut calls)
            )
            .unwrap(),
            0
        );
        assert!(calls.is_empty());
    }

    #[test]
    fn failed_dock_split_leaves_other_placed_children_visible() {
        let spec = dock_launch_spec("AskHuman", None, "s", "w", "m", "/");
        let mut calls = vec![];
        let mut run = runner(&["m", "a", "b"], &["c"], &[], &mut calls);
        let error = ensure_dock_open_with(
            "s",
            "w",
            "m",
            None,
            Some("a"),
            true,
            None,
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            &spec,
            move |args| {
                let response = run(args)?;
                if args[2] == "session.new_split" {
                    anyhow::bail!("split rejected");
                }
                Ok(response)
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "split rejected");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "session.new_split");
    }

    #[test]
    fn ensure_focus_keeps_one_minimized_pool_and_reabsorbs_extra_floats() {
        let spec = dock_launch_spec("AskHuman", None, "s", "w", "m", "/");
        let mut calls = vec![];
        // "b" and "c" are minimized floats while "a" is tiled -> keep "b" as swap pool, detach "c".
        let outcome = ensure_dock_open_with(
            "s",
            "w",
            "m",
            Some("d"),
            Some("a"),
            true,
            Some("a"),
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            &spec,
            runner(&["m", "d", "a"], &["b", "c"], &[], &mut calls),
        )
        .unwrap();
        assert!(outcome.detail_open);
        assert_eq!(outcome.live_children, 3);
        assert_eq!(
            calls,
            [(
                "session.detach_block".into(),
                json!({"session_id":"s","block_id":"c"})
            )]
        );

        // Collapsed dock focusing "b" (sole minimized pool): widen Master first, park "a", place "b".
        calls.clear();
        let focused = ensure_dock_open_with(
            "s",
            "w",
            "m",
            Some("d"),
            Some("a"),
            false,
            Some("b"),
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            &spec,
            runner(&["m", "d"], &["b"], &["a"], &mut calls),
        )
        .unwrap();
        assert_eq!(focused.active_block_id.as_deref(), Some("b"));
        assert!(focused.detail_open);
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "session.resize_pane");
        assert_eq!(calls[1].0, "session.move_block");
        assert_eq!(calls[1].1["block_id"], "a");
        assert_eq!(calls[2].0, "session.move_block");
        assert_eq!(calls[2].1["anchor_block_id"], "d");

        // Reopening missing dock when "a" is tiled and "b" is detached.
        calls.clear();
        let reopened = ensure_dock_open_with(
            "s",
            "w",
            "m",
            None,
            Some("a"),
            false,
            Some("b"),
            None,
            DEFAULT_CHROME_ROWS,
            &children(),
            &spec,
            runner(&["a"], &[], &["b"], &mut calls),
        )
        .unwrap();
        assert_eq!(reopened.dock_block_id.as_deref(), Some("new-dock"));
        assert_eq!(reopened.active_block_id.as_deref(), Some("b"));
        assert!(reopened.detail_open);
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].1["block_id"], "b");
        assert_eq!(calls[0].1["anchor_block_id"], "a");
        assert_eq!(calls[1].0, "session.new_split");
        assert_eq!(calls[1].1["anchor_id"], "b");
        assert_eq!(calls[2].0, "session.detach_block");
        assert_eq!(calls[2].1["block_id"], "a");
    }
}
