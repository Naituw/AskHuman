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
/// Top dock height ratio inside the right column when detail is expanded (28% Dock / 72% Detail).
pub const DOCK_HEIGHT_RATIO: f64 = 0.28;
/// Right-aligned bounds used for explicit `--placement float` and unexpected dock-close fallback so
/// floating layers never cover the left Master pane.
pub const RIGHT_FLOAT_BOUNDS: [f64; 4] = [0.54, 0.0, 0.46, 1.0];

/// A floating block observed inside the target Rex window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatingBlock {
    pub block_id: String,
    pub layer_id: String,
    pub minimized: bool,
}

/// Complete live layout state for one Rex window, joining `session.view` (tiled + floating) and
/// `session.list_blocks` (detached blocks belonging to tracked children of this window).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
}

/// Parameters required to launch the built-in `AskHuman __rex-child-dock` pane inside a Rex window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockLaunchSpec {
    pub command: Vec<String>,
    pub cwd: String,
    pub label: String,
}

/// Outcome of selecting/toggling a child in the dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOutcome {
    pub active_block_id: Option<String>,
    pub detail_open: bool,
}

/// Outcome of reconciling a window after a child exits or closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileOutcome {
    /// Absent from the whole session, not just moved out of this window.
    pub closed_children: Vec<String>,
    pub live_children: Vec<String>,
    pub active_block_id: Option<String>,
    pub detail_open: bool,
    pub close_dock: bool,
    pub toast: Option<String>,
}

/// Outcome of ensuring the dock is open (e.g. `agents dock`, Console focus, or spawn recovery).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureDockOutcome {
    pub dock_block_id: Option<String>,
    pub active_block_id: Option<String>,
    pub detail_open: bool,
    pub live_children: usize,
}

/// Outcome of placing a new child under `RexPlacementMode::Auto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoPlaceOutcome {
    pub placement: &'static str,
    pub created_block_id: Option<String>,
    pub dock_block_id: Option<String>,
    pub active_block_id: Option<String>,
    pub detail_open: bool,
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

/// Handle a user click/selection in the dock: toggle collapse if clicking the active expanded row,
/// expand from collapsed, or swap another child into the detail slot.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub fn toggle_or_select_child(
    server: Option<&str>,
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    target_block_id: &str,
    tracked_children: &[String],
) -> Result<SelectOutcome> {
    toggle_or_select_child_with(
        session_id,
        window_id,
        master_block_id,
        dock_block_id,
        current_active_block_id,
        detail_open,
        target_block_id,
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
/// minimized/floating children of this window cleanly back into the dock pool.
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
        json!({
            "flavor": "com.superlogical.terminal.shell", "label": self.label,
            "options": {
                "command": self.command, "cwd": self.cwd, "interactive": true,
                "exit": {"on_completion": !self.keep_open}
            }
        })
    }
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
    for layer in window["layers"]
        .as_array()
        .context("missing window layers")?
    {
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
    master: Option<&'a str>,
    run: F,
}

impl<'a, F: FnMut(&[&str]) -> Result<Vec<u8>>> Session<'a, F> {
    fn new(id: &'a str, master: &'a str, state: &RexWindowState, run: F) -> Self {
        Self {
            id,
            master: state.master_present.then_some(master),
            run,
        }
    }

    fn call(&mut self, method: &str, mut payload: Value) -> Result<Vec<u8>> {
        payload["session_id"] = json!(self.id);
        (self.run)(&["api", "call", method, &payload.to_string()])
    }

    fn move_after(&mut self, block: &str, anchor: &str, direction: &str, ratio: f64) -> Result<()> {
        self.call(
            "session.move_block",
            json!({
                "block_id": block, "anchor_block_id": anchor,
                "direction": direction, "side": "after", "ratio": ratio
            }),
        )?;
        Ok(())
    }

    fn detach(&mut self, block: &str) -> Result<()> {
        self.call("session.detach_block", json!({"block_id": block}))?;
        Ok(())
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

    fn create_detached_child(&mut self, child: &AutoChildSpec<'_>) -> Result<Option<String>> {
        let raw = self.call("session.new_block", child.shell_block())?;
        Ok(rex::parse_created_target(&raw).block_id)
    }

    fn create_dock_above(&mut self, anchor: &str, spec: &DockLaunchSpec) -> Result<String> {
        let raw = self.call(
            "session.new_split",
            json!({
                "anchor_id": anchor, "direction": "vertical", "side": "before",
                "ratio": DOCK_HEIGHT_RATIO, "focus": false,
                "layout": {"block": {
                    "flavor": "com.superlogical.terminal.shell", "label": spec.label,
                    "options": {
                        "command": spec.command, "cwd": spec.cwd, "shell": "none",
                        "exit": {"on_completion": true}
                    }
                }}
            }),
        )?;
        rex::parse_created_target(&raw)
            .block_id
            .context("Rex returned no dock block_id")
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

    fn open_dock(
        &mut self,
        state: &RexWindowState,
        chosen: &str,
        spec: &DockLaunchSpec,
    ) -> Result<String> {
        self.ensure_tiled(state, None, chosen)?;
        let dock = self.create_dock_above(chosen, spec)?;
        for id in state.placed_children() {
            if id != chosen {
                self.detach(id)?;
            }
        }
        // A user-edited split tree may not have a shared horizontal border.
        if let Err(error) = self.resize_master(&dock, MASTER_RATIO_EXPANDED) {
            eprintln!("Cannot resize Rex master after opening dock: {error:#}");
        }
        Ok(dock)
    }

    fn show_detail(&mut self, dock: &str, current: Option<&str>, target: &str) -> Result<()> {
        if let Some(old) = current {
            if old != target {
                // Place the new block first so the detail slot retains its size.
                self.move_after(target, old, "horizontal", 0.5)?;
                self.detach(old)?;
            }
        } else {
            self.move_after(target, dock, "vertical", DOCK_HEIGHT_RATIO)?;
            self.resize_master(dock, MASTER_RATIO_EXPANDED)?;
        }
        Ok(())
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
    let mut session = Session::new(session_id, master_block_id, &state, run);
    let (dock_block_id, active_block_id, detail_open) = if state.dock_present {
        (
            dock_block_id.map(str::to_owned),
            active_detail_block_id.map(str::to_owned),
            detail_open,
        )
    } else if let Some(chosen) = state.preferred_child(active_detail_block_id) {
        let dock = session.open_dock(&state, chosen, dock_spec)?;
        (Some(dock), Some(chosen.into()), true)
    } else {
        let raw = (session.run)(&child.split_args(session_id, master_block_id))?;
        let created_block_id = rex::parse_created_target(&raw).block_id;
        return Ok(AutoPlaceOutcome {
            placement: "split",
            active_block_id: created_block_id.clone(),
            created_block_id,
            dock_block_id: None,
            detail_open: true,
        });
    };
    Ok(AutoPlaceOutcome {
        placement: "dock",
        created_block_id: session.create_detached_child(child)?,
        dock_block_id,
        active_block_id,
        detail_open,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn toggle_or_select_child_with(
    session_id: &str,
    window_id: &str,
    master_block_id: &str,
    dock_block_id: &str,
    current_active_block_id: Option<&str>,
    detail_open: bool,
    target_block_id: &str,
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
    let mut session = Session::new(session_id, master_block_id, &state, run);
    let shown = state
        .tiled_detail(current_active_block_id)
        .filter(|_| detail_open);
    let collapse = shown == Some(target_block_id);
    if collapse {
        session.detach(target_block_id)?;
        session.resize_master(anchor, MASTER_RATIO_COLLAPSED)?;
    } else {
        session.show_detail(anchor, shown, target_block_id)?;
    }
    Ok(SelectOutcome {
        active_block_id: Some(target_block_id.into()),
        detail_open: !collapse,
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
    let mut session = Session::new(session_id, master_block_id, &state, run);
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
        });
    }
    if let Some(dock) = dock {
        if detail_open && member(&state.tiled_children, current_active_block_id).is_none() {
            session.resize_master(dock, MASTER_RATIO_COLLAPSED)?;
            return Ok(ReconcileOutcome {
                active_block_id: live.first().cloned(),
                detail_open: false,
                close_dock: false,
                toast: Some("子会话已关闭 · 点任意行继续查看".into()),
                closed_children,
                live_children: live,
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
    let mut session = Session::new(session_id, master_block_id, &state, run);
    for id in &state.detached_children {
        let anchor = session
            .master
            .or_else(|| state.tiled_anchor(id))
            .context("missing Rex recovery anchor")?;
        session.move_after(id, anchor, "horizontal", MASTER_RATIO_EXPANDED)?;
        let raw = session.call(
            "session.float_block",
            json!({
                "block_id": id, "bounds": RIGHT_FLOAT_BOUNDS
            }),
        )?;
        let layer: Value = serde_json::from_slice(&raw)?;
        let layer_id = layer["layer_id"]
            .as_str()
            .context("Rex returned no floating layer_id")?;
        session.call(
            "session.set_layer_state",
            json!({"layer_id": layer_id, "state": "minimized"}),
        )?;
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
    let mut session = Session::new(session_id, master_block_id, &state, run);
    let live_children = state.live_child_count();
    let target = focus_target_block_id.filter(|target| state.live_ids().any(|id| id == *target));
    let Some(chosen) = target.or_else(|| state.preferred_child(current_active_block_id)) else {
        return Ok(EnsureDockOutcome {
            dock_block_id: None,
            active_block_id: None,
            detail_open: false,
            live_children: 0,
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
        });
    }
    let (dock, detail_open) = if let Some(dock) = dock {
        for floating in &state.floating_children {
            if Some(floating.block_id.as_str()) != target {
                session.detach(&floating.block_id)?;
            }
        }
        if let Some(target) = target {
            let shown = state
                .tiled_detail(current_active_block_id)
                .filter(|_| detail_open);
            session.show_detail(dock, shown, target)?;
        }
        (dock.to_owned(), target.is_some() || detail_open)
    } else {
        (session.open_dock(&state, chosen, dock_spec)?, true)
    };
    Ok(EnsureDockOutcome {
        dock_block_id: Some(dock),
        active_block_id: Some(chosen.into()),
        detail_open,
        live_children,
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
        let blocks = |ids: &[&str]| {
            ids.iter()
                .map(|id| json!({"block_id":id}))
                .collect::<Vec<_>>()
        };
        let view = json!({"windows":[{"window_id":"w","focused_block_id":"m","layers":[
            {"kind":"tiled","blocks":blocks(tiled)},
            {"kind":"floating","layer_id":"f","state":"minimized","blocks":blocks(floating)}
        ]}]});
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
        move |args| {
            assert_eq!(&args[..2], ["api", "call"]);
            let payload: Value = serde_json::from_str(args[3])?;
            assert_eq!(payload["session_id"], "s");
            let response = match args[2] {
                "session.view" => return Ok(serde_json::to_vec(&view)?),
                "session.list_blocks" => json!({"blocks":list}),
                method => {
                    let response = match method {
                        "session.new_split" => json!({"block_ids":["new-dock"]}),
                        "session.float_block" => {
                            json!({"layer_id":format!("layer:{}",payload["block_id"].as_str().unwrap())})
                        }
                        "session.detach_block"
                        | "session.move_block"
                        | "session.resize_pane"
                        | "session.set_layer_state" => json!({}),
                        _ => panic!("unexpected call {method}"),
                    };
                    calls.push((method.into(), payload));
                    response
                }
            };
            Ok(serde_json::to_vec(&response)?)
        }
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
    fn inspection_tracks_only_children_and_retains_session_and_layer_metadata() {
        let mut tracked = children();
        tracked.extend(["m", "d"].map(str::to_owned));
        let state = inspect_window_state_with(
            "s",
            "w",
            "m",
            Some("d"),
            &tracked,
            runner(
                &["m", "user", "a"],
                &["d", "b"],
                &["c", "other"],
                &mut vec![],
            ),
        )
        .unwrap();
        assert!(state.master_present && state.dock_present);
        assert_eq!(state.focused_block_id.as_deref(), Some("m"));
        assert_eq!(state.all_tiled_blocks, ["m", "user", "a"]);
        assert_eq!(
            state.all_session_blocks,
            ["m", "user", "a", "d", "b", "c", "other"]
        );
        assert_eq!(state.tiled_children, ["a"]);
        assert_eq!(
            state.floating_children,
            [FloatingBlock {
                layer_id: "f".into(),
                block_id: "b".into(),
                minimized: true
            }]
        );
        assert_eq!(state.detached_children, ["c"]);
        assert_eq!(state.all_live_children(), children());
    }

    #[test]
    fn selection_collapses_the_actual_tiled_child_and_expands_directly_to_another() {
        let mut calls = vec![];
        let collapsed = toggle_or_select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("b"),
            true,
            "a",
            &children(),
            runner(&["m", "d", "a"], &[], &["b"], &mut calls),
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

        calls.clear();
        let expanded = toggle_or_select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            false,
            "b",
            &children(),
            runner(&["m", "d"], &[], &["a", "b"], &mut calls),
        )
        .unwrap();
        assert_eq!(expanded.active_block_id.as_deref(), Some("b"));
        assert!(expanded.detail_open);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "session.move_block");
        assert_eq!(
            calls[0].1,
            json!({"session_id":"s","block_id":"b","anchor_block_id":"d","direction":"vertical","side":"after","ratio":0.28})
        );
        assert_eq!(calls[1].0, "session.resize_pane");
        assert_eq!(calls[1].1["ratio"], 0.54);
    }

    #[test]
    fn selection_without_master_uses_the_surviving_dock_or_tile_without_resizing() {
        for anchor in ["d", "user"] {
            let mut calls = vec![];
            let expanded = toggle_or_select_child_with(
                "s",
                "w",
                "m",
                "d",
                Some("a"),
                false,
                "b",
                &children(),
                runner(&[anchor], &[], &["a", "b"], &mut calls),
            )
            .unwrap();
            assert!(expanded.detail_open);
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "session.move_block");
            assert_eq!(calls[0].1["anchor_block_id"], anchor);

            calls.clear();
            let collapsed = toggle_or_select_child_with(
                "s",
                "w",
                "m",
                "d",
                Some("b"),
                true,
                "b",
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
    fn swap_moves_the_target_before_detaching_the_old_detail() {
        let mut calls = vec![];
        let selected = toggle_or_select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            true,
            "b",
            &children(),
            runner(&["m", "d", "a"], &[], &["b"], &mut calls),
        )
        .unwrap();
        assert_eq!(selected.active_block_id.as_deref(), Some("b"));
        assert!(selected.detail_open);
        assert_eq!(
            calls,
            [
                (
                    "session.move_block".into(),
                    json!({"session_id":"s","block_id":"b","anchor_block_id":"a","direction":"horizontal","side":"after","ratio":0.5})
                ),
                (
                    "session.detach_block".into(),
                    json!({"session_id":"s","block_id":"a"})
                ),
            ]
        );
        calls.clear();
        assert!(toggle_or_select_child_with(
            "s",
            "w",
            "m",
            "d",
            Some("a"),
            true,
            "user",
            &children(),
            runner(&["m", "d", "a", "user"], &[], &["b"], &mut calls)
        )
        .is_err());
        assert!(calls.is_empty());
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
                assert_eq!(
                    outcome.toast.as_deref(),
                    Some("子会话已关闭 · 点任意行继续查看")
                );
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
    fn ensure_focus_is_idempotent_and_reabsorbs_floats() {
        let spec = dock_launch_spec("AskHuman", None, "s", "w", "m", "/");
        let mut calls = vec![];
        let outcome = ensure_dock_open_with(
            "s",
            "w",
            "m",
            Some("d"),
            Some("a"),
            true,
            Some("a"),
            &children(),
            &spec,
            runner(&["m", "d", "a"], &["b"], &["c"], &mut calls),
        )
        .unwrap();
        assert!(outcome.detail_open);
        assert_eq!(outcome.live_children, 3);
        assert_eq!(
            calls,
            [(
                "session.detach_block".into(),
                json!({"session_id":"s","block_id":"b"})
            )]
        );

        calls.clear();
        let focused = ensure_dock_open_with(
            "s",
            "w",
            "m",
            Some("d"),
            Some("a"),
            false,
            Some("b"),
            &children(),
            &spec,
            runner(&["m", "d"], &["b"], &["a"], &mut calls),
        )
        .unwrap();
        assert_eq!(focused.active_block_id.as_deref(), Some("b"));
        assert!(focused.detail_open);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "session.move_block");
        assert_eq!(calls[0].1["anchor_block_id"], "d");
        assert_eq!(calls[1].0, "session.resize_pane");

        calls.clear();
        let reopened = ensure_dock_open_with(
            "s",
            "w",
            "m",
            None,
            Some("a"),
            false,
            Some("b"),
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
