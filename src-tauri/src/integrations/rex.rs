//! Rex terminal launch bridge (macOS and Linux).
//!
//! Launches CLI Agent tasks, directory shells, and terminal self-tests via the `rex` CLI without
//! AppleScript keystroke injection. Sessions are mapped lazily in `~/.askhuman/rex-sessions.json`
//! and validated against `rex session ls --json` before reuse so deleted or renamed sessions never
//! leave stale state.
//!
//! On Linux, GUI focus currently falls back to `rex-rune` (an unofficial client); official Rex
//! Linux client detection will be added or replace it once available.

use crate::config::RexSessionMode;
use crate::integrations::agent_launch::{LaunchMode, LaunchRecord};
use crate::paths;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::Command;

const MAX_TAB_LABEL_CHARS: usize = 32;
const SHARED_SESSION_LABEL: &str = "AskHuman";
const REX_SERVER_CLI_REL_PATH: &str =
    "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RexSession {
    pub session_id: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct RexSessionMap {
    pub by_workspace: BTreeMap<String, String>,
    pub shared_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SessionPlan {
    /// Reuse an existing session without updating the map.
    Reuse(String),
    /// Reuse an existing session (matched by unique label) and bind it in the map.
    ReuseAndBind {
        session_id: String,
        bind_workspace: Option<String>,
        bind_shared: bool,
    },
    /// Create a new session with `label` and optionally bind it in the map.
    Create {
        label: String,
        bind_workspace: Option<String>,
        bind_shared: bool,
    },
}

/// Extract a local filesystem path from Rex's OSC-7 `pwd` string (e.g. `file://host/Users/me/repo`
/// or a plain absolute path).
pub(crate) fn parse_rex_pwd_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path_str = if let Some(rest) = trimmed.strip_prefix("file://") {
        let slash = rest.find('/')?;
        percent_decode_utf8(&rest[slash..])?
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        return None;
    };
    let clean = if path_str.len() > 1 {
        path_str.trim_end_matches('/')
    } else {
        path_str.as_str()
    };
    (!clean.is_empty()).then(|| PathBuf::from(clean))
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Given `(session_id, block_pwds)` pairs, find the unique session that already has a terminal
/// block whose canonicalized `pwd` matches `workspace_key`.
pub(crate) fn unique_session_matching_pwd(
    workspace_key: &str,
    session_pwds: &[(String, Vec<String>)],
) -> Option<String> {
    let matches: Vec<&str> = session_pwds
        .iter()
        .filter(|(_, pwds)| pwds.iter().any(|p| p == workspace_key))
        .map(|(sid, _)| sid.as_str())
        .collect();
    if matches.len() == 1 {
        Some(matches[0].to_string())
    } else {
        None
    }
}

/// Resolve the `rex` CLI binary, avoiding `/Applications/Rex.app/Contents/MacOS/Rex` (which matches
/// `rex` on case-insensitive APFS and launches the GUI app instead of the CLI).
pub fn resolve_binary() -> Option<PathBuf> {
    resolve_binary_in(
        dirs::home_dir().as_deref(),
        std::env::var_os("PATH").as_deref(),
    )
}

fn resolve_binary_in(
    home_dir: Option<&Path>,
    path_env: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(home) = home_dir {
        let bundled = home.join(REX_SERVER_CLI_REL_PATH);
        if is_executable_file(&bundled) {
            return Some(bundled);
        }
    }
    if let Some(path_env) = path_env {
        for dir in std::env::split_paths(path_env) {
            let candidate = dir.join("rex");
            if is_rex_gui_app_binary(&candidate) {
                continue;
            }
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_rex_gui_app_binary(path: &Path) -> bool {
    let text = path.to_string_lossy().to_ascii_lowercase();
    text.ends_with("/rex.app/contents/macos/rex")
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Whether Rex CLI is available on this machine (macOS and Linux).
pub fn is_available() -> bool {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        resolve_binary().is_some()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rex_unavailable_message() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Rex CLI is unavailable. Install or open Rex.app first."
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Rex CLI is unavailable. Install Rex first."
    }
}

fn session_map_path() -> PathBuf {
    paths::config_dir().join("rex-sessions.json")
}

fn load_session_map(path: &Path) -> RexSessionMap {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<RexSessionMap>(&raw).ok())
        .unwrap_or_default()
}

fn save_session_map(path: &Path, map: &RexSessionMap) {
    let Ok(bytes) = serde_json::to_vec_pretty(map) else {
        return;
    };
    let _ = crate::integrations::hook_edit::atomic_write_private(path, &bytes);
}

fn canonical_workspace_key(cwd: &Path) -> String {
    fs::canonicalize(cwd)
        .unwrap_or_else(|_| cwd.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn workspace_project_name(cwd: &Path) -> String {
    cwd.file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(SHARED_SESSION_LABEL)
        .to_string()
}

/// Choose whether to reuse a live Rex session or create a new one.
/// `pwd_match` is an optional unique live `session_id` discovered from terminal block `pwd` values
/// (used when a session was renamed by the user and does not match the directory name).
pub(crate) fn pick_session_plan(
    mode: RexSessionMode,
    workspace_key: &str,
    project_name: &str,
    fallback_task_label: &str,
    map: &RexSessionMap,
    live_sessions: &[RexSession],
    pwd_match: Option<&str>,
) -> SessionPlan {
    let is_live = |id: &str| live_sessions.iter().any(|s| s.session_id == id);

    match mode {
        RexSessionMode::ByWorkspace => {
            if let Some(saved_id) = map.by_workspace.get(workspace_key) {
                if is_live(saved_id) {
                    return SessionPlan::Reuse(saved_id.clone());
                }
            }
            let exact: Vec<&RexSession> = live_sessions
                .iter()
                .filter(|s| s.label == project_name)
                .collect();
            if exact.len() == 1 {
                return SessionPlan::ReuseAndBind {
                    session_id: exact[0].session_id.clone(),
                    bind_workspace: Some(workspace_key.to_string()),
                    bind_shared: false,
                };
            }
            if let Some(matched_id) = pwd_match.filter(|id| is_live(id)) {
                return SessionPlan::ReuseAndBind {
                    session_id: matched_id.to_string(),
                    bind_workspace: Some(workspace_key.to_string()),
                    bind_shared: false,
                };
            }
            SessionPlan::Create {
                label: project_name.to_string(),
                bind_workspace: Some(workspace_key.to_string()),
                bind_shared: false,
            }
        }
        RexSessionMode::Shared => {
            if let Some(saved_id) = map.shared_session_id.as_deref() {
                if is_live(saved_id) {
                    return SessionPlan::Reuse(saved_id.to_string());
                }
            }
            let exact: Vec<&RexSession> = live_sessions
                .iter()
                .filter(|s| s.label == SHARED_SESSION_LABEL)
                .collect();
            if exact.len() == 1 {
                return SessionPlan::ReuseAndBind {
                    session_id: exact[0].session_id.clone(),
                    bind_workspace: None,
                    bind_shared: true,
                };
            }
            SessionPlan::Create {
                label: SHARED_SESSION_LABEL.to_string(),
                bind_workspace: None,
                bind_shared: true,
            }
        }
        RexSessionMode::PerTask => {
            let label = if !fallback_task_label.trim().is_empty() {
                fallback_task_label.trim().to_string()
            } else {
                project_name.to_string()
            };
            SessionPlan::Create {
                label,
                bind_workspace: None,
                bind_shared: false,
            }
        }
    }
}

/// Clean a short Tab (Window) title from the first non-empty line of a task, without adding an
/// Agent prefix because Rex detects running Agents natively.
pub(crate) fn clean_tab_label(raw: &str, fallback: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let stripped = first_line
        .trim_start_matches(['#', '-', '*', '>', '•', '·', ' '])
        .trim();
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    let base = if collapsed.is_empty() {
        fallback.trim()
    } else {
        collapsed.as_str()
    };
    let base = if base.is_empty() { "Task" } else { base };
    let count = base.chars().count();
    if count <= MAX_TAB_LABEL_CHARS {
        base.to_string()
    } else {
        let mut clipped: String = base
            .chars()
            .take(MAX_TAB_LABEL_CHARS.saturating_sub(1))
            .collect();
        clipped.push('…');
        clipped
    }
}

/// Use the task or fork title, or identify the Agent being tested.
pub(crate) fn tab_label_for_record(record: &LaunchRecord) -> String {
    let project = workspace_project_name(Path::new(&record.cwd));
    match &record.launch_mode {
        LaunchMode::Fork { source_session_id } => {
            let source_title = crate::agents::title::resolve_popup_title(
                record.kind,
                source_session_id,
                None,
                &crate::codex_desktop::Config::default(),
            );
            match source_title {
                Some(title) if !title.trim().is_empty() => clean_tab_label(&title, "Fork"),
                _ => clean_tab_label(&record.task, "Fork"),
            }
        }
        LaunchMode::New => clean_tab_label(&record.task, &project),
        LaunchMode::Test => format!("Test · {}", record.kind.label()),
    }
}

pub(crate) fn parse_session_list(raw: &[u8]) -> Result<Vec<RexSession>> {
    let value: serde_json::Value =
        serde_json::from_slice(raw).context("invalid JSON from `rex session ls --json`")?;
    let sessions = value
        .get("sessions")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("`rex session ls --json` missing `sessions` array"))?;
    Ok(sessions
        .iter()
        .filter_map(|item| {
            let session_id = item.get("session_id")?.as_str()?.trim();
            if session_id.is_empty() {
                return None;
            }
            let label = item
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(RexSession {
                session_id: session_id.to_string(),
                label,
            })
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CreatedTarget {
    pub session_id: Option<String>,
    pub window_id: Option<String>,
    pub block_id: Option<String>,
}

pub(crate) fn parse_created_target(raw: &[u8]) -> CreatedTarget {
    let value = serde_json::from_slice::<serde_json::Value>(raw).unwrap_or_default();
    let id = |path: &str| {
        value
            .pointer(path)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    CreatedTarget {
        session_id: id("/session_id"),
        window_id: id("/window_id")
            .or_else(|| id("/initial_windows/0/window_id"))
            .or_else(|| id("/window/window_id")),
        block_id: id("/block_id")
            .or_else(|| id("/block_ids/0"))
            .or_else(|| id("/initial_windows/0/block_ids/0"))
            .or_else(|| id("/window/block_ids/0")),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_rex(rex_bin: &Path, args: &[&str], action: &str) -> Result<Vec<u8>> {
    let mut cmd = Command::new(rex_bin);
    cmd.args(args);
    run_rex_command(cmd, action)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn run_rex_command(mut cmd: Command, action: &str) -> Result<Vec<u8>> {
    crate::development::routing::scrub_external_command_env(&mut cmd);
    let out = cmd
        .output()
        .with_context(|| format!("failed to invoke rex {action}"))?;
    rex_stdout(out, action)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rex_stdout(out: std::process::Output, action: &str) -> Result<Vec<u8>> {
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("exit status {}", out.status)
        } else {
            stderr
        };
        return Err(anyhow!("Rex {action} failed: {detail}"));
    }
    Ok(out.stdout)
}

/// Only the selected server may supply the block. With no selection, use the local default.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn rex_server_command(rex_bin: &Path, server: Option<&str>) -> Command {
    let mut cmd = super::terminal_focus::rex_command(rex_bin, server);
    crate::development::routing::scrub_external_command_env(&mut cmd);
    cmd.env_remove("REX_SERVER");
    cmd
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn run_rex_bounded(
    server: Option<&str>,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<Vec<u8>> {
    let server = server
        .map(|s| super::terminal_focus::validate_rex_arg(s, "REX_SERVER"))
        .transpose()
        .map_err(anyhow::Error::msg)?;
    let rex = resolve_binary().context("Rex CLI is unavailable")?;
    let mut cmd = rex_server_command(&rex, server);
    cmd.args(args);
    run_bounded(cmd, timeout)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn run_bounded(mut cmd: Command, timeout: std::time::Duration) -> Result<Vec<u8>> {
    use std::process::Stdio;
    use std::sync::mpsc;

    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to invoke rex")?;
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    // Drain both pipes while Rex runs. The waiter also reaps the child after a timeout.
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(timeout) {
        Ok(out) => rex_stdout(out?, "command"),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            // SAFETY: signal only the CLI child spawned above.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            Err(anyhow!("Rex command timed out"))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(anyhow!("Rex command waiter stopped")),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn list_live_sessions(rex_bin: &Path) -> Result<Vec<RexSession>> {
    let out = run_rex(rex_bin, &["session", "ls", "--json"], "session ls")?;
    parse_session_list(&out)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn discover_unique_session_by_pwd(
    rex_bin: &Path,
    live_sessions: &[RexSession],
    workspace_key: &str,
) -> Option<String> {
    let mut session_pwds: Vec<(String, Vec<String>)> = Vec::with_capacity(live_sessions.len());
    for session in live_sessions {
        let Ok(out) = run_rex(
            rex_bin,
            &["block", "ls", "-s", &session.session_id, "--json"],
            "block ls",
        ) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&out) else {
            continue;
        };
        let Some(blocks) = value.get("blocks").and_then(|v| v.as_array()) else {
            continue;
        };
        let mut pwds = Vec::new();
        for block in blocks {
            if block.get("creator_name").and_then(|v| v.as_str())
                != Some("com.superlogical.terminal")
            {
                continue;
            }
            let Some(block_id) = block.get("block_id").and_then(|v| v.as_str()) else {
                continue;
            };
            let Ok(pwd_out) = run_rex(
                rex_bin,
                &[
                    "block",
                    "call",
                    "-s",
                    &session.session_id,
                    "-b",
                    block_id,
                    "pwd",
                    "{}",
                ],
                "block pwd",
            ) else {
                continue;
            };
            let Ok(pwd_json) = serde_json::from_slice::<serde_json::Value>(&pwd_out) else {
                continue;
            };
            if let Some(path) = pwd_json
                .get("pwd")
                .and_then(|v| v.as_str())
                .and_then(parse_rex_pwd_path)
            {
                pwds.push(canonical_workspace_key(&path));
            }
        }
        session_pwds.push((session.session_id.clone(), pwds));
    }
    unique_session_matching_pwd(workspace_key, &session_pwds)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn resolve_session_plan(
    rex_bin: &Path,
    mode: RexSessionMode,
    workspace_key: &str,
    project_name: &str,
    fallback_task_label: &str,
    map: &RexSessionMap,
    live: &[RexSession],
) -> SessionPlan {
    let initial = pick_session_plan(
        mode,
        workspace_key,
        project_name,
        fallback_task_label,
        map,
        live,
        None,
    );
    if mode == RexSessionMode::ByWorkspace && matches!(initial, SessionPlan::Create { .. }) {
        if let Some(pwd_sid) = discover_unique_session_by_pwd(rex_bin, live, workspace_key) {
            return pick_session_plan(
                mode,
                workspace_key,
                project_name,
                fallback_task_label,
                map,
                live,
                Some(&pwd_sid),
            );
        }
    }
    initial
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn apply_binding(
    map_path: &Path,
    map: &mut RexSessionMap,
    session_id: &str,
    bind_workspace: Option<&str>,
    bind_shared: bool,
) {
    let mut changed = false;
    if let Some(ws) = bind_workspace {
        if map.by_workspace.get(ws).map(String::as_str) != Some(session_id) {
            map.by_workspace
                .insert(ws.to_string(), session_id.to_string());
            changed = true;
        }
    }
    if bind_shared && map.shared_session_id.as_deref() != Some(session_id) {
        map.shared_session_id = Some(session_id.to_string());
        changed = true;
    }
    if changed {
        save_session_map(map_path, map);
    }
}

/// How Rex should focus a newly created task tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RexLaunchFocus {
    /// Remote or headless launches (iOS / IM / Dev): leave Rex's active tab and app untouched.
    Background,
    /// Local Mac GUI New Task / Fork launches: select the new tab inside Rex (and silently select
    /// the session when Rex Remote Control is enabled), without activating Rex.app over AskHuman.
    SelectInPlace,
    /// Explicit terminal test launches: select the new tab and bring Rex.app to the front.
    ActivateApp,
}

impl RexLaunchFocus {
    #[cfg(any(target_os = "macos", target_os = "linux", test))]
    pub(crate) fn window_focus_flag(self) -> &'static str {
        match self {
            Self::Background => "--focus=false",
            Self::SelectInPlace | Self::ActivateApp => "--focus=true",
        }
    }
}

/// A successful launch may have only a session ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedRexTerminal {
    pub session_id: String,
    pub window_id: Option<String>,
    pub block_id: Option<String>,
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn task_terminal_args<'a>(
    plan: &'a SessionPlan,
    record: &'a LaunchRecord,
    tab_label: &'a str,
    focus: RexLaunchFocus,
    keep_open: bool,
) -> (&'static str, Vec<&'a str>) {
    let (action, mut args) = match plan {
        SessionPlan::Reuse(sid)
        | SessionPlan::ReuseAndBind {
            session_id: sid, ..
        } => (
            "window new",
            vec!["window", "new", "-s", sid.as_str(), tab_label],
        ),
        SessionPlan::Create { label, .. } => {
            ("session new", vec!["session", "new", label.as_str()])
        }
    };
    args.extend(["--cwd", &record.cwd, "--interactive"]);
    if keep_open {
        args.push("--keep-open");
    }
    if matches!(plan, SessionPlan::Create { .. }) {
        args.extend(["--window", tab_label]);
    } else {
        args.push(focus.window_focus_flag());
    }
    args.extend([
        "--json",
        "--",
        &record.askhuman_executable,
        "__agent-launch",
        &record.id,
    ]);
    (action, args)
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn created_task_terminal(plan: &SessionPlan, raw: &[u8]) -> Result<CreatedRexTerminal> {
    let created = parse_created_target(raw);
    let session_id = match plan {
        SessionPlan::Reuse(sid)
        | SessionPlan::ReuseAndBind {
            session_id: sid, ..
        } => sid.clone(),
        SessionPlan::Create { .. } => created
            .session_id
            .context("Rex session new succeeded without returning session_id")?,
    };
    // A missing window or block ID must never trigger a second launch.
    Ok(CreatedRexTerminal {
        session_id,
        window_id: created.window_id,
        block_id: created.block_id,
    })
}

/// Open a CLI Agent launch record in Rex.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn open_task_terminal(
    record: &LaunchRecord,
    mode: RexSessionMode,
    focus: RexLaunchFocus,
) -> Result<()> {
    open_task_terminal_with_options(record, mode, focus, true).map(|_| ())
}

/// Open a task and return the Rex identifiers available for subsequent inspection.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn open_task_terminal_with_options(
    record: &LaunchRecord,
    mode: RexSessionMode,
    focus: RexLaunchFocus,
    keep_open: bool,
) -> Result<CreatedRexTerminal> {
    let rex_bin = resolve_binary().ok_or_else(|| anyhow!("{}", rex_unavailable_message()))?;
    let cwd = Path::new(&record.cwd);
    let workspace_key = canonical_workspace_key(cwd);
    let project_name = workspace_project_name(cwd);
    let tab_label = tab_label_for_record(record);

    let map_path = session_map_path();
    let mut map = load_session_map(&map_path);
    let live = list_live_sessions(&rex_bin)?;
    let plan = resolve_session_plan(
        &rex_bin,
        mode,
        &workspace_key,
        &project_name,
        &tab_label,
        &map,
        &live,
    );

    let (action, args) = task_terminal_args(&plan, record, &tab_label, focus, keep_open);
    let out = run_rex(&rex_bin, &args, action)?;
    let created = created_task_terminal(&plan, &out)?;
    if let SessionPlan::ReuseAndBind {
        bind_workspace,
        bind_shared,
        ..
    }
    | SessionPlan::Create {
        bind_workspace,
        bind_shared,
        ..
    } = plan
    {
        apply_binding(
            &map_path,
            &mut map,
            &created.session_id,
            bind_workspace.as_deref(),
            bind_shared,
        );
    }

    match focus {
        RexLaunchFocus::Background => {}
        RexLaunchFocus::SelectInPlace => {
            crate::integrations::terminal_focus::select_rex_session_in_background(
                &rex_bin,
                None,
                &created.session_id,
                created.window_id.as_deref(),
                None,
            );
        }
        RexLaunchFocus::ActivateApp => {
            let _ = crate::integrations::terminal_focus::focus_rex_session(
                &rex_bin,
                None,
                &created.session_id,
                created.window_id.as_deref(),
                created.block_id.as_deref(),
                None,
                false,
            );
        }
    }
    Ok(created)
}

/// Open a plain interactive shell tab in Rex for a project directory (used by popup "Open in
/// Terminal"). Always reuses the project's Rex session (matching by workspace map or unique
/// directory name), activates the new tab, and brings Rex to the front.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn open_directory(path: &Path) -> Result<(), String> {
    let rex_bin = resolve_binary().ok_or_else(|| rex_unavailable_message().to_string())?;
    let cwd_str = path.to_string_lossy().into_owned();
    let workspace_key = canonical_workspace_key(path);
    let project_name = workspace_project_name(path);

    let map_path = session_map_path();
    let mut map = load_session_map(&map_path);
    let live = list_live_sessions(&rex_bin).map_err(|e| e.to_string())?;
    let plan = resolve_session_plan(
        &rex_bin,
        RexSessionMode::ByWorkspace,
        &workspace_key,
        &project_name,
        &project_name,
        &map,
        &live,
    );

    let (session_id, created) = match plan {
        SessionPlan::Reuse(sid) => {
            let out = run_rex(
                &rex_bin,
                &[
                    "window",
                    "new",
                    "-s",
                    &sid,
                    "--cwd",
                    &cwd_str,
                    "--focus=true",
                    "--json",
                ],
                "window new",
            )
            .map_err(|e| e.to_string())?;
            (sid, parse_created_target(&out))
        }
        SessionPlan::ReuseAndBind {
            session_id: sid,
            bind_workspace,
            bind_shared,
        } => {
            let out = run_rex(
                &rex_bin,
                &[
                    "window",
                    "new",
                    "-s",
                    &sid,
                    "--cwd",
                    &cwd_str,
                    "--focus=true",
                    "--json",
                ],
                "window new",
            )
            .map_err(|e| e.to_string())?;
            apply_binding(
                &map_path,
                &mut map,
                &sid,
                bind_workspace.as_deref(),
                bind_shared,
            );
            (sid, parse_created_target(&out))
        }
        SessionPlan::Create {
            label,
            bind_workspace,
            bind_shared,
        } => {
            let out = run_rex(
                &rex_bin,
                &["session", "new", &label, "--cwd", &cwd_str, "--json"],
                "session new",
            )
            .map_err(|e| e.to_string())?;
            let created = parse_created_target(&out);
            let sid = created
                .session_id
                .clone()
                .ok_or_else(|| "Rex session new returned no session_id".to_string())?;
            apply_binding(
                &map_path,
                &mut map,
                &sid,
                bind_workspace.as_deref(),
                bind_shared,
            );
            (sid, created)
        }
    };

    let _ = crate::integrations::terminal_focus::focus_rex_session(
        &rex_bin,
        None,
        &session_id,
        created.window_id.as_deref(),
        created.block_id.as_deref(),
        None,
        false,
    );
    Ok(())
}

/// Open a harmless self-test tab in Rex and bring Rex to the front.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn test_terminal() -> Result<()> {
    let rex_bin = resolve_binary().ok_or_else(|| anyhow!("{}", rex_unavailable_message()))?;
    let home = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/"))
        .to_string_lossy()
        .into_owned();
    let map_path = session_map_path();
    let mut map = load_session_map(&map_path);
    let live = list_live_sessions(&rex_bin)?;
    let plan = pick_session_plan(
        RexSessionMode::Shared,
        "",
        SHARED_SESSION_LABEL,
        "Test",
        &map,
        &live,
        None,
    );
    let test_cmd = "printf '\\nAskHuman Rex terminal test succeeded.\\n'";

    let (session_id, created) = match plan {
        SessionPlan::Reuse(sid) => {
            let out = run_rex(
                &rex_bin,
                &[
                    "window",
                    "new",
                    "-s",
                    &sid,
                    "Test",
                    "--cwd",
                    &home,
                    "--keep-open",
                    "--focus=true",
                    "--json",
                    "--",
                    "/bin/sh",
                    "-c",
                    test_cmd,
                ],
                "window new",
            )?;
            (sid, parse_created_target(&out))
        }
        SessionPlan::ReuseAndBind {
            session_id: sid,
            bind_workspace,
            bind_shared,
        } => {
            let out = run_rex(
                &rex_bin,
                &[
                    "window",
                    "new",
                    "-s",
                    &sid,
                    "Test",
                    "--cwd",
                    &home,
                    "--keep-open",
                    "--focus=true",
                    "--json",
                    "--",
                    "/bin/sh",
                    "-c",
                    test_cmd,
                ],
                "window new",
            )?;
            apply_binding(
                &map_path,
                &mut map,
                &sid,
                bind_workspace.as_deref(),
                bind_shared,
            );
            (sid, parse_created_target(&out))
        }
        SessionPlan::Create {
            label,
            bind_workspace,
            bind_shared,
        } => {
            let out = run_rex(
                &rex_bin,
                &[
                    "session",
                    "new",
                    &label,
                    "--cwd",
                    &home,
                    "--keep-open",
                    "--window",
                    "Test",
                    "--json",
                    "--",
                    "/bin/sh",
                    "-c",
                    test_cmd,
                ],
                "session new",
            )?;
            let created = parse_created_target(&out);
            let sid = created
                .session_id
                .clone()
                .ok_or_else(|| anyhow!("Rex session new returned no session_id"))?;
            apply_binding(
                &map_path,
                &mut map,
                &sid,
                bind_workspace.as_deref(),
                bind_shared,
            );
            (sid, created)
        }
    };

    let _ = crate::integrations::terminal_focus::focus_rex_session(
        &rex_bin,
        None,
        &session_id,
        created.window_id.as_deref(),
        created.block_id.as_deref(),
        None,
        false,
    );
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn open_task_terminal(
    _record: &LaunchRecord,
    _mode: RexSessionMode,
    _focus: RexLaunchFocus,
) -> Result<()> {
    Err(anyhow!(
        "Rex terminal launch is only supported on macOS and Linux"
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn open_directory(_path: &Path) -> Result<(), String> {
    Err("Rex terminal launch is only supported on macOS and Linux".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn test_terminal() -> Result<()> {
    Err(anyhow!(
        "Rex terminal launch is only supported on macOS and Linux"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, label: &str) -> RexSession {
        RexSession {
            session_id: id.into(),
            label: label.into(),
        }
    }

    #[test]
    fn by_workspace_reuses_mapped_session_even_after_rename() {
        let mut map = RexSessionMap::default();
        map.by_workspace
            .insert("/Users/me/HumanInLoop".into(), "session:1".into());
        let live = vec![session("session:1", "renamed-by-user")];
        assert_eq!(
            pick_session_plan(
                RexSessionMode::ByWorkspace,
                "/Users/me/HumanInLoop",
                "HumanInLoop",
                "Fix bug",
                &map,
                &live,
                None
            ),
            SessionPlan::Reuse("session:1".into())
        );
    }

    #[test]
    fn by_workspace_reuses_unique_exact_label_match_and_avoids_ambiguous_duplicates() {
        let map = RexSessionMap::default();
        let single = vec![
            session("session:1", "HumanInLoop"),
            session("session:2", "Other"),
        ];
        assert_eq!(
            pick_session_plan(
                RexSessionMode::ByWorkspace,
                "/Users/me/HumanInLoop",
                "HumanInLoop",
                "Fix bug",
                &map,
                &single,
                None
            ),
            SessionPlan::ReuseAndBind {
                session_id: "session:1".into(),
                bind_workspace: Some("/Users/me/HumanInLoop".into()),
                bind_shared: false,
            }
        );

        let dup = vec![
            session("session:1", "HumanInLoop"),
            session("session:2", "HumanInLoop"),
        ];
        assert_eq!(
            pick_session_plan(
                RexSessionMode::ByWorkspace,
                "/Users/me/HumanInLoop",
                "HumanInLoop",
                "Fix bug",
                &map,
                &dup,
                None
            ),
            SessionPlan::Create {
                label: "HumanInLoop".into(),
                bind_workspace: Some("/Users/me/HumanInLoop".into()),
                bind_shared: false,
            }
        );
    }

    #[test]
    fn by_workspace_reuses_renamed_session_matched_by_block_pwd() {
        let map = RexSessionMap::default();
        let live = vec![
            session("session:askhuman", "AskHuman"),
            session("session:other", "morning-creek"),
        ];
        assert_eq!(
            pick_session_plan(
                RexSessionMode::ByWorkspace,
                "/Users/me/HumanInLoop",
                "HumanInLoop",
                "Fix bug",
                &map,
                &live,
                Some("session:askhuman")
            ),
            SessionPlan::ReuseAndBind {
                session_id: "session:askhuman".into(),
                bind_workspace: Some("/Users/me/HumanInLoop".into()),
                bind_shared: false,
            }
        );
    }

    #[test]
    fn parse_rex_pwd_and_unique_pwd_matching_handle_file_uris_and_duplicates() {
        assert_eq!(
            parse_rex_pwd_path("file://dev-mac/Users/me/Developer/HumanInLoop"),
            Some(PathBuf::from("/Users/me/Developer/HumanInLoop"))
        );
        assert_eq!(
            parse_rex_pwd_path("file:///Users/me/My%20Repo/"),
            Some(PathBuf::from("/Users/me/My Repo"))
        );
        assert_eq!(
            parse_rex_pwd_path("/Users/me/Repo"),
            Some(PathBuf::from("/Users/me/Repo"))
        );
        assert_eq!(parse_rex_pwd_path(""), None);

        let unique = vec![
            (
                "session:askhuman".into(),
                vec!["/Users/me/Developer/HumanInLoop".into()],
            ),
            ("session:other".into(), vec!["/Users/me".into()]),
        ];
        assert_eq!(
            unique_session_matching_pwd("/Users/me/Developer/HumanInLoop", &unique).as_deref(),
            Some("session:askhuman")
        );

        let ambiguous = vec![
            (
                "session:1".into(),
                vec!["/Users/me/Developer/HumanInLoop".into()],
            ),
            (
                "session:2".into(),
                vec!["/Users/me/Developer/HumanInLoop".into()],
            ),
        ];
        assert_eq!(
            unique_session_matching_pwd("/Users/me/Developer/HumanInLoop", &ambiguous),
            None
        );
    }

    #[test]
    fn by_workspace_recreates_when_cached_session_was_killed() {
        let mut map = RexSessionMap::default();
        map.by_workspace
            .insert("/Users/me/HumanInLoop".into(), "session:dead".into());
        let live = vec![session("session:other", "Other")];
        assert_eq!(
            pick_session_plan(
                RexSessionMode::ByWorkspace,
                "/Users/me/HumanInLoop",
                "HumanInLoop",
                "Fix bug",
                &map,
                &live,
                None
            ),
            SessionPlan::Create {
                label: "HumanInLoop".into(),
                bind_workspace: Some("/Users/me/HumanInLoop".into()),
                bind_shared: false,
            }
        );
    }

    #[test]
    fn shared_and_per_task_modes_plan_as_expected() {
        let map = RexSessionMap::default();
        let live = vec![session("session:ah", "AskHuman")];
        assert_eq!(
            pick_session_plan(
                RexSessionMode::Shared,
                "/Users/me/Repo",
                "Repo",
                "Fix login",
                &map,
                &live,
                None
            ),
            SessionPlan::ReuseAndBind {
                session_id: "session:ah".into(),
                bind_workspace: None,
                bind_shared: true,
            }
        );

        assert_eq!(
            pick_session_plan(
                RexSessionMode::PerTask,
                "/Users/me/Repo",
                "Repo",
                "Fix login",
                &map,
                &live,
                None
            ),
            SessionPlan::Create {
                label: "Fix login".into(),
                bind_workspace: None,
                bind_shared: false,
            }
        );
    }

    #[test]
    fn clean_tab_label_uses_first_line_without_markdown_and_clips() {
        assert_eq!(
            clean_tab_label("\n## 修复登录状态检查\n第二行详情", "Repo"),
            "修复登录状态检查"
        );
        assert_eq!(clean_tab_label("   \n  ", "HumanInLoop"), "HumanInLoop");
        let long = "这是一段非常非常长的任务标题用来验证截断逻辑是否严格控制在三十二个字符以内";
        let clipped = clean_tab_label(long, "Repo");
        assert_eq!(clipped.chars().count(), MAX_TAB_LABEL_CHARS);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn parse_session_list_reads_live_sessions() {
        let list = parse_session_list(
            br#"{"sessions":[{"session_id":"session:1","label":"AskHuman"},{"session_id":"session:2","label":"morning-creek"}]}"#,
        )
        .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].label, "AskHuman");
    }

    #[test]
    fn created_target_reads_the_first_block_of_the_created_window() {
        for raw in [
            r#"{"window_id":"window:1","block_id":" block:1 "}"#,
            r#"{"window_id":"window:1","block_ids":["block:1","block:2"]}"#,
            r#"{"window":{"window_id":"window:1","block_ids":["block:1"]}}"#,
        ] {
            let created = parse_created_target(raw.as_bytes());
            assert_eq!(created.session_id, None);
            assert_eq!(created.window_id.as_deref(), Some("window:1"), "{raw}");
            assert_eq!(created.block_id.as_deref(), Some("block:1"), "{raw}");
        }
        let created = parse_created_target(
            br#"{"session_id":"session:1","initial_windows":[
                {"window_id":"window:1","block_ids":["block:1","block:2"]},
                {"window_id":"window:2","block_ids":["block:3"]}
            ]}"#,
        );
        assert_eq!(created.session_id.as_deref(), Some("session:1"));
        assert_eq!(created.window_id.as_deref(), Some("window:1"));
        assert_eq!(created.block_id.as_deref(), Some("block:1"));
    }

    #[test]
    fn missing_or_empty_block_ids_leave_the_target_untracked() {
        for raw in [
            r#"{"window_id":"window:2"}"#,
            r#"{"window_id":"window:2","block_ids":[]}"#,
            r#"{"window_id":"window:2","block_id":"  "}"#,
            r#"{"window":{"window_id":"window:2","block_ids":null}}"#,
            r#"{"initial_windows":[{"window_id":"window:2"}]}"#,
        ] {
            let created = parse_created_target(raw.as_bytes());
            assert_eq!(created.window_id.as_deref(), Some("window:2"), "{raw}");
            assert_eq!(created.block_id, None, "{raw}");
        }
    }

    fn task_plans() -> [SessionPlan; 3] {
        [
            SessionPlan::Reuse("session:1".into()),
            SessionPlan::ReuseAndBind {
                session_id: "session:1".into(),
                bind_workspace: Some("/tmp/project".into()),
                bind_shared: false,
            },
            SessionPlan::Create {
                label: "project".into(),
                bind_workspace: None,
                bind_shared: false,
            },
        ]
    }

    #[test]
    fn successful_launches_do_not_require_window_or_block_ids() {
        for plan in task_plans() {
            let raw = if matches!(plan, SessionPlan::Create { .. }) {
                r#"{"session_id":"session:1"}"#
            } else {
                "{}"
            };
            assert_eq!(
                created_task_terminal(&plan, raw.as_bytes()).unwrap(),
                CreatedRexTerminal {
                    session_id: "session:1".into(),
                    window_id: None,
                    block_id: None,
                },
                "{plan:?}"
            );
            let created =
                created_task_terminal(&plan, br#"{"session_id":"session:1","block_id":"block:1"}"#)
                    .unwrap();
            assert_eq!(created.block_id.as_deref(), Some("block:1"));
            assert_eq!(created.window_id, None);
        }
    }

    #[test]
    fn every_task_plan_only_keeps_the_terminal_open_when_requested() {
        let record = serde_json::from_value(serde_json::json!({
            "id": "launch-1", "createdAt": 1, "expiresAt": 2,
            "source": {"channel": "popup", "target": ""},
            "task": "Review", "taskSha256": "hash", "cwd": "/tmp/project",
            "kind": "claude", "permission": "agent-default",
            "executable": "/usr/bin/claude", "askhumanExecutable": "/usr/bin/AskHuman"
        }))
        .unwrap();
        for plan in task_plans() {
            let args = |keep_open| {
                task_terminal_args(
                    &plan,
                    &record,
                    "Review",
                    RexLaunchFocus::Background,
                    keep_open,
                )
            };
            let (action, prefix) = if matches!(plan, SessionPlan::Create { .. }) {
                ("session new", "session new project --cwd /tmp/project --interactive --keep-open --window Review")
            } else {
                ("window new", "window new -s session:1 Review --cwd /tmp/project --interactive --keep-open --focus=false")
            };
            let mut expected: Vec<_> = prefix.split_ascii_whitespace().collect();
            expected.extend([
                "--json",
                "--",
                "/usr/bin/AskHuman",
                "__agent-launch",
                "launch-1",
            ]);
            assert_eq!(args(true), (action, expected.clone()), "{plan:?}");
            expected.retain(|&arg| arg != "--keep-open");
            assert_eq!(args(false), (action, expected), "{plan:?}");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn server_commands_scrub_the_environment_and_never_autostart() {
        for server in [None, Some("unix:///tmp/rex.sock")] {
            let cmd = rex_server_command(Path::new("rex"), server);
            let args: Vec<_> = cmd.get_args().collect();
            if let Some(server) = server {
                assert_eq!(args, ["--autostart=false", "-S", server]);
            } else {
                assert_eq!(args, ["--autostart=false"]);
            }
            assert!(cmd
                .get_envs()
                .any(|(key, value)| key == "REX_SERVER" && value.is_none()));
        }
        let err = run_rex_bounded(Some("--bad"), &[], std::time::Duration::ZERO).unwrap_err();
        assert!(err.to_string().contains("invalid REX_SERVER"));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn bounded_commands_drain_output_report_failures_and_time_out() {
        use std::time::Duration;
        let mut large = Command::new("head");
        large.args(["-c", "131072", "/dev/zero"]);
        assert_eq!(
            run_bounded(large, Duration::from_secs(5)).unwrap().len(),
            131072
        );
        let mut failed = Command::new("/bin/sh");
        failed.args(["-c", "echo rejected >&2; exit 1"]);
        let err = run_bounded(failed, Duration::from_secs(5)).unwrap_err();
        assert!(err.to_string().contains("rejected"));
        let mut slow = Command::new("sleep");
        slow.arg("10");
        let err = run_bounded(slow, Duration::from_millis(50)).unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }

    #[test]
    fn binary_resolution_ignores_gui_app_bundle_binary() {
        assert!(is_rex_gui_app_binary(Path::new(
            "/Applications/Rex.app/Contents/MacOS/rex"
        )));
        assert!(!is_rex_gui_app_binary(Path::new(
            "/Users/me/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"
        )));
    }

    #[cfg(unix)]
    #[test]
    fn resolve_binary_in_finds_linux_path_binary_and_skips_macos_gui_app() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let gui_dir = dir.path().join("Rex.app/Contents/MacOS");
        let bin_dir = dir.path().join("bin");
        fs::create_dir_all(&gui_dir).unwrap();
        fs::create_dir_all(&bin_dir).unwrap();

        let gui_bin = gui_dir.join("rex");
        let cli_bin = bin_dir.join("rex");
        for path in [&gui_bin, &cli_bin] {
            fs::write(path, b"#!/bin/sh\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path_env = std::env::join_paths([&gui_dir, &bin_dir]).unwrap();
        assert_eq!(
            resolve_binary_in(Some(dir.path()), Some(&path_env)),
            Some(cli_bin)
        );
    }

    #[test]
    fn launch_focus_maps_to_expected_rex_window_flag() {
        assert_eq!(
            RexLaunchFocus::Background.window_focus_flag(),
            "--focus=false"
        );
        assert_eq!(
            RexLaunchFocus::SelectInPlace.window_focus_flag(),
            "--focus=true"
        );
        assert_eq!(
            RexLaunchFocus::ActivateApp.window_focus_flag(),
            "--focus=true"
        );
    }
}
