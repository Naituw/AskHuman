//! Context-aware terminal placement for spawned child Agents (docs/specs/agent-collaboration-api.md D11).

use crate::config::RexPlacementMode;
use crate::integrations::agent_launch::LaunchRecord;
use anyhow::Result;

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
}

/// Open a terminal for a spawned child `LaunchRecord`, placing it beside/inside the parent's
/// native terminal surface when supported and falling back cleanly otherwise.
pub fn open_spawn_terminal(
    record: &LaunchRecord,
    request: &SpawnPlacementRequest,
) -> Result<SpawnPlacementResult> {
    crate::integrations::agent_launch::write_spawn_record(record)?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let (Some(pid), Some(kind)) = (request.parent_pid, request.parent_terminal.as_deref()) {
        if parent_supports_colocation(Some(kind)) {
            if let Ok(result) = native::open(pid, kind, record, request) {
                return Ok(result);
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = request;
    let terminal_name = crate::integrations::agent_launch::open_terminal_named(record)?;
    Ok(SpawnPlacementResult {
        placement_label: terminal_name.to_string(),
        terminal_name: terminal_name.to_string(),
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
    ) -> Result<SpawnPlacementResult> {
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
            "rex" => ("Rex", open_rex(pid, &child, request.mode)?),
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
    #[cfg(target_os = "macos")]
    use crate::{
        agents::detect,
        integrations::{rex, terminal_focus},
    };
    use anyhow::{ensure, Context};
    use serde_json::{json, Value};
    #[cfg(target_os = "macos")]
    use std::{
        collections::HashMap,
        sync::{Arc, LazyLock, Mutex},
    };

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
    pub(super) fn open_rex(
        pid: u32,
        child: &Child<'_>,
        mode: RexPlacementMode,
    ) -> Result<&'static str> {
        let env = detect::find_process_env_with(pid, "REX_BLOCK").context("missing Rex context")?;
        let parent = terminal_focus::validate_rex_arg(&env["REX_BLOCK"], "REX_BLOCK")
            .map_err(anyhow::Error::msg)?;
        let server = env
            .get("REX_SERVER")
            .filter(|s| !s.trim().is_empty())
            .map(|s| terminal_focus::validate_rex_arg(s, "REX_SERVER"))
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let bin = rex::resolve_binary().context("Rex unavailable")?;
        let run = |args: &[&str]| {
            let mut cmd = terminal_focus::rex_command(&bin, server);
            cmd.env_remove("REX_SERVER").args(args);
            rex::run_rex_command(cmd, args[0])
        };
        let inspect = run(&["block", "inspect", "-s", parent, parent, "--json"])?;
        // Never derive the local host identity from the parent's selected server.
        let mut local = terminal_focus::rex_command(&bin, None);
        local
            .env_remove("REX_SERVER")
            .args(["api", "call", "server.status"]);
        let status = rex::run_rex_command(local, "server.status")?;
        let (sid, wid) = local_target(
            &serde_json::from_slice(&inspect)?,
            &serde_json::from_slice(&status)?,
        )?;
        terminal_focus::validate_rex_arg(&sid, "session_id").map_err(anyhow::Error::msg)?;
        // Serialize discovery and creation within a window without blocking other windows.
        type Windows = HashMap<(String, String), Arc<Mutex<Vec<String>>>>;
        static SPAWNED: LazyLock<Mutex<Windows>> = LazyLock::new(Mutex::default);
        let window = SPAWNED
            .lock()
            .unwrap()
            .entry((sid.clone(), wid.clone()))
            .or_default()
            .clone();
        let mut spawned = window.lock().unwrap();
        place_rex(child, mode, &sid, &wid, parent, &mut spawned, run)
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

    fn adaptive<'a>(
        view: &'a Value,
        wid: &str,
        parent: &'a str,
        spawned: &mut Vec<String>,
    ) -> Result<Layout<'a>> {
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
        let spawned_tiled: Vec<_> = tiled.into_iter().filter(tracked).collect();
        let spawned_floating = floating.into_iter().filter(tracked).count();
        Ok(match (spawned_tiled.as_slice(), spawned_floating) {
            ([], 0) => Layout::Split(parent, "right", "40"),
            ([first], 0) => Layout::Split(first, "below", "50"),
            _ => Layout::Float(spawned_tiled, spawned_floating),
        })
    }

    fn record_spawn(spawned: &mut Vec<String>, raw: &[u8]) {
        // A successful launch must not be retried if Rex omitted its creation ID.
        if let Ok(result) = serde_json::from_slice::<Value>(raw) {
            if let Some(id) = result["block_id"]
                .as_str()
                .or_else(|| result["block_ids"][0].as_str())
            {
                spawned.push(id.to_owned());
            }
        }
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
        sid: &str,
        wid: &str,
        parent: &str,
        spawned: &mut Vec<String>,
        mut run: impl FnMut(&[&str]) -> Result<Vec<u8>>,
    ) -> Result<&'static str> {
        let view;
        let auto = if mode == RexPlacementMode::Auto || !spawned.is_empty() {
            view = run(&[
                "api",
                "call",
                "session.view",
                &json!({"session_id": sid}).to_string(),
            ])
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or(Value::Null);
            adaptive(&view, wid, parent, spawned).ok()
        } else {
            None
        };
        let layout = match mode {
            RexPlacementMode::Tab => Layout::Tab,
            RexPlacementMode::Float => Layout::Float(vec![], 0),
            RexPlacementMode::Split => Layout::Split(parent, "right", "40"),
            RexPlacementMode::Auto => auto.unwrap_or(Layout::Float(vec![], 0)),
        };
        if let Layout::Split(anchor, direction, ratio) = layout {
            let split = format!("--split={direction}");
            if let Ok(raw) = run(&launch_args(
                child,
                vec!["split", "-s", sid, "-b", anchor, &split, "--ratio", ratio],
            )) {
                record_spawn(spawned, &raw);
                return Ok("split");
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
                record_spawn(spawned, &raw);
                return Ok("float");
            }
        }
        run(&launch_args(
            child,
            vec!["window", "new", "-s", sid, child.label],
        ))?;
        Ok("tab")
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
                    "s",
                    "w",
                    "p",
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
                assert_eq!(result, "split");
            }
            assert_eq!(spawned, ["a", "b"]);
        }

        #[test]
        fn auto_prunes_closed_children_and_counts_only_tracked_layers() {
            let mut spawned = vec!["closed".into(), "a".into(), "b".into()];
            assert!(adaptive(&view(&["p"], &[]), "missing", "p", &mut spawned).is_err());
            assert_eq!(
                adaptive(&view(&["p", "a"], &["b", "user"]), "w", "p", &mut spawned).unwrap(),
                Layout::Float(vec!["a"], 1)
            );
            assert_eq!(spawned, ["a", "b"]);
            let empty_layers = json!({"windows": [{"window_id": "w", "layers": [
                {"layer_id": "layer:tiled", "kind": "tiled", "bounds": [0, 0, 1, 1], "layout": null, "blocks": null}
            ]}]});
            assert_eq!(
                adaptive(&empty_layers, "w", "p", &mut spawned).unwrap(),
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
                "s",
                "w",
                "p",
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
            assert_eq!(result, "float");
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
                "s",
                "w",
                "p",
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
            assert_eq!(result, "tab");
        }

        #[test]
        fn explicit_modes_skip_layout_discovery_and_surface_tab_failure() {
            let task = child();
            let result = place_rex(
                &task,
                RexPlacementMode::Float,
                "s",
                "w",
                "p",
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
            assert_eq!(result, "float");
            let result = place_rex(
                &task,
                RexPlacementMode::Tab,
                "s",
                "w",
                "p",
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
