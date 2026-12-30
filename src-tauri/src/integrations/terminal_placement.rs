//! Context-aware terminal placement for spawned child Agents (docs/specs/agent-collaboration-api.md D11).

use crate::agents::registry::OwnedRexBlock;
use crate::config::RexPlacementMode;
use crate::integrations::agent_launch::LaunchRecord;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

#[cfg(target_os = "macos")]
pub use mac::{discover_parent_rex_block, inspect_window_children};

pub type RexWindowKey = (Option<String>, String, String);

pub fn rex_window_lock(key: &RexWindowKey) -> Arc<tokio::sync::Mutex<()>> {
    type Locks = HashMap<RexWindowKey, Arc<tokio::sync::Mutex<()>>>;
    static LOCKS: LazyLock<Mutex<Locks>> = LazyLock::new(Mutex::default);
    LOCKS
        .lock()
        .unwrap()
        .entry(key.clone())
        .or_default()
        .clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentRexWindow {
    pub server: Option<String>,
    pub session_id: String,
    pub window_id: String,
    pub parent_block_id: String,
}

impl ParentRexWindow {
    pub fn key(&self) -> RexWindowKey {
        (
            self.server.clone(),
            self.session_id.clone(),
            self.window_id.clone(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredRexBlock {
    pub server: Option<String>,
    pub session_id: String,
    pub window_id: Option<String>,
    pub block_id: String,
    pub detached: bool,
}

#[cfg(target_os = "macos")]
pub fn discover_parent_rex_window(parent_pid: u32) -> Result<ParentRexWindow> {
    use anyhow::Context;
    let parent = discover_parent_rex_block(parent_pid)?;
    Ok(ParentRexWindow {
        server: parent.server,
        session_id: parent.session_id,
        window_id: parent
            .window_id
            .context("detached Rex parent has no window")?,
        parent_block_id: parent.block_id,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowLayerSnapshot {
    pub tiled_children: Vec<String>,
    pub floating_children: Vec<String>,
    pub detached_children: Vec<String>,
}

pub fn needs_pressure_reclaim(snap: &WindowLayerSnapshot) -> bool {
    snap.tiled_children.len() + snap.floating_children.len() + snap.detached_children.len() >= 2
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RexAutoContext {
    pub dock_block_id: Option<String>,
    pub active_detail_block_id: Option<String>,
    pub detail_open: bool,
}

type LockedWindow<'a> = (&'a ParentRexWindow, &'a [String], &'a RexAutoContext);

#[derive(Debug, Clone, PartialEq)]
pub struct RexDockSpawnUpdate {
    pub window: ParentRexWindow,
    pub dock_block_id: Option<String>,
    pub active_block_id: Option<String>,
    pub detail_open: bool,
    pub created_vertical_split_id: Option<String>,
    pub vertical_ratio: Option<f64>,
}

/// Context describing where the parent Agent lives and how the child should be placed.
#[derive(Debug, Clone)]
pub struct SpawnPlacementRequest {
    /// Live PID of the parent Agent process, if known (used to resolve Rex/Terminal/iTerm2/tmux anchor).
    pub parent_pid: Option<u32>,
    /// Parent terminal kind previously detected by `agents::detect::terminal_kind`.
    pub parent_terminal: Option<String>,
    /// Requested Rex/multiplexer placement mode (`auto`, `split`, `float`, `tab`).
    pub mode: RexPlacementMode,
    /// When true, keep the child terminal open even after exit 0.
    pub keep_open: bool,
    /// Short label for the new pane/layer/tab.
    pub label: Option<String>,
}

/// Outcome of placing and opening a spawned child terminal.
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnPlacementResult {
    /// Human-readable short placement hint for Console UI (e.g. `Rex · split`, `Terminal.app · tab`).
    pub placement_label: String,
    /// Host terminal family name (`Rex`, `Terminal.app`, `iTerm2`, `tmux`, etc.).
    pub terminal_name: String,
    pub rex: Option<OwnedRexBlock>,
    pub dock_update: Option<RexDockSpawnUpdate>,
}

impl SpawnPlacementResult {
    /// Canonical terminal identifier matching `agents::detect::terminal_kind`.
    pub fn terminal_kind(&self) -> Option<&'static str> {
        if self.rex.is_some() {
            return Some("rex");
        }
        match self.terminal_name.as_str() {
            "Rex" => Some("rex"),
            "Terminal.app" => Some("apple-terminal"),
            "iTerm2" => Some("iterm2"),
            "tmux" => Some("tmux"),
            "Windows Terminal" | "Windows Console" => Some("windows-terminal"),
            _ => None,
        }
    }
}

/// Open a terminal for a spawned child `LaunchRecord`, placing it beside/inside the parent's
/// native terminal surface when supported and falling back cleanly otherwise.
pub fn open_spawn_terminal(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
) -> Result<SpawnPlacementResult> {
    open_spawn(record, request, None)
}

/// The caller serializes reclamation and this blocking launch for the window.
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Compatibility entry point for callers without a dock manager.
pub fn open_spawn_terminal_with_window(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
    window: &ParentRexWindow,
    persisted_blocks: &[String],
) -> Result<SpawnPlacementResult> {
    open_spawn_terminal_with_dock(
        record,
        request,
        window,
        persisted_blocks,
        &RexAutoContext::default(),
    )
}

/// Pass the dock manager's state while holding the window's operation permit.
#[cfg(target_os = "macos")]
pub fn open_spawn_terminal_with_dock(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
    window: &ParentRexWindow,
    persisted_blocks: &[String],
    context: &RexAutoContext,
) -> Result<SpawnPlacementResult> {
    open_spawn(record, request, Some((window, persisted_blocks, context)))
}

fn open_spawn(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
    locked_window: Option<LockedWindow<'_>>,
) -> Result<SpawnPlacementResult> {
    crate::integrations::agent_launch::write_spawn_record(record)?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let (Some(pid), Some(kind)) = (request.parent_pid, request.parent_terminal.as_deref()) {
        if parent_supports_colocation(Some(kind)) {
            match native::open(pid, kind, record, request, locked_window) {
                Ok(result) => return Ok(result),
                Err(error) if locked_window.is_some() && request.mode == RexPlacementMode::Auto => {
                    return Err(error)
                }
                Err(error) => {
                    eprintln!("Cannot place child in {kind}, using default terminal: {error:#}")
                }
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = (request, locked_window);
    #[cfg(target_os = "macos")]
    let terminal_name = {
        use crate::integrations::{agent_launch, rex};
        let tasks = crate::config::AppConfig::load_without_secrets().agent_tasks;
        if tasks.terminal == crate::config::AgentTaskTerminal::Rex {
            let created = rex::open_task_terminal_with_options(
                record,
                tasks.rex_session_mode,
                agent_launch::rex_launch_focus(record),
                request.keep_open,
            )?;
            return Ok(SpawnPlacementResult {
                placement_label: "Rex".into(),
                terminal_name: "Rex".into(),
                dock_update: None,
                rex: created
                    .window_id
                    .zip(created.block_id)
                    .map(|(window_id, block_id)| OwnedRexBlock {
                        server: None,
                        session_id: created.session_id,
                        window_id,
                        block_id,
                        parent_window_id: None,
                        parent_block_id: None,
                        dedicated_window: true,
                        launch_id: record.id.clone(),
                    }),
            });
        }
        agent_launch::open_apple_terminal(record)?
    };
    #[cfg(not(target_os = "macos"))]
    let terminal_name = crate::integrations::agent_launch::open_terminal_named(record)?;
    Ok(SpawnPlacementResult {
        placement_label: terminal_name.to_string(),
        terminal_name: terminal_name.to_string(),
        rex: None,
        dock_update: None,
    })
}

pub fn parent_supports_colocation(parent_terminal: Option<&str>) -> bool {
    (cfg!(any(target_os = "macos", target_os = "linux")) && parent_terminal == Some("tmux"))
        || (cfg!(target_os = "macos")
            && matches!(parent_terminal, Some("rex" | "apple-terminal" | "iterm2")))
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
struct Child<'a> {
    command: [&'a str; 3],
    cwd: &'a str,
    label: &'a str,
    #[cfg(any(target_os = "macos", test))]
    keep_open: bool,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod native {
    #[cfg(target_os = "macos")]
    use super::mac::{iterm_script, open_rex, TERMINAL_SCRIPT};
    use super::*;
    use crate::{
        agents::detect,
        integrations::{agent_launch, rex},
    };
    use anyhow::{ensure, Context};
    use std::process::Command;

    pub(super) fn open(
        pid: u32,
        kind: &str,
        record: &LaunchRecord,
        request: &SpawnPlacementRequest,
        locked_window: Option<LockedWindow<'_>>,
    ) -> Result<SpawnPlacementResult> {
        #[cfg(not(target_os = "macos"))]
        let _ = locked_window;
        let label = request
            .label
            .as_deref()
            .map(|s| rex::clean_tab_label(s, "Task"))
            .unwrap_or_else(|| rex::tab_label_for_record(record));
        let label = crate::agents::title_sync::clean_title(&label);
        let child = Child {
            command: [&record.askhuman_executable, "__agent-launch", &record.id],
            cwd: &record.cwd,
            label: label.as_ref().map_or("Task", |title| &title.text),
            #[cfg(any(target_os = "macos", test))]
            keep_open: request.keep_open,
        };
        let split = request.mode == RexPlacementMode::Split;
        let (name, placement) = match kind {
            #[cfg(target_os = "macos")]
            "rex" => return open_rex(pid, &child, request.mode, locked_window),
            "tmux" => {
                let env = detect::find_process_env_with(pid, "TMUX_PANE")
                    .context("missing tmux context")?;
                let tmux = env
                    .get("TMUX")
                    .filter(|s| !s.is_empty())
                    .context("missing TMUX")?;
                let pane = &env["TMUX_PANE"];
                let mut cmd =
                    Command::new(agent_launch::lookup_program("tmux").context("tmux unavailable")?);
                crate::development::routing::scrub_external_command_env(&mut cmd);
                cmd.env("TMUX", tmux).env("TMUX_PANE", pane);
                tmux_args(&mut cmd, &child, pane, split);
                let out = cmd.output()?;
                ensure!(out.status.success(), "tmux rejected launch");
                ("tmux", if split { "split" } else { "window" })
            }
            #[cfg(target_os = "macos")]
            "apple-terminal" | "iterm2" => {
                let out = Command::new("ps")
                    .args(["-o", "tty=", "-p", &pid.to_string()])
                    .output()?;
                ensure!(out.status.success(), "parent process unavailable");
                let tty = std::str::from_utf8(&out.stdout)?.trim();
                ensure!(
                    !tty.is_empty() && tty != "-" && !tty.contains('?'),
                    "missing controlling tty"
                );
                let dev = format!("/dev/{}", tty.trim_start_matches("/dev/"));
                let (name, placement, script) = if kind == "apple-terminal" {
                    ensure!(
                        agent_launch::terminal_supports_new_tab(),
                        "Terminal.app does not support native new tabs"
                    );
                    ("Terminal.app", "tab", TERMINAL_SCRIPT.to_owned())
                } else {
                    (
                        "iTerm2",
                        if split { "split" } else { "tab" },
                        iterm_script(split),
                    )
                };
                let command =
                    agent_launch::terminal_helper_command(&record.askhuman_executable, &record.id);
                let result = Command::new("/usr/bin/osascript")
                    .args(["-e", &script, &dev, &command, child.label])
                    .output()?;
                ensure!(result.status.success(), "terminal rejected launch");
                (name, placement)
            }
            _ => unreachable!(),
        };
        Ok(SpawnPlacementResult {
            placement_label: format!("{name} · {placement}"),
            terminal_name: name.into(),
            rex: None,
            dock_update: None,
        })
    }

    pub(super) fn tmux_args(cmd: &mut Command, child: &Child<'_>, pane: &str, split: bool) {
        if let Some(socket) = agent_launch::tmux_socket_name() {
            cmd.arg("-L").arg(socket);
        }
        if split {
            cmd.args(["split-window", "-h", "-d", "-t", pane, "-c", child.cwd]);
        } else {
            cmd.args([
                "new-window",
                "-a",
                "-d",
                "-t",
                pane,
                "-c",
                child.cwd,
                "-n",
                child.label,
            ]);
        }
        #[cfg(target_os = "linux")]
        agent_launch::tmux_helper_env(cmd);
        cmd.arg("--").args(child.command);
    }
}

#[cfg(any(target_os = "macos", test))]
mod mac {
    use super::*;
    use crate::integrations::{rex, rex_dock::layout};
    #[cfg(target_os = "macos")]
    use crate::{agents::detect, integrations::terminal_focus};
    use anyhow::{ensure, Context};
    use serde_json::{json, Value};
    #[cfg(target_os = "macos")]
    use std::time::Duration;

    pub(super) const TERMINAL_SCRIPT: &str = r#"on run argv
tell application "Terminal"
    set prevWinId to missing value
    repeat with w in windows
        try
            if class of w is window and (count of tabs of w) > 0 then
                if frontmost of w then
                    set prevWinId to id of w
                    exit repeat
                end if
                if prevWinId is missing value then set prevWinId to id of w
            end if
        end try
    end repeat
    repeat with w in windows
        try
            if class of w is window and (count of tabs of w) > 0 then
                repeat with parentTab in tabs of w
                    if (tty of parentTab) is (item 1 of argv) then
                        set previousTab to missing value
                        try
                            set previousTab to selected tab of w
                        end try
                        set launchTab to do script in new tab "" next to parentTab
                        try
                            set custom title of launchTab to (item 3 of argv)
                        end try
                        if previousTab is not missing value then
                            try
                                set selected of previousTab to true
                            end try
                        end if
                        if prevWinId is not missing value then
                            try
                                set frontmost of window id prevWinId to true
                            end try
                        end if
                        set attempts to 0
                        repeat while busy of launchTab and attempts < 200
                            delay 0.05
                            set attempts to attempts + 1
                        end repeat
                        delay 0.1
                        do script (item 2 of argv) in launchTab
                        return
                    end if
                end repeat
            end if
        end try
    end repeat
    error "Parent tab not found"
end tell
end run"#;

    pub(super) fn iterm_script(split: bool) -> String {
        let create = if split {
            r#"set previousTab to current tab of parentWindow
                        set previousSession to current session of parentTab
                        tell parentSession to set childSession to split vertically with default profile
                        if previousTab is parentTab then
                            tell previousSession to select
                        else
                            tell previousTab to select
                        end if"#
        } else {
            r#"set previousTab to current tab of parentWindow
                        tell parentWindow to set newTab to create tab with default profile
                        if previousTab is parentTab then
                            tell parentTab to select
                        else
                            tell previousTab to select
                        end if
                        set childSession to current session of newTab"#
        };
        format!(
            r#"on run argv
tell application id "com.googlecode.iterm2"
    repeat with parentWindow in windows
        repeat with parentTab in tabs of parentWindow
            repeat with parentSession in sessions of parentTab
                if (tty of parentSession) is (item 1 of argv) then
                    {create}
                    tell childSession to write text (item 2 of argv)
                    return
                end if
            end repeat
        end repeat
    end repeat
    error "Parent session not found"
end tell
end run"#
        )
    }

    #[cfg(target_os = "macos")]
    const RPC_TIMEOUT: Duration = Duration::from_secs(5);

    #[cfg(target_os = "macos")]
    pub fn discover_parent_rex_block(parent_pid: u32) -> Result<DiscoveredRexBlock> {
        let env = detect::find_process_env_with(parent_pid, "REX_BLOCK")
            .context("missing Rex context")?;
        let parent = terminal_focus::validate_rex_arg(&env["REX_BLOCK"], "REX_BLOCK")
            .map_err(anyhow::Error::msg)?;
        let server = env
            .get("REX_SERVER")
            .filter(|s| !s.trim().is_empty())
            .map(|s| terminal_focus::validate_rex_arg(s, "REX_SERVER"))
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let inspect = rex::run_rex_bounded(
            server,
            &["block", "inspect", "-s", parent, parent, "--json"],
            RPC_TIMEOUT,
        )?;
        // Never derive the local host identity from the parent's selected server.
        let status = rex::run_rex_bounded(None, &["api", "call", "server.status"], RPC_TIMEOUT)?;
        local_target(
            server,
            parent,
            &serde_json::from_slice(&inspect)?,
            &serde_json::from_slice(&status)?,
        )
    }

    fn local_target(
        server: Option<&str>,
        parent: &str,
        inspect: &Value,
        status: &Value,
    ) -> Result<DiscoveredRexBlock> {
        let block = &inspect["block"];
        let local = status["host_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("unknown local host")?;
        ensure!(block["host_id"].as_str() == Some(local), "remote Rex block");
        let session = inspect["session_id"].as_str().context("missing session")?;
        let session_id =
            crate::integrations::terminal_focus::validate_rex_arg(session, "session_id")
                .map_err(anyhow::Error::msg)?;
        let detached = block["placement"] == "detached";
        let window_id = block["window_id"].as_str().filter(|s| !s.is_empty());
        ensure!(detached || window_id.is_some(), "missing window");
        Ok(DiscoveredRexBlock {
            server: server.map(str::to_owned),
            session_id: session_id.into(),
            window_id: window_id.map(str::to_owned),
            block_id: parent.into(),
            detached,
        })
    }

    #[cfg(target_os = "macos")]
    static SPAWNED: LazyLock<Mutex<HashMap<RexWindowKey, Vec<String>>>> =
        LazyLock::new(Mutex::default);

    fn merge_tracked(mut spawned: Vec<String>, persisted: &[String]) -> Vec<String> {
        for id in persisted {
            if !spawned.contains(id) {
                spawned.push(id.clone());
            }
        }
        spawned
    }

    #[cfg(target_os = "macos")]
    fn tracked(window: &ParentRexWindow, persisted: &[String]) -> Vec<String> {
        let spawned = SPAWNED
            .lock()
            .unwrap()
            .get(&window.key())
            .cloned()
            .unwrap_or_default();
        merge_tracked(spawned, persisted)
    }

    #[cfg(target_os = "macos")]
    pub fn inspect_window_children(
        window: &ParentRexWindow,
        persisted_blocks: &[String],
    ) -> Result<WindowLayerSnapshot> {
        let state = layout::inspect_window_state(
            window.server.as_deref(),
            &window.session_id,
            &window.window_id,
            &window.parent_block_id,
            None,
            &tracked(window, persisted_blocks),
        )?;
        SPAWNED
            .lock()
            .unwrap()
            .insert(window.key(), state.all_live_children());
        Ok(snapshot(state))
    }

    fn snapshot(state: layout::RexWindowState) -> WindowLayerSnapshot {
        WindowLayerSnapshot {
            tiled_children: state.tiled_children,
            floating_children: state
                .floating_children
                .into_iter()
                .map(|f| f.block_id)
                .collect(),
            detached_children: state.detached_children,
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn open_rex(
        pid: u32,
        child: &Child<'_>,
        mode: RexPlacementMode,
        locked_window: Option<LockedWindow<'_>>,
    ) -> Result<SpawnPlacementResult> {
        let discovered;
        let _guard;
        let default_context = RexAutoContext::default();
        let (window, persisted, context) = match locked_window {
            Some(existing) => existing,
            None => {
                discovered = discover_parent_rex_window(pid)?;
                _guard = rex_window_lock(&discovered.key()).blocking_lock_owned();
                (&discovered, &[][..], &default_context)
            }
        };
        let mut spawned = tracked(window, persisted);
        let placed = place_rex(child, mode, window, &mut spawned, context, |args| {
            rex::run_rex_bounded(window.server.as_deref(), args, RPC_TIMEOUT)
        })?;
        SPAWNED.lock().unwrap().insert(window.key(), spawned);
        Ok(placed)
    }

    fn record_spawn(
        child: &Child<'_>,
        window: &ParentRexWindow,
        spawned: &mut Vec<String>,
        placement: &'static str,
        block_id: Option<String>,
        created_window: Option<String>,
        dock_update: Option<RexDockSpawnUpdate>,
    ) -> SpawnPlacementResult {
        // A successful launch must not be retried if Rex omitted its creation ID.
        let dedicated_window = placement == "tab";
        let rex = block_id.and_then(|block_id| {
            let window_id = if dedicated_window {
                created_window?
            } else {
                spawned.push(block_id.clone());
                window.window_id.clone()
            };
            Some(OwnedRexBlock {
                server: window.server.clone(),
                session_id: window.session_id.clone(),
                window_id,
                block_id,
                parent_window_id: Some(window.window_id.clone()),
                parent_block_id: Some(window.parent_block_id.clone()),
                dedicated_window,
                launch_id: child.command[2].into(),
            })
        });
        SpawnPlacementResult {
            placement_label: format!("Rex · {placement}"),
            terminal_name: "Rex".into(),
            rex,
            dock_update,
        }
    }

    fn place_rex(
        child: &Child<'_>,
        mode: RexPlacementMode,
        window: &ParentRexWindow,
        spawned: &mut Vec<String>,
        context: &RexAutoContext,
        mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
    ) -> Result<SpawnPlacementResult> {
        let sid = window.session_id.as_str();
        let wid = window.window_id.as_str();
        let parent = window.parent_block_id.as_str();
        let spec = layout::AutoChildSpec {
            command: &child.command,
            cwd: child.cwd,
            label: child.label,
            keep_open: child.keep_open,
        };
        if mode == RexPlacementMode::Auto {
            let dock = layout::dock_launch_spec(
                child.command[0],
                window.server.as_deref(),
                sid,
                wid,
                parent,
                child.cwd,
            );
            let placed = layout::place_auto_with(
                sid,
                wid,
                parent,
                context.dock_block_id.as_deref(),
                context.active_detail_block_id.as_deref(),
                context.detail_open,
                spawned,
                &spec,
                &dock,
                run,
            )?;
            return Ok(record_spawn(
                child,
                window,
                spawned,
                placed.placement,
                placed.created_block_id,
                None,
                Some(RexDockSpawnUpdate {
                    window: window.clone(),
                    dock_block_id: placed.dock_block_id,
                    active_block_id: placed.active_block_id,
                    detail_open: placed.detail_open,
                    created_vertical_split_id: placed.created_vertical_split_id,
                    vertical_ratio: placed.vertical_ratio,
                }),
            ));
        }

        let mut record = |placement, raw: &[u8]| {
            let created = rex::parse_created_target(raw);
            record_spawn(
                child,
                window,
                spawned,
                placement,
                created.block_id,
                created.window_id,
                None,
            )
        };
        if mode == RexPlacementMode::Split {
            match run(&spec.split_args(sid, parent)) {
                Ok(raw) => return Ok(record("split", &raw)),
                Err(error) => eprintln!("Cannot split Rex pane, trying floating layer: {error:#}"),
            }
        }
        if mode != RexPlacementMode::Tab {
            let layer = json!({
                "session_id": sid, "window_id": wid, "bounds": layout::RIGHT_FLOAT_BOUNDS,
                "focus": false, "layout": {"block": spec.shell_block()}
            });
            match run(&["api", "call", "session.new_layer", &layer.to_string()]) {
                Ok(raw) => return Ok(record("float", &raw)),
                Err(error) => eprintln!("Cannot open floating Rex layer, trying tab: {error:#}"),
            }
        }
        let mut args = vec![
            "window",
            "new",
            "-s",
            sid,
            child.label,
            "--cwd",
            child.cwd,
            "--interactive",
        ];
        if child.keep_open {
            args.push("--keep-open");
        }
        args.extend(["--focus=false", "--json", "--"]);
        args.extend(child.command);
        Ok(record("tab", &run(&args)?))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn child() -> Child<'static> {
            Child {
                command: ["/Sample App/AskHuman", "__agent-launch", "launch-id"],
                cwd: "/project folder",
                label: "Review changes",
                keep_open: false,
            }
        }

        fn window() -> ParentRexWindow {
            ParentRexWindow {
                server: Some("unix:///tmp/sample.sock".into()),
                session_id: "s".into(),
                window_id: "w".into(),
                parent_block_id: "p".into(),
            }
        }

        #[tokio::test]
        async fn locks_serialize_only_the_same_server_session_and_window() {
            let key = window().key();
            let _guard = rex_window_lock(&key).lock_owned().await;
            assert!(rex_window_lock(&key).try_lock_owned().is_err());
            assert!(rex_window_lock(&(None, "s".into(), "w".into()))
                .try_lock_owned()
                .is_ok());
            assert!(rex_window_lock(&(key.0, "s".into(), "other".into()))
                .try_lock_owned()
                .is_ok());
        }

        fn view(tiled: &[&str], floating: &[&str]) -> Value {
            let mut layers = vec![json!({
                "kind": "tiled", "blocks": tiled.iter().map(|id| json!({"block_id": id})).collect::<Vec<_>>()
            })];
            for id in floating {
                layers.push(json!({
                    "layer_id": format!("layer:{id}"), "kind": "floating", "state": "minimized",
                    "blocks": [{"block_id": id}]
                }));
            }
            json!({"windows": [
                {"window_id":"other","layers":[{"kind":"tiled","blocks":[{"block_id":"gone"}]}]},
                {"window_id":"w","layers":layers}
            ]})
        }

        fn list_blocks(tiled: &[&str], floating: &[&str], detached: &[&str]) -> Value {
            let mut blocks: Vec<_> = tiled
                .iter()
                .chain(floating)
                .map(|id| json!({"block_id":id, "placement":"placed", "window_id":"w"}))
                .collect();
            blocks.extend(
                detached
                    .iter()
                    .map(|id| json!({"block_id":id, "placement":"detached"})),
            );
            json!({"blocks": blocks})
        }

        #[test]
        fn pressure_uses_live_children_across_daemon_restarts() {
            let ids = merge_tracked(
                vec!["a".into()],
                &["p".into(), "a".into(), "b".into(), "gone".into()],
            );
            assert_eq!(ids, ["a", "p", "b", "gone"]);
            let inspect = |tiled: &[&str], floating: &[&str]| {
                let state = layout::inspect_window_state_with("s", "w", "p", None, &ids, |args| {
                    let response = match args[2] {
                        "session.view" => view(tiled, floating),
                        "session.list_blocks" => list_blocks(tiled, floating, &["b", "untracked"]),
                        _ => panic!("unexpected call {args:?}"),
                    };
                    Ok(serde_json::to_vec(&response)?)
                })
                .unwrap();
                snapshot(state)
            };
            let snap = inspect(&["p", "user", "a"], &["user-layer"]);
            assert_eq!(snap.tiled_children, ["a"]);
            assert_eq!(snap.detached_children, ["b"]);
            assert!(snap.floating_children.is_empty());
            assert!(needs_pressure_reclaim(&snap));
            assert!(needs_pressure_reclaim(&inspect(&["p"], &["a"])));
            assert!(!needs_pressure_reclaim(&inspect(&["p"], &[])));
            assert!(!needs_pressure_reclaim(&WindowLayerSnapshot {
                floating_children: vec!["a".into()],
                ..Default::default()
            }));
        }

        #[test]
        fn tab_owns_only_the_returned_window_and_block() {
            let mut spawned = vec![];
            let result = place_rex(
                &child(),
                RexPlacementMode::Tab,
                &window(),
                &mut spawned,
                &RexAutoContext::default(),
                |_| Ok(br#"{"window":{"window_id":"new","block_ids":["b"]}}"#.to_vec()),
            )
            .unwrap();
            assert_eq!(result.placement_label, "Rex · tab");
            assert_eq!(result.dock_update, None);
            let meta = result.rex.unwrap();
            assert_eq!(meta.server, window().server);
            assert_eq!(meta.window_id, "new");
            assert_eq!(meta.block_id, "b");
            assert_eq!(meta.parent_window_id.as_deref(), Some("w"));
            assert_eq!(meta.parent_block_id.as_deref(), Some("p"));
            assert!(meta.dedicated_window && spawned.is_empty());
        }

        #[test]
        fn missing_created_block_never_retries_a_successful_launch() {
            for mode in [
                RexPlacementMode::Split,
                RexPlacementMode::Float,
                RexPlacementMode::Tab,
            ] {
                let mut calls = 0;
                let result = place_rex(
                    &child(),
                    mode,
                    &window(),
                    &mut vec![],
                    &RexAutoContext::default(),
                    |_| {
                        calls += 1;
                        Ok(br#"{"window_id":"new"}"#.to_vec())
                    },
                )
                .unwrap();
                assert_eq!(calls, 1);
                assert_eq!(result.rex, None);
            }
        }

        #[test]
        fn only_supported_parents_prefer_colocation() {
            for name in ["rex", "iterm2", "apple-terminal"] {
                assert_eq!(
                    parent_supports_colocation(Some(name)),
                    cfg!(target_os = "macos")
                );
            }
            assert_eq!(
                parent_supports_colocation(Some("tmux")),
                cfg!(any(target_os = "macos", target_os = "linux"))
            );
            assert!(!parent_supports_colocation(None));
            assert!(!parent_supports_colocation(Some("desktop")));
        }

        #[test]
        fn inspect_requires_a_matching_local_host_even_for_detached_parents() {
            let inspect = json!({"session_id":"s","block":{"host_id":"local","window_id":"w"}});
            let local = json!({"host_id":"local"});
            let found = local_target(None, "p", &inspect, &local).unwrap();
            assert_eq!(found.window_id.as_deref(), Some("w"));
            assert!(!found.detached);
            let detached =
                json!({"session_id":"s","block":{"host_id":"local","placement":"detached"}});
            assert_eq!(
                local_target(Some("server"), "p", &detached, &local).unwrap(),
                DiscoveredRexBlock {
                    server: Some("server".into()),
                    session_id: "s".into(),
                    window_id: None,
                    block_id: "p".into(),
                    detached: true,
                }
            );
            for info in [inspect, detached] {
                assert!(local_target(None, "p", &info, &json!({"host_id":"remote"})).is_err());
                assert!(local_target(None, "p", &info, &json!({})).is_err());
            }
            assert!(local_target(
                None,
                "p",
                &json!({"session_id":"s","block":{"host_id":"local"}}),
                &local
            )
            .is_err());
        }

        fn auto(
            tiled: &[&str],
            floating: &[&str],
            detached: &[&str],
            context: &RexAutoContext,
        ) -> (SpawnPlacementResult, Vec<(String, Value)>) {
            let mut calls = vec![];
            let mut spawned = vec!["a".into(), "b".into(), "c".into(), "gone".into()];
            let result = place_rex(
                &child(),
                RexPlacementMode::Auto,
                &window(),
                &mut spawned,
                context,
                |args| {
                    if args[0] == "split" {
                        assert_eq!(
                            args,
                            [
                                "split",
                                "-s",
                                "s",
                                "-b",
                                "p",
                                "--split=right",
                                "--ratio",
                                "46",
                                "--cwd",
                                "/project folder",
                                "--interactive",
                                "--label",
                                "Review changes",
                                "--focus=false",
                                "--json",
                                "--",
                                "/Sample App/AskHuman",
                                "__agent-launch",
                                "launch-id"
                            ]
                        );
                        calls.push(("split".to_string(), Value::Null));
                        return Ok(br#"{"block_ids":["new"]}"#.to_vec());
                    }
                    assert_eq!(&args[..2], ["api", "call"]);
                    let payload: Value = serde_json::from_str(args[3])?;
                    assert_eq!(payload["session_id"], "s");
                    let response = match args[2] {
                        "session.view" => view(tiled, floating),
                        "session.list_blocks" => list_blocks(tiled, floating, detached),
                        "com.superlogical.terminal.size" => {
                            json!({"columns":80,"rows":24,"cell_width_px":0,"cell_height_px":0,"owner":null,"desired":[]})
                        }
                        method => {
                            calls.push((method.to_owned(), payload));
                            match method {
                                "session.new_split" => {
                                    json!({"block_ids":["dock"],"split_ids":["v-split"]})
                                }
                                "session.new_layer" => {
                                    json!({"layer_id":"layer:new","block_ids":["new"]})
                                }
                                "session.new_block" => json!({"block_id":"new"}),
                                "session.move_block"
                                | "session.swap_blocks"
                                | "session.detach_block"
                                | "session.resize_pane"
                                | "session.set_layer_state" => json!({}),
                                _ => panic!("unexpected call {method}"),
                            }
                        }
                    };
                    Ok(serde_json::to_vec(&response)?)
                },
            )
            .unwrap();
            assert_eq!(spawned.last().unwrap(), "new");
            let meta = result.rex.as_ref().unwrap();
            assert_eq!(meta.block_id, "new");
            assert_eq!(meta.window_id, "w");
            assert_eq!(meta.parent_block_id.as_deref(), Some("p"));
            assert_eq!(meta.launch_id, "launch-id");
            assert!(!meta.dedicated_window);
            (result, calls)
        }

        #[test]
        fn auto_splits_first_child_beside_master() {
            let (result, calls) = auto(
                &["p", "user"],
                &["user-layer"],
                &[],
                &RexAutoContext::default(),
            );
            assert_eq!(calls, [("split".to_string(), Value::Null)]);
            assert_eq!(result.placement_label, "Rex · split");
            assert_eq!(
                result.dock_update.unwrap(),
                RexDockSpawnUpdate {
                    window: window(),
                    dock_block_id: None,
                    active_block_id: Some("new".into()),
                    detail_open: true,
                    created_vertical_split_id: None,
                    vertical_ratio: None,
                }
            );
        }

        #[test]
        fn second_child_starts_in_minimized_pool_without_moving_the_first() {
            let (result, calls) = auto(&["p", "a"], &[], &[], &RexAutoContext::default());
            assert_eq!(result.placement_label, "Rex · dock");
            let owned = result.rex.as_ref().unwrap();
            assert_eq!(owned.block_id, "new");
            assert_eq!(owned.session_id, window().session_id);
            assert!(!owned.dedicated_window);
            assert_eq!(
                result.dock_update.unwrap(),
                RexDockSpawnUpdate {
                    window: window(),
                    dock_block_id: Some("dock".into()),
                    active_block_id: Some("a".into()),
                    detail_open: true,
                    created_vertical_split_id: Some("v-split".into()),
                    vertical_ratio: Some(0.28),
                }
            );
            assert_eq!(calls.len(), 4);
            assert_eq!(calls[0].0, "session.new_split");
            let split = &calls[0].1;
            assert_eq!(split["anchor_id"], "a");
            assert_eq!(split["direction"], "vertical");
            assert_eq!(split["side"], "before");
            assert_eq!(split["ratio"], 0.28);
            assert_eq!(split["focus"], false);
            let block = &split["layout"]["block"];
            assert_eq!(block["label"], "子会话");
            let options = &block["options"];
            assert_eq!(options["shell"], "none");
            assert_eq!(options["exit"]["on_completion"], true);
            let command = options["command"].as_array().unwrap();
            assert_eq!(command[0], child().command[0]);
            assert!(command.ends_with(&[
                json!("__rex-child-dock"),
                json!("--server"),
                json!("unix:///tmp/sample.sock"),
                json!("s"),
                json!("w"),
                json!("p")
            ]));
            assert_eq!(calls[1].0, "session.resize_pane");
            assert_eq!(calls[1].1["ratio"], 0.54);
            assert_eq!(calls[2].0, "session.new_layer");
            assert_eq!(
                calls[2].1,
                json!({
                    "session_id":"s","window_id":"w","bounds":[0.54,0.28,0.46,0.72],"focus":false,
                    "layout":{"block":{
                        "flavor":"com.superlogical.terminal.shell","label":"Review changes",
                        "options":{"command":child().command,"cwd":"/project folder","interactive":true,
                            "exit":{"on_completion":true}}
                    }}
                })
            );
            assert_eq!(calls[3].0, "session.set_layer_state");
            assert_eq!(
                calls[3].1,
                json!({"session_id":"s","layer_id":"layer:new","state":"minimized"})
            );
        }

        #[test]
        fn later_spawns_do_not_change_an_open_or_collapsed_dock() {
            for detail_open in [false, true] {
                let context = RexAutoContext {
                    dock_block_id: Some("dock".into()),
                    active_detail_block_id: Some("a".into()),
                    detail_open,
                };
                // When a minimized swap pool already exists, later children start detached.
                let (result, calls) = if detail_open {
                    auto(&["p", "dock", "a"], &["b"], &[], &context)
                } else {
                    auto(&["p", "dock"], &["b"], &["a"], &context)
                };
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].0, "session.new_block");
                assert_eq!(
                    result.dock_update.unwrap(),
                    RexDockSpawnUpdate {
                        window: window(),
                        dock_block_id: context.dock_block_id,
                        active_block_id: context.active_detail_block_id,
                        detail_open,
                        created_vertical_split_id: None,
                        vertical_ratio: Some(0.28),
                    }
                );
            }
        }

        #[test]
        fn missing_dock_reabsorbs_excess_tracked_floats_and_restores_active_detail() {
            let context = RexAutoContext {
                dock_block_id: Some("closed".into()),
                active_detail_block_id: Some("b".into()),
                detail_open: false,
            };
            // "a" is kept as the single minimized swap pool, "c" is excess and detached, "user" untouched.
            let (result, calls) = auto(&["p"], &["user", "a", "b", "c"], &[], &context);
            let update = result.dock_update.unwrap();
            assert_eq!(update.active_block_id.as_deref(), Some("b"));
            assert!(update.detail_open);
            assert_eq!(update.created_vertical_split_id.as_deref(), Some("v-split"));
            assert_eq!(
                calls
                    .iter()
                    .map(|(method, _)| method.as_str())
                    .collect::<Vec<_>>(),
                [
                    "session.move_block",
                    "session.new_split",
                    "session.detach_block",
                    "session.resize_pane",
                    "session.new_block"
                ]
            );
            assert_eq!(
                calls[0].1,
                json!({"session_id":"s","block_id":"b","anchor_block_id":"p",
                "direction":"horizontal","side":"after","ratio":0.54})
            );
            assert_eq!(calls[1].1["anchor_id"], "b");
            assert_eq!(calls[2].1["block_id"], "c");
        }

        #[test]
        fn auto_inspection_failure_does_not_launch_elsewhere() {
            let mut calls = 0;
            let result = place_rex(
                &child(),
                RexPlacementMode::Auto,
                &window(),
                &mut vec![],
                &RexAutoContext::default(),
                |args| {
                    calls += 1;
                    assert_eq!(args[2], "session.view");
                    anyhow::bail!("session unavailable")
                },
            );
            assert!(result.is_err());
            assert_eq!(calls, 1);
        }

        #[test]
        fn split_falls_back_through_float_and_background_tab() {
            let mut task = child();
            task.keep_open = true;
            let mut calls = vec![];
            let result = place_rex(
                &task,
                RexPlacementMode::Split,
                &window(),
                &mut vec![],
                &RexAutoContext::default(),
                |args| {
                    calls.push(args[0].to_string());
                    if args[0] == "split" {
                        assert_eq!(&args[5..8], ["--split=right", "--ratio", "46"]);
                        assert!(args.contains(&"--keep-open"));
                    }
                    if args[0] == "api" {
                        assert_eq!(args[2], "session.new_layer");
                    }
                    if args[0] != "window" {
                        anyhow::bail!("unsupported");
                    }
                    assert_eq!(
                        args,
                        [
                            "window",
                            "new",
                            "-s",
                            "s",
                            task.label,
                            "--cwd",
                            task.cwd,
                            "--interactive",
                            "--keep-open",
                            "--focus=false",
                            "--json",
                            "--",
                            task.command[0],
                            "__agent-launch",
                            "launch-id"
                        ]
                    );
                    Ok(vec![])
                },
            )
            .unwrap();
            assert_eq!(calls, ["split", "api", "window"]);
            assert_eq!(result.placement_label, "Rex · tab");
        }

        #[test]
        fn explicit_modes_skip_layout_discovery_and_surface_tab_failure() {
            let task = child();
            let result = place_rex(
                &task,
                RexPlacementMode::Float,
                &window(),
                &mut vec![],
                &RexAutoContext::default(),
                |args| {
                    assert_eq!(&args[..3], ["api", "call", "session.new_layer"]);
                    assert_eq!(
                        serde_json::from_str::<Value>(args[3])?,
                        json!({"session_id":"s","window_id":"w","bounds":[0.54,0.0,0.46,1.0],"focus":false,
                            "layout":{"block":{"flavor":"com.superlogical.terminal.shell","label":"Review changes",
                                "options":{"command":task.command,"cwd":task.cwd,"interactive":true,
                                    "exit":{"on_completion":true}}}}})
                    );
                    Ok(vec![])
                },
            )
            .unwrap();
            assert_eq!(result.placement_label, "Rex · float");
            let result = place_rex(
                &task,
                RexPlacementMode::Tab,
                &window(),
                &mut vec![],
                &RexAutoContext::default(),
                |args| {
                    assert_eq!(&args[..4], ["window", "new", "-s", "s"]);
                    anyhow::bail!("session unavailable")
                },
            );
            assert!(result.is_err());
        }

        #[test]
        fn scripts_keep_selection_and_use_only_native_commands() {
            assert!(TERMINAL_SCRIPT
                .contains("if class of w is window and (count of tabs of w) > 0 then"));
            assert!(TERMINAL_SCRIPT.contains("do script in new tab \"\" next to parentTab"));
            assert!(TERMINAL_SCRIPT.contains("set frontmost of window id prevWinId to true"));
            assert!(TERMINAL_SCRIPT.contains("set selected of previousTab to true"));
            assert!(TERMINAL_SCRIPT.contains("attempts < 200"));
            assert!(TERMINAL_SCRIPT.contains("delay 0.1"));
            assert!(
                TERMINAL_SCRIPT.find("repeat while busy").unwrap()
                    < TERMINAL_SCRIPT.find("do script (item 2").unwrap()
            );
            let tab = iterm_script(false);
            let split = iterm_script(true);
            assert!(tab.contains("create tab with default profile"));
            assert!(tab.contains("tell parentTab to select"));
            assert!(tab.contains("current session of newTab"));
            assert!(split.contains("split vertically with default profile"));
            for script in [TERMINAL_SCRIPT, &tab, &split] {
                assert!(script.contains("tty of"));
                for forbidden in ["System Events", "keystroke", "activate"] {
                    assert!(!script.contains(forbidden));
                }
            }
            for script in [&tab, &split] {
                assert!(!script.contains("frontmost"));
            }
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[test]
        fn tmux_targets_parent_detached_with_separate_argv() {
            use crate::onboarding::testutil;
            if !testutil::in_child() {
                return testutil::run_in_child(
                    module_path!(),
                    "tmux_targets_parent_detached_with_separate_argv",
                );
            }
            let socket = crate::integrations::agent_launch::tmux_socket_name().unwrap();
            let task = child();
            for (split, expected) in [
                (
                    true,
                    vec!["split-window", "-h", "-d", "-t", "%7", "-c", task.cwd],
                ),
                (
                    false,
                    vec![
                        "new-window",
                        "-a",
                        "-d",
                        "-t",
                        "%7",
                        "-c",
                        task.cwd,
                        "-n",
                        task.label,
                    ],
                ),
            ] {
                let mut cmd = std::process::Command::new("tmux");
                native::tmux_args(&mut cmd, &task, "%7", split);
                let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
                assert_eq!(&args[..2], ["-L", &socket]);
                assert!(args[2..].starts_with(&expected));
                assert_eq!(args[args.len() - 4], "--");
                assert!(args.ends_with(&task.command));
                #[cfg(target_os = "linux")]
                {
                    let vars = &args[2 + expected.len()..args.len() - 4];
                    assert_eq!(vars[0], "-e");
                    assert!(vars[1].starts_with("PATH="));
                    assert_eq!(vars[2], "-e");
                    assert!(vars[3].starts_with("ASKHUMAN_RESOLVED_TARGET_V1="));
                }
            }
        }

        #[test]
        fn placement_result_maps_canonical_terminal_kinds() {
            for (name, expected) in [
                ("Rex", Some("rex")),
                ("Terminal.app", Some("apple-terminal")),
                ("iTerm2", Some("iterm2")),
                ("tmux", Some("tmux")),
                ("Windows Terminal", Some("windows-terminal")),
                ("Windows Console", Some("windows-terminal")),
                ("gnome-terminal", None),
            ] {
                let result = SpawnPlacementResult {
                    placement_label: name.into(),
                    terminal_name: name.into(),
                    rex: None,
                    dock_update: None,
                };
                assert_eq!(result.terminal_kind(), expected, "{name}");
            }
        }
    }
}
