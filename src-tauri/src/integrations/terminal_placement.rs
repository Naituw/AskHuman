//! Context-aware terminal placement for spawned child Agents (docs/specs/agent-collaboration-api.md D11).

use crate::agents::registry::OwnedRexBlock;
use crate::config::RexPlacementMode;
use crate::integrations::agent_launch::LaunchRecord;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

#[cfg(target_os = "macos")]
pub use mac::{discover_parent_rex_window, inspect_window_children};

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
pub struct WindowLayerSnapshot {
    pub tiled_children: Vec<String>,
    pub floating_children: Vec<String>,
}

pub fn needs_pressure_reclaim(snap: &WindowLayerSnapshot) -> bool {
    !(snap.floating_children.is_empty() && snap.tiled_children.len() <= 1)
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnPlacementResult {
    /// Human-readable short placement hint for Console UI (e.g. `Rex · split`, `Terminal.app · tab`).
    pub placement_label: String,
    /// Host terminal family name (`Rex`, `Terminal.app`, `iTerm2`, `tmux`, etc.).
    pub terminal_name: String,
    pub rex: Option<OwnedRexBlock>,
}

/// Open a terminal for a spawned child `LaunchRecord`, placing it beside/inside the parent's
/// native terminal surface when supported and falling back cleanly otherwise.
pub fn open_spawn_terminal(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
) -> Result<SpawnPlacementResult> {
    open_spawn(record, request, None)
}

/// The caller holds the window's owned guard across reclamation and this blocking launch.
#[cfg(target_os = "macos")]
pub fn open_spawn_terminal_with_window(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
    window: &ParentRexWindow,
    persisted_blocks: &[String],
) -> Result<SpawnPlacementResult> {
    open_spawn(record, request, Some((window, persisted_blocks)))
}

fn open_spawn(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
    locked_window: Option<(&ParentRexWindow, &[String])>,
) -> Result<SpawnPlacementResult> {
    crate::integrations::agent_launch::write_spawn_record(record)?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let (Some(pid), Some(kind)) = (request.parent_pid, request.parent_terminal.as_deref()) {
        if parent_supports_colocation(Some(kind)) {
            if let Ok(result) = native::open(pid, kind, record, request, locked_window) {
                return Ok(result);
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
        locked_window: Option<(&ParentRexWindow, &[String])>,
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
        let (name, placement, rex) = match kind {
            #[cfg(target_os = "macos")]
            "rex" => {
                let (placement, rex) = open_rex(pid, &child, request.mode, locked_window)?;
                ("Rex", placement, rex)
            }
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
                ("tmux", if split { "split" } else { "window" }, None)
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
                (name, placement, None)
            }
            _ => unreachable!(),
        };
        Ok(SpawnPlacementResult {
            placement_label: format!("{name} · {placement}"),
            terminal_name: name.into(),
            rex,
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
    use crate::integrations::rex;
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
    pub fn discover_parent_rex_window(parent_pid: u32) -> Result<ParentRexWindow> {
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
        let (session_id, window_id) = local_target(
            &serde_json::from_slice(&inspect)?,
            &serde_json::from_slice(&status)?,
        )?;
        terminal_focus::validate_rex_arg(&session_id, "session_id").map_err(anyhow::Error::msg)?;
        Ok(ParentRexWindow {
            server: server.map(str::to_owned),
            session_id,
            window_id,
            parent_block_id: parent.into(),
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
        let payload = json!({"session_id": window.session_id}).to_string();
        let raw = rex::run_rex_bounded(
            window.server.as_deref(),
            &["api", "call", "session.view", &payload],
            RPC_TIMEOUT,
        )?;
        let mut spawned = tracked(window, persisted_blocks);
        snapshot(
            &serde_json::from_slice(&raw)?,
            &window.window_id,
            &window.parent_block_id,
            &mut spawned,
        )
    }

    #[cfg(target_os = "macos")]
    pub(super) fn open_rex(
        pid: u32,
        child: &Child<'_>,
        mode: RexPlacementMode,
        locked_window: Option<(&ParentRexWindow, &[String])>,
    ) -> Result<(&'static str, Option<OwnedRexBlock>)> {
        let discovered;
        let _guard;
        let (window, persisted) = match locked_window {
            Some(existing) => existing,
            None => {
                discovered = discover_parent_rex_window(pid)?;
                _guard = rex_window_lock(&discovered.key()).blocking_lock_owned();
                (&discovered, &[][..])
            }
        };
        let mut spawned = tracked(window, persisted);
        let placed = place_rex(child, mode, window, &mut spawned, |args| {
            rex::run_rex_bounded(window.server.as_deref(), args, RPC_TIMEOUT)
        })?;
        SPAWNED.lock().unwrap().insert(window.key(), spawned);
        Ok(placed)
    }

    fn local_target(inspect: &Value, status: &Value) -> Result<(String, String)> {
        let block = &inspect["block"];
        let local = status["host_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("unknown local host")?;
        ensure!(block["host_id"].as_str() == Some(local), "remote Rex block");
        Ok((
            inspect["session_id"]
                .as_str()
                .context("missing session")?
                .into(),
            block["window_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing window")?
                .into(),
        ))
    }

    #[derive(Debug, PartialEq)]
    enum Layout<'a> {
        Split(&'a str, &'static str, &'static str),
        Float(Vec<&'a str>, usize),
        Tab,
    }

    fn snapshot(
        view: &Value,
        wid: &str,
        parent: &str,
        spawned: &mut Vec<String>,
    ) -> Result<WindowLayerSnapshot> {
        let window = view["windows"]
            .as_array()
            .and_then(|windows| windows.iter().find(|w| w["window_id"] == wid))
            .context("missing parent window")?;
        let layers = window["layers"]
            .as_array()
            .context("missing window layers")?;
        let mut tiled = Vec::new();
        let mut floating = Vec::new();
        for layer in layers {
            let ids = layer["blocks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|block| block["block_id"].as_str());
            if layer["kind"].as_str() == Some("tiled") {
                tiled.extend(ids);
            } else {
                floating.extend(ids);
            }
        }
        spawned.retain(|id| tiled.contains(&id.as_str()) || floating.contains(&id.as_str()));
        let tracked = |id: &&str| *id != parent && spawned.iter().any(|child| child == *id);
        Ok(WindowLayerSnapshot {
            tiled_children: tiled
                .into_iter()
                .filter(tracked)
                .map(str::to_owned)
                .collect(),
            floating_children: floating
                .into_iter()
                .filter(tracked)
                .map(str::to_owned)
                .collect(),
        })
    }

    fn adaptive<'a>(snap: &'a WindowLayerSnapshot, parent: &'a str) -> Layout<'a> {
        if needs_pressure_reclaim(snap) {
            Layout::Float(
                snap.tiled_children.iter().map(String::as_str).collect(),
                snap.floating_children.len(),
            )
        } else if let Some(first) = snap.tiled_children.first() {
            Layout::Split(first, "below", "50")
        } else {
            Layout::Split(parent, "right", "40")
        }
    }

    fn record_spawn(
        child: &Child<'_>,
        window: &ParentRexWindow,
        spawned: &mut Vec<String>,
        placement: &'static str,
        raw: &[u8],
    ) -> (&'static str, Option<OwnedRexBlock>) {
        // A successful launch must not be retried if Rex omitted its creation ID.
        let created = rex::parse_created_target(raw);
        let dedicated_window = placement == "tab";
        let owned = created.block_id.and_then(|block_id| {
            let window_id = if dedicated_window {
                created.window_id?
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
        (placement, owned)
    }

    fn bounds(index: usize) -> [f64; 4] {
        let offset = index.min(6);
        [
            (26 - offset) as f64 / 100.0,
            (8 + offset) as f64 / 100.0,
            0.72,
            0.84,
        ]
    }

    fn new_layer(child: &Child<'_>, sid: &str, wid: &str, index: usize) -> Value {
        json!({
            "session_id": sid, "window_id": wid, "bounds": bounds(index), "focus": false,
            "layout": {"block": {
                "flavor": "com.superlogical.terminal.shell", "label": child.label,
                "options": {
                    "command": child.command, "cwd": child.cwd, "interactive": true,
                    "exit": {"on_completion": !child.keep_open}
                }
            }}
        })
    }

    fn launch_args<'a>(child: &Child<'a>, mut args: Vec<&'a str>) -> Vec<&'a str> {
        args.extend(["--cwd", child.cwd, "--interactive"]);
        if child.keep_open {
            args.push("--keep-open");
        }
        if args[0] == "split" {
            args.extend(["--label", child.label]);
        }
        args.extend(["--focus=false", "--json", "--"]);
        args.extend(child.command);
        args
    }

    fn place_rex(
        child: &Child<'_>,
        mode: RexPlacementMode,
        window: &ParentRexWindow,
        spawned: &mut Vec<String>,
        mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
    ) -> Result<(&'static str, Option<OwnedRexBlock>)> {
        let sid = window.session_id.as_str();
        let wid = window.window_id.as_str();
        let parent = window.parent_block_id.as_str();
        let snap = if mode == RexPlacementMode::Auto || !spawned.is_empty() {
            run(&[
                "api",
                "call",
                "session.view",
                &json!({"session_id": sid}).to_string(),
            ])
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .and_then(|view| snapshot(&view, wid, parent, spawned).ok())
        } else {
            None
        };
        let layout = match mode {
            RexPlacementMode::Tab => Layout::Tab,
            RexPlacementMode::Float => Layout::Float(vec![], 0),
            RexPlacementMode::Split => Layout::Split(parent, "right", "40"),
            RexPlacementMode::Auto => snap
                .as_ref()
                .map(|s| adaptive(s, parent))
                .unwrap_or(Layout::Float(vec![], 0)),
        };
        if let Layout::Split(anchor, direction, ratio) = layout {
            let split = format!("--split={direction}");
            if let Ok(raw) = run(&launch_args(
                child,
                vec!["split", "-s", sid, "-b", anchor, &split, "--ratio", ratio],
            )) {
                return Ok(record_spawn(child, window, spawned, "split", &raw));
            }
        }
        if layout != Layout::Tab {
            let mut index = 0;
            if let Layout::Float(blocks, floating) = layout {
                for (offset, block) in blocks.iter().enumerate() {
                    let payload = json!({
                        "session_id": sid,
                        "block_id": block,
                        "bounds": bounds(floating + offset),
                    });
                    let _ = run(&["api", "call", "session.float_block", &payload.to_string()]);
                }
                index = floating + blocks.len();
            }
            let payload = new_layer(child, sid, wid, index);
            if let Ok(raw) = run(&["api", "call", "session.new_layer", &payload.to_string()]) {
                return Ok(record_spawn(child, window, spawned, "float", &raw));
            }
        }
        let raw = run(&launch_args(
            child,
            vec!["window", "new", "-s", sid, child.label],
        ))?;
        Ok(record_spawn(child, window, spawned, "tab", &raw))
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

        #[test]
        fn pressure_uses_live_children_across_daemon_restarts() {
            let mut ids = merge_tracked(
                vec!["a".into()],
                &["p".into(), "a".into(), "b".into(), "gone".into()],
            );
            let snap = snapshot(
                &view(&["p", "user", "a"], &["b", "user-layer"]),
                "w",
                "p",
                &mut ids,
            )
            .unwrap();
            assert_eq!(snap.tiled_children, ["a"]);
            assert_eq!(snap.floating_children, ["b"]);
            assert!(needs_pressure_reclaim(&snap));
            let snap = snapshot(&view(&["p", "a", "b"], &[]), "w", "p", &mut ids).unwrap();
            assert!(needs_pressure_reclaim(&snap));
            let snap = snapshot(&view(&["p", "b"], &[]), "w", "p", &mut ids).unwrap();
            assert!(!needs_pressure_reclaim(&snap));
        }

        #[test]
        fn tab_owns_only_the_returned_window_and_block() {
            let mut spawned = vec![];
            let (placement, meta) = place_rex(
                &child(),
                RexPlacementMode::Tab,
                &window(),
                &mut spawned,
                |_| Ok(br#"{"window":{"window_id":"new","block_ids":["b"]}}"#.to_vec()),
            )
            .unwrap();
            assert_eq!(placement, "tab");
            let meta = meta.unwrap();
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
                let (_, owned) = place_rex(&child(), mode, &window(), &mut vec![], |_| {
                    calls += 1;
                    Ok(br#"{"window_id":"new"}"#.to_vec())
                })
                .unwrap();
                assert_eq!(calls, 1);
                assert_eq!(owned, None);
            }
        }

        fn view(ids: &[&str], floating: &[&str]) -> Value {
            let blocks: Vec<_> = ids.iter().map(|id| json!({"block_id": id})).collect();
            let mut layers = vec![json!({
                "layer_id": "layer:tiled",
                "kind": "tiled",
                "bounds": [0, 0, 1, 1],
                "layout": null,
                "blocks": blocks
            })];
            for (i, id) in floating.iter().enumerate() {
                layers.push(json!({
                    "layer_id": format!("layer:float-{i}"),
                    "kind": "floating",
                    "bounds": bounds(i),
                    "layout": null,
                    "blocks": [{"block_id": id}]
                }));
            }
            json!({"windows": [
                {"window_id":"other","layers":[{"layer_id":"layer:other","kind":"tiled","bounds":[0,0,1,1],"layout":null,"blocks":[{"block_id":"unrelated"}]}]},
                {"window_id":"w","layers":layers}
            ]})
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
        fn inspect_requires_a_matching_local_host() {
            let inspect = json!({"session_id":"s","block":{"host_id":"local","window_id":"w"}});
            assert_eq!(
                local_target(&inspect, &json!({"host_id":"local"})).unwrap(),
                ("s".into(), "w".into())
            );
            assert!(local_target(&inspect, &json!({"host_id":"remote"})).is_err());
            assert!(local_target(&inspect, &json!({})).is_err());
        }

        #[test]
        fn auto_splits_only_the_right_column_for_the_second_child() {
            let mut spawned = vec![];
            for (ids, anchor, direction, ratio, created) in [
                (
                    vec!["p", "lazygit", "htop"],
                    "p",
                    "--split=right",
                    "40",
                    "a",
                ),
                (
                    vec!["lazygit", "a", "p", "htop"],
                    "a",
                    "--split=below",
                    "50",
                    "b",
                ),
            ] {
                let result = place_rex(
                    &child(),
                    RexPlacementMode::Auto,
                    &window(),
                    &mut spawned,
                    |args| {
                        if args[0] == "api" {
                            assert_eq!(args[2], "session.view");
                            return Ok(serde_json::to_vec(&view(&ids, &["user-layer"]))?);
                        }
                        assert_eq!(
                            &args[..8],
                            ["split", "-s", "s", "-b", anchor, direction, "--ratio", ratio]
                        );
                        assert!(args.contains(&"--focus=false"));
                        assert!(!args.contains(&"--keep-open"));
                        Ok(serde_json::to_vec(&json!({"block_ids":[created]}))?)
                    },
                )
                .unwrap();
                assert_eq!(result.0, "split");
                let block = result.1.unwrap();
                assert_eq!(block.block_id, created);
                assert_eq!(block.window_id, "w");
                assert_eq!(block.launch_id, "launch-id");
                assert!(!block.dedicated_window);
            }
            assert_eq!(spawned, ["a", "b"]);
        }

        #[test]
        fn auto_prunes_closed_children_and_counts_only_tracked_layers() {
            let mut spawned = vec!["closed".into(), "a".into(), "b".into()];
            assert!(snapshot(&view(&["p"], &[]), "missing", "p", &mut spawned).is_err());
            assert_eq!(
                adaptive(
                    &snapshot(&view(&["p", "a"], &["b", "user"]), "w", "p", &mut spawned).unwrap(),
                    "p"
                ),
                Layout::Float(vec!["a"], 1)
            );
            assert_eq!(spawned, ["a", "b"]);
            let empty_layers = json!({"windows": [{"window_id": "w", "layers": [
                {"layer_id": "layer:tiled", "kind": "tiled", "bounds": [0, 0, 1, 1], "layout": null, "blocks": null}
            ]}]});
            assert_eq!(
                adaptive(
                    &snapshot(&empty_layers, "w", "p", &mut spawned).unwrap(),
                    "p"
                ),
                Layout::Split("p", "right", "40")
            );
            assert!(spawned.is_empty());
        }

        #[test]
        fn third_child_floats_only_tracked_siblings_even_if_one_move_fails() {
            let mut spawned = vec!["a".into(), "b".into()];
            let mut moved = Vec::new();
            let result = place_rex(
                &child(),
                RexPlacementMode::Auto,
                &window(),
                &mut spawned,
                |args| {
                    let payload: Value = serde_json::from_str(args[3])?;
                    assert_eq!(payload["session_id"], "s");
                    match args[2] {
                        "session.view" => {
                            return Ok(serde_json::to_vec(&view(
                                &["lazygit", "a", "p", "htop", "b"],
                                &["user-layer"],
                            ))?)
                        }
                        "session.float_block" => {
                            let expected_bounds = bounds(moved.len());
                            moved.push(payload["block_id"].clone());
                            assert_eq!(payload["bounds"], json!(expected_bounds));
                            if moved.len() == 1 {
                                anyhow::bail!("move refused");
                            }
                        }
                        "session.new_layer" => {
                            assert_eq!(payload, new_layer(&child(), "s", "w", 2))
                        }
                        _ => panic!("unexpected call"),
                    }
                    Ok(br#"{"block_ids":["c"]}"#.to_vec())
                },
            )
            .unwrap();
            assert_eq!(spawned, ["a", "b", "c"]);
            assert_eq!(moved, [json!("a"), json!("b")]);
            assert_eq!(result.0, "float");
            let block = result.1.unwrap();
            assert_eq!(block.block_id, "c");
            assert_eq!(block.parent_block_id.as_deref(), Some("p"));
            assert!(!block.dedicated_window);
        }

        #[test]
        fn float_uses_background_shell_and_bounded_cascade() {
            let mut task = child();
            let layer = new_layer(&task, "s", "w", 0);
            assert_eq!(
                layer,
                json!({"session_id":"s","window_id":"w","bounds":[0.26,0.08,0.72,0.84],"focus":false,
                "layout":{"block":{"flavor":"com.superlogical.terminal.shell","label":"Review changes",
                    "options":{"command":["/Sample App/AskHuman","__agent-launch","launch-id"],
                        "cwd":"/project folder","interactive":true,"exit":{"on_completion":true}}}}})
            );
            task.keep_open = true;
            assert_eq!(
                new_layer(&task, "s", "w", 1)["layout"]["block"]["options"]["exit"]
                    ["on_completion"],
                false
            );
            for i in [0, 1, 2, 100] {
                let [x, y, w, h] = bounds(i);
                assert!(x >= 0.0 && y >= 0.0 && x + w <= 1.0 && y + h <= 1.0);
            }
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
                |args| {
                    calls.push(args[0].to_string());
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
            assert_eq!(result, ("tab", None));
        }

        #[test]
        fn explicit_modes_skip_layout_discovery_and_surface_tab_failure() {
            let task = child();
            let result = place_rex(
                &task,
                RexPlacementMode::Float,
                &window(),
                &mut vec![],
                |args| {
                    assert_eq!(&args[..3], ["api", "call", "session.new_layer"]);
                    assert_eq!(
                        serde_json::from_str::<Value>(args[3])?,
                        new_layer(&task, "s", "w", 0)
                    );
                    Ok(vec![])
                },
            )
            .unwrap();
            assert_eq!(result, ("float", None));
            let result = place_rex(
                &task,
                RexPlacementMode::Tab,
                &window(),
                &mut vec![],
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
    }
}
