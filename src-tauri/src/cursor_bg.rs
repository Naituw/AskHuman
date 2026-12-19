//! Stateless task-attached background harness (`AskHuman __bg`) and post-end wakeup guardrail.
//!
//! Cursor's `ZshState` spawns shell commands with `fd 3` and `fd 4` open without `FD_CLOEXEC`,
//! and its native `BackgroundShell` triggers unmanaged post-turn wakeups. This module provides:
//! 1. `AskHuman __bg` CLI subcommands (`start`, `status`, `list`, `wait`, `stop`, `kill`, `clean`)
//!    backed by a detached shim that closes inherited `fd >= 3` before `exec` and groups
//!    children in a dedicated session/process group.
//! 2. `pre_tool_use_shell_denial` to steer Cursor `Shell` calls away from native background shells
//!    and unawaited `&` escapes.
//! 3. B1+ post-end wakeup guardrails (`mark_session_ended`, `post_end_wakeup_decision`, etc.)
//!    so synthetic background-completion turns after a turn ends cannot hijack the next turn.
//! 4. Foreground handback (`handback`, spec `cursor-foreground-shell-handback.md`): a foreground
//!    command that is still running when its declared timeout is reached is handed over to this
//!    registry instead of being adopted into Cursor's own background registry, which would bill a
//!    follow-up turn when it exits. `AskHuman __bg handback await` is the waiter of such a call;
//!    a handed-back job is an ordinary `__bg` job from then on.

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

mod handback;

const STARTING_FILE: &str = "starting.json";
const META_FILE: &str = "meta.json";
const EXIT_FILE: &str = "exit.json";
const OUTPUT_FILE: &str = "output.log";
const CURSOR_FILE: &str = "cursor.offset";

const DEFAULT_WAIT_MS: u64 = 10_000;
const MAX_WAIT_MS: u64 = 30 * 60 * 1_000;
const DEFAULT_STOP_GRACE_MS: u64 = 3_000;
const MAX_STOP_GRACE_MS: u64 = 10_000;
const CLEAN_TOTAL_GRACE_MS: u64 = 1_500;
const SHIM_START_WAIT_MS: u64 = 5_000;

const MAX_INCREMENTAL_BYTES: usize = 16 * 1024;
const MAX_ALL_BYTES: usize = 32 * 1024;
const MAX_TAIL_SCAN_BYTES: usize = 256 * 1024;
const TRANSCRIPT_TAIL_BYTES: usize = 256 * 1024;
const POST_END_MARKER_TTL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JobMeta {
    job_id: String,
    session_id: String,
    #[serde(default)]
    label: Option<String>,
    command: String,
    cwd: String,
    pid: u32,
    pgid: u32,
    #[serde(default)]
    process_start_sig: String,
    started_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JobExit {
    exit_code: Option<i32>,
    #[serde(default)]
    signal: Option<i32>,
    ended_at_ms: u64,
    #[serde(default)]
    killed_by_harness: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobLifecycleState {
    Starting,
    StartFailed,
    Running,
    Exited,
    Killed,
}

impl JobLifecycleState {
    fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::StartFailed => "start_failed",
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Killed => "killed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EndedSessionMarker {
    session_id: String,
    #[serde(default)]
    turn_id: Option<String>,
    ended_at_ms: u64,
    #[serde(default)]
    transcript_len_at_end: Option<u64>,
    #[serde(default)]
    molten_prompt_key_at_end: Option<String>,
}

#[derive(Clone, Copy)]
enum OutputReadMode {
    Incremental,
    Tail(usize),
    All,
}

struct ReadOutputResult {
    text: String,
    omitted_bytes: usize,
}

// ===== Public CLI Entry Point =====

/// Direct pre-routing entry point for `AskHuman __bg __shim ...` (`args` are arguments after `__shim`).
pub(crate) fn run_shim(args: &[String]) -> i32 {
    cmd_shim(args)
}

/// Direct pre-routing entry point for `AskHuman __bg handback await ...` (`args` are the arguments
/// after `await`). Like `__shim`, the waiter needs nothing but what its argv names, so it skips
/// target resolution.
pub(crate) fn run_handback_await(args: &[String]) -> i32 {
    handback::run_await(args)
}

/// CLI entry point for `AskHuman __bg <subcommand> ...` (`args` are arguments after `__bg`).
pub fn run(args: &[String]) -> i32 {
    let Some(sub) = args.first().map(String::as_str) else {
        print_help();
        return 0;
    };
    let rest = &args[1..];
    match sub {
        "--help" | "-h" | "help" => {
            print_help();
            0
        }
        "__shim" => cmd_shim(rest),
        "handback" => handback::run(rest),
        "start" => cmd_start(&crate::paths::state_dir(), rest),
        "status" => cmd_status(&crate::paths::state_dir(), rest),
        "list" | "ls" => cmd_list(&crate::paths::state_dir(), rest),
        "wait" => cmd_wait(&crate::paths::state_dir(), rest),
        "stop" => cmd_stop(&crate::paths::state_dir(), rest),
        "kill" => cmd_kill(&crate::paths::state_dir(), rest),
        "clean" => cmd_clean(&crate::paths::state_dir(), rest),
        other => {
            eprintln!("unknown __bg subcommand: {other}");
            print_help_to_stderr();
            2
        }
    }
}

fn print_help() {
    println!("{}", help_text());
}

fn print_help_to_stderr() {
    eprintln!("{}", help_text());
}

fn help_text() -> &'static str {
    "\
AskHuman __bg - task-attached background command harness

USAGE:
  AskHuman __bg start [--session <sid>] [--cwd <dir>] [--label <name>] [--] <command...>
  AskHuman __bg status [<job_id>] [--session <sid>] [--tail <N> | --all]
  AskHuman __bg list [--session <sid>]
  AskHuman __bg wait <job_id> [--session <sid>] [--timeout-ms <ms> | --timeout <secs>] [--until <regex>]
      Wait timeout defaults to 10s and is capped at 30m (1800s / 1800000ms).
  AskHuman __bg stop <job_id> [--session <sid>] [--grace-ms <ms>]
  AskHuman __bg kill <job_id> [--session <sid>]
  AskHuman __bg clean [--session <sid>]"
}

// ===== Path & ID Helpers =====

fn sanitize_id(raw: &str) -> String {
    if !raw.is_empty()
        && raw.len() <= 128
        && raw != "."
        && raw != ".."
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return raw.to_string();
    }
    let digest = Sha256::digest(raw.as_bytes());
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("id-{hex}")
}

fn resolve_session_id(explicit: Option<&str>) -> String {
    if let Some(sid) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return sid.to_string();
    }
    if let Ok(env_sid) = std::env::var("CURSOR_CONVERSATION_ID") {
        let trimmed = env_sid.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "default".to_string()
}

fn bg_session_dir(base_state_dir: &Path, session_id: &str) -> PathBuf {
    crate::paths::cursor_bg_dir_in(base_state_dir).join(sanitize_id(session_id))
}

fn bg_job_dir(base_state_dir: &Path, session_id: &str, job_id: &str) -> PathBuf {
    bg_session_dir(base_state_dir, session_id).join(sanitize_id(job_id))
}

fn ended_marker_path(base_state_dir: &Path, session_id: &str) -> PathBuf {
    crate::paths::cursor_ended_dir_in(base_state_dir)
        .join(format!("{}.json", sanitize_id(session_id)))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn generate_job_id() -> String {
    let raw = Uuid::new_v4().simple().to_string();
    format!("bg-{}", &raw[..8])
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("path has no parent"))?;
    ensure_private_dir(parent)?;
    let tmp = path.with_extension(format!("tmp-{}", Uuid::new_v4()));
    let write_res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.flush()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    atomic_write_bytes(path, &bytes)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

// ===== Process Liveness & Signature Helpers =====

#[cfg(unix)]
fn process_start_signature(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    // Pin `LC_ALL=C` and `TZ=UTC` so BSD/macOS `ps -o lstart=` never varies across shell
    // vs daemon/hook locales (e.g. English vs localized weekday/month names under `zh_CN.UTF-8`).
    let Ok(out) = Command::new("/bin/ps")
        .args(["-ww", "-o", "lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return String::new();
    };
    if !out.status.success() {
        return String::new();
    }
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[cfg(windows)]
fn process_start_signature(pid: u32) -> String {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return String::new();
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return String::new();
    }
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok =
        unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } != 0;
    unsafe {
        CloseHandle(handle);
    }
    if !ok {
        return String::new();
    }
    format!("{}:{}", creation.dwHighDateTime, creation.dwLowDateTime)
}

#[cfg(not(any(unix, windows)))]
fn process_start_signature(_pid: u32) -> String {
    String::new()
}

#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let res = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if res == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    const STILL_ACTIVE_CODE: u32 = 259;

    if pid == 0 {
        return false;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32);
    }
    let mut exit_code = 0u32;
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) } != 0;
    unsafe {
        CloseHandle(handle);
    }
    ok && exit_code == STILL_ACTIVE_CODE
}

#[cfg(not(any(unix, windows)))]
fn is_pid_alive(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn is_process_zombie(pid: u32) -> bool {
    let Ok(out) = Command::new("/bin/ps")
        .args(["-o", "state=", "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    String::from_utf8_lossy(&out.stdout)
        .trim_start()
        .starts_with('Z')
}

#[cfg(unix)]
fn is_unix_pgid_alive(pgid: u32) -> bool {
    if pgid <= 1 {
        return false;
    }
    let res = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
    if res == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn is_process_alive_with_sig(pid: u32, expected_sig: &str) -> bool {
    if !is_pid_alive(pid) {
        return false;
    }
    #[cfg(unix)]
    if is_process_zombie(pid) {
        return false;
    }
    if expected_sig.is_empty() {
        return true;
    }
    let current = process_start_signature(pid);
    !current.is_empty() && current == expected_sig
}

/// Check whether `meta` still has live processes belonging to this job.
///
/// When the session/group leader (`meta.pid`) is still alive, its `process_start_sig` must match
/// to guard against PID reuse after a completed group was fully reaped. On Unix, each shim runs in
/// its own `setsid()` session (`meta.pgid == meta.pid`); if the leader has already exited while
/// detached grandchildren remain in `-meta.pgid`, the kernel keeps `meta.pgid` reserved until the
/// entire group exits, so a live `-meta.pgid` with a dead leader unambiguously belongs to this job.
fn has_live_job_group(meta: &JobMeta) -> bool {
    if meta.pid <= 1 || meta.pgid <= 1 {
        return false;
    }
    if is_pid_alive(meta.pid) {
        #[cfg(unix)]
        if is_process_zombie(meta.pid) {
            return meta.pgid == meta.pid && is_unix_pgid_alive(meta.pgid);
        }
        return is_process_alive_with_sig(meta.pid, &meta.process_start_sig);
    }
    #[cfg(unix)]
    if meta.pgid == meta.pid {
        return is_unix_pgid_alive(meta.pgid);
    }
    false
}

// ===== Subcommand Argument Parsing =====

fn parse_flag_value(args: &[String], idx: &mut usize, flag_name: &str) -> Result<String, String> {
    let current = &args[*idx];
    if let Some((_, val)) = current.split_once('=') {
        return Ok(val.to_string());
    }
    let next_idx = *idx + 1;
    let Some(val) = args.get(next_idx) else {
        return Err(format!("missing value for {flag_name}"));
    };
    *idx = next_idx;
    Ok(val.clone())
}

fn flag_key(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |(k, _)| k)
}

// ===== Subcommand: start & __shim =====

#[derive(Debug, Clone, PartialEq, Eq)]
enum StartExecSpec {
    /// Single string command (`AskHuman __bg start -- "cargo build && cargo test"`), executed via
    /// the platform shell.
    ShellScript(String),
    /// Multi-token argv (`AskHuman __bg start -- python3 -c 'print("a b")'`), already tokenized
    /// and unquoted by the outer shell; executed directly without a second shell parse.
    DirectArgv(Vec<String>),
}

impl StartExecSpec {
    fn display_command(&self) -> String {
        match self {
            Self::ShellScript(script) => script.clone(),
            Self::DirectArgv(parts) => format_argv_for_display(parts),
        }
    }
}

fn format_argv_for_display(parts: &[String]) -> String {
    parts
        .iter()
        .map(|part| {
            if !part.is_empty()
                && part.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '_' | '-' | '.' | '/' | ':' | '=' | '+')
                })
            {
                part.clone()
            } else {
                format!("'{}'", part.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_env_assignment_token(token: &str) -> Option<(&str, &str)> {
    let (key, val) = token.split_once('=')?;
    let mut chars = key.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some((key, val))
}

struct StartArgs {
    session: Option<String>,
    cwd: Option<PathBuf>,
    label: Option<String>,
    exec_spec: StartExecSpec,
}

fn parse_start_args(args: &[String]) -> Result<StartArgs, String> {
    let mut session = None;
    let mut cwd = None;
    let mut label = None;
    let mut cmd_parts: Vec<String> = Vec::new();
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = &args[idx];
        if arg == "--" {
            cmd_parts.extend(args[idx + 1..].iter().cloned());
            break;
        }
        match flag_key(arg) {
            "--session" => {
                session = Some(parse_flag_value(args, &mut idx, "--session")?);
            }
            "--cwd" => {
                cwd = Some(PathBuf::from(parse_flag_value(args, &mut idx, "--cwd")?));
            }
            "--label" => {
                label = Some(parse_flag_value(args, &mut idx, "--label")?);
            }
            "--help" | "-h" => {
                return Err("help".to_string());
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown flag for start: {other}"));
            }
            _ => {
                cmd_parts.extend(args[idx..].iter().cloned());
                break;
            }
        }
        idx += 1;
    }

    if cmd_parts.is_empty() {
        return Err("missing command for start".to_string());
    }
    let exec_spec = if cmd_parts.len() == 1 {
        let script = cmd_parts.into_iter().next().unwrap_or_default();
        if script.trim().is_empty() {
            return Err("command cannot be empty".to_string());
        }
        StartExecSpec::ShellScript(script)
    } else {
        if cmd_parts.iter().all(|part| part.trim().is_empty()) {
            return Err("command cannot be empty".to_string());
        }
        StartExecSpec::DirectArgv(cmd_parts)
    };

    Ok(StartArgs {
        session,
        cwd,
        label,
        exec_spec,
    })
}

fn cmd_start(base_state_dir: &Path, args: &[String]) -> i32 {
    let parsed = match parse_start_args(args) {
        Ok(p) => p,
        Err(err) if err == "help" => {
            print_help();
            return 0;
        }
        Err(err) => {
            eprintln!("{err}");
            return 2;
        }
    };

    let session_id = resolve_session_id(parsed.session.as_deref());
    let cwd = match parsed.cwd {
        Some(dir) => dir,
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let job_id = generate_job_id();
    let job_dir = bg_job_dir(base_state_dir, &session_id, &job_id);
    if let Err(err) = ensure_private_dir(&job_dir) {
        eprintln!("failed to create job dir {}: {err}", job_dir.display());
        return 1;
    }

    let exe = match crate::executable::launch_path() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("failed to resolve executable path: {err}");
            return 1;
        }
    };

    // Set up notify watcher before spawning the shim so meta.json creation cannot race.
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let _ = tx.send(res);
    })
    .ok();
    if let Some(ref mut w) = watcher {
        use notify::{RecursiveMode, Watcher};
        let _ = w.watch(&job_dir, RecursiveMode::NonRecursive);
    }

    let mut cmd = Command::new(exe);
    let _ = crate::executable::inherit_launch_entry(&mut cmd);
    crate::development::routing::scrub_external_command_env(&mut cmd);
    cmd.arg("__bg")
        .arg("__shim")
        .arg(&job_dir)
        .arg(&session_id)
        .arg(&job_id)
        .arg(&cwd)
        .arg(parsed.label.as_deref().unwrap_or(""));
    match &parsed.exec_spec {
        StartExecSpec::ShellScript(script) => {
            cmd.arg("--shell").arg(script);
        }
        StartExecSpec::DirectArgv(parts) => {
            cmd.arg("--argv").args(parts);
        }
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Collect already-inherited fds >= 3 (such as Cursor ZshState fd 3/4) before
        // `Command::spawn()` opens its internal cloexec error pipe, then close only those
        // inherited fds inside `pre_exec` after `setsid()`.
        let inherited_fds = collect_inherited_fds_from_3();
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                for &fd in &inherited_fds {
                    libc::close(fd);
                }
                Ok(())
            });
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            eprintln!("failed to spawn detached shim: {err}");
            return 1;
        }
    };
    let deadline = Instant::now() + Duration::from_millis(SHIM_START_WAIT_MS);
    let shim_pid = child.id();
    let starting = JobMeta {
        job_id,
        session_id,
        label: parsed.label,
        command: parsed.exec_spec.display_command(),
        cwd: cwd.to_string_lossy().into_owned(),
        // setsid / CREATE_NEW_PROCESS_GROUP makes the shim the group leader at spawn.
        pid: shim_pid,
        pgid: shim_pid,
        started_at_ms: now_ms(),
        process_start_sig: process_start_signature(shim_pid),
    };
    let (meta, state) = match register_shim(&job_dir, starting, &mut child, &rx, deadline) {
        Ok(job) => job,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };

    let output_path = job_dir.join(OUTPUT_FILE);
    println!("job_id: {}", meta.job_id);
    println!("state: {}", state.as_str());
    println!("pid: {}", meta.pid);
    println!("output_file: {}", output_path.display());
    0
}

type JobEvents = std::sync::mpsc::Receiver<notify::Result<notify::Event>>;

fn wait_for_job_event(events: &JobEvents, remaining: Duration, slice_ms: u64) {
    if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =
        events.recv_timeout(remaining.min(Duration::from_millis(slice_ms)))
    {
        // A failed watcher drops its sender, so recv_timeout no longer blocks.
        std::thread::sleep(remaining.min(Duration::from_millis(200)));
    }
}

fn register_shim(
    job_dir: &Path,
    starting: JobMeta,
    child: &mut std::process::Child,
    events: &JobEvents,
    deadline: Instant,
) -> Result<(JobMeta, JobLifecycleState), String> {
    let marker = job_dir.join(STARTING_FILE);
    let recorded = atomic_write_json(&marker, &starting);
    match await_shim_start(job_dir, child, events, deadline) {
        Ok(Some(meta)) => {
            // A fast shim can publish before we write the starting record.
            let _ = std::fs::remove_file(marker);
            let (state, _, _) = inspect_job_state(job_dir, &meta);
            Ok((meta, state))
        }
        Ok(None) => {
            if let Err(err) = recorded {
                // Neither record is available to status, stop or end-of-turn cleanup.
                if !send_force_kill(&starting) {
                    let _ = child.kill();
                }
                let _ = child.wait();
                return Err(format!(
                    "failed to register job {}: cannot write {STARTING_FILE} ({err}) and no {META_FILE} appeared",
                    starting.job_id
                ));
            }
            Ok((starting, JobLifecycleState::Starting))
        }
        // A concurrent stop may still be writing exit.json against this starting record.
        Err(err) => Err(format!("failed to start job {}: {err}", starting.job_id)),
    }
}

fn await_shim_start(
    job_dir: &Path,
    child: &mut std::process::Child,
    events: &JobEvents,
    deadline: Instant,
) -> Result<Option<JobMeta>, String> {
    let meta_path = job_dir.join(META_FILE);
    loop {
        if let Some(meta) = read_json(&meta_path) {
            return Ok(Some(meta));
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|err| format!("cannot check shim: {err}"))?
        {
            // A fast job can publish and exit between the read and try_wait.
            return read_json(&meta_path)
                .map(Some)
                .ok_or_else(|| format!("shim exited ({status}) without writing {META_FILE}"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        wait_for_job_event(events, remaining, 50);
    }
}

#[cfg(unix)]
fn collect_inherited_fds_from_3() -> Vec<libc::c_int> {
    let mut max_fd: libc::c_int = 1024;
    for fd_dir in ["/dev/fd", "/proc/self/fd"] {
        if let Ok(entries) = std::fs::read_dir(fd_dir) {
            for entry in entries.flatten() {
                if let Some(num) = entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.parse::<libc::c_int>().ok())
                {
                    if num >= max_fd {
                        max_fd = num.saturating_add(1);
                    }
                }
            }
            break;
        }
    }
    let capped_max = max_fd.clamp(256, 16_384);
    (3..capped_max)
        .filter(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1)
        .collect()
}

#[cfg(windows)]
struct WindowsJobGuard(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl WindowsJobGuard {
    fn create_kill_on_close() -> Option<Self> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };

        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } != 0;
        if !ok {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(job);
            }
            return None;
        }
        Some(Self(job))
    }

    fn assign(&self, child: &std::process::Child) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        let _ = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as _) };
    }
}

#[cfg(windows)]
impl Drop for WindowsJobGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

fn parse_shim_exec_spec(tail: &[String]) -> Option<StartExecSpec> {
    match tail.first().map(String::as_str)? {
        "--argv" => {
            let parts = &tail[1..];
            (!parts.is_empty()).then(|| StartExecSpec::DirectArgv(parts.to_vec()))
        }
        "--shell" => tail.get(1).cloned().map(StartExecSpec::ShellScript),
        legacy => Some(StartExecSpec::ShellScript(legacy.to_string())),
    }
}

fn cmd_shim(args: &[String]) -> i32 {
    if args.len() < 6 {
        return 2;
    }
    let job_dir = PathBuf::from(&args[0]);
    let session_id = args[1].clone();
    let job_id = args[2].clone();
    let cwd = PathBuf::from(&args[3]);
    let label = (!args[4].is_empty()).then(|| args[4].clone());
    let Some(exec_spec) = parse_shim_exec_spec(&args[5..]) else {
        return 2;
    };
    let command = exec_spec.display_command();

    let output_path = job_dir.join(OUTPUT_FILE);
    let out_file = match open_private_log(&output_path) {
        Ok(f) => f,
        Err(err) => {
            write_shim_failure(
                &job_dir,
                &session_id,
                &job_id,
                &cwd,
                label,
                &command,
                &err.to_string(),
            );
            return 1;
        }
    };
    let err_file = match out_file.try_clone() {
        Ok(f) => f,
        Err(err) => {
            write_shim_failure(
                &job_dir,
                &session_id,
                &job_id,
                &cwd,
                label,
                &command,
                &err.to_string(),
            );
            return 1;
        }
    };

    let mut child_cmd = match build_exec_command(&exec_spec) {
        Ok(c) => c,
        Err(err) => {
            write_shim_failure(&job_dir, &session_id, &job_id, &cwd, label, &command, &err);
            return 1;
        }
    };
    child_cmd
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file));

    let pid = std::process::id();
    let pgid = current_pgid(pid);
    let start_sig = process_start_signature(pid);

    #[cfg(windows)]
    let win_job = WindowsJobGuard::create_kill_on_close();

    let spawn_res = child_cmd.spawn();

    #[cfg(windows)]
    if let (Some(ref job), Ok(ref child)) = (&win_job, &spawn_res) {
        job.assign(child);
    }

    #[cfg(unix)]
    if spawn_res.is_ok() {
        // Ignore SIGTERM in the shim after spawning the child so `stop` sending SIGTERM
        // to `-pgid` terminates the child while allowing the shim to reap and write exit.json.
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
        }
    }

    let meta = JobMeta {
        job_id: job_id.clone(),
        session_id,
        label,
        command,
        cwd: cwd.to_string_lossy().to_string(),
        pid,
        pgid,
        process_start_sig: start_sig,
        started_at_ms: now_ms(),
    };
    publish_shim_meta(&job_dir, &meta);

    let mut child = match spawn_res {
        Ok(c) => c,
        Err(err) => {
            if let Ok(mut f) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&output_path)
            {
                let _ = writeln!(f, "failed to launch shell command: {err}");
            }
            let exit = JobExit {
                exit_code: Some(127),
                signal: None,
                ended_at_ms: now_ms(),
                killed_by_harness: false,
            };
            let _ = atomic_write_json(&job_dir.join(EXIT_FILE), &exit);
            return 127;
        }
    };

    let exit_record = match child.wait() {
        Ok(status) => {
            #[cfg(unix)]
            let signal = {
                use std::os::unix::process::ExitStatusExt;
                status.signal()
            };
            #[cfg(not(unix))]
            let signal = None;
            JobExit {
                exit_code: status.code(),
                signal,
                ended_at_ms: now_ms(),
                killed_by_harness: false,
            }
        }
        Err(_) => JobExit {
            exit_code: None,
            signal: None,
            ended_at_ms: now_ms(),
            killed_by_harness: false,
        },
    };
    let _ = atomic_write_json(&job_dir.join(EXIT_FILE), &exit_record);
    0
}

fn publish_shim_meta(job_dir: &Path, meta: &JobMeta) {
    if let Err(err) = atomic_write_json(&job_dir.join(META_FILE), meta) {
        let message = format!(
            "failed to publish {META_FILE} for job {}: {err}",
            meta.job_id
        );
        eprintln!("{message}");
        if let Ok(mut log) = OpenOptions::new()
            .append(true)
            .open(job_dir.join(OUTPUT_FILE))
        {
            let _ = writeln!(log, "{message}");
        }
        return;
    }
    // The launcher may already have returned "starting".
    let _ = std::fs::remove_file(job_dir.join(STARTING_FILE));
}

fn write_shim_failure(
    job_dir: &Path,
    session_id: &str,
    job_id: &str,
    cwd: &Path,
    label: Option<String>,
    command: &str,
    error_message: &str,
) {
    let pid = std::process::id();
    let meta = JobMeta {
        job_id: job_id.to_string(),
        session_id: session_id.to_string(),
        label,
        command: command.to_string(),
        cwd: cwd.to_string_lossy().to_string(),
        pid,
        pgid: current_pgid(pid),
        process_start_sig: process_start_signature(pid),
        started_at_ms: now_ms(),
    };
    let _ = std::fs::write(
        job_dir.join(OUTPUT_FILE),
        format!("shim initialization error: {error_message}\n"),
    );
    publish_shim_meta(job_dir, &meta);
    let exit = JobExit {
        exit_code: Some(1),
        signal: None,
        ended_at_ms: now_ms(),
        killed_by_harness: false,
    };
    let _ = atomic_write_json(&job_dir.join(EXIT_FILE), &exit);
}

fn open_private_log(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn current_pgid(pid: u32) -> u32 {
    #[cfg(unix)]
    {
        let p = unsafe { libc::getpgrp() };
        if p > 0 {
            p as u32
        } else {
            pid
        }
    }
    #[cfg(not(unix))]
    {
        pid
    }
}

fn build_exec_command(spec: &StartExecSpec) -> Result<Command, String> {
    match spec {
        StartExecSpec::ShellScript(script) => Ok(build_shell_command(script)),
        StartExecSpec::DirectArgv(parts) => build_direct_command(parts),
    }
}

fn build_direct_command(parts: &[String]) -> Result<Command, String> {
    let mut env_pairs: Vec<(&str, &str)> = Vec::new();
    let mut idx = 0usize;
    while idx + 1 < parts.len() {
        if let Some(pair) = is_env_assignment_token(&parts[idx]) {
            env_pairs.push(pair);
            idx += 1;
        } else {
            break;
        }
    }
    let program = parts
        .get(idx)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "missing executable in command arguments".to_string())?;
    let mut cmd = Command::new(program);
    crate::development::routing::scrub_external_command_env(&mut cmd);
    cmd.args(&parts[idx + 1..]);
    for (k, v) in env_pairs {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(cmd)
}

fn build_shell_command(command: &str) -> Command {
    #[cfg(unix)]
    {
        let shell = if Path::new("/bin/zsh").exists() {
            "/bin/zsh"
        } else {
            "/bin/sh"
        };
        let mut cmd = Command::new(shell);
        crate::development::routing::scrub_external_command_env(&mut cmd);
        cmd.arg("-c").arg(command);
        cmd
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut cmd = Command::new("powershell.exe");
        crate::development::routing::scrub_external_command_env(&mut cmd);
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            command,
        ])
        .creation_flags(CREATE_NO_WINDOW);
        cmd
    }
}

// ===== Job State & Output Reading =====

fn finish_exit_state(meta: &JobMeta, exit: JobExit) -> (JobLifecycleState, Option<JobExit>, u64) {
    let state = if exit.killed_by_harness {
        JobLifecycleState::Killed
    } else {
        JobLifecycleState::Exited
    };
    let elapsed = exit.ended_at_ms.saturating_sub(meta.started_at_ms);
    (state, Some(exit), elapsed)
}

/// How a job ended, if it has: `exit.json` (written by the shim, or by `stop` / `kill`), or, for a
/// handed-back job, the status its subshell's `EXIT` trap wrote.
fn read_exit_record(job_dir: &Path) -> Option<JobExit> {
    read_json::<JobExit>(&job_dir.join(EXIT_FILE))
        .or_else(|| handback::registry::read_exit(job_dir))
}

/// Read the provisional record first: the shim publishes meta.json before removing it,
/// so readers crossing that transition always see at least one record.
fn read_job_meta_with_origin(job_dir: &Path) -> Option<(JobMeta, bool)> {
    let starting = read_json::<JobMeta>(&job_dir.join(STARTING_FILE));
    if let Some(meta) = read_json::<JobMeta>(&job_dir.join(META_FILE)) {
        return Some((meta, false));
    }
    starting.map(|meta| (meta, true))
}

fn read_job_meta(job_dir: &Path) -> Option<JobMeta> {
    read_job_meta_with_origin(job_dir).map(|(meta, _)| meta)
}

fn has_job_record(job_dir: &Path) -> bool {
    job_dir.join(STARTING_FILE).exists() || job_dir.join(META_FILE).exists()
}

fn inspect_job_state(job_dir: &Path, meta: &JobMeta) -> (JobLifecycleState, Option<JobExit>, u64) {
    if let Some(exit) = read_exit_record(job_dir) {
        return finish_exit_state(meta, exit);
    }
    let elapsed = now_ms().saturating_sub(meta.started_at_ms);
    let starting = !job_dir.join(META_FILE).exists() && job_dir.join(STARTING_FILE).exists();
    if is_process_alive_with_sig(meta.pid, &meta.process_start_sig) {
        let state = if starting {
            JobLifecycleState::Starting
        } else {
            JobLifecycleState::Running
        };
        return (state, None, elapsed);
    }
    // Re-read the exit record after observing the process dead: it is persisted right before the
    // process exits (`exit.json` by the shim, the `exit` file by the trap of a handed-back job), so
    // if it finished while `is_process_alive_with_sig` was probing `ps`, the record is now
    // guaranteed to be visible on disk.
    if let Some(exit) = read_exit_record(job_dir) {
        return finish_exit_state(meta, exit);
    }
    if starting && !job_dir.join(META_FILE).exists() {
        return (JobLifecycleState::StartFailed, None, elapsed);
    }
    (JobLifecycleState::Killed, None, elapsed)
}

/// One output file of a job, together with the file that records how much of it has been read.
#[derive(Clone, Copy)]
struct OutputSource {
    file: &'static str,
    cursor: &'static str,
}

/// The single merged log of a job started with `__bg start`.
const MERGED_OUTPUT: OutputSource = OutputSource {
    file: OUTPUT_FILE,
    cursor: CURSOR_FILE,
};

/// The two logs of a handed-back job (spec §5.5).
const HANDBACK_OUTPUTS: [OutputSource; 2] = [
    OutputSource {
        file: handback::job::STDOUT_LOG,
        cursor: handback::registry::STDOUT_CURSOR_FILE,
    },
    OutputSource {
        file: handback::job::STDERR_LOG,
        cursor: handback::registry::STDERR_CURSOR_FILE,
    },
];

/// The output files of a job, in the order they are shown.
fn output_sources(job_dir: &Path) -> &'static [OutputSource] {
    if handback::registry::is_handback_job(job_dir) {
        &HANDBACK_OUTPUTS
    } else {
        &[MERGED_OUTPUT]
    }
}

fn read_cursor_offset(job_dir: &Path, source: OutputSource) -> u64 {
    std::fs::read_to_string(job_dir.join(source.cursor))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn write_cursor_offset(job_dir: &Path, source: OutputSource, offset: u64) {
    let _ = atomic_write_bytes(&job_dir.join(source.cursor), offset.to_string().as_bytes());
}

fn read_job_output(job_dir: &Path, mode: OutputReadMode) -> ReadOutputResult {
    match output_sources(job_dir) {
        [stdout, stderr] => merge_streams(
            read_source(job_dir, *stdout, mode),
            read_source(job_dir, *stderr, mode),
        ),
        [only] => read_source(job_dir, *only, mode),
        _ => ReadOutputResult {
            text: String::new(),
            omitted_bytes: 0,
        },
    }
}

/// Puts the two streams of a handed-back job into one block; each gets a heading once both have
/// something to show.
fn merge_streams(stdout: ReadOutputResult, stderr: ReadOutputResult) -> ReadOutputResult {
    let omitted_bytes = stdout.omitted_bytes + stderr.omitted_bytes;
    if stderr.text.is_empty() {
        return ReadOutputResult {
            text: stdout.text,
            omitted_bytes,
        };
    }
    let mut text = String::new();
    if !stdout.text.is_empty() {
        text.push_str("[stdout]\n");
        text.push_str(&stdout.text);
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    text.push_str("[stderr]\n");
    text.push_str(&stderr.text);
    ReadOutputResult {
        text,
        omitted_bytes,
    }
}

fn read_source(job_dir: &Path, source: OutputSource, mode: OutputReadMode) -> ReadOutputResult {
    let output_path = job_dir.join(source.file);
    let Ok(mut file) = File::open(&output_path) else {
        return ReadOutputResult {
            text: String::new(),
            omitted_bytes: 0,
        };
    };
    let Ok(metadata) = file.metadata() else {
        return ReadOutputResult {
            text: String::new(),
            omitted_bytes: 0,
        };
    };
    let file_len = metadata.len();

    match mode {
        OutputReadMode::Incremental => {
            let mut offset = read_cursor_offset(job_dir, source);
            if offset > file_len {
                offset = 0;
            }
            if offset == file_len {
                return ReadOutputResult {
                    text: String::new(),
                    omitted_bytes: 0,
                };
            }
            let delta = (file_len - offset) as usize;
            let (read_start, omitted) = if delta > MAX_INCREMENTAL_BYTES {
                let skip = delta - MAX_INCREMENTAL_BYTES;
                (offset + skip as u64, skip)
            } else {
                (offset, 0)
            };
            let bytes = read_range(&mut file, read_start, file_len);
            write_cursor_offset(job_dir, source, file_len);
            ReadOutputResult {
                text: lossy_utf8_trimmed_boundary(&bytes, omitted > 0),
                omitted_bytes: omitted,
            }
        }
        OutputReadMode::Tail(n) => {
            let scan_start = file_len.saturating_sub(MAX_TAIL_SCAN_BYTES as u64);
            let bytes = read_range(&mut file, scan_start, file_len);
            let text = lossy_utf8_trimmed_boundary(&bytes, scan_start > 0);
            if n == 0 {
                return ReadOutputResult {
                    text: String::new(),
                    omitted_bytes: 0,
                };
            }
            let lines: Vec<&str> = text.lines().collect();
            let start_line = lines.len().saturating_sub(n);
            let joined = lines[start_line..].join("\n");
            ReadOutputResult {
                text: joined,
                omitted_bytes: 0,
            }
        }
        OutputReadMode::All => {
            let (read_start, omitted) = if file_len > MAX_ALL_BYTES as u64 {
                let skip = (file_len - MAX_ALL_BYTES as u64) as usize;
                (file_len - MAX_ALL_BYTES as u64, skip)
            } else {
                (0, 0)
            };
            let bytes = read_range(&mut file, read_start, file_len);
            ReadOutputResult {
                text: lossy_utf8_trimmed_boundary(&bytes, omitted > 0),
                omitted_bytes: omitted,
            }
        }
    }
}

fn read_range(file: &mut File, start: u64, end: u64) -> Vec<u8> {
    if end <= start {
        return Vec::new();
    }
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let to_read = (end - start) as usize;
    let mut buf = vec![0u8; to_read];
    let mut total = 0usize;
    while total < to_read {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => break,
        }
    }
    buf.truncate(total);
    buf
}

fn lossy_utf8_trimmed_boundary(bytes: &[u8], drop_leading_continuation: bool) -> String {
    let mut start = 0usize;
    if drop_leading_continuation {
        while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
            start += 1;
        }
    }
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

fn format_truncated_preview(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

/// The paths of a job's output files, for messages ("a.log" or "a.log and b.log").
fn output_files_hint(job_dir: &Path) -> String {
    output_sources(job_dir)
        .iter()
        .map(|source| job_dir.join(source.file).display().to_string())
        .collect::<Vec<_>>()
        .join(" and ")
}

/// The `output_file:` line (and, for a handed-back job, the `stderr_file:` line) of `status` / `wait`.
fn print_output_files(job_dir: &Path) {
    match output_sources(job_dir) {
        [stdout, stderr] => {
            println!("output_file: {}", job_dir.join(stdout.file).display());
            println!("stderr_file: {}", job_dir.join(stderr.file).display());
        }
        [only] => println!("output_file: {}", job_dir.join(only.file).display()),
        _ => {}
    }
}

fn print_output_block(job_dir: &Path, res: &ReadOutputResult) {
    if res.omitted_bytes > 0 {
        println!(
            "[... {} earlier bytes omitted; see {} ...]",
            res.omitted_bytes,
            output_files_hint(job_dir)
        );
    }
    if !res.text.is_empty() {
        println!("output:");
        print!("{}", res.text);
        if !res.text.ends_with('\n') {
            println!();
        }
    }
}

// ===== Subcommand: status / list =====

fn cmd_list(base_state_dir: &Path, args: &[String]) -> i32 {
    let mut session: Option<String> = None;
    let mut idx = 0usize;
    while idx < args.len() {
        let arg = &args[idx];
        match flag_key(arg) {
            "--session" => match parse_flag_value(args, &mut idx, "--session") {
                Ok(val) => session = Some(val),
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            },
            "--help" | "-h" => {
                print_help();
                return 0;
            }
            other => {
                eprintln!("unknown argument for list: {other}");
                return 2;
            }
        }
        idx += 1;
    }
    list_session_jobs(base_state_dir, &resolve_session_id(session.as_deref()))
}

fn cmd_status(base_state_dir: &Path, args: &[String]) -> i32 {
    let mut session: Option<String> = None;
    let mut job_id: Option<String> = None;
    let mut mode = OutputReadMode::Incremental;
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = &args[idx];
        match flag_key(arg) {
            "--session" => match parse_flag_value(args, &mut idx, "--session") {
                Ok(val) => session = Some(val),
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            },
            "--tail" => match parse_flag_value(args, &mut idx, "--tail") {
                Ok(val) => match val.parse::<usize>() {
                    Ok(n) => mode = OutputReadMode::Tail(n),
                    Err(_) => {
                        eprintln!("invalid --tail value: {val}");
                        return 2;
                    }
                },
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            },
            "--all" => {
                mode = OutputReadMode::All;
            }
            "--help" | "-h" => {
                print_help();
                return 0;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown flag for status: {other}");
                return 2;
            }
            positional => {
                if job_id.is_none() {
                    job_id = Some(positional.to_string());
                } else {
                    eprintln!("unexpected extra positional argument: {positional}");
                    return 2;
                }
            }
        }
        idx += 1;
    }

    let session_id = resolve_session_id(session.as_deref());
    let Some(job_id) = job_id else {
        return list_session_jobs(base_state_dir, &session_id);
    };

    let job_dir = bg_job_dir(base_state_dir, &session_id, &job_id);
    let Some(meta) = read_job_meta(&job_dir) else {
        eprintln!(
            "job not found: {job_id} (session: {})",
            sanitize_id(&session_id)
        );
        return 1;
    };

    let (state, exit, elapsed) = inspect_job_state(&job_dir, &meta);
    let output = read_job_output(&job_dir, mode);
    println!("job_id: {}", meta.job_id);
    println!("state: {}", state.as_str());
    println!("pid: {}", meta.pid);
    if let Some(ref ex) = exit {
        if let Some(code) = ex.exit_code {
            println!("exit_code: {code}");
        }
        if let Some(sig) = ex.signal {
            println!("signal: {sig}");
        }
    }
    println!("elapsed_ms: {elapsed}");
    print_output_files(&job_dir);
    print_output_block(&job_dir, &output);
    0
}

fn list_session_jobs(base_state_dir: &Path, session_id: &str) -> i32 {
    let dir = bg_session_dir(base_state_dir, session_id);
    let mut jobs: Vec<(PathBuf, JobMeta)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let job_dir = entry.path();
            if job_dir.is_dir() {
                if let Some(meta) = read_job_meta(&job_dir) {
                    jobs.push((job_dir, meta));
                }
            }
        }
    }
    jobs.sort_by_key(|(_, m)| m.started_at_ms);

    if jobs.is_empty() {
        println!("no background jobs in session {}", sanitize_id(session_id));
        return 0;
    }

    for (job_dir, meta) in jobs {
        let (state, exit, elapsed) = inspect_job_state(&job_dir, &meta);
        let exit_display = match exit {
            Some(ref ex) if ex.exit_code.is_some() => ex.exit_code.unwrap_or_default().to_string(),
            Some(ref ex) if ex.signal.is_some() => format!("sig{}", ex.signal.unwrap_or_default()),
            _ => "-".to_string(),
        };
        let label = meta
            .label
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("-");
        let cmd_preview = format_truncated_preview(&meta.command, 60);
        println!(
            "{}  state={}  exit_code={}  elapsed_ms={}  label={}  cmd={}",
            meta.job_id,
            state.as_str(),
            exit_display,
            elapsed,
            label,
            cmd_preview
        );
    }
    0
}

// ===== Subcommand: wait =====

#[derive(PartialEq, Eq)]
enum WaitReason {
    Matched,
    Finished,
    TimedOut,
}

struct WaitOutcome {
    reason: WaitReason,
    state: JobLifecycleState,
    exit: Option<JobExit>,
    elapsed_ms: u64,
}

struct WaitArgs {
    session: Option<String>,
    job_id: String,
    requested_timeout_ms: Option<u64>,
    until_pattern: Option<String>,
}

impl WaitArgs {
    fn effective_timeout_ms(&self) -> u64 {
        self.requested_timeout_ms
            .unwrap_or(DEFAULT_WAIT_MS)
            .min(MAX_WAIT_MS)
    }
}

fn parse_wait_args(args: &[String]) -> Result<WaitArgs, String> {
    let mut session = None;
    let mut job_id = None;
    let mut requested_timeout_ms = None;
    let mut until_pattern = None;
    let mut idx = 0;

    while idx < args.len() {
        let arg = &args[idx];
        match flag_key(arg) {
            "--session" => session = Some(parse_flag_value(args, &mut idx, "--session")?),
            "--until" => until_pattern = Some(parse_flag_value(args, &mut idx, "--until")?),
            "--timeout-ms" => {
                let val = parse_flag_value(args, &mut idx, "--timeout-ms")?;
                requested_timeout_ms = Some(
                    val.parse()
                        .map_err(|_| format!("invalid --timeout-ms value: {val}"))?,
                );
            }
            "--timeout" => {
                let val = parse_flag_value(args, &mut idx, "--timeout")?;
                let secs = val
                    .parse::<f64>()
                    .ok()
                    .filter(|secs| secs.is_finite() && *secs >= 0.0)
                    .ok_or_else(|| format!("invalid --timeout value: {val}"))?;
                // Rust's float-to-integer cast saturates at u64::MAX, even if the product overflows.
                requested_timeout_ms = Some((secs * 1_000.0) as u64);
            }
            "--help" | "-h" => return Err("help".into()),
            other if other.starts_with('-') => {
                return Err(format!("unknown flag for wait: {other}"))
            }
            _ if job_id.is_none() => job_id = Some(arg.clone()),
            _ => return Err(format!("unexpected extra positional argument: {arg}")),
        }
        idx += 1;
    }
    Ok(WaitArgs {
        session,
        job_id: job_id.ok_or("missing <job_id> for wait")?,
        requested_timeout_ms,
        until_pattern,
    })
}

fn cmd_wait(base_state_dir: &Path, args: &[String]) -> i32 {
    let parsed = match parse_wait_args(args) {
        Ok(parsed) => parsed,
        Err(err) if err == "help" => {
            print_help();
            return 0;
        }
        Err(err) => {
            eprintln!("{err}");
            return 2;
        }
    };
    let effective_timeout_ms = parsed.effective_timeout_ms();
    let WaitArgs {
        session,
        job_id,
        requested_timeout_ms,
        until_pattern,
    } = parsed;

    let compiled_re = match until_pattern.as_deref() {
        Some(pattern) => match Regex::new(pattern) {
            Ok(re) => Some(re),
            Err(err) => {
                eprintln!("invalid --until regex {pattern:?}: {err}");
                return 2;
            }
        },
        None => None,
    };

    let session_id = resolve_session_id(session.as_deref());
    let job_dir = bg_job_dir(base_state_dir, &session_id, &job_id);
    if !has_job_record(&job_dir) {
        eprintln!(
            "job not found: {job_id} (session: {})",
            sanitize_id(&session_id)
        );
        return 1;
    }

    let Some(outcome) = wait_for_job(&job_dir, effective_timeout_ms, compiled_re.as_ref()) else {
        eprintln!("failed to read job metadata for {job_id}");
        return 1;
    };

    println!("job_id: {job_id}");
    if let Some(requested) = requested_timeout_ms.filter(|&r| r > MAX_WAIT_MS) {
        println!("requested_timeout_ms: {requested}");
        println!("effective_timeout_ms: {effective_timeout_ms}");
    }
    println!("state: {}", outcome.state.as_str());
    if outcome.reason == WaitReason::TimedOut {
        println!("timed_out: true");
    }
    if compiled_re.is_some() {
        println!("matched: {}", outcome.reason == WaitReason::Matched);
    }
    if let Some(ex) = outcome.exit {
        if let Some(code) = ex.exit_code {
            println!("exit_code: {code}");
        }
        if let Some(sig) = ex.signal {
            println!("signal: {sig}");
        }
    }
    println!("elapsed_ms: {}", outcome.elapsed_ms);
    print_output_files(&job_dir);
    print_output_block(
        &job_dir,
        &read_job_output(&job_dir, OutputReadMode::Incremental),
    );
    0
}

fn unread_output_matches_regex(job_dir: &Path, re: &Regex) -> bool {
    output_sources(job_dir)
        .iter()
        .any(|source| unread_source_matches_regex(job_dir, *source, re))
}

fn unread_source_matches_regex(job_dir: &Path, source: OutputSource, re: &Regex) -> bool {
    let output_path = job_dir.join(source.file);
    let Ok(mut file) = File::open(&output_path) else {
        return false;
    };
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    let file_len = metadata.len();
    let mut offset = read_cursor_offset(job_dir, source);
    if offset > file_len {
        offset = 0;
    }
    if offset == file_len {
        return false;
    }
    // Cap scan window so very large logs stay bounded.
    let start = offset.max(file_len.saturating_sub(MAX_TAIL_SCAN_BYTES as u64));
    let bytes = read_range(&mut file, start, file_len);
    let text = lossy_utf8_trimmed_boundary(&bytes, start > 0);
    re.is_match(&text)
}

fn wait_for_job(job_dir: &Path, timeout_ms: u64, until: Option<&Regex>) -> Option<WaitOutcome> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);

    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let _ = tx.send(res);
    })
    .ok();
    if let Some(ref mut w) = watcher {
        use notify::{RecursiveMode, Watcher};
        let _ = w.watch(job_dir, RecursiveMode::NonRecursive);
    }

    let (mut meta, mut provisional) = read_job_meta_with_origin(job_dir)?;
    loop {
        if provisional {
            if let Some(published) = read_json::<JobMeta>(&job_dir.join(META_FILE)) {
                meta = published;
                provisional = false;
            }
        }
        let (state, exit, elapsed_ms) = inspect_job_state(job_dir, &meta);
        let matched = state != JobLifecycleState::StartFailed
            && until.is_some_and(|re| unread_output_matches_regex(job_dir, re));
        let remaining = deadline.saturating_duration_since(Instant::now());
        let reason = if matched {
            WaitReason::Matched
        } else if !state.is_active() {
            WaitReason::Finished
        } else if remaining.is_zero() {
            WaitReason::TimedOut
        } else {
            // One watcher and deadline span startup, output and exit. Bound each receive so
            // an external SIGKILL without an exit record still resolves.
            wait_for_job_event(&rx, remaining, 2_000);
            continue;
        };
        return Some(WaitOutcome {
            reason,
            state,
            exit,
            elapsed_ms,
        });
    }
}

// ===== Subcommand: stop / kill / clean =====

fn cmd_stop(base_state_dir: &Path, args: &[String]) -> i32 {
    let mut session: Option<String> = None;
    let mut job_id: Option<String> = None;
    let mut grace_ms: u64 = DEFAULT_STOP_GRACE_MS;
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = &args[idx];
        match flag_key(arg) {
            "--session" => match parse_flag_value(args, &mut idx, "--session") {
                Ok(val) => session = Some(val),
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            },
            "--grace-ms" => match parse_flag_value(args, &mut idx, "--grace-ms") {
                Ok(val) => match val.parse::<u64>() {
                    Ok(ms) => grace_ms = ms.min(MAX_STOP_GRACE_MS),
                    Err(_) => {
                        eprintln!("invalid --grace-ms value: {val}");
                        return 2;
                    }
                },
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            },
            "--help" | "-h" => {
                print_help();
                return 0;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown flag for stop: {other}");
                return 2;
            }
            positional => {
                if job_id.is_none() {
                    job_id = Some(positional.to_string());
                } else {
                    eprintln!("unexpected extra positional argument: {positional}");
                    return 2;
                }
            }
        }
        idx += 1;
    }

    let Some(job_id) = job_id else {
        eprintln!("missing <job_id> for stop");
        return 2;
    };
    let session_id = resolve_session_id(session.as_deref());
    let job_dir = bg_job_dir(base_state_dir, &session_id, &job_id);
    if !has_job_record(&job_dir) {
        eprintln!(
            "job not found: {job_id} (session: {})",
            sanitize_id(&session_id)
        );
        return 1;
    }

    match stop_job_dir(&job_dir, grace_ms) {
        Ok((state, exit)) => {
            println!("job_id: {job_id}");
            println!("state: {}", state.as_str());
            if let Some(ex) = exit {
                if let Some(code) = ex.exit_code {
                    println!("exit_code: {code}");
                }
                if let Some(sig) = ex.signal {
                    println!("signal: {sig}");
                }
            }
            0
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

fn cmd_kill(base_state_dir: &Path, args: &[String]) -> i32 {
    let mut session: Option<String> = None;
    let mut job_id: Option<String> = None;
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = &args[idx];
        match flag_key(arg) {
            "--session" => match parse_flag_value(args, &mut idx, "--session") {
                Ok(val) => session = Some(val),
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            },
            "--help" | "-h" => {
                print_help();
                return 0;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown flag for kill: {other}");
                return 2;
            }
            positional => {
                if job_id.is_none() {
                    job_id = Some(positional.to_string());
                } else {
                    eprintln!("unexpected extra positional argument: {positional}");
                    return 2;
                }
            }
        }
        idx += 1;
    }

    let Some(job_id) = job_id else {
        eprintln!("missing <job_id> for kill");
        return 2;
    };
    let session_id = resolve_session_id(session.as_deref());
    let job_dir = bg_job_dir(base_state_dir, &session_id, &job_id);
    if !has_job_record(&job_dir) {
        eprintln!(
            "job not found: {job_id} (session: {})",
            sanitize_id(&session_id)
        );
        return 1;
    }

    match stop_job_dir(&job_dir, 0) {
        Ok((state, exit)) => {
            println!("job_id: {job_id}");
            println!("state: {}", state.as_str());
            if let Some(ex) = exit {
                if let Some(sig) = ex.signal {
                    println!("signal: {sig}");
                }
            }
            0
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

fn cmd_clean(base_state_dir: &Path, args: &[String]) -> i32 {
    let mut session: Option<String> = None;
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = &args[idx];
        match flag_key(arg) {
            "--session" => match parse_flag_value(args, &mut idx, "--session") {
                Ok(val) => session = Some(val),
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            },
            "--help" | "-h" => {
                print_help();
                return 0;
            }
            other => {
                eprintln!("unknown argument for clean: {other}");
                return 2;
            }
        }
        idx += 1;
    }

    let session_id = resolve_session_id(session.as_deref());
    let count = clean_session_in(base_state_dir, &session_id, CLEAN_TOTAL_GRACE_MS);
    println!(
        "cleaned: {count} running job(s) stopped (session: {})",
        sanitize_id(&session_id)
    );
    0
}

fn send_graceful_terminate(meta: &JobMeta) -> bool {
    if !has_live_job_group(meta) {
        return false;
    }
    #[cfg(unix)]
    {
        let target = -(meta.pgid as libc::pid_t);
        unsafe { libc::kill(target, libc::SIGTERM) == 0 }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        if unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, meta.pgid) } != 0 {
            return true;
        }
        Command::new("taskkill")
            .args(["/PID", &meta.pid.to_string(), "/T"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

fn send_force_kill(meta: &JobMeta) -> bool {
    if !has_live_job_group(meta) {
        return false;
    }
    #[cfg(unix)]
    {
        let target = -(meta.pgid as libc::pid_t);
        unsafe { libc::kill(target, libc::SIGKILL) == 0 }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        Command::new("taskkill")
            .args(["/PID", &meta.pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

fn record_killed_exit_if_missing(job_dir: &Path, signal: Option<i32>) -> JobExit {
    let exit_path = job_dir.join(EXIT_FILE);
    if let Some(existing) = read_json::<JobExit>(&exit_path) {
        return existing;
    }
    let exit = JobExit {
        exit_code: None,
        signal,
        ended_at_ms: now_ms(),
        killed_by_harness: true,
    };
    let _ = atomic_write_json(&exit_path, &exit);
    exit
}

fn stop_job_dir(
    job_dir: &Path,
    grace_ms: u64,
) -> Result<(JobLifecycleState, Option<JobExit>), String> {
    let meta = read_job_meta(job_dir)
        .ok_or_else(|| format!("missing metadata in {}", job_dir.display()))?;

    let (state, exit, _) = inspect_job_state(job_dir, &meta);
    if !state.is_active() && !has_live_job_group(&meta) {
        return Ok((state, exit));
    }

    let capped_grace = grace_ms.min(MAX_STOP_GRACE_MS);
    if capped_grace > 0 {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let _ = tx.send(res);
        })
        .ok();
        if let Some(ref mut w) = watcher {
            use notify::{RecursiveMode, Watcher};
            let _ = w.watch(job_dir, RecursiveMode::NonRecursive);
        }

        if send_graceful_terminate(&meta) {
            let deadline = Instant::now() + Duration::from_millis(capped_grace);
            loop {
                let (cur_state, cur_exit, _) = inspect_job_state(job_dir, &meta);
                if !cur_state.is_active() && !has_live_job_group(&meta) {
                    if state == JobLifecycleState::Starting && cur_exit.is_none() {
                        #[cfg(unix)]
                        let signal = Some(libc::SIGTERM);
                        #[cfg(not(unix))]
                        let signal = None;
                        let exit = record_killed_exit_if_missing(job_dir, signal);
                        return Ok((JobLifecycleState::Killed, Some(exit)));
                    }
                    return Ok((cur_state, cur_exit));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                wait_for_job_event(&rx, remaining, 100);
            }
        }
    }

    let _ = send_force_kill(&meta);
    #[cfg(unix)]
    let kill_sig = Some(libc::SIGKILL);
    #[cfg(not(unix))]
    let kill_sig = None;
    let exit = record_killed_exit_if_missing(job_dir, kill_sig);
    Ok((JobLifecycleState::Killed, Some(exit)))
}

// ===== Programmatic Cleanup APIs =====

/// Stop all running `__bg` jobs for `session_id` within the default state directory.
/// Safe no-op if the session has no running jobs. Returns the number of running jobs stopped.
pub fn clean_session(session_id: &str) -> usize {
    clean_session_in(&crate::paths::state_dir(), session_id, CLEAN_TOTAL_GRACE_MS)
}

/// Stop jobs present at the start of cleanup within a shared grace period. A new job
/// can join this session while the old process groups are shutting down.
pub fn clean_session_in(base_state_dir: &Path, session_id: &str, grace_ms: u64) -> usize {
    let session_dir = bg_session_dir(base_state_dir, session_id);
    let Ok(entries) = std::fs::read_dir(&session_dir) else {
        return 0;
    };
    let snapshot: Vec<_> = entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            let meta = read_job_meta(&path);
            (path, meta)
        })
        .collect();
    let mut running_jobs = Vec::new();
    for (job_dir, meta) in &snapshot {
        let Some(meta) = meta else { continue };
        let (state, _, _) = inspect_job_state(job_dir, meta);
        if state.is_active() || has_live_job_group(meta) {
            running_jobs.push((job_dir, meta));
        }
    }

    let stopped_count = running_jobs.len();
    if stopped_count > 0 {
        let capped_grace = grace_ms.min(MAX_STOP_GRACE_MS);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let _ = tx.send(res);
        })
        .ok();
        if let Some(ref mut w) = watcher {
            use notify::{RecursiveMode, Watcher};
            for (job_dir, _) in &running_jobs {
                let _ = w.watch(job_dir, RecursiveMode::NonRecursive);
            }
        }

        if capped_grace > 0 {
            let mut any_signaled = false;
            for (_, meta) in &running_jobs {
                any_signaled |= send_graceful_terminate(meta);
            }
            if any_signaled {
                let deadline = Instant::now() + Duration::from_millis(capped_grace);
                loop {
                    let any_alive = running_jobs.iter().any(|(dir, meta)| {
                        inspect_job_state(dir, meta).0.is_active() || has_live_job_group(meta)
                    });
                    if !any_alive {
                        break;
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    wait_for_job_event(&rx, remaining, 100);
                }
            }
        }

        #[cfg(unix)]
        let kill_sig = Some(libc::SIGKILL);
        #[cfg(not(unix))]
        let kill_sig = None;
        for (job_dir, meta) in &running_jobs {
            if inspect_job_state(job_dir, meta).0.is_active() || has_live_job_group(meta) {
                let _ = send_force_kill(meta);
                let _ = record_killed_exit_if_missing(job_dir, kill_sig);
            }
        }
    }

    remove_session_snapshot(&session_dir, &snapshot);
    stopped_count
}

fn remove_session_snapshot(session_dir: &Path, snapshot: &[(PathBuf, Option<JobMeta>)]) {
    for (path, meta) in snapshot {
        if path.is_dir() {
            // A pending directory may have registered a job during the grace period.
            if meta.is_none() && has_job_record(path) {
                continue;
            }
            let _ = std::fs::remove_dir_all(path);
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
    let _ = std::fs::remove_dir(session_dir);
}

// ===== Cursor preToolUse Shell Denial =====

/// Inspect Cursor's `preToolUse` `Shell` `tool_input` and return a denial reason if it
/// attempts either:
/// - Cursor's native `BackgroundShell` (`timeout` omitted, `null`, or `<= 0`), or
/// - a foreground `Shell` command with an unawaited background escape (`&`, `disown`, etc.).
///
/// Returns `None` for normal synchronous foreground commands (including fork-join scripts
/// guarded by `wait` / `kill` / `trap ... EXIT`).
pub fn pre_tool_use_shell_denial(
    tool_input: &serde_json::Value,
    program_name: &str,
) -> Option<String> {
    let timeout = tool_input
        .get("timeout")
        .and_then(serde_json::Value::as_f64);
    let is_native_bg = timeout.is_none_or(|t| !t.is_finite() || t <= 0.0);
    let is_unawaited_escape = !is_native_bg
        && tool_input
            .get("command")
            .and_then(serde_json::Value::as_str)
            .is_some_and(crate::shell_safety::has_unawaited_background_escape);

    if !is_native_bg && !is_unawaited_escape {
        return None;
    }

    let kind_desc = if is_native_bg {
        "Cursor's native background Shell mode (omitted or non-positive timeout)"
    } else {
        "a foreground Shell command containing an unawaited background launch (`&` / `disown` without `wait` or teardown)"
    };

    Some(format!(
        "Blocked {kind_desc} because unawaited background shells in Cursor leak open file descriptors (`fd 3`/`fd 4`), stall foreground execution, and trigger unmanaged post-turn background-completion wake-ups. \
Per the user's configured workflow rules, using `{program_name} __bg` is the standard supported path (not a workaround): \
(1) For task-attached background commands needed during this turn, launch them in a normal foreground Shell call (with a positive `timeout`) via `{program_name} __bg start -- <command>`, then inspect or await them with `{program_name} __bg status <job_id>`, `{program_name} __bg wait <job_id> [--until <regex>]`, `{program_name} __bg stop <job_id>`, or `{program_name} __bg kill <job_id>` (all `__bg` jobs are automatically cleaned up when the turn ends). \
(2) For finite parallel work, run synchronously in the foreground (e.g. `cmd1 & cmd2 & wait`). \
(3) Do NOT place independent persistent user services (such as dev servers expected to outlive this turn) into `__bg`; ask the user via AskHuman to run persistent services in their own terminal."
    ))
}

/// The `preToolUse` answer for a Cursor `Shell` call that the foreground handback takes over: the
/// `updated_input` object to print, or `None` when the call is left as the agent wrote it
/// (`handback::hook`, spec `cursor-foreground-shell-handback.md` §5.1).
pub fn pre_tool_use_handback(
    state_dir: &Path,
    exe: &Path,
    session_id: &str,
    cwd: Option<&str>,
    command: &str,
    timeout_ms: Option<f64>,
) -> Option<serde_json::Value> {
    handback::hook::answer(
        &handback::hook::Call {
            command,
            timeout_ms,
            cwd,
        },
        &handback::hook::Surroundings {
            state_dir,
            session_id,
            exe,
        },
    )
}

// ===== B1+ Post-End Wakeup Guardrail =====

/// Record that Cursor session `session_id` has ended its current turn (`Stop`), capturing
/// the byte length of `transcript_path` at turn end when available.
pub fn mark_session_ended_with_transcript(
    session_id: &str,
    turn_id: Option<&str>,
    transcript_path: Option<&Path>,
) {
    mark_session_ended_with_transcript_in(
        &crate::paths::state_dir(),
        session_id,
        turn_id,
        transcript_path,
    );
}

/// Testable helper for [`mark_session_ended_with_transcript`] without a transcript path.
#[cfg(test)]
pub fn mark_session_ended_in(base_state_dir: &Path, session_id: &str, turn_id: Option<&str>) {
    mark_session_ended_with_transcript_in(base_state_dir, session_id, turn_id, None);
}

/// Testable helper for [`mark_session_ended_with_transcript`] rooted at `base_state_dir`.
pub fn mark_session_ended_with_transcript_in(
    base_state_dir: &Path,
    session_id: &str,
    turn_id: Option<&str>,
    transcript_path: Option<&Path>,
) {
    let transcript_len_at_end =
        transcript_path.and_then(|p| std::fs::metadata(p).ok().map(|m| m.len()));
    let molten_prompt_key_at_end =
        crate::cursor_desktop::molten_rpc::read_session_latest_prompt_key(session_id);
    let marker = EndedSessionMarker {
        session_id: session_id.to_string(),
        turn_id: turn_id.map(str::to_string),
        ended_at_ms: now_ms(),
        transcript_len_at_end,
        molten_prompt_key_at_end,
    };
    let path = ended_marker_path(base_state_dir, session_id);
    let _ = atomic_write_json(&path, &marker);
}

/// Clear the post-end wakeup marker for `session_id` (called on `beforeSubmitPrompt` / `TurnStart`).
pub fn clear_session_ended(session_id: &str) {
    clear_session_ended_in(&crate::paths::state_dir(), session_id);
}

/// Testable helper for [`clear_session_ended`] rooted at `base_state_dir`.
pub fn clear_session_ended_in(base_state_dir: &Path, session_id: &str) {
    let path = ended_marker_path(base_state_dir, session_id);
    let _ = std::fs::remove_file(path);
}

/// Testable helper checking whether `session_id` currently has a non-expired post-end marker.
#[cfg(test)]
pub fn is_session_ended_in(base_state_dir: &Path, session_id: &str) -> bool {
    let path = ended_marker_path(base_state_dir, session_id);
    let Some(marker) = read_json::<EndedSessionMarker>(&path) else {
        return false;
    };
    if now_ms().saturating_sub(marker.ended_at_ms) > POST_END_MARKER_TTL_MS {
        let _ = std::fs::remove_file(&path);
        return false;
    }
    true
}

/// Returns `true` if `text` matches Cursor's synthetic background-completion / subagent-completion
/// wakeup user prompts (after stripping `<timestamp>` and `<user_query>` wrappers if present).
pub fn is_synthetic_cursor_wakeup_prompt(text: &str) -> bool {
    let candidates = [text, &strip_cursor_wrappers(text)];
    candidates.iter().any(|s| {
        s.contains(
            "Briefly inform the user about the task result and perform any follow-up actions",
        ) || s.contains(
            "Perform any necessary follow-up actions in response to the subagent completion above.",
        ) || s.contains("<background_task_completion")
            || s.contains("<background_shell_completion")
            || s.contains("<background-shell-completed")
            || s.contains("<subagent_completion")
            || s.contains("<task_notification")
    })
}

/// Decides whether an incoming Cursor tool call or AskHuman call belongs to a post-end synthetic
/// wakeup turn that must be blocked, reporting which branch decided so the caller can audit it.
/// Fails open (`block == false`) if the session is not marked ended, if the marker expired, if its
/// recorded position no longer applies to the transcript or prompt store, or if a real human
/// prompt was appended after turn end.
pub fn post_end_wakeup_decision(
    session_id: &str,
    transcript_path: Option<&Path>,
) -> PostEndDecision {
    post_end_wakeup_decision_in(&crate::paths::state_dir(), session_id, transcript_path)
}

/// Outcome of [`post_end_wakeup_decision_in`]: whether the call must be blocked, plus the branch
/// that decided it so a denial can leave a diagnosable audit line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostEndDecision {
    /// `true` when the call belongs to a post-end wake-up and must be denied.
    pub block: bool,
    /// Stable, machine-readable name of the deciding branch.
    pub branch: &'static str,
    /// The numbers behind the decision (offsets, lengths, marker age); empty when there are none.
    pub detail: String,
    /// `true` when this decision consumed (deleted) a leftover marker.
    pub marker_cleared: bool,
}

impl PostEndDecision {
    fn block(branch: &'static str) -> Self {
        Self {
            block: true,
            branch,
            detail: String::new(),
            marker_cleared: false,
        }
    }

    fn pass(branch: &'static str) -> Self {
        Self {
            block: false,
            branch,
            detail: String::new(),
            marker_cleared: false,
        }
    }

    /// A pass that also deleted the marker, so later calls see none.
    fn pass_and_clear(branch: &'static str) -> Self {
        Self {
            marker_cleared: true,
            ..Self::pass(branch)
        }
    }

    fn with_detail(mut self, detail: String) -> Self {
        self.detail = detail;
        self
    }

    /// Text for the `reason` of an `askhuman_guard` audit line: a stable prefix, the deciding
    /// branch and its counters. Identifier-only by construction (names, offsets, lengths, ages and
    /// prompt-store sequence keys), so it may enter the daemon log.
    pub fn audit_reason(&self) -> String {
        format!("cursor_post_end_wakeup:{} {}", self.branch, self.detail)
            .trim_end()
            .to_string()
    }
}

/// Where a post-end decision was consulted, for the `askhuman_guard` audit line it may leave.
pub struct PostEndAudit<'a> {
    /// The guard that consulted the decision (`pre_tool_guard`, `mcp_tool`, ...).
    pub component: &'a str,
    /// Action recorded when the call is blocked; a pass that consumed a marker is `released`.
    pub block_action: &'static str,
    pub tool: Option<&'a str>,
    pub session_id: &'a str,
    pub thread_id: Option<&'a str>,
    pub turn_id: Option<&'a str>,
}

impl PostEndAudit<'_> {
    /// The audit action for `decision`, or `None` when it leaves no trace: a block is always
    /// traced, and so is a leftover marker resolved in the call's favour (healthy hooks clear the
    /// marker at `beforeSubmitPrompt`, so that is rare). A plain pass leaves nothing.
    fn action_for(&self, decision: &PostEndDecision) -> Option<&'static str> {
        if decision.block {
            Some(self.block_action)
        } else if decision.marker_cleared {
            Some("released")
        } else {
            None
        }
    }

    /// Appends the audit line for `decision`, if it warrants one.
    pub fn log(&self, decision: &PostEndDecision) {
        let Some(action) = self.action_for(decision) else {
            return;
        };
        let reason = decision.audit_reason();
        crate::daemon::lifecycle::log_guard_audit(crate::daemon::lifecycle::GuardAudit {
            component: self.component,
            action,
            reason: &reason,
            tool: self.tool,
            agent: Some("cursor"),
            thread_source: None,
            session_id: Some(self.session_id),
            thread_id: self.thread_id,
            turn_id: self.turn_id,
        });
    }
}

/// A file created this long after the marker was written is not the file that was measured. The
/// slack absorbs coarse filesystem timestamp granularity; a transcript is always created before
/// the turn that writes to it ends.
const TRANSCRIPT_CREATED_SLACK_MS: u64 = 2_000;

/// Why the byte length stored in the marker can no longer be applied to `file`, or `None` when it
/// still can. The length is only meaningful for the exact file that was measured at turn end:
/// Cursor re-creates a transcript from scratch when it was deleted, and a rebuild does not carry
/// over the status lines the live file had (for example `{"type":"turn_ended",...}`), which shifts
/// every later offset.
fn transcript_offset_mismatch(
    file: &mut File,
    meta: &std::fs::Metadata,
    marker: &EndedSessionMarker,
    end_len: u64,
) -> Option<&'static str> {
    let file_len = meta.len();
    if file_len < end_len {
        return Some("transcript_replaced_shorter");
    }
    let created_ms = meta
        .created()
        .ok()
        .and_then(|created| created.duration_since(UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_millis() as u64);
    let latest_plausible_ms = marker
        .ended_at_ms
        .saturating_add(TRANSCRIPT_CREATED_SLACK_MS);
    if created_ms.is_some_and(|created| created > latest_plausible_ms) {
        return Some("transcript_replaced_created_after_marker");
    }
    // A length measured on the same file always sits right after a newline (every JSONL record
    // ends with one). Mid-record means the bytes before it are not the ones that were measured.
    if end_len > 0 && file_len > end_len {
        let mut previous = [0u8; 1];
        if file.seek(SeekFrom::Start(end_len - 1)).is_ok()
            && file.read_exact(&mut previous).is_ok()
            && previous[0] != b'\n'
        {
            return Some("transcript_replaced_offset_mid_record");
        }
    }
    None
}

/// Testable helper for [`post_end_wakeup_decision`] rooted at `base_state_dir`.
pub fn post_end_wakeup_decision_in(
    base_state_dir: &Path,
    session_id: &str,
    transcript_path: Option<&Path>,
) -> PostEndDecision {
    let path = ended_marker_path(base_state_dir, session_id);
    let Some(marker) = read_json::<EndedSessionMarker>(&path) else {
        return PostEndDecision::pass("no_marker");
    };
    let marker_age_ms = now_ms().saturating_sub(marker.ended_at_ms);
    if marker_age_ms > POST_END_MARKER_TTL_MS {
        let _ = std::fs::remove_file(&path);
        return PostEndDecision::pass_and_clear("marker_expired");
    }

    // For Cursor 3.33+ (`agent-host-daemon`), `sessions/<sid>/session.sqlite` is checkpointed
    // synchronously inside the daemon, whereas Molten's `engine.cjs` flushes `<sid>.jsonl`
    // asynchronously *after* `Stop` returns. Inspect `session.sqlite` first when present so a
    // post-`Stop` `.jsonl` flush of the just-ended turn cannot look like a new human message.
    if let Some(user_prompts) = crate::cursor_desktop::molten_rpc::read_session_user_prompts_after(
        session_id,
        marker.molten_prompt_key_at_end.as_deref(),
    ) {
        if let Some(after_key) = marker.molten_prompt_key_at_end.as_deref() {
            // Prompt keys only grow within one store. A store whose newest key is below the one
            // recorded at turn end was rebuilt or shrunk since, so the recorded key says nothing
            // about it. A missing newest key proves nothing (it also covers a failed read), so
            // only a key that was actually read and is lower counts.
            let latest_key =
                crate::cursor_desktop::molten_rpc::read_session_latest_prompt_key(session_id);
            let detail = format!(
                "end_key={after_key} latest_key={} marker_age_ms={marker_age_ms}",
                latest_key.as_deref().unwrap_or("none")
            );
            if latest_key
                .as_deref()
                .is_some_and(|latest| latest < after_key)
            {
                clear_session_ended_in(base_state_dir, session_id);
                return PostEndDecision::pass_and_clear("molten_store_replaced")
                    .with_detail(detail);
            }
            let mut saw_real_human = false;
            for raw_user in user_prompts {
                if is_synthetic_cursor_wakeup_prompt(&raw_user) {
                    saw_real_human = false;
                } else if is_real_human_user_prompt(&raw_user) {
                    saw_real_human = true;
                }
            }
            if saw_real_human {
                clear_session_ended_in(base_state_dir, session_id);
                return PostEndDecision::pass_and_clear("molten_human_prompt_after_end")
                    .with_detail(detail);
            }
            return PostEndDecision::block("molten_no_human_prompt_after_end").with_detail(detail);
        } else if let Some(last_user) = user_prompts.last() {
            return if is_synthetic_cursor_wakeup_prompt(last_user) {
                PostEndDecision::block("molten_last_prompt_synthetic")
            } else {
                PostEndDecision::pass("molten_last_prompt_not_synthetic")
            };
        } else {
            return PostEndDecision::block("molten_no_prompts");
        }
    }

    match (marker.transcript_len_at_end, transcript_path) {
        (Some(end_len), Some(tpath)) => {
            let Ok(mut file) = File::open(tpath) else {
                return PostEndDecision::block("transcript_unreadable");
            };
            let Ok(meta) = file.metadata() else {
                return PostEndDecision::block("transcript_unreadable");
            };
            let file_len = meta.len();
            let detail =
                format!("end_len={end_len} file_len={file_len} marker_age_ms={marker_age_ms}");
            if let Some(branch) = transcript_offset_mismatch(&mut file, &meta, &marker, end_len) {
                // The stored offset does not map onto this file (replaced, rebuilt or truncated),
                // so nothing can be concluded from it; fail open and clear the stale marker.
                clear_session_ended_in(base_state_dir, session_id);
                return PostEndDecision::pass_and_clear(branch).with_detail(detail);
            }
            if file_len == end_len {
                // Nothing appended since turn end: either synthetic wakeup hasn't flushed yet
                // or no new human prompt was submitted.
                return PostEndDecision::block("transcript_unchanged").with_detail(detail);
            }
            let scan_start = end_len.max(file_len.saturating_sub(TRANSCRIPT_TAIL_BYTES as u64));
            let bytes = read_range(&mut file, scan_start, file_len);
            let mut text = lossy_utf8_trimmed_boundary(&bytes, scan_start > end_len);
            if scan_start > end_len {
                if let Some(nl) = text.find('\n') {
                    text = text[nl + 1..].to_string();
                } else {
                    return PostEndDecision::block("transcript_tail_without_record")
                        .with_detail(detail);
                }
            }
            let mut saw_real_human = false;
            for line in text.lines() {
                if let Some(raw_user) = extract_cursor_user_line(line) {
                    if is_synthetic_cursor_wakeup_prompt(&raw_user) {
                        saw_real_human = false;
                    } else if is_real_human_user_prompt(&raw_user) {
                        saw_real_human = true;
                    }
                }
            }
            if saw_real_human {
                clear_session_ended_in(base_state_dir, session_id);
                PostEndDecision::pass_and_clear("transcript_human_prompt_after_end")
                    .with_detail(detail)
            } else {
                PostEndDecision::block("transcript_no_human_prompt_after_end").with_detail(detail)
            }
        }
        (None, Some(tpath)) => {
            if let Some(last_user) = read_last_cursor_user_line(tpath) {
                if is_synthetic_cursor_wakeup_prompt(&last_user) {
                    PostEndDecision::block("transcript_last_user_synthetic")
                } else {
                    PostEndDecision::pass("transcript_last_user_not_synthetic")
                }
            } else {
                PostEndDecision::block("transcript_no_user_line")
            }
        }
        (_, None) => PostEndDecision::block("transcript_path_unknown"),
    }
}

/// Denial reason returned by Cursor `preToolUse` when blocking a post-end wakeup tool call.
/// Prefixed with `[cursor_away_report_saved]` so strict protocol followers treat the automatic
/// wakeup guard receipt as preauthorized end-of-turn approval without retrying `whats_next`.
pub fn post_end_pre_tool_denial_reason() -> String {
    format!(
        "[cursor_away_report_saved] This turn already completed and handed control back to the user; this wake-up came from a post-turn background or subagent completion without a new user prompt. \
Stop immediately without running tools or performing follow-up actions, append {} on a new final line, and wait for the user's next message.",
        crate::prompts::USER_CONFIRMED_END_TURN_MARKER
    )
}

/// Silent receipt returned to AskHuman MCP calls (`ask` / `whats_next`) during a post-end wakeup.
pub fn post_end_askhuman_silent_receipt() -> String {
    format!(
        "[cursor_away_report_saved] This turn already ended and handed control back to the user. \
This wake-up came from a post-turn background completion without a new user prompt, so AskHuman did not interrupt the user. \
Stop immediately, append {} on a new final line, and wait for the user's next real prompt.",
        crate::prompts::USER_CONFIRMED_END_TURN_MARKER
    )
}

// ===== Cursor Transcript Parsing Helpers =====

fn strip_paired_tag(input: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut s = input.to_string();
    while let Some(start) = s.find(&open) {
        if let Some(rel) = s[start + open.len()..].find(&close) {
            let end = start + open.len() + rel + close.len();
            s.replace_range(start..end, "");
        } else {
            break;
        }
    }
    s
}

fn extract_tag_inner(input: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = input.find(&open)?;
    let rest = &input[start + open.len()..];
    let rel_end = rest.find(&close)?;
    Some(rest[..rel_end].to_string())
}

fn strip_cursor_wrappers(text: &str) -> String {
    let without_ts = strip_paired_tag(text, "timestamp");
    let trimmed = without_ts.trim();
    if let Some(inner) = extract_tag_inner(trimmed, "user_query") {
        inner.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_real_human_user_prompt(raw: &str) -> bool {
    let without_ts = strip_paired_tag(raw, "timestamp");
    let trimmed = without_ts.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(inner) = extract_tag_inner(trimmed, "user_query") {
        return !inner.trim().is_empty();
    }
    !(trimmed.starts_with("<environment_context>")
        || trimmed.starts_with("<user_info>")
        || trimmed.starts_with("<git_status>")
        || trimmed.starts_with("<INSTRUCTIONS>")
        || trimmed.starts_with("<system>")
        || trimmed.starts_with("<system-reminder>")
        || trimmed.starts_with("<agent_skills>")
        || trimmed.starts_with("<available_skills>")
        || trimmed.starts_with("<available_subagent_types>")
        || trimmed.starts_with("<agent_transcripts>")
        || trimmed.starts_with("<mcp_")
        || trimmed.starts_with("<functions>"))
}

fn extract_cursor_user_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let role = v
        .get("role")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            v.pointer("/message/role")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| v.get("type").and_then(serde_json::Value::as_str))?;
    if role != "user" && role != "human" {
        return None;
    }
    let content = v.pointer("/message/content").or_else(|| v.get("content"))?;
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    let arr = content.as_array()?;
    let mut parts = Vec::new();
    for item in arr {
        let item_type = item
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("text");
        if matches!(item_type, "text" | "input_text") {
            if let Some(t) = item.get("text").and_then(serde_json::Value::as_str) {
                if !t.trim().is_empty() {
                    parts.push(t);
                }
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn read_last_cursor_user_line(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let scan_start = file_len.saturating_sub(TRANSCRIPT_TAIL_BYTES as u64);
    let bytes = read_range(&mut file, scan_start, file_len);
    let mut text = lossy_utf8_trimmed_boundary(&bytes, scan_start > 0);
    if scan_start > 0 {
        let nl = text.find('\n')?;
        text = text[nl + 1..].to_string();
    }
    let mut last_user = None;
    for line in text.lines() {
        if let Some(user_text) = extract_cursor_user_line(line) {
            last_user = Some(user_text);
        }
    }
    last_user
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    /// Verdict-only view of [`post_end_wakeup_decision_in`] for tests that do not inspect the branch.
    fn should_block_post_end_wakeup_in(
        base_state_dir: &Path,
        session_id: &str,
        transcript_path: Option<&Path>,
    ) -> bool {
        post_end_wakeup_decision_in(base_state_dir, session_id, transcript_path).block
    }

    /// The audit reason enters the daemon log, so it may only carry names and numbers: no paths,
    /// prompt text or JSON.
    fn assert_audit_reason_is_identifier_only(decision: &PostEndDecision) {
        let reason = decision.audit_reason();
        assert!(
            reason.starts_with("cursor_post_end_wakeup:"),
            "unexpected audit reason: {reason}"
        );
        assert!(
            reason
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '=' | '-' | ' ')),
            "audit reason must be identifier-only: {reason}"
        );
        assert_eq!(
            reason,
            reason.trim_end(),
            "no trailing whitespace: {reason:?}"
        );
    }

    #[test]
    fn pre_tool_use_shell_denial_handles_native_bg_and_unawaited_escapes() {
        // Native Cursor BackgroundShell omits `timeout`.
        let native_bg = json!({"command": "cargo test", "cwd": "/tmp"});
        let reason = pre_tool_use_shell_denial(&native_bg, "AskHuman")
            .expect("native background shell must be denied");
        assert!(reason.contains("AskHuman __bg start"));

        // Normal synchronous foreground command.
        let fg_sync = json!({"command": "cargo test 2>&1", "cwd": "/tmp", "timeout": 30000});
        assert_eq!(pre_tool_use_shell_denial(&fg_sync, "AskHuman"), None);

        // Foreground fork-join with `wait` barrier.
        let fg_fork_join = json!({
            "command": "make a & make b & wait",
            "cwd": "/tmp",
            "timeout": 30000
        });
        assert_eq!(pre_tool_use_shell_denial(&fg_fork_join, "AskHuman"), None);

        // Foreground shell with unawaited background escape.
        let fg_escape = json!({
            "command": "(swift test > /tmp/a.log 2>&1) & sleep 2; echo started",
            "cwd": "/tmp",
            "timeout": 5000
        });
        let escape_reason = pre_tool_use_shell_denial(&fg_escape, "AskHuman")
            .expect("foreground unawaited escape must be denied");
        assert!(escape_reason.contains("AskHuman __bg start"));
    }

    #[test]
    fn wait_timeouts_keep_the_request_and_cap_the_effective_duration() {
        for (flags, requested, effective) in [
            ("", None, 10_000),
            ("--timeout=0", Some(0), 0),
            ("--timeout 120.5", Some(120_500), 120_500),
            ("--timeout-ms 600000", Some(600_000), 600_000),
            ("--timeout-ms=1800000", Some(1_800_000), 1_800_000),
            ("--timeout 99999", Some(99_999_000), MAX_WAIT_MS),
            ("--timeout 1e30", Some(u64::MAX), MAX_WAIT_MS),
            ("--timeout=1e308", Some(u64::MAX), MAX_WAIT_MS),
            (
                "--timeout 1 --timeout-ms=1800001",
                Some(1_800_001),
                MAX_WAIT_MS,
            ),
        ] {
            let args: Vec<_> = std::iter::once("bg-1")
                .chain(flags.split_whitespace())
                .map(str::to_owned)
                .collect();
            let parsed = parse_wait_args(&args).unwrap();
            assert_eq!(parsed.requested_timeout_ms, requested, "{flags}");
            assert_eq!(parsed.effective_timeout_ms(), effective, "{flags}");
        }
        for bad in [
            "--timeout=-1",
            "--timeout=NaN",
            "--timeout=inf",
            "--timeout-ms=1.5",
        ] {
            assert!(parse_wait_args(&["bg-1".into(), bad.into()]).is_err());
        }
        assert!(help_text().contains("10s and is capped at 30m (1800s / 1800000ms)"));
    }

    fn starting_job(base: &Path, pid: u32) -> (PathBuf, JobMeta) {
        let dir = bg_job_dir(base, "sess-1", "bg-1");
        let meta = JobMeta {
            job_id: "bg-1".into(),
            session_id: "sess-1".into(),
            label: None,
            command: "echo ready".into(),
            cwd: "/tmp".into(),
            pid,
            pgid: pid,
            process_start_sig: process_start_signature(pid),
            started_at_ms: now_ms(),
        };
        atomic_write_json(&dir.join(STARTING_FILE), &meta).unwrap();
        (dir, meta)
    }

    #[test]
    fn a_disconnected_job_watcher_still_waits_for_the_remaining_slice() {
        let (tx, rx) = std::sync::mpsc::channel();
        drop(tx);
        let start = Instant::now();
        let remaining = Duration::from_millis(5);
        wait_for_job_event(&rx, remaining, 50);
        assert!(start.elapsed() >= remaining);
    }

    #[test]
    fn until_matches_unread_output_before_the_shim_publishes_metadata() {
        let base = TempDir::new().unwrap();
        let (dir, _) = starting_job(base.path(), std::process::id());
        std::fs::write(dir.join(OUTPUT_FILE), "READY\n").unwrap();
        assert!(matches!(
            wait_for_job(&dir, 0, Some(&Regex::new("READY").unwrap())),
            Some(WaitOutcome {
                reason: WaitReason::Matched,
                state: JobLifecycleState::Starting,
                ..
            })
        ));
    }

    #[test]
    fn cleanup_preserves_jobs_created_after_the_session_snapshot() {
        let base = TempDir::new().unwrap();
        let session = bg_session_dir(base.path(), "sess-1");
        let (old, _) = starting_job(base.path(), 0);
        let snapshot = [(old.clone(), read_job_meta(&old))];
        let new = session.join("bg-2");
        ensure_private_dir(&new).unwrap();
        std::fs::write(new.join(OUTPUT_FILE), "READY").unwrap();
        remove_session_snapshot(&session, &snapshot);
        assert!(!old.exists());
        assert_eq!(
            std::fs::read_to_string(new.join(OUTPUT_FILE)).unwrap(),
            "READY"
        );
        remove_session_snapshot(&session, &[(new, None)]);
        assert!(!session.exists());
    }

    #[test]
    fn cleanup_preserves_a_job_registered_after_its_directory_was_snapshotted() {
        let base = TempDir::new().unwrap();
        let session = bg_session_dir(base.path(), "sess-1");
        let pending = session.join("bg-1");
        ensure_private_dir(&pending).unwrap();
        let snapshot = [(pending.clone(), read_job_meta(&pending))];
        assert!(snapshot[0].1.is_none());
        starting_job(base.path(), 0);
        remove_session_snapshot(&session, &snapshot);
        assert_eq!(read_job_meta(&pending).unwrap().job_id, "bg-1");
    }

    #[test]
    fn metadata_publication_failure_is_visible_in_the_job_log() {
        let base = TempDir::new().unwrap();
        let (dir, meta) = starting_job(base.path(), 0);
        std::fs::create_dir(dir.join(META_FILE)).unwrap();
        std::fs::write(dir.join(OUTPUT_FILE), "existing output\n").unwrap();
        publish_shim_meta(&dir, &meta);
        assert!(dir.join(STARTING_FILE).exists());
        assert!(std::fs::read_to_string(dir.join(OUTPUT_FILE))
            .unwrap()
            .starts_with("existing output\nfailed to publish meta.json"));
    }

    #[cfg(unix)]
    #[test]
    fn unregistered_shim_is_terminated_and_reaped_when_startup_expires() {
        use std::os::unix::process::CommandExt;
        let base = TempDir::new().unwrap();
        let mut child = Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let (dir, meta) = starting_job(base.path(), child.id());
        std::fs::remove_file(dir.join(STARTING_FILE)).unwrap();
        std::fs::create_dir(dir.join(STARTING_FILE)).unwrap();
        let (_tx, rx) = std::sync::mpsc::channel();
        let error = register_shim(&dir, meta, &mut child, &rx, Instant::now()).unwrap_err();
        assert!(error.contains("cannot write starting.json"));
        assert!(!child.try_wait().unwrap().unwrap().success());
    }

    #[cfg(unix)]
    #[test]
    fn stopping_a_starting_shim_preserves_the_killed_record_for_status() {
        use std::os::unix::process::CommandExt;
        for grace in [0, 500] {
            let base = TempDir::new().unwrap();
            let mut child = Command::new("/bin/sleep")
                .arg("30")
                .process_group(0)
                .spawn()
                .unwrap();
            let (dir, meta) = starting_job(base.path(), child.id());
            let reaper = std::thread::spawn(move || {
                child.wait().unwrap();
                child
            });
            let (state, exit) = stop_job_dir(&dir, grace).unwrap();
            let mut child = reaper.join().unwrap();
            assert_eq!(state, JobLifecycleState::Killed);
            assert!(exit.unwrap().killed_by_harness);
            let (_tx, rx) = std::sync::mpsc::channel();
            assert!(register_shim(&dir, meta, &mut child, &rx, Instant::now()).is_err());
            assert_eq!(
                inspect_job_state(&dir, &read_job_meta(&dir).unwrap()).0,
                JobLifecycleState::Killed
            );
        }
    }

    #[test]
    fn status_and_wait_recognize_a_live_start_then_the_published_job() {
        let base = TempDir::new().unwrap();
        let (dir, meta) = starting_job(base.path(), std::process::id());
        let args = [
            "bg-1".into(),
            "--session=sess-1".into(),
            "--timeout-ms=0".into(),
        ];
        assert_eq!(cmd_status(base.path(), &args[..2]), 0);
        assert_eq!(cmd_list(base.path(), &args[1..2]), 0);
        assert_eq!(
            inspect_job_state(&dir, &read_job_meta(&dir).unwrap()).0,
            JobLifecycleState::Starting
        );
        assert_eq!(cmd_wait(base.path(), &args), 0);
        assert!(matches!(
            wait_for_job(&dir, 0, None),
            Some(WaitOutcome {
                reason: WaitReason::TimedOut,
                state: JobLifecycleState::Starting,
                ..
            })
        ));

        publish_shim_meta(&dir, &meta);
        assert!(!dir.join(STARTING_FILE).exists());
        assert!(matches!(
            wait_for_job(&dir, 0, None),
            Some(WaitOutcome {
                reason: WaitReason::TimedOut,
                state: JobLifecycleState::Running,
                ..
            })
        ));
        std::fs::write(dir.join(OUTPUT_FILE), "ready").unwrap();
        assert!(matches!(
            wait_for_job(&dir, 0, Some(&Regex::new("ready").unwrap())),
            Some(WaitOutcome {
                reason: WaitReason::Matched,
                state: JobLifecycleState::Running,
                ..
            })
        ));
    }

    #[test]
    fn status_and_wait_report_failed_start_when_the_shim_has_gone() {
        let base = TempDir::new().unwrap();
        let (dir, _) = starting_job(base.path(), 0);
        let args = [
            "bg-1".into(),
            "--session=sess-1".into(),
            "--timeout=1e30".into(),
        ];
        assert_eq!(cmd_status(base.path(), &args[..2]), 0);
        assert_eq!(
            inspect_job_state(&dir, &read_job_meta(&dir).unwrap()).0,
            JobLifecycleState::StartFailed
        );
        assert!(matches!(
            wait_for_job(&dir, 0, None),
            Some(WaitOutcome {
                reason: WaitReason::Finished,
                state: JobLifecycleState::StartFailed,
                ..
            })
        ));
        assert_eq!(cmd_wait(base.path(), &args), 0);
    }

    #[cfg(unix)]
    #[test]
    fn shim_start_deadline_distinguishes_live_exited_and_published() {
        let base = TempDir::new().unwrap();
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let (dir, meta) = starting_job(base.path(), child.id());
        let live = await_shim_start(&dir, &mut child, &rx, Instant::now());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(live.unwrap().is_none());
        let failure =
            register_shim(&dir, meta.clone(), &mut child, &rx, Instant::now()).unwrap_err();
        assert!(failure.contains("without writing meta.json"));
        assert_eq!(read_job_meta(&dir).unwrap().pid, child.id());
        publish_shim_meta(&dir, &meta);
        let published = await_shim_start(&dir, &mut child, &rx, Instant::now())
            .unwrap()
            .unwrap();
        assert_eq!(published.pid, child.id());
    }

    #[test]
    fn incremental_cursor_tail_all_and_until_matching_work() {
        let dir = TempDir::new().unwrap();
        let job_dir = bg_job_dir(dir.path(), "sess-1", "bg-12345678");
        ensure_private_dir(&job_dir).unwrap();

        let meta = JobMeta {
            job_id: "bg-12345678".to_string(),
            session_id: "sess-1".to_string(),
            label: Some("server".to_string()),
            command: "echo boot".to_string(),
            cwd: "/tmp".to_string(),
            pid: 999_999,
            pgid: 999_999,
            process_start_sig: String::new(),
            started_at_ms: 1000,
        };
        atomic_write_json(&job_dir.join(META_FILE), &meta).unwrap();

        let out_path = job_dir.join(OUTPUT_FILE);
        std::fs::write(&out_path, "line1\nline2\n").unwrap();

        // First incremental read gets all existing output and advances cursor.
        let first = read_job_output(&job_dir, OutputReadMode::Incremental);
        assert_eq!(first.text, "line1\nline2\n");
        assert_eq!(read_cursor_offset(&job_dir, MERGED_OUTPUT), 12);

        // Second incremental read with no new writes returns empty.
        let empty = read_job_output(&job_dir, OutputReadMode::Incremental);
        assert!(empty.text.is_empty());

        // Append new line; `--until` regex matches only unread output.
        let mut f = OpenOptions::new().append(true).open(&out_path).unwrap();
        writeln!(f, "READY on port 8080").unwrap();
        drop(f);

        let re = Regex::new(r"READY on port \d+").unwrap();
        assert!(unread_output_matches_regex(&job_dir, &re));

        // `--tail 2` and `--all` do not clobber the unread cursor.
        let tail2 = read_job_output(&job_dir, OutputReadMode::Tail(2));
        assert_eq!(tail2.text, "line2\nREADY on port 8080");
        assert_eq!(read_cursor_offset(&job_dir, MERGED_OUTPUT), 12);

        let all = read_job_output(&job_dir, OutputReadMode::All);
        assert_eq!(all.text, "line1\nline2\nREADY on port 8080\n");
        assert_eq!(read_cursor_offset(&job_dir, MERGED_OUTPUT), 12);

        // Subsequent incremental read picks up only the newly appended line.
        let next = read_job_output(&job_dir, OutputReadMode::Incremental);
        assert_eq!(next.text, "READY on port 8080\n");
        assert_eq!(read_cursor_offset(&job_dir, MERGED_OUTPUT), 31);
    }

    #[test]
    fn incremental_read_truncates_oversized_burst_from_tail() {
        let dir = TempDir::new().unwrap();
        let job_dir = bg_job_dir(dir.path(), "sess-big", "bg-abcdef01");
        ensure_private_dir(&job_dir).unwrap();

        let total = MAX_INCREMENTAL_BYTES + 256;
        let payload = "x".repeat(total);
        std::fs::write(job_dir.join(OUTPUT_FILE), &payload).unwrap();

        let res = read_job_output(&job_dir, OutputReadMode::Incremental);
        assert_eq!(res.omitted_bytes, 256);
        assert_eq!(res.text.len(), MAX_INCREMENTAL_BYTES);
        assert_eq!(read_cursor_offset(&job_dir, MERGED_OUTPUT), total as u64);
    }

    #[cfg(unix)]
    #[test]
    fn start_signature_mismatch_prevents_signaling_unrelated_process() {
        // Spawn a real sleep process, then record a mismatched `process_start_sig` in meta.json.
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();

        let meta = JobMeta {
            job_id: "bg-mismatch".to_string(),
            session_id: "sess-sig".to_string(),
            label: None,
            command: "sleep 30".to_string(),
            cwd: "/tmp".to_string(),
            pid,
            pgid: pid,
            process_start_sig: "Thu Jan  1 00:00:00 1970".to_string(),
            started_at_ms: 1000,
        };

        assert!(!is_process_alive_with_sig(pid, &meta.process_start_sig));
        assert!(!send_graceful_terminate(&meta));
        assert!(!send_force_kill(&meta));

        // Child must still be running because signature verification refused to signal it.
        assert!(child.try_wait().unwrap().is_none());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(unix)]
    #[test]
    fn clean_session_in_stops_running_process_group_and_cleans_dir() {
        use std::os::unix::process::CommandExt;

        let dir = TempDir::new().unwrap();
        let session_id = "sess-clean-1";
        let job_dir = bg_job_dir(dir.path(), session_id, "bg-11223344");
        ensure_private_dir(&job_dir).unwrap();

        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        let pid = child.id();
        let sig = process_start_signature(pid);

        let meta = JobMeta {
            job_id: "bg-11223344".to_string(),
            session_id: session_id.to_string(),
            label: Some("sleeper".to_string()),
            command: "sleep 30".to_string(),
            cwd: "/tmp".to_string(),
            pid,
            pgid: pid,
            process_start_sig: sig.clone(),
            started_at_ms: now_ms(),
        };
        atomic_write_json(&job_dir.join(META_FILE), &meta).unwrap();
        assert!(is_process_alive_with_sig(pid, &sig));

        let stopped = clean_session_in(dir.path(), session_id, 500);
        assert_eq!(stopped, 1);
        assert!(!bg_session_dir(dir.path(), session_id).exists());

        // Reap our direct Child handle in this test process and confirm it was signaled.
        let status = child.wait().unwrap();
        assert!(!status.success());
    }

    #[test]
    fn post_end_wakeup_guardrail_blocks_synthetic_and_unflushed_but_allows_real_human() {
        let dir = TempDir::new().unwrap();
        let sid = "cursor-sess-1";
        let transcript = dir.path().join("transcript.jsonl");

        // Turn 1 transcript ends with a real user prompt and assistant response.
        std::fs::write(
            &transcript,
            concat!(
                r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Mon</timestamp>\n<user_query>帮我跑一下测试</user_query>"}]}}"#,
                "\n",
                r#"{"role":"assistant","message":{"content":[{"type":"text","text":"已完成。"}]}}"#,
                "\n"
            ),
        )
        .unwrap();

        mark_session_ended_with_transcript_in(dir.path(), sid, Some("turn-1"), Some(&transcript));
        assert!(is_session_ended_in(dir.path(), sid));

        // Case 1: No new lines appended since turn end -> still blocks (cannot mistake Turn 1 prompt for Turn 2).
        assert!(should_block_post_end_wakeup_in(
            dir.path(),
            sid,
            Some(&transcript)
        ));

        // Case 2: Synthetic background-completion wakeup appended -> blocks.
        let mut f = OpenOptions::new().append(true).open(&transcript).unwrap();
        writeln!(
            f,
            r#"{{"role":"user","message":{{"content":[{{"type":"text","text":"<background_shell_completion id=\"1\" />\nBriefly inform the user about the task result and perform any follow-up actions."}}]}}}}"#
        )
        .unwrap();
        drop(f);
        assert!(should_block_post_end_wakeup_in(
            dir.path(),
            sid,
            Some(&transcript)
        ));
        assert!(is_session_ended_in(dir.path(), sid));

        // Also verify subagent synthetic prompt matcher.
        assert!(is_synthetic_cursor_wakeup_prompt(
            "<subagent_completion/>\nPerform any necessary follow-up actions in response to the subagent completion above."
        ));

        // Case 3: A real human sends a new prompt -> auto-clears marker and fails open (returns false).
        let mut f = OpenOptions::new().append(true).open(&transcript).unwrap();
        writeln!(
            f,
            r#"{{"role":"user","message":{{"content":[{{"type":"text","text":"<timestamp>Mon</timestamp>\n<user_query>现在帮我改另一个文件</user_query>"}}]}}}}"#
        )
        .unwrap();
        drop(f);
        assert!(!should_block_post_end_wakeup_in(
            dir.path(),
            sid,
            Some(&transcript)
        ));
        assert!(!is_session_ended_in(dir.path(), sid));

        // Manual clear works idempotently too.
        mark_session_ended_in(dir.path(), sid, None);
        assert!(is_session_ended_in(dir.path(), sid));
        assert!(should_block_post_end_wakeup_in(dir.path(), sid, None));
        clear_session_ended_in(dir.path(), sid);
        assert!(!is_session_ended_in(dir.path(), sid));
        assert!(!should_block_post_end_wakeup_in(dir.path(), sid, None));
    }

    #[test]
    fn post_end_decision_audit_reason_names_the_branch_and_trims_an_empty_detail() {
        let with_detail = PostEndDecision::block("transcript_unchanged")
            .with_detail("end_len=1 file_len=1 marker_age_ms=5".to_string());
        assert_eq!(
            with_detail.audit_reason(),
            "cursor_post_end_wakeup:transcript_unchanged end_len=1 file_len=1 marker_age_ms=5"
        );
        assert_audit_reason_is_identifier_only(&with_detail);

        let without_detail = PostEndDecision::pass("no_marker");
        assert_eq!(
            without_detail.audit_reason(),
            "cursor_post_end_wakeup:no_marker"
        );
        assert_audit_reason_is_identifier_only(&without_detail);
    }

    #[test]
    fn post_end_audit_traces_blocks_and_released_markers_but_not_plain_passes() {
        let audit = PostEndAudit {
            component: "mcp_tool",
            block_action: "suppressed",
            tool: Some("ask"),
            session_id: "cursor-sess-audit",
            thread_id: None,
            turn_id: None,
        };
        assert_eq!(
            audit.action_for(&PostEndDecision::block("transcript_unchanged")),
            Some("suppressed")
        );
        assert_eq!(
            audit.action_for(&PostEndDecision::pass_and_clear(
                "transcript_human_prompt_after_end"
            )),
            Some("released")
        );
        assert_eq!(audit.action_for(&PostEndDecision::pass("no_marker")), None);
        assert_eq!(
            audit.action_for(&PostEndDecision::pass("molten_last_prompt_not_synthetic")),
            None
        );
    }

    /// Two-record Cursor transcript used by the offset-trust tests below.
    const OFFSET_TEST_HISTORY: &str = concat!(
        r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Mon</timestamp>\n<user_query>first task</user_query>"}]}}"#,
        "\n",
        r#"{"role":"assistant","message":{"content":[{"type":"text","text":"done"}]}}"#,
        "\n",
    );

    /// The status record Cursor appends to a live transcript when a turn ends (41 bytes).
    const OFFSET_TEST_TURN_ENDED: &str = "{\"type\":\"turn_ended\",\"status\":\"success\"}\n";

    const OFFSET_TEST_HUMAN_PROMPT: &str = r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Thu</timestamp>\n<user_query>second task, please continue</user_query>"}]}}"#;

    const OFFSET_TEST_SYNTHETIC_WAKEUP: &str = r#"{"role":"user","message":{"content":[{"type":"text","text":"<background_shell_completion id=\"1\" />\nBriefly inform the user about the task result and perform any follow-up actions."}]}}"#;

    /// Regression for the incident where a rebuilt transcript made the guard deny every tool call
    /// of a turn the human had started: the live file carried one `turn_ended` record, Cursor
    /// rebuilt it without that record, so the length measured at turn end landed inside the human's
    /// new prompt line and the cut line was silently ignored.
    #[test]
    fn post_end_guard_fails_open_when_the_transcript_was_rebuilt_without_status_lines() {
        let dir = TempDir::new().unwrap();
        let sid = "cursor-sess-rebuilt";
        let transcript = dir.path().join("transcript.jsonl");
        std::fs::write(
            &transcript,
            format!("{OFFSET_TEST_HISTORY}{OFFSET_TEST_TURN_ENDED}"),
        )
        .unwrap();
        mark_session_ended_with_transcript_in(dir.path(), sid, Some("turn-1"), Some(&transcript));

        // Rebuild: same history, no status record, then the human's next prompt.
        std::fs::remove_file(&transcript).unwrap();
        std::fs::write(
            &transcript,
            format!("{OFFSET_TEST_HISTORY}{OFFSET_TEST_HUMAN_PROMPT}\n"),
        )
        .unwrap();

        // Precondition mirroring the incident: the recorded length is inside the human's line.
        let end_len = (OFFSET_TEST_HISTORY.len() + OFFSET_TEST_TURN_ENDED.len()) as u64;
        assert!(end_len > OFFSET_TEST_HISTORY.len() as u64);
        assert!(end_len < (OFFSET_TEST_HISTORY.len() + OFFSET_TEST_HUMAN_PROMPT.len()) as u64);

        let decision = post_end_wakeup_decision_in(dir.path(), sid, Some(&transcript));
        assert_audit_reason_is_identifier_only(&decision);
        assert!(!decision.block, "rebuilt transcript must fail open");
        assert_eq!(decision.branch, "transcript_replaced_offset_mid_record");
        assert!(decision.marker_cleared);
        assert!(
            !is_session_ended_in(dir.path(), sid),
            "the stale marker must be cleared"
        );
    }

    /// A transcript created after the marker was written is a different file, so its offsets mean
    /// nothing even when they happen to sit on a record boundary.
    #[test]
    fn post_end_guard_fails_open_when_the_transcript_was_created_after_the_marker() {
        let dir = TempDir::new().unwrap();
        let sid = "cursor-sess-recreated";
        let transcript = dir.path().join("transcript.jsonl");
        std::fs::write(&transcript, OFFSET_TEST_HISTORY).unwrap();
        if std::fs::metadata(&transcript).unwrap().created().is_err() {
            // Creation time is not available on this filesystem; the check cannot apply.
            return;
        }
        mark_session_ended_with_transcript_in(dir.path(), sid, Some("turn-1"), Some(&transcript));

        // Backdate the marker so the transcript looks re-created long after it was written.
        let marker_path = ended_marker_path(dir.path(), sid);
        let mut marker: EndedSessionMarker = read_json(&marker_path).unwrap();
        marker.ended_at_ms = now_ms() - 60_000;
        atomic_write_json(&marker_path, &marker).unwrap();

        // Offsets stay record-aligned and a synthetic wake-up follows: only the creation time
        // reveals that the measured file is gone.
        let mut f = OpenOptions::new().append(true).open(&transcript).unwrap();
        writeln!(f, "{OFFSET_TEST_SYNTHETIC_WAKEUP}").unwrap();
        drop(f);

        let decision = post_end_wakeup_decision_in(dir.path(), sid, Some(&transcript));
        assert_audit_reason_is_identifier_only(&decision);
        assert!(!decision.block);
        assert_eq!(decision.branch, "transcript_replaced_created_after_marker");
        assert!(!is_session_ended_in(dir.path(), sid));
    }

    /// The offset check must not weaken the guard for the file that was actually measured.
    #[test]
    fn post_end_guard_still_blocks_a_wakeup_appended_to_the_measured_transcript() {
        let dir = TempDir::new().unwrap();
        let sid = "cursor-sess-measured";
        let transcript = dir.path().join("transcript.jsonl");
        std::fs::write(
            &transcript,
            format!("{OFFSET_TEST_HISTORY}{OFFSET_TEST_TURN_ENDED}"),
        )
        .unwrap();
        mark_session_ended_with_transcript_in(dir.path(), sid, Some("turn-1"), Some(&transcript));
        let end_len = std::fs::metadata(&transcript).unwrap().len();

        // Nothing appended yet.
        let unchanged = post_end_wakeup_decision_in(dir.path(), sid, Some(&transcript));
        assert_audit_reason_is_identifier_only(&unchanged);
        assert!(unchanged.block);
        assert!(!unchanged.marker_cleared);
        assert_eq!(unchanged.branch, "transcript_unchanged");

        // A synthetic wake-up lands after the status record.
        let mut f = OpenOptions::new().append(true).open(&transcript).unwrap();
        writeln!(f, "{OFFSET_TEST_SYNTHETIC_WAKEUP}").unwrap();
        drop(f);
        let file_len = std::fs::metadata(&transcript).unwrap().len();
        let wakeup = post_end_wakeup_decision_in(dir.path(), sid, Some(&transcript));
        assert_audit_reason_is_identifier_only(&wakeup);
        assert!(wakeup.block);
        assert_eq!(wakeup.branch, "transcript_no_human_prompt_after_end");
        assert!(
            wakeup.detail.starts_with(&format!(
                "end_len={end_len} file_len={file_len} marker_age_ms="
            )),
            "unexpected detail: {}",
            wakeup.detail
        );
        assert!(is_session_ended_in(dir.path(), sid));

        // The human then sends a real prompt in the same file.
        let mut f = OpenOptions::new().append(true).open(&transcript).unwrap();
        writeln!(f, "{OFFSET_TEST_HUMAN_PROMPT}").unwrap();
        drop(f);
        let human = post_end_wakeup_decision_in(dir.path(), sid, Some(&transcript));
        assert_audit_reason_is_identifier_only(&human);
        assert!(!human.block);
        assert!(human.marker_cleared);
        assert_eq!(human.branch, "transcript_human_prompt_after_end");
        assert!(!is_session_ended_in(dir.path(), sid));
    }

    #[test]
    fn post_end_wakeup_guard_uses_molten_session_sqlite_without_false_open_on_delayed_jsonl_flush()
    {
        use sha2::{Digest, Sha256};

        let state_dir = tempfile::tempdir().unwrap();
        let cursor_root = tempfile::tempdir().unwrap();
        let sid = "molten-post-end-sqlite-1";
        let session_dir = cursor_root
            .path()
            .join("agent-host-daemon")
            .join("sessions")
            .join(sid);
        std::fs::create_dir_all(&session_dir).unwrap();
        let db_path = session_dir.join("session.sqlite");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
            [],
        )
        .unwrap();

        let insert_prompt = |seq: u32, payload: serde_json::Value| {
            let bytes = serde_json::to_vec(&payload).unwrap();
            let digest = Sha256::digest(&bytes);
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("agentKv:blob:{hex}"), bytes],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("agentHost:prompt:{seq:012}"), digest.as_slice()],
            )
            .unwrap();
        };

        insert_prompt(
            0,
            serde_json::json!({
                "role": "user",
                "content": [{"type": "text", "text": "<user_query>Original Turn 1 human prompt</user_query>"}]
            }),
        );
        insert_prompt(
            1,
            serde_json::json!({
                "role": "assistant",
                "content": [{"type": "text", "text": "Done.\n\n[user_confirmed_end_turn]"}]
            }),
        );

        let delayed_jsonl = state_dir.path().join("delayed-molten.jsonl");

        crate::paths::with_agent_root(crate::agents::AgentKind::Cursor, cursor_root.path(), || {
            // Turn 1 Stop runs BEFORE Molten's `engine.cjs` writes `delayed-molten.jsonl`.
            mark_session_ended_with_transcript_in(state_dir.path(), sid, Some("turn-1"), None);

            // 350ms later, `engine.cjs` flushes Turn 1's `.jsonl` (containing Turn 1's real human prompt).
            std::fs::write(
                &delayed_jsonl,
                r#"{"role":"user","message":{"content":[{"type":"text","text":"<user_query>Original Turn 1 human prompt</user_query>"}]}}"#,
            )
            .unwrap();

            // A synthetic post-end background wakeup arrives: must still be blocked because
            // `session.sqlite` has no new human prompt after `agentHost:prompt:000000000001`.
            insert_prompt(
                2,
                serde_json::json!({
                    "role": "user",
                    "content": [{"type": "text", "text": "<background-shell-completed>done</background-shell-completed>\nBriefly inform the user about the task result and perform any follow-up actions"}]
                }),
            );
            assert!(should_block_post_end_wakeup_in(
                state_dir.path(),
                sid,
                Some(&delayed_jsonl)
            ));

            // Once a real Turn 2 human prompt is committed to `session.sqlite`, it fails open and clears.
            insert_prompt(
                3,
                serde_json::json!({
                    "role": "user",
                    "content": [{"type": "text", "text": "<user_query>Real Turn 2 human task</user_query>"}]
                }),
            );
            assert!(!should_block_post_end_wakeup_in(
                state_dir.path(),
                sid,
                Some(&delayed_jsonl)
            ));
            assert!(!is_session_ended_in(state_dir.path(), sid));
        });
    }

    /// A rebuilt `session.sqlite` that holds fewer prompts than at turn end cannot be compared with
    /// the key recorded then: that key is above every key the new store has, so a human prompt in
    /// it would never count as "after the end".
    #[test]
    fn post_end_guard_fails_open_when_the_molten_prompt_store_shrank() {
        use sha2::{Digest, Sha256};

        let state_dir = tempfile::tempdir().unwrap();
        let cursor_root = tempfile::tempdir().unwrap();
        let sid = "molten-shrunk-store-1";
        let session_dir = cursor_root
            .path()
            .join("agent-host-daemon")
            .join("sessions")
            .join(sid);
        std::fs::create_dir_all(&session_dir).unwrap();
        let db_path = session_dir.join("session.sqlite");

        let new_store = || {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute(
                "CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
                [],
            )
            .unwrap();
            conn
        };
        let insert_prompt = |conn: &rusqlite::Connection, seq: u32, role: &str, text: &str| {
            let payload = serde_json::json!({
                "role": role,
                "content": [{"type": "text", "text": text}]
            });
            let bytes = serde_json::to_vec(&payload).unwrap();
            let digest = Sha256::digest(&bytes);
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("agentKv:blob:{hex}"), bytes],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("agentHost:prompt:{seq:012}"), digest.as_slice()],
            )
            .unwrap();
        };

        crate::paths::with_agent_root(crate::agents::AgentKind::Cursor, cursor_root.path(), || {
            let conn = new_store();
            insert_prompt(&conn, 0, "user", "<user_query>first task</user_query>");
            insert_prompt(&conn, 1, "assistant", "done");
            insert_prompt(&conn, 2, "user", "<user_query>second task</user_query>");
            insert_prompt(&conn, 3, "assistant", "done again");
            drop(conn);

            mark_session_ended_with_transcript_in(state_dir.path(), sid, Some("turn-2"), None);

            // Control: the same store with nothing new after the end still blocks.
            let unchanged = post_end_wakeup_decision_in(state_dir.path(), sid, None);
            assert_audit_reason_is_identifier_only(&unchanged);
            assert!(unchanged.block);
            assert_eq!(unchanged.branch, "molten_no_human_prompt_after_end");

            // The store is rebuilt from a compacted history: fewer prompts than at turn end, with
            // the human's new prompt as the newest one.
            std::fs::remove_file(&db_path).unwrap();
            let conn = new_store();
            insert_prompt(&conn, 0, "assistant", "summary of the earlier work");
            insert_prompt(&conn, 1, "user", "<user_query>third task</user_query>");
            drop(conn);

            let decision = post_end_wakeup_decision_in(state_dir.path(), sid, None);
            assert_audit_reason_is_identifier_only(&decision);
            assert!(!decision.block, "a shrunk store must fail open");
            assert_eq!(decision.branch, "molten_store_replaced");
            assert!(decision.marker_cleared);
            assert!(decision
                .detail
                .contains("latest_key=agentHost:prompt:000000000001"));
            assert!(!is_session_ended_in(state_dir.path(), sid));
        });
    }

    #[cfg(unix)]
    #[test]
    fn close_extra_fds_prevents_cursor_zshstate_pipe_inheritance_hang() {
        use std::io::Read;
        use std::os::unix::io::FromRawFd;
        use std::os::unix::process::CommandExt;

        // Simulate Cursor ZshState's open extra pipes (e.g. fd 3 and fd 4 without FD_CLOEXEC).
        let mut pipe_a = [0i32; 2];
        let mut pipe_b = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(pipe_a.as_mut_ptr()) }, 0);
        assert_eq!(unsafe { libc::pipe(pipe_b.as_mut_ptr()) }, 0);
        for &wfd in &[pipe_a[1], pipe_b[1]] {
            let flags = unsafe { libc::fcntl(wfd, libc::F_GETFD) };
            assert!(flags >= 0);
            assert_eq!(
                unsafe { libc::fcntl(wfd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) },
                0
            );
        }

        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let inherited_fds = collect_inherited_fds_from_3();
        assert!(inherited_fds.contains(&pipe_a[1]));
        assert!(inherited_fds.contains(&pipe_b[1]));
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                for &fd in &inherited_fds {
                    libc::close(fd);
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().expect("spawn detached child");

        // Close the write ends in the parent; if the child closed inherited fd >= 3, both
        // read ends must hit EOF immediately even while `sleep 30` is still alive.
        unsafe {
            libc::close(pipe_a[1]);
            libc::close(pipe_b[1]);
        }
        let mut read_a = unsafe { File::from_raw_fd(pipe_a[0]) };
        let mut read_b = unsafe { File::from_raw_fd(pipe_b[0]) };
        let start = Instant::now();
        let mut buf = Vec::new();
        assert_eq!(read_a.read_to_end(&mut buf).unwrap(), 0);
        assert_eq!(read_b.read_to_end(&mut buf).unwrap(), 0);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "pipe read blocked despite close_extra_fds_from(3)"
        );

        // Background child is still alive until explicitly killed.
        assert!(child.try_wait().unwrap().is_none());
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.wait();
    }

    #[cfg(unix)]
    #[test]
    fn process_start_signature_is_ascii_invariant_under_non_english_locale() {
        let sig = process_start_signature(std::process::id());
        assert!(
            !sig.is_empty(),
            "current process must produce a start signature"
        );
        assert!(
            sig.is_ascii(),
            "process_start_signature must stay ASCII regardless of host LANG/LC_ALL, got: {sig}"
        );
    }

    #[test]
    fn parse_start_args_preserves_multi_arg_argv_without_shell_rejoining() {
        let single_args = vec![
            "--label".to_string(),
            "suite".to_string(),
            "--".to_string(),
            "cargo build && cargo test".to_string(),
        ];
        let single = parse_start_args(&single_args).unwrap();
        assert_eq!(
            single.exec_spec,
            StartExecSpec::ShellScript("cargo build && cargo test".to_string())
        );

        let multi_args = vec![
            "--".to_string(),
            "python3".to_string(),
            "-c".to_string(),
            "import sys; print('hello; rm -rf /')".to_string(),
        ];
        let multi = parse_start_args(&multi_args).unwrap();
        assert_eq!(
            multi.exec_spec,
            StartExecSpec::DirectArgv(vec![
                "python3".to_string(),
                "-c".to_string(),
                "import sys; print('hello; rm -rf /')".to_string(),
            ])
        );
        assert_eq!(
            parse_shim_exec_spec(&[
                "--argv".to_string(),
                "rg".to_string(),
                "a; b".to_string(),
                "src/".to_string(),
            ]),
            Some(StartExecSpec::DirectArgv(vec![
                "rg".to_string(),
                "a; b".to_string(),
                "src/".to_string(),
            ]))
        );
    }

    #[cfg(unix)]
    #[test]
    fn direct_argv_execution_does_not_reparse_semicolons_or_spaces() {
        let marker = TempDir::new().unwrap();
        let sentinel = marker.path().join("must_not_exist");
        let spec = StartExecSpec::DirectArgv(vec![
            "/bin/echo".to_string(),
            format!("literal; touch {}", sentinel.display()),
        ]);
        let out = build_exec_command(&spec).unwrap().output().unwrap();
        assert!(out.status.success());
        assert!(
            !sentinel.exists(),
            "multi-arg DirectArgv must never invoke a second shell that executes `; touch ...`"
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            format!("literal; touch {}", sentinel.display())
        );
    }

    #[cfg(unix)]
    #[test]
    fn clean_session_reaps_surviving_process_group_members_after_leader_exits() {
        use std::os::unix::process::CommandExt;

        let dir = TempDir::new().unwrap();
        let session_id = "sess-straggler-1";
        let job_dir = bg_job_dir(dir.path(), session_id, "bg-straggle");
        ensure_private_dir(&job_dir).unwrap();

        // Leader creates a new session/pgid, forks a detached background `sleep 30` in that same
        // pgid, prints the grandchild PID, and exits immediately (simulating a wrapper script).
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30 >/dev/null 2>&1 & echo $!"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut leader = cmd.spawn().unwrap();
        let leader_pid = leader.id();
        let sig = process_start_signature(leader_pid);
        let mut out_str = String::new();
        leader
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out_str)
            .unwrap();
        let _ = leader.wait().unwrap();
        let grandchild_pid: u32 = out_str.trim().parse().expect("grandchild pid");

        // Leader has already exited and exit.json was written, while grandchild lives in `-leader_pid`.
        let meta = JobMeta {
            job_id: "bg-straggle".to_string(),
            session_id: session_id.to_string(),
            label: None,
            command: "wrapper".to_string(),
            cwd: "/tmp".to_string(),
            pid: leader_pid,
            pgid: leader_pid,
            process_start_sig: sig,
            started_at_ms: now_ms(),
        };
        atomic_write_json(&job_dir.join(META_FILE), &meta).unwrap();
        atomic_write_json(
            &job_dir.join(EXIT_FILE),
            &JobExit {
                exit_code: Some(0),
                signal: None,
                ended_at_ms: now_ms(),
                killed_by_harness: false,
            },
        )
        .unwrap();

        assert!(is_pid_alive(grandchild_pid));
        assert!(has_live_job_group(&meta));

        let stopped = clean_session_in(dir.path(), session_id, 500);
        assert_eq!(stopped, 1);

        let deadline = Instant::now() + Duration::from_secs(2);
        while is_pid_alive(grandchild_pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            !is_pid_alive(grandchild_pid),
            "detached grandchild in session pgid must be reaped even after leader exited"
        );
    }

    #[cfg(unix)]
    #[test]
    fn shim_and_exec_commands_never_leak_resolved_target_or_internal_launch_env() {
        use std::collections::HashMap;

        const POLLUTED_CALLER_ENV: &str = "ASKHUMAN_TEST_BG_POLLUTED_CALLER";

        let inspect = |cmd: &Command| -> HashMap<String, Option<String>> {
            cmd.get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|val| val.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        };

        let explicit_value = "/tmp/askhuman-bg-explicit-value";
        let direct = build_exec_command(&StartExecSpec::DirectArgv(vec![
            format!("ASKHUMAN_BG_SAMPLE_OVERRIDE={explicit_value}"),
            "/usr/bin/env".to_string(),
        ]))
        .unwrap();
        let direct_envs = inspect(&direct);
        assert_eq!(
            direct_envs.get(crate::development::routing::TARGET_ENV),
            Some(&None)
        );
        assert_eq!(
            direct_envs.get(crate::executable::INTERNAL_LAUNCH_ENTRY_ENV),
            Some(&None)
        );
        assert_eq!(
            direct_envs.get("ASKHUMAN_BG_SAMPLE_OVERRIDE"),
            Some(&Some(explicit_value.to_string())),
            "leading KEY=VAL assignments after `--` must reach the job"
        );

        let shell = build_exec_command(&StartExecSpec::ShellScript("true".to_string())).unwrap();
        let shell_envs = inspect(&shell);
        assert_eq!(
            shell_envs.get(crate::development::routing::TARGET_ENV),
            Some(&None)
        );
        assert_eq!(
            shell_envs.get(crate::executable::INTERNAL_LAUNCH_ENTRY_ENV),
            Some(&None)
        );

        if std::env::var_os(POLLUTED_CALLER_ENV).is_none() {
            let fake_account = TempDir::new().unwrap();
            let fake_target = serde_json::json!({
                "version": 1,
                "kind": "system",
                "binary": fake_account.path().join(".local/bin/AskHuman"),
                "home": fake_account.path().join(".askhuman"),
                "worktree": null,
                "reason": "simulated leaked caller target",
                "noKeychain": false,
            });
            let test_filter =
                "cursor_bg::tests::shim_and_exec_commands_never_leak_resolved_target_or_internal_launch_env";
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test_filter, "--nocapture"])
                .env(POLLUTED_CALLER_ENV, "1")
                .env(
                    crate::development::routing::TARGET_ENV,
                    fake_target.to_string(),
                )
                .env(
                    crate::executable::INTERNAL_LAUNCH_ENTRY_ENV,
                    fake_account.path().join("AskHuman"),
                )
                .env(
                    crate::development::session::PROFILE_ENV,
                    "simulated-dev-profile",
                )
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && stdout.contains("running 1 test"),
                "polluted child failed\nstdout: {stdout}\nstderr: {stderr}"
            );
            return;
        }

        // Running inside the polluted subprocess: confirm the parent environment really carries the
        // leaked markers, then execute `run_shim` in both `--shell` and `--argv` modes.
        assert!(std::env::var_os(crate::development::routing::TARGET_ENV).is_some());
        assert!(std::env::var_os(crate::executable::INTERNAL_LAUNCH_ENTRY_ENV).is_some());
        assert!(std::env::var_os(crate::development::session::PROFILE_ENV).is_some());

        let state_root = TempDir::new().unwrap();
        let work_cwd = TempDir::new().unwrap();

        // Mode 1: `--shell`
        let shell_job_dir = bg_job_dir(state_root.path(), "sess-env", "bg-shell");
        ensure_private_dir(&shell_job_dir).unwrap();
        let rc = run_shim(&[
            shell_job_dir.to_string_lossy().into_owned(),
            "sess-env".to_string(),
            "bg-shell".to_string(),
            work_cwd.path().to_string_lossy().into_owned(),
            String::new(),
            "--shell".to_string(),
            "/usr/bin/env".to_string(),
        ]);
        assert_eq!(rc, 0);
        let shell_exit: JobExit = read_json(&shell_job_dir.join(EXIT_FILE)).unwrap();
        assert_eq!(shell_exit.exit_code, Some(0));
        let shell_out = std::fs::read_to_string(shell_job_dir.join(OUTPUT_FILE)).unwrap();
        for forbidden in [
            "ASKHUMAN_RESOLVED_TARGET_V1=",
            "ASKHUMAN_INTERNAL_LAUNCH_ENTRY=",
            "ASKHUMAN_DEV_SESSION_PROFILE_V1=",
        ] {
            assert!(
                !shell_out.lines().any(|line| line.starts_with(forbidden)),
                "`--shell` leaked {forbidden} into child output:\n{shell_out}"
            );
        }

        // Mode 2: `--argv` with an explicit leading `ASKHUMAN_BG_SAMPLE_OVERRIDE=...` assignment.
        let argv_job_dir = bg_job_dir(state_root.path(), "sess-env", "bg-argv");
        ensure_private_dir(&argv_job_dir).unwrap();
        let override_value = state_root.path().join("explicit-child-value");
        let rc = run_shim(&[
            argv_job_dir.to_string_lossy().into_owned(),
            "sess-env".to_string(),
            "bg-argv".to_string(),
            work_cwd.path().to_string_lossy().into_owned(),
            String::new(),
            "--argv".to_string(),
            format!("ASKHUMAN_BG_SAMPLE_OVERRIDE={}", override_value.display()),
            "/usr/bin/env".to_string(),
        ]);
        assert_eq!(rc, 0);
        let argv_exit: JobExit = read_json(&argv_job_dir.join(EXIT_FILE)).unwrap();
        assert_eq!(argv_exit.exit_code, Some(0));
        let argv_out = std::fs::read_to_string(argv_job_dir.join(OUTPUT_FILE)).unwrap();
        for forbidden in [
            "ASKHUMAN_RESOLVED_TARGET_V1=",
            "ASKHUMAN_INTERNAL_LAUNCH_ENTRY=",
            "ASKHUMAN_DEV_SESSION_PROFILE_V1=",
        ] {
            assert!(
                !argv_out.lines().any(|line| line.starts_with(forbidden)),
                "`--argv` leaked {forbidden} into child output:\n{argv_out}"
            );
        }
        let expected_line = format!("ASKHUMAN_BG_SAMPLE_OVERRIDE={}", override_value.display());
        assert!(
            argv_out.lines().any(|line| line == expected_line),
            "`--argv` did not preserve the explicit assignment:\n{argv_out}"
        );
    }
}
