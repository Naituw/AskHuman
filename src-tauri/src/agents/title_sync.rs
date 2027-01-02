//! The local half of `AskHuman agents title` (`docs/specs/session-title-sync.md` §3.2, §5.1):
//! renaming the container an Agent runs in and the Agent's own conversation where the host
//! exposes a channel for it, next to recording the title in AskHuman.
//!
//! Terminal updates are independent. Antigravity confirms the name before local publication.
//!
//! - **terminal**: the outer container, first match wins: Rex block or window, tmux window, Zellij tab,
//!   then an OSC 2 write to the outermost controlling terminal of the process tree.
//! - **antigravity**: the Antigravity language server's `GetConversation` and `UpdateConversation`.
//! - **askhuman**: the daemon's per-session title (the caller supplies this layer).
//!
//! Everything here is synchronous and bounded by short timeouts; the orchestrator runs the local
//! layers concurrently with the daemon call so the command stays fast.

use crate::config::SessionTitleConfig;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Longest title the command keeps (characters); a longer one is shortened with an ellipsis.
pub const MAX_TITLE_CHARS: usize = 64;
/// How many process levels the terminal search climbs from this process.
const MAX_TTY_LEVELS: usize = 16;
const REX_TIMEOUT: Duration = Duration::from_secs(3);
const MULTIPLEXER_TIMEOUT: Duration = Duration::from_secs(2);
const PROCESS_TABLE_TIMEOUT: Duration = Duration::from_millis(1500);
const ANTIGRAVITY_TIMEOUT: Duration = Duration::from_millis(2500);

// ——— title text ———

/// A title as the command sends it everywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanTitle {
    pub text: String,
    /// The text was longer than [`MAX_TITLE_CHARS`] and has been shortened.
    pub truncated: bool,
}

/// Marks that hide or reorder text without being visible themselves. They are dropped, because a
/// terminal tab or a window list would render the label differently from what was sent. The joiner
/// and non-joiner (U+200C, U+200D) stay: emoji sequences and several scripts need them.
fn is_hidden_mark(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// Normalize a title for every layer: drop hidden marks, turn control characters into spaces,
/// collapse whitespace, and shorten to [`MAX_TITLE_CHARS`] with a trailing ellipsis. `None` when
/// nothing printable remains.
pub fn clean_title(raw: &str) -> Option<CleanTitle> {
    let spaced: String = raw
        .chars()
        .filter(|c| !is_hidden_mark(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= MAX_TITLE_CHARS {
        return Some(CleanTitle {
            text,
            truncated: false,
        });
    }
    let head: String = text.chars().take(MAX_TITLE_CHARS - 1).collect();
    Some(CleanTitle {
        text: format!("{}…", head.trim_end()),
        truncated: true,
    })
}

// ——— layer results ———

/// What one layer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

impl Layer {
    pub fn done(name: &'static str, detail: impl Into<String>) -> Self {
        Self::with(name, Status::Done, detail)
    }

    pub fn skipped(name: &'static str, detail: impl Into<String>) -> Self {
        Self::with(name, Status::Skipped, detail)
    }

    pub fn failed(name: &'static str, detail: impl Into<String>) -> Self {
        Self::with(name, Status::Failed, detail)
    }

    fn with(name: &'static str, status: Status, detail: impl Into<String>) -> Self {
        Self {
            name,
            status,
            detail: detail.into(),
        }
    }

    /// One `-v` line: a status mark, the layer, and what happened.
    pub fn line(&self) -> String {
        let mark = match self.status {
            Status::Done => '✓',
            Status::Skipped => '–',
            Status::Failed => '✗',
        };
        format!("{mark} {}: {}", self.name, self.detail)
    }
}

// ——— running outside programs ———

#[derive(Debug)]
struct Finished {
    code: Option<i32>,
    output: String,
}

#[derive(Debug)]
enum RunError {
    Spawn(String),
    TimedOut,
}

#[cfg(unix)]
fn kill_process(pid: u32) {
    if pid > 0 && pid <= i32::MAX as u32 {
        // SAFETY: plain signal delivery to a child this module spawned.
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn kill_process(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Run `program` with `args`, never longer than `timeout`; a program still running then is
/// killed. Read stdout on success and prefer stderr for failure messages.
fn run_with_timeout(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    envs: Option<&[(OsString, OsString)]>,
) -> Result<Finished, RunError> {
    let mut command = Command::new(program);
    crate::development::routing::scrub_external_command_env(&mut command);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(envs) = envs {
        // The container variables this process holds belong to whatever started it, not to the
        // Agent: only the Agent's own reach the program.
        for (name, _) in std::env::vars_os() {
            if is_container_var(&name.to_string_lossy()) {
                command.env_remove(name);
            }
        }
        command.envs(envs.iter().map(|(name, value)| (name, value)));
    }
    let child = command
        .spawn()
        .map_err(|error| RunError::Spawn(error.to_string()))?;
    let pid = child.id();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    match receiver.recv_timeout(timeout) {
        Ok(Ok(output)) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            Ok(Finished {
                code: output.status.code(),
                output: if output.status.success() || stderr.is_empty() {
                    stdout
                } else {
                    stderr
                },
            })
        }
        Ok(Err(error)) => Err(RunError::Spawn(error.to_string())),
        Err(_) => {
            kill_process(pid);
            Err(RunError::TimedOut)
        }
    }
}

/// The first executable file called `name` in `path_env`.
fn find_on_path(name: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let path_env = path_env?;
    std::env::split_paths(path_env)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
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

// ——— terminal layer ———

/// What the terminal layer reads from the environment, captured once so tests can set it freely.
#[derive(Debug, Clone, Default)]
pub struct ContainerEnv {
    /// `REX_BLOCK` is set: the Agent runs inside a Rex block.
    pub rex_block: bool,
    pub rex_bin_dir: Option<PathBuf>,
    /// `TMUX_PANE`, present only together with `TMUX`.
    pub tmux_pane: Option<String>,
    pub zellij: bool,
    pub path: Option<OsString>,
    /// The environment the container programs run with. `None` (the command itself) lets them
    /// inherit this process's; the daemon, which runs in no terminal, hands over the Agent's.
    pub child_env: Option<Vec<(OsString, OsString)>>,
}

/// The variables that tell a program which Rex block, tmux server or Zellij session it is in.
fn is_container_var(name: &str) -> bool {
    name.starts_with("REX_") || name.starts_with("TMUX") || name.starts_with("ZELLIJ")
}

/// Where the daemon looks for `tmux` and `zellij` after the Agent's own `PATH`: a program started
/// from the Dock or a login item has no Homebrew in its `PATH`.
#[cfg(target_os = "macos")]
const FALLBACK_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";
#[cfg(target_os = "linux")]
const FALLBACK_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

impl ContainerEnv {
    /// The container of the Agent process `pid`, read from that process's own environment, for
    /// the daemon naming a session on the person's behalf. Rex, tmux and Zellij are exclusive in
    /// that order, as in [`set_terminal_title`]; none found leaves the terminal itself (OSC 2).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn from_agent_process(pid: u32) -> Self {
        use crate::agents::detect::find_process_env_with;
        let non_empty = |value: &String| !value.trim().is_empty();
        let mut env = Self::default();
        let mut child: Vec<(OsString, OsString)> = Vec::new();
        let take = |found: &std::collections::HashMap<String, String>,
                    child: &mut Vec<(OsString, OsString)>| {
            let mut names: Vec<&String> = found.keys().filter(|n| is_container_var(n)).collect();
            names.sort();
            for name in names {
                child.push((OsString::from(name), OsString::from(&found[name])));
            }
        };
        let mut path = None;
        let rex = cfg!(any(target_os = "macos", target_os = "linux"))
            .then(|| find_process_env_with(pid, "REX_BLOCK"))
            .flatten();
        if let Some(found) = rex {
            env.rex_block = true;
            env.rex_bin_dir = found
                .get("REX_BIN_DIR")
                .filter(|v| non_empty(v))
                .map(|v| PathBuf::from(v.trim()));
            path = found.get("PATH").cloned();
            take(&found, &mut child);
        } else if let Some(found) = find_process_env_with(pid, "TMUX") {
            env.tmux_pane = found.get("TMUX_PANE").filter(|v| non_empty(v)).cloned();
            path = found.get("PATH").cloned();
            take(&found, &mut child);
        } else if let Some(found) = find_process_env_with(pid, "ZELLIJ") {
            env.zellij = true;
            path = found.get("PATH").cloned();
            take(&found, &mut child);
        }
        let mut joined = path.unwrap_or_default();
        if !joined.is_empty() {
            joined.push(':');
        }
        joined.push_str(FALLBACK_PATH);
        env.path = Some(OsString::from(joined));
        env.child_env = Some(child);
        env
    }

    pub fn from_process() -> Self {
        let set = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        Self {
            rex_block: set("REX_BLOCK").is_some(),
            rex_bin_dir: set("REX_BIN_DIR").map(PathBuf::from),
            tmux_pane: set("TMUX").and_then(|_| set("TMUX_PANE")),
            zellij: set("ZELLIJ").is_some(),
            path: std::env::var_os("PATH"),
            child_env: None,
        }
    }

    fn rex_binary(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.rex_bin_dir {
            let candidate = dir.join("rex");
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
        crate::integrations::rex::resolve_binary()
    }
}

/// Finds the outermost terminal device of this process tree; injectable for tests.
pub type TtyFinder<'a> = &'a (dyn Fn() -> Option<PathBuf> + Sync);

/// A command line as a shell would take it back: what a dry run reports, so that it is exactly
/// what the real run executes.
fn command_line(program: &Path, args: &[OsString]) -> String {
    fn quoted(text: &str) -> String {
        let plain = !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c));
        if plain {
            text.to_string()
        } else {
            format!("'{}'", text.replace('\'', "'\\''"))
        }
    }
    std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(|part| quoted(&part.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Run one multiplexer command and turn its outcome into the terminal layer's result.
fn run_container(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    label: &str,
    done: String,
    envs: Option<&[(OsString, OsString)]>,
) -> Layer {
    match container_output(program, args, timeout, label, envs) {
        Ok(_) => Layer::done("terminal", done),
        Err(error) => error,
    }
}

fn container_output(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    label: &str,
    envs: Option<&[(OsString, OsString)]>,
) -> Result<String, Layer> {
    let detail = match run_with_timeout(program, args, timeout, envs) {
        Ok(finished) if finished.code == Some(0) => return Ok(finished.output),
        Ok(finished) if finished.output.is_empty() => {
            format!("exit {}", finished.code.unwrap_or(-1))
        }
        Ok(finished) => finished.output,
        Err(RunError::TimedOut) => format!("timed out after {} s", timeout.as_secs_f64()),
        Err(RunError::Spawn(error)) => error,
    };
    Err(Layer::failed("terminal", format!("{label}: {detail}")))
}

fn rex_title_target(env: &ContainerEnv, rex: &Path) -> Result<&'static str, Layer> {
    use serde_json::{json, Value};

    let block = env
        .child_env
        .as_deref()
        .and_then(|vars| vars.iter().find(|(key, _)| key == "REX_BLOCK"))
        .and_then(|(_, value)| value.to_str().map(str::to_owned))
        .or_else(|| std::env::var("REX_BLOCK").ok());
    let block = block.ok_or_else(|| Layer::failed("terminal", "rex: missing REX_BLOCK"))?;
    let block = crate::integrations::terminal_focus::validate_rex_arg(&block, "REX_BLOCK")
        .map_err(|error| Layer::failed("terminal", error))?;
    let query = |args: &[&str]| {
        let args: Vec<_> = args.iter().map(OsStr::new).collect();
        container_output(rex, &args, REX_TIMEOUT, "rex", env.child_env.as_deref())
    };
    let raw = query(&[
        "--autostart=false",
        "block",
        "inspect",
        "-s",
        block,
        block,
        "--json",
    ])?;
    let Ok(inspect) = serde_json::from_str::<Value>(&raw) else {
        // A shim that emits no JSON cannot establish exclusive window ownership.
        return Ok("block");
    };
    if inspect["block"]["placement"] == "detached" {
        return Ok("block");
    }
    let missing = || Layer::failed("terminal", "rex: cannot locate block in its window");
    let session = inspect["session_id"].as_str().ok_or_else(missing)?;
    let window = inspect["block"]["window_id"].as_str().ok_or_else(missing)?;
    let payload = json!({"session_id": session}).to_string();
    let raw = query(&["--autostart=false", "api", "call", "session.view", &payload])?;
    let view: Value = serde_json::from_str(&raw).map_err(|_| missing())?;
    let layers = view["windows"]
        .as_array()
        .and_then(|windows| windows.iter().find(|w| w["window_id"] == window))
        .and_then(|w| w["layers"].as_array())
        .ok_or_else(missing)?;
    let mut blocks = layers.iter().flat_map(|layer| {
        layer["blocks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(move |entry| (layer, entry))
    });
    let (layer, first) = blocks.next().ok_or_else(missing)?;
    if blocks.next().is_some() || layer["kind"] != "tiled" {
        return Ok("block");
    }
    if first["block_id"] != block {
        return Err(missing());
    }
    Ok("window")
}

/// Rename the container the Agent runs in. Rex, tmux and Zellij are exclusive, in that order;
/// without one, the title goes to the outermost terminal as an OSC 2 sequence.
pub fn set_terminal_title(
    env: &ContainerEnv,
    title: &str,
    tty: TtyFinder<'_>,
    dry_run: bool,
) -> Layer {
    let os = |text: &str| OsString::from(text);
    if env.rex_block {
        let Some(rex) = env.rex_binary() else {
            return Layer::failed("terminal", "rex binary not found");
        };
        let target = if dry_run {
            "window"
        } else {
            match rex_title_target(env, &rex) {
                Ok(target) => target,
                Err(error) => return error,
            }
        };
        // `--` ends option parsing, so a title that starts with a dash stays a title.
        let args = [
            os("--autostart=false"),
            os(target),
            os("rename"),
            os("--"),
            os(title),
        ];
        if dry_run {
            return Layer::done(
                "terminal",
                format!("would run: {}", command_line(&rex, &args)),
            );
        }
        let refs: Vec<&OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        return run_container(
            &rex,
            &refs,
            REX_TIMEOUT,
            "rex",
            format!("renamed Rex {target}"),
            env.child_env.as_deref(),
        );
    }
    if let Some(pane) = &env.tmux_pane {
        let Some(tmux) = find_on_path("tmux", env.path.as_deref()) else {
            return Layer::failed("terminal", "tmux binary not found");
        };
        let mut args = Vec::new();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(socket) = crate::integrations::agent_launch::tmux_socket_name() {
            args.extend([os("-L"), os(&socket)]);
        }
        args.extend([os("rename-window"), os("-t"), os(pane), os("--"), os(title)]);
        if dry_run {
            return Layer::done(
                "terminal",
                format!("would run: {}", command_line(&tmux, &args)),
            );
        }
        let refs: Vec<&OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        return run_container(
            &tmux,
            &refs,
            MULTIPLEXER_TIMEOUT,
            "tmux",
            format!("renamed tmux window ({pane})"),
            env.child_env.as_deref(),
        );
    }
    if env.zellij {
        let Some(zellij) = find_on_path("zellij", env.path.as_deref()) else {
            return Layer::failed("terminal", "zellij binary not found");
        };
        let args = [os("action"), os("rename-tab"), os("--"), os(title)];
        if dry_run {
            return Layer::done(
                "terminal",
                format!("would run: {}", command_line(&zellij, &args)),
            );
        }
        let refs: Vec<&OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        return run_container(
            &zellij,
            &refs,
            MULTIPLEXER_TIMEOUT,
            "zellij",
            "renamed Zellij tab".into(),
            env.child_env.as_deref(),
        );
    }
    let Some(device) = tty() else {
        return Layer::skipped("terminal", "no supported terminal or multiplexer detected");
    };
    if dry_run {
        return Layer::done(
            "terminal",
            format!("would write OSC 2 to {}: {title:?}", device.display()),
        );
    }
    match write_osc2(&device, title) {
        Ok(()) => Layer::done("terminal", format!("wrote OSC 2 to {}", device.display())),
        Err(error) => Layer::failed(
            "terminal",
            format!("cannot write {}: {error}", device.display()),
        ),
    }
}

/// The OSC 2 ("set window title") sequence for `title`. A cleaned title holds no control
/// character, so nothing in it can end the sequence early or start another.
pub fn osc2_bytes(title: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(title.len() + 5);
    bytes.extend_from_slice(b"\x1b]2;");
    bytes.extend_from_slice(title.as_bytes());
    bytes.push(0x07);
    bytes
}

/// Write the title to a terminal device without becoming its controller and without blocking on
/// a full buffer.
#[cfg(unix)]
fn write_osc2(device: &Path, title: &str) -> Result<(), String> {
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    let meta = std::fs::metadata(device).map_err(|error| error.to_string())?;
    if !meta.file_type().is_char_device() {
        return Err("not a character device".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(device)
        .map_err(|error| error.to_string())?;
    file.write_all(&osc2_bytes(title))
        .map_err(|error| error.to_string())
}

/// Windows consoles are reached through `CONOUT$` only when the process has one; best effort.
#[cfg(not(unix))]
fn write_osc2(device: &Path, title: &str) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(device)
        .map_err(|error| error.to_string())?;
    file.write_all(&osc2_bytes(title))
        .map_err(|error| error.to_string())
}

/// One row of the process table: a process, its parent and its terminal (`None` without one).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessRow {
    ppid: u32,
    tty: Option<String>,
}

/// Parse `ps -A -o pid=,ppid=,tty=` output.
fn parse_process_table(text: &str) -> std::collections::HashMap<u32, ProcessRow> {
    let mut table = std::collections::HashMap::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pid), Some(ppid), Some(tty)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (Ok(pid), Ok(ppid)) = (pid.parse::<u32>(), ppid.parse::<u32>()) else {
            continue;
        };
        let tty = match tty {
            "?" | "??" | "-" => None,
            other => Some(other.to_string()),
        };
        table.insert(pid, ProcessRow { ppid, tty });
    }
    table
}

/// Climb from `start` through at most [`MAX_TTY_LEVELS`] parents and return the outermost
/// terminal device `exists` accepts. Agents run commands inside an inner pseudo terminal of
/// their own; the outermost one belongs to the window the person looks at.
fn outermost_tty(
    table: &std::collections::HashMap<u32, ProcessRow>,
    start: u32,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut pid = start;
    let mut seen = std::collections::HashSet::new();
    let mut found = None;
    for _ in 0..MAX_TTY_LEVELS {
        if pid <= 1 || !seen.insert(pid) {
            break;
        }
        let Some(row) = table.get(&pid) else {
            break;
        };
        if let Some(tty) = &row.tty {
            let device = if tty.starts_with("/dev/") {
                PathBuf::from(tty)
            } else {
                Path::new("/dev").join(tty)
            };
            if exists(&device) {
                found = Some(device);
            }
        }
        pid = row.ppid;
    }
    found
}

/// The outermost controlling terminal of this process tree, from one `ps` listing.
pub fn find_outermost_tty() -> Option<PathBuf> {
    find_outermost_tty_from(std::process::id())
}

/// The outermost controlling terminal of the process tree `start` belongs to.
pub fn find_outermost_tty_from(start: u32) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        let ps = find_on_path("ps", std::env::var_os("PATH").as_deref())
            .unwrap_or_else(|| PathBuf::from("/bin/ps"));
        let args = [
            OsString::from("-A"),
            OsString::from("-o"),
            OsString::from("pid=,ppid=,tty="),
        ];
        let refs: Vec<&OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        let finished = run_with_timeout(&ps, &refs, PROCESS_TABLE_TIMEOUT, None).ok()?;
        if finished.code != Some(0) {
            return None;
        }
        let table = parse_process_table(&finished.output);
        outermost_tty(&table, start, &|path| path.exists())
    }
    #[cfg(not(unix))]
    {
        let _ = start;
        let console = PathBuf::from("CONOUT$");
        std::fs::OpenOptions::new()
            .write(true)
            .open(&console)
            .ok()
            .map(|_| console)
    }
}

// ——— Antigravity layer ———

/// How to reach the Antigravity language server of the conversation this process runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityEnv {
    pub address: String,
    pub csrf_token: String,
    pub conversation_id: String,
}

impl AntigravityEnv {
    /// `None` outside an Antigravity conversation (any of the three variables missing).
    pub fn from_process() -> Option<Self> {
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        Some(Self {
            address: read("ANTIGRAVITY_LS_ADDRESS")?,
            csrf_token: read("ANTIGRAVITY_CSRF_TOKEN")?,
            conversation_id: read("ANTIGRAVITY_CONVERSATION_ID")?,
        })
    }
}

/// Resolve the server address, accepting loopback targets only: the request carries the CSRF
/// token, which must never leave the machine because an environment variable said so.
/// Keeps every unique loopback address (for example `[::1]` and `127.0.0.1` for `localhost`) so
/// requests can fall back when the server listens on only one address family.
fn loopback_addresses(address: &str) -> Result<Vec<SocketAddr>, String> {
    let mut resolved = Vec::new();
    for candidate in address
        .to_socket_addrs()
        .map_err(|error| format!("cannot resolve {address}: {error}"))?
    {
        if candidate.ip().is_loopback() && !resolved.contains(&candidate) {
            resolved.push(candidate);
        }
    }
    if resolved.is_empty() {
        return Err(format!("{address} is not a loopback address"));
    }
    Ok(resolved)
}

/// What the language server actually shows, before AskHuman publishes anything.
#[derive(Debug, PartialEq, Eq)]
enum AntigravityTitle {
    Applied,
    Unchanged,
    Summary,
    Protected(String),
}

#[derive(serde::Deserialize)]
struct Conversation {
    id: String,
    #[serde(default)]
    annotations: Annotations,
    #[serde(default)]
    state: ConversationState,
}

#[derive(Default, serde::Deserialize)]
struct Annotations {
    title: Option<String>,
}

#[derive(Default, serde::Deserialize)]
struct ConversationState {
    summary: Option<String>,
}

enum AntigravityPostError {
    Connect,
    Other(String),
}

impl AntigravityPostError {
    fn into_message(self, method: &str) -> String {
        match self {
            Self::Connect => format!("{method} failed"),
            Self::Other(message) => message,
        }
    }
}

async fn post_antigravity(
    client: &reqwest::Client,
    address: SocketAddr,
    env: &AntigravityEnv,
    method: &'static str,
    body: &serde_json::Value,
) -> Result<Conversation, AntigravityPostError> {
    let response = client
        .post(format!(
            "http://{address}/product.v1.ConversationService/{method}"
        ))
        .header("Connect-Protocol-Version", "1")
        .header("x-antigravity-csrf-token", &env.csrf_token)
        .json(body)
        .send()
        .await
        .map_err(|error| {
            if error.is_connect() {
                AntigravityPostError::Connect
            } else {
                AntigravityPostError::Other(format!("{method} failed"))
            }
        })?;
    if !response.status().is_success() {
        return Err(AntigravityPostError::Other(format!(
            "{method}: HTTP {}",
            response.status().as_u16()
        )));
    }
    let conversation = response
        .json::<Conversation>()
        .await
        .map_err(|_| AntigravityPostError::Other(format!("{method}: invalid conversation")))?;
    if conversation.id != env.conversation_id {
        return Err(AntigravityPostError::Other(format!(
            "{method}: conversation ID mismatch"
        )));
    }
    Ok(conversation)
}

async fn sync_antigravity(
    env: &AntigravityEnv,
    addresses: &[SocketAddr],
    title: &str,
) -> Result<AntigravityTitle, String> {
    use super::{session_titles, AgentKind};
    use serde_json::json;

    // Connect only to the checked loopback addresses. The process-local token must never reach
    // a proxy or a redirect target.
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "cannot create Antigravity client")?;
    let id = &env.conversation_id;
    let get_body = json!({"conversationId": id});
    let mut active_address = None;
    let mut current = None;
    for &address in addresses {
        match post_antigravity(&client, address, env, "GetConversation", &get_body).await {
            Ok(conversation) => {
                active_address = Some(address);
                current = Some(conversation);
                break;
            }
            Err(AntigravityPostError::Connect) => continue,
            Err(AntigravityPostError::Other(message)) => return Err(message),
        }
    }
    let (Some(address), Some(current)) = (active_address, current) else {
        return Err("GetConversation failed".into());
    };
    let current_title = current.annotations.title.filter(|s| !s.trim().is_empty());
    if let Some(manual) = session_titles::antigravity_manual_title(id) {
        return Ok(AntigravityTitle::Protected(current_title.unwrap_or(manual)));
    }
    if let Some(name) = current_title {
        // Antigravity CLI writes its own opening auto-title into `annotations.title` right after
        // conversation creation with no author field. Treat an opening title before AskHuman's
        // first confirmed sync as replaceable, then protect any later out-of-band rename.
        let ours = session_titles::get_entry(AgentKind::Antigravity, id)
            .and_then(|entry| entry.native_synced_title);
        if let Some(ours) = ours {
            if ours != name {
                return Ok(AntigravityTitle::Protected(name));
            }
            if name == title {
                return Ok(AntigravityTitle::Unchanged);
            }
        } else if name == title {
            return Ok(AntigravityTitle::Applied);
        }
    } else if current.state.summary.as_deref() == Some(title) {
        return Ok(AntigravityTitle::Summary);
    }
    let updated = post_antigravity(
        &client,
        address,
        env,
        "UpdateConversation",
        &json!({
            "conversationId": id, "annotations": {"title": title}
        }),
    )
    .await
    .map_err(|error| error.into_message("UpdateConversation"))?;
    if updated.annotations.title.as_deref() != Some(title) {
        return Err("UpdateConversation did not confirm the new title".into());
    }
    Ok(AntigravityTitle::Applied)
}

fn set_antigravity_title_on(
    env: &AntigravityEnv,
    addresses: &[SocketAddr],
    title: &str,
) -> Result<AntigravityTitle, Layer> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Layer::failed("antigravity", "cannot start title sync"))?;
    runtime.block_on(async {
        tokio::time::timeout(ANTIGRAVITY_TIMEOUT, sync_antigravity(env, addresses, title))
            .await
            .map_err(|_| Layer::failed("antigravity", "title sync timed out"))?
            .map_err(|error| Layer::failed("antigravity", error))
    })
}

fn set_antigravity_title(env: &AntigravityEnv, title: &str) -> Result<AntigravityTitle, Layer> {
    let addresses =
        loopback_addresses(&env.address).map_err(|error| Layer::skipped("antigravity", error))?;
    set_antigravity_title_on(env, &addresses, title)
}

// ——— orchestration ———

/// What the command is asked to do with the title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Set(CleanTitle),
    /// Remove the AskHuman title override; containers and hosts keep what they show.
    Clear,
}

/// The environment of the process that runs the local layers.
#[derive(Debug, Clone, Default)]
pub struct Locals {
    pub container: ContainerEnv,
    pub antigravity: Option<AntigravityEnv>,
}

impl Locals {
    pub fn from_process() -> Self {
        Self {
            container: ContainerEnv::from_process(),
            antigravity: AntigravityEnv::from_process(),
        }
    }
}

/// Every result travels as a distinct internal event. Only the Codex tool
/// accepts a result from the model, through its existing public schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeTitleResult {
    Codex(CodexTitleResult),
    AntigravityApplied,
    AntigravityProtected,
}

impl NativeTitleResult {
    pub fn event(self) -> &'static str {
        match self {
            Self::Codex(result) => result.event(),
            Self::AntigravityApplied => "antigravity-title-applied",
            Self::AntigravityProtected => "antigravity-title-protected",
        }
    }

    pub fn from_event(event: &str) -> Option<Self> {
        match event {
            "antigravity-title-applied" => Some(Self::AntigravityApplied),
            "antigravity-title-protected" => Some(Self::AntigravityProtected),
            _ => CodexTitleResult::from_event(event).map(Self::Codex),
        }
    }
}

/// The title the daemon should show after any native decision.
#[derive(Debug, PartialEq, Eq)]
pub enum Publication<'a> {
    Set(&'a str),
    Clear,
    AntigravityApplied(&'a str),
    AntigravityProtected(String),
}

/// The Desktop tool reports back through a distinct event so an older daemon cannot
/// mistake a protected title for a request to overwrite it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum CodexTitleResult {
    Applied,
    Protected,
    Unavailable,
}

impl CodexTitleResult {
    pub fn event(self) -> &'static str {
        match self {
            Self::Applied => "codex-title-applied",
            Self::Protected => "codex-title-protected",
            Self::Unavailable => "codex-title-unavailable",
        }
    }

    pub fn from_event(event: &str) -> Option<Self> {
        [Self::Applied, Self::Protected, Self::Unavailable]
            .into_iter()
            .find(|result| result.event() == event)
    }
}

/// Who is asking, as the daemon needs it to find the session.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    pub agent_kind: Option<String>,
    pub session_id: Option<String>,
    /// Antigravity only: the conversation the process environment names; the daemon verifies it.
    pub session_candidate: Option<String>,
    pub hint_pid: Option<u32>,
    pub codex_result: Option<CodexTitleResult>,
    pub mcp_codex_result: bool,
}

impl Caller {
    /// What the Agent is told when the person chose this session's title in AskHuman. It is
    /// asked before any layer is touched: the terminal and the Agent's own title are written by
    /// the caller's process, ahead of the daemon that owns the store.
    pub fn pinned_refusal(&self) -> Option<String> {
        use crate::agents::{session_titles, AgentKind};
        let kind = AgentKind::parse(self.agent_kind.as_deref()?)?;
        let session = self
            .session_id
            .as_deref()
            .or(self.session_candidate.as_deref())?;
        session_titles::is_pinned(kind, session).then(|| session_titles::pinned_refusal(kind))
    }

    /// The report of a title the Agent may not set, `None` when it may.
    pub fn pinned_report(&self) -> Option<Report> {
        let reason = self.pinned_refusal()?;
        let reason = reason.strip_prefix("skipped:").unwrap_or(&reason).trim();
        Some(Report {
            layers: vec![Layer::skipped("askhuman", reason.to_string())],
            truncated: false,
        })
    }
}

/// The daemon's answer to a set-title request as the AskHuman layer of a report. A reply that
/// starts with `skipped:` means the daemon could not match a session; anything else is a change
/// (or a confirmed no-change) it made.
pub fn askhuman_layer(outcome: crate::client::SetSessionTitleOutcome) -> Layer {
    use crate::client::SetSessionTitleOutcome as Outcome;
    match outcome {
        Outcome::Handled(message) => match message.strip_prefix("skipped:") {
            Some(reason) => Layer::skipped("askhuman", reason.trim().to_string()),
            None => Layer::done("askhuman", message),
        },
        Outcome::DaemonNotRunning => Layer::skipped("askhuman", "daemon not running"),
        Outcome::PermissionDenied(detail) => Layer::failed("askhuman", detail),
        Outcome::UnsupportedOrSilent => {
            Layer::skipped("askhuman", "daemon did not acknowledge set-title")
        }
    }
}

/// Send `request` to the running daemon (never starting one) as the AskHuman layer. Blocking.
pub fn ask_daemon(caller: &Caller, request: Publication<'_>) -> Layer {
    let (title, result) = match request {
        Publication::Set(title) => (
            Some(title.to_owned()),
            caller.codex_result.map(NativeTitleResult::Codex),
        ),
        Publication::Clear => (None, None),
        Publication::AntigravityApplied(title) => (
            Some(title.to_owned()),
            Some(NativeTitleResult::AntigravityApplied),
        ),
        Publication::AntigravityProtected(name) => {
            (Some(name), Some(NativeTitleResult::AntigravityProtected))
        }
    };
    askhuman_layer(crate::client::set_session_title(caller, result, title))
}

/// The outcome of one `agents title` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub layers: Vec<Layer>,
    /// The title was shortened before it was sent.
    pub truncated: bool,
}

impl Report {
    /// The `-v` text, one line per layer, then a note when the title was shortened.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.layers.iter().map(Layer::line).collect();
        if self.truncated {
            lines.push(format!(
                "note: the title was shortened to {MAX_TITLE_CHARS} characters"
            ));
        }
        lines
    }
}

/// Publish only what the Antigravity session confirmed. The terminal remains independent.
pub fn apply(
    request: &Request,
    cfg: &SessionTitleConfig,
    locals: &Locals,
    tty: TtyFinder<'_>,
    ask: Option<&(dyn Fn(Publication<'_>) -> Layer + Sync)>,
    dry_run: bool,
) -> Report {
    let publish = |request| match ask {
        Some(ask) if !dry_run => ask(request),
        Some(_) => Layer::skipped("askhuman", "dry run, nothing sent"),
        None => Layer::skipped("askhuman", "caller not identified"),
    };
    let Request::Set(title) = request else {
        return Report {
            layers: vec![publish(Publication::Clear)],
            truncated: false,
        };
    };
    let layers = std::thread::scope(|scope| {
        let terminal = scope.spawn(|| {
            if cfg.sync_terminal {
                set_terminal_title(&locals.container, &title.text, tty, dry_run)
            } else {
                Layer::skipped("terminal", "terminal sync is off")
            }
        });
        let mut layers = Vec::new();
        let proposed = || publish(Publication::Set(&title.text));
        let asked = match &locals.antigravity {
            None => proposed(),
            Some(_) if !cfg.sync_native => {
                layers.push(Layer::skipped("antigravity", "native sync is off"));
                proposed()
            }
            Some(env) if dry_run => {
                layers.push(Layer::done("antigravity", format!(
                    "would POST GetConversation to {} and use UpdateConversation only if needed", env.address
                )));
                proposed()
            }
            Some(env) => match set_antigravity_title(env, &title.text) {
                Ok(AntigravityTitle::Applied) => {
                    layers.push(Layer::done(
                        "antigravity",
                        "updated Antigravity conversation title",
                    ));
                    publish(Publication::AntigravityApplied(&title.text))
                }
                Ok(AntigravityTitle::Unchanged) => {
                    layers.push(Layer::done("antigravity", "unchanged"));
                    Layer::done("askhuman", "unchanged")
                }
                Ok(AntigravityTitle::Summary) => {
                    layers.push(Layer::done(
                        "antigravity",
                        "already shown as the automatic summary",
                    ));
                    proposed()
                }
                Ok(AntigravityTitle::Protected(existing)) => {
                    layers.push(Layer::skipped("antigravity", "Preserving the existing conversation name. Stop automatic naming for this conversation, including future tasks. Do not call set_session_title, agents title or agent-title again."));
                    publish(Publication::AntigravityProtected(existing))
                }
                Err(layer) => {
                    layers.push(layer);
                    Layer::skipped("askhuman", "Antigravity did not confirm a change. Leave the title unchanged and do not retry this call.")
                }
            },
        };
        layers.insert(
            0,
            terminal
                .join()
                .unwrap_or_else(|_| Layer::failed("terminal", "internal error")),
        );
        layers.push(asked);
        layers
    });
    Report {
        layers,
        truncated: title.truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;

    fn no_tty() -> Option<PathBuf> {
        None
    }

    // ——— title text ———

    #[test]
    fn a_title_is_collapsed_and_stripped_of_control_and_hidden_marks() {
        let cleaned = clean_title("  Fix\tauth\n\n flow \u{7}\u{202E}x\u{200B}y \u{0}").unwrap();
        assert_eq!(cleaned.text, "Fix auth flow xy");
        assert!(!cleaned.truncated);
    }

    #[test]
    fn joiners_that_build_emoji_and_scripts_survive() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} plan";
        assert_eq!(clean_title(family).unwrap().text, family);
        let persian = "می\u{200C}خواهم";
        assert_eq!(clean_title(persian).unwrap().text, persian);
    }

    #[test]
    fn nothing_printable_is_no_title() {
        assert_eq!(clean_title(""), None);
        assert_eq!(clean_title(" \n\t \u{200B}\u{202E} "), None);
    }

    #[test]
    fn a_long_title_is_cut_with_an_ellipsis_and_flagged() {
        let at_limit = "a".repeat(MAX_TITLE_CHARS);
        let exact = clean_title(&at_limit).unwrap();
        assert_eq!(exact.text, at_limit);
        assert!(!exact.truncated);

        let over = clean_title(&"word ".repeat(40)).unwrap();
        assert!(over.truncated);
        assert!(over.text.chars().count() <= MAX_TITLE_CHARS);
        assert!(over.text.ends_with('…'));
        assert!(
            !over.text.ends_with(" …"),
            "trailing space before the ellipsis"
        );

        let cjk = clean_title(&"标题".repeat(60)).unwrap();
        assert_eq!(cjk.text.chars().count(), MAX_TITLE_CHARS);
        assert!(cjk.truncated);
    }

    // ——— the process table ———

    #[test]
    fn the_process_table_parses_ttys_and_skips_what_is_not_a_row() {
        let table = parse_process_table(
            "    1     0 ??\n  200     1 ttys001\n  300   200 ttys003\nnoise\n  400   300 -\n",
        );
        assert_eq!(table.len(), 4);
        assert_eq!(table[&1].tty, None);
        assert_eq!(table[&200].tty.as_deref(), Some("ttys001"));
        assert_eq!(table[&400].tty, None);
        assert_eq!(table[&300].ppid, 200);
    }

    #[test]
    fn the_outermost_existing_terminal_of_the_ancestry_wins() {
        // Agent shell (ttys003) inside an inner pty, inside the window's terminal (ttys001).
        let table = parse_process_table(
            "  1 0 ??\n 200 1 ttys001\n 300 200 ttys003\n 400 300 ttys003\n 500 400 ??\n",
        );
        let exists = |_: &Path| true;
        assert_eq!(
            outermost_tty(&table, 500, &exists),
            Some(PathBuf::from("/dev/ttys001"))
        );
        // A device that is gone is passed over.
        let only_inner = |path: &Path| path.ends_with("ttys003");
        assert_eq!(
            outermost_tty(&table, 500, &only_inner),
            Some(PathBuf::from("/dev/ttys003"))
        );
        // A process without any ancestor terminal yields nothing.
        assert_eq!(outermost_tty(&table, 1, &exists), None);
        // Linux style names.
        let linux = parse_process_table(" 1 0 ?\n 20 1 pts/4\n 30 20 pts/9\n");
        assert_eq!(
            outermost_tty(&linux, 30, &exists),
            Some(PathBuf::from("/dev/pts/4"))
        );
    }

    #[test]
    fn a_parent_cycle_and_a_missing_row_end_the_climb() {
        let cycle = parse_process_table(" 10 20 ttys001\n 20 10 ttys002\n");
        assert_eq!(
            outermost_tty(&cycle, 10, &|_| true),
            Some(PathBuf::from("/dev/ttys002"))
        );
        let table = parse_process_table(" 10 99 ttys001\n");
        assert_eq!(
            outermost_tty(&table, 10, &|_| true),
            Some(PathBuf::from("/dev/ttys001"))
        );
    }

    // ——— the terminal layer, with stand-in programs ———

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    fn env_with_path(dir: &Path) -> ContainerEnv {
        ContainerEnv {
            path: Some(dir.as_os_str().to_os_string()),
            ..ContainerEnv::default()
        }
    }

    #[cfg(unix)]
    #[test]
    fn tmux_renames_the_pane_window() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        script(
            dir.path(),
            "tmux",
            &format!("printf '%s|' \"$@\" > '{}'", log.display()),
        );
        let env = ContainerEnv {
            tmux_pane: Some("%3".into()),
            ..env_with_path(dir.path())
        };
        let layer = set_terminal_title(&env, "Fix auth flow", &no_tty, false);
        assert_eq!(layer.status, Status::Done, "{layer:?}");
        assert_eq!(layer.detail, "renamed tmux window (%3)");
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "rename-window|-t|%3|--|Fix auth flow|"
        );
    }

    #[cfg(unix)]
    #[test]
    fn zellij_renames_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        script(
            dir.path(),
            "zellij",
            &format!("printf '%s|' \"$@\" > '{}'", log.display()),
        );
        let env = ContainerEnv {
            zellij: true,
            ..env_with_path(dir.path())
        };
        let layer = set_terminal_title(&env, "Fix auth flow", &no_tty, false);
        assert_eq!(layer.status, Status::Done, "{layer:?}");
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "action|rename-tab|--|Fix auth flow|"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rex_without_inspect_json_renames_only_its_block_and_wins_over_tmux() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        script(
            dir.path(),
            "rex",
            &format!("printf '%s|' \"$@\" > '{}'", log.display()),
        );
        script(dir.path(), "tmux", "exit 9");
        let env = ContainerEnv {
            rex_block: true,
            child_env: Some(vec![("REX_BLOCK".into(), "block:child".into())]),
            rex_bin_dir: Some(dir.path().to_path_buf()),
            tmux_pane: Some("%1".into()),
            ..env_with_path(dir.path())
        };
        let layer = set_terminal_title(&env, "标题 one", &no_tty, false);
        assert_eq!(layer.status, Status::Done, "{layer:?}");
        assert_eq!(layer.detail, "renamed Rex block");
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "--autostart=false|block|rename|--|标题 one|"
        );
    }

    #[cfg(unix)]
    fn check_rex_rename(layers: Option<serde_json::Value>, title: &str, target: &str) {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let block = if layers.is_some() {
            json!({"block_id":"block:child","placement":"placed","window_id":"window:1"})
        } else {
            json!({"block_id":"block:child","placement":"detached"})
        };
        let inspect = json!({"session_id":"session:1","block":block});
        let view = json!({"windows":[
            {"window_id":"window:other","layers":[{"kind":"tiled","blocks":[{"block_id":"other"}]}]},
            {"window_id":"window:1","layers":layers}
        ]});
        script(
            dir.path(),
            "rex",
            &format!(
                r#"
[ "$REX_BLOCK" = block:child ] && [ "$1" = --autostart=false ] || exit 1
case "$2 $3" in
    "block inspect")
        [ "$4 $5 $6 $7" = "-s block:child block:child --json" ] || exit 2
        echo '{inspect}' ;;
    "api call")
        [ "$4" = session.view ] && [ "$5" = '{{"session_id":"session:1"}}' ] || exit 3
        echo '{view}' ;;
    "block rename"|"window rename")
        printf '%s|' "$@" > '{}' ;;
    *) exit 4 ;;
esac
"#,
                log.display()
            ),
        );
        let env = ContainerEnv {
            rex_block: true,
            rex_bin_dir: Some(dir.path().to_path_buf()),
            child_env: Some(vec![("REX_BLOCK".into(), "block:child".into())]),
            ..ContainerEnv::default()
        };
        let layer = set_terminal_title(&env, title, &no_tty, false);
        assert_eq!(
            layer,
            Layer::done("terminal", format!("renamed Rex {target}"))
        );
        assert_eq!(
            std::fs::read_to_string(log).unwrap(),
            format!("--autostart=false|{target}|rename|--|{title}|")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rex_dedicated_tiled_block_renames_its_window() {
        check_rex_rename(
            Some(serde_json::json!([
                {"kind":"tiled","blocks":[{"block_id":"block:child"}]}
            ])),
            "Review",
            "window",
        );
    }

    #[cfg(unix)]
    #[test]
    fn rex_shared_window_renames_only_the_block_even_for_a_leading_dash() {
        for layers in [
            serde_json::json!([{"kind":"tiled","blocks":[{"block_id":"block:child"},{"block_id":"block:other"}]}]),
            serde_json::json!([
                {"kind":"tiled","blocks":[{"block_id":"block:child"}]},
                {"kind":"floating","blocks":[{"block_id":"block:other"}]}
            ]),
        ] {
            check_rex_rename(Some(layers), "-review changes", "block");
        }
    }

    #[cfg(unix)]
    #[test]
    fn rex_floating_block_keeps_the_window_title_even_when_alone() {
        check_rex_rename(
            Some(serde_json::json!([
                {"kind":"tiled","blocks":null},
                {"kind":"floating","blocks":[{"block_id":"block:child"}]}
            ])),
            "Review",
            "block",
        );
    }

    #[cfg(unix)]
    #[test]
    fn rex_detached_block_needs_no_window_to_rename() {
        check_rex_rename(None, "Review", "block");
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_container_command_reports_its_message_and_does_not_fall_through() {
        let dir = tempfile::tempdir().unwrap();
        script(dir.path(), "tmux", "echo 'no server running' >&2; exit 1");
        let tty_called = std::sync::atomic::AtomicBool::new(false);
        let tty = || {
            tty_called.store(true, std::sync::atomic::Ordering::SeqCst);
            Some(PathBuf::from("/dev/null"))
        };
        let env = ContainerEnv {
            tmux_pane: Some("%3".into()),
            ..env_with_path(dir.path())
        };
        let layer = set_terminal_title(&env, "x", &tty, false);
        assert_eq!(layer.status, Status::Failed);
        assert_eq!(layer.detail, "tmux: no server running");
        assert!(!tty_called.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn a_missing_multiplexer_binary_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let env = ContainerEnv {
            zellij: true,
            path: Some(dir.path().as_os_str().to_os_string()),
            ..ContainerEnv::default()
        };
        let layer = set_terminal_title(&env, "x", &no_tty, false);
        assert_eq!(layer.status, Status::Failed);
        assert_eq!(layer.detail, "zellij binary not found");
    }

    #[cfg(unix)]
    #[test]
    fn a_container_command_that_hangs_is_killed_at_its_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let started = script(dir.path(), "slow", "sleep 30");
        let begin = std::time::Instant::now();
        let layer = run_container(
            &started,
            &[],
            Duration::from_millis(200),
            "tmux",
            "unused".into(),
            None,
        );
        assert_eq!(layer.status, Status::Failed);
        assert_eq!(layer.detail, "tmux: timed out after 0.2 s");
        assert!(begin.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_run_for_the_agent_gets_the_agents_container_variables() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("seen");
        let probe = script(
            dir.path(),
            "probe",
            &format!(
                "printf '%s|%s' \"$TMUX\" \"$REX_SESSION\" > '{}'",
                out.display()
            ),
        );
        let envs = vec![
            (OsString::from("TMUX"), OsString::from("/tmp/agent,1,0")),
            (OsString::from("REX_SESSION"), OsString::from("s9")),
        ];
        let finished = run_with_timeout(&probe, &[], Duration::from_secs(5), Some(&envs)).unwrap();
        assert_eq!(finished.code, Some(0));
        assert_eq!(std::fs::read_to_string(out).unwrap(), "/tmp/agent,1,0|s9");
    }

    #[test]
    fn only_rex_tmux_and_zellij_variables_are_container_variables() {
        for name in [
            "REX_BLOCK",
            "REX_SERVER",
            "TMUX",
            "TMUX_PANE",
            "ZELLIJ",
            "ZELLIJ_PANE_ID",
        ] {
            assert!(is_container_var(name), "{name}");
        }
        for name in ["PATH", "HOME", "TERM", "REXX", "MY_TMUX", "SHELL"] {
            assert!(!is_container_var(name), "{name}");
        }
    }

    #[test]
    fn a_pinned_title_turns_the_agent_away_before_any_layer_runs() {
        use crate::agents::{session_titles, AgentKind};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        session_titles::with_test_file(&file, || {
            let caller = Caller {
                agent_kind: Some("claude".into()),
                session_id: Some("s1".into()),
                ..Caller::default()
            };
            assert_eq!(caller.pinned_refusal(), None, "nothing is pinned yet");
            assert!(caller.pinned_report().is_none());
            session_titles::set_user(AgentKind::Claude, "s1", "Mine", None).unwrap();
            let refusal = caller.pinned_refusal().expect("a pinned title refuses");
            assert!(refusal.starts_with(&format!(
                "skipped: {} is preserving a manually chosen title.",
                AgentKind::Claude.label()
            )));
            let report = caller.pinned_report().expect("and reports it");
            assert_eq!(report.layers.len(), 1);
            assert_eq!(report.layers[0].status, Status::Skipped);
            assert!(report.layers[0]
                .detail
                .starts_with(&format!("{} is preserving", AgentKind::Claude.label())));
            // Another session, another Agent, an unidentified caller: not affected.
            let other = Caller {
                session_id: Some("s2".into()),
                ..caller.clone()
            };
            assert_eq!(other.pinned_refusal(), None);
            let codex = Caller {
                agent_kind: Some("codex".into()),
                ..caller.clone()
            };
            assert_eq!(codex.pinned_refusal(), None);
            assert_eq!(Caller::default().pinned_refusal(), None);
            // An Antigravity caller names its conversation by candidate.
            session_titles::set_user(AgentKind::Antigravity, "conv-1", "Mine", None).unwrap();
            let antigravity = Caller {
                agent_kind: Some("antigravity".into()),
                session_candidate: Some("conv-1".into()),
                ..Caller::default()
            };
            assert!(antigravity.pinned_refusal().is_some());
        });
    }

    #[test]
    fn no_container_and_no_terminal_is_a_skip() {
        let layer = set_terminal_title(&ContainerEnv::default(), "x", &no_tty, false);
        assert_eq!(layer.status, Status::Skipped);
    }

    #[test]
    fn a_dry_run_looks_up_the_binary_but_runs_nothing() {
        let missing = set_terminal_title(
            &ContainerEnv {
                tmux_pane: Some("%2".into()),
                path: Some(OsString::from("/nonexistent")),
                ..ContainerEnv::default()
            },
            "T",
            &no_tty,
            true,
        );
        assert_eq!(missing.detail, "tmux binary not found");

        let osc = set_terminal_title(
            &ContainerEnv::default(),
            "T",
            &|| Some(PathBuf::from("/dev/ttys042")),
            true,
        );
        assert_eq!(osc.status, Status::Done);
        assert_eq!(osc.detail, "would write OSC 2 to /dev/ttys042: \"T\"");
    }

    #[cfg(unix)]
    #[test]
    fn a_dry_run_does_not_start_the_multiplexer() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ran");
        script(dir.path(), "tmux", &format!("touch '{}'", marker.display()));
        let layer = set_terminal_title(
            &ContainerEnv {
                tmux_pane: Some("%2".into()),
                ..env_with_path(dir.path())
            },
            "T",
            &no_tty,
            true,
        );
        assert_eq!(layer.status, Status::Done);
        // The exact command: the program as found, the arguments as the real run passes them.
        assert_eq!(
            layer.detail,
            format!(
                "would run: {} rename-window -t %2 -- T",
                dir.path().join("tmux").display()
            )
        );
        assert!(!marker.exists());
    }

    #[test]
    fn a_dry_run_shows_the_command_a_shell_would_take_back() {
        let args = [
            OsString::from("--autostart=false"),
            OsString::from("--"),
            OsString::from("fix the 'build'"),
            OsString::from("标题"),
            OsString::new(),
        ];
        assert_eq!(
            command_line(Path::new("/opt/rex"), &args),
            "/opt/rex --autostart=false -- 'fix the '\\''build'\\''' '标题' ''"
        );
    }

    // ——— OSC 2 over a real pseudo terminal ———

    #[test]
    fn osc2_wraps_the_title_in_the_set_title_sequence() {
        assert_eq!(osc2_bytes("Fix"), b"\x1b]2;Fix\x07".to_vec());
    }

    #[cfg(unix)]
    #[test]
    fn the_title_reaches_a_pseudo_terminal_as_osc2() {
        use std::os::fd::FromRawFd;
        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        let mut name = [0 as libc::c_char; 128];
        // SAFETY: openpty fills the three out parameters; the buffer is large enough for a name.
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                name.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0, "openpty failed");
        // SAFETY: both descriptors were just created here and are owned by these Files.
        let mut master = unsafe { std::fs::File::from_raw_fd(master) };
        let _slave = unsafe { std::fs::File::from_raw_fd(slave) };
        let device = PathBuf::from(
            unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
                .to_string_lossy()
                .into_owned(),
        );

        let layer = set_terminal_title(
            &ContainerEnv::default(),
            "Fix auth flow",
            &|| Some(device.clone()),
            false,
        );
        assert_eq!(layer.status, Status::Done, "{layer:?}");

        let mut buffer = [0u8; 64];
        let count = master.read(&mut buffer).unwrap();
        assert_eq!(&buffer[..count], b"\x1b]2;Fix auth flow\x07");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_a_terminal_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let regular = dir.path().join("file");
        std::fs::write(&regular, "").unwrap();
        let layer = set_terminal_title(
            &ContainerEnv::default(),
            "x",
            &|| Some(regular.clone()),
            false,
        );
        assert_eq!(layer.status, Status::Failed);
        assert!(layer.detail.contains("not a character device"), "{layer:?}");
        assert_eq!(std::fs::read_to_string(&regular).unwrap(), "");
    }

    // ——— Antigravity over a fake language server ———

    struct FakeServer {
        address: String,
        request: mpsc::Receiver<String>,
    }

    fn fake_language_server(replies: &'static [(u16, &str)]) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            for (status, reply) in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    let blank = line == "\r\n";
                    head.push_str(&line);
                    if blank {
                        break;
                    }
                }
                let mut body = vec![0u8; length];
                reader.read_exact(&mut body).unwrap();
                head.push_str(&String::from_utf8(body).unwrap());
                let mut stream = stream;
                let _ = stream.write_all(
                format!("HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len())
                    .as_bytes(),
            );
                let _ = sender.send(head);
            }
        });
        FakeServer {
            address,
            request: receiver,
        }
    }

    fn antigravity_env(address: &str) -> AntigravityEnv {
        AntigravityEnv {
            address: address.to_string(),
            csrf_token: "csrf-secret".into(),
            conversation_id: "conv-1".into(),
        }
    }

    const AUTO: &str = r#"{"id":"conv-1","state":{"summary":"Auto"}}"#;
    const FIX: &str = r#"{"id":"conv-1","annotations":{"title":"Fix auth"}}"#;
    const NEXT: &str = r#"{"id":"conv-1","annotations":{"title":"Next"}}"#;

    #[test]
    fn antigravity_reads_then_updates_only_a_different_title() {
        let server = fake_language_server(&[(200, AUTO), (200, FIX)]);
        let result = set_antigravity_title(&antigravity_env(&server.address), "Fix auth");
        assert_eq!(result, Ok(AntigravityTitle::Applied));
        for (method, body) in [
            (
                "GetConversation",
                serde_json::json!({"conversationId":"conv-1"}),
            ),
            (
                "UpdateConversation",
                serde_json::json!({"conversationId":"conv-1", "annotations":{"title":"Fix auth"}}),
            ),
        ] {
            let request = server.request.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(request.starts_with(&format!(
                "POST /product.v1.ConversationService/{method} HTTP/1.1\r\n"
            )));
            let (head, raw) = request.split_once("\r\n\r\n").unwrap();
            let headers = head.to_ascii_lowercase();
            assert!(headers.contains("x-antigravity-csrf-token: csrf-secret"));
            assert!(headers.contains("connect-protocol-version: 1"));
            assert!(headers.contains("content-type: application/json"));
            let sent: serde_json::Value = serde_json::from_str(raw).unwrap();
            assert_eq!(sent, body);
        }
    }

    const AUTO_ANNOTATION: &str = r#"{"id":"conv-1","annotations":{"title":"Auto Title"}}"#;
    const MANUAL: &str = r#"{"id":"conv-1","annotations":{"title":"Manual Name"}}"#;

    #[test]
    fn antigravity_replaces_opening_auto_title_and_protects_subsequent_manual_renames() {
        use super::super::{session_titles, AgentKind};
        let dir = tempfile::tempdir().unwrap();
        let server = fake_language_server(&[
            (200, AUTO),
            (200, AUTO_ANNOTATION),
            (200, FIX),
            (200, FIX),
            (200, FIX),
            (200, NEXT),
            (200, MANUAL),
            (200, MANUAL),
        ]);
        let env = antigravity_env(&server.address);
        let sync = |name| set_antigravity_title(&env, name).unwrap();
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            let kind = AgentKind::Antigravity;
            // Summary matches proposed title: no write needed.
            assert_eq!(sync("Auto"), AntigravityTitle::Summary);
            // Opening auto-generated annotations.title before first confirmed sync is replaceable.
            assert_eq!(sync("Fix auth"), AntigravityTitle::Applied);
            session_titles::set_with_baseline(kind, "conv-1", "Fix auth", None).unwrap();
            assert!(session_titles::mark_native_synced(
                kind, "conv-1", "Fix auth"
            ));
            // Same title after sync is a no-op.
            assert_eq!(sync("Fix auth"), AntigravityTitle::Unchanged);
            // New task while LS still shows AskHuman's confirmed title updates cleanly.
            assert_eq!(sync("Next"), AntigravityTitle::Applied);
            session_titles::set_with_baseline(kind, "conv-1", "Next", None).unwrap();
            assert!(session_titles::mark_native_synced(kind, "conv-1", "Next"));
            // Out-of-band rename after sync is detected and protected.
            assert_eq!(
                sync("Later"),
                AntigravityTitle::Protected("Manual Name".into())
            );
            session_titles::protect_antigravity_title("conv-1", "Manual Name");
            // Once protected, future calls keep protecting even though native_synced_title is None.
            assert_eq!(
                sync("Another"),
                AntigravityTitle::Protected("Manual Name".into())
            );
        });
        let writes = server
            .request
            .iter()
            .filter(|raw| raw.contains("/UpdateConversation "))
            .count();
        assert_eq!(writes, 2);
    }

    #[test]
    fn antigravity_falls_back_across_loopback_addresses() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let refused_addr = closed.local_addr().unwrap();
        drop(closed);
        let server = fake_language_server(&[(200, AUTO), (200, FIX)]);
        let live_addr: SocketAddr = server.address.parse().unwrap();
        let env = antigravity_env(&server.address);
        let result = set_antigravity_title_on(&env, &[refused_addr, live_addr], "Fix auth");
        assert_eq!(result, Ok(AntigravityTitle::Applied));
        let writes = server
            .request
            .iter()
            .filter(|raw| raw.contains("/UpdateConversation "))
            .count();
        assert_eq!(writes, 1);
    }

    #[test]
    fn antigravity_errors_do_not_publish_and_the_next_call_can_retry() {
        let server = fake_language_server(&[
            (403, "{}"),
            (200, "invalid"),
            (200, r#"{"id":"elsewhere"}"#),
            (200, AUTO),
            (500, "{}"),
            (200, AUTO),
            (200, NEXT),
            (200, AUTO),
            (200, FIX),
        ]);
        let locals = Locals {
            antigravity: Some(antigravity_env(&server.address)),
            ..Default::default()
        };
        let call = |ask: &(dyn Fn(Publication<'_>) -> Layer + Sync)| {
            apply(
                &title("Fix auth"),
                &cfg(),
                &locals,
                &no_tty,
                Some(ask),
                false,
            )
        };
        for detail in [
            "HTTP 403",
            "invalid conversation",
            "mismatch",
            "HTTP 500",
            "did not confirm",
        ] {
            let report = call(&|_| panic!("an unsuccessful change reached the daemon"));
            assert_eq!(report.layers[1].status, Status::Failed);
            assert!(report.layers[1].detail.contains(detail), "{report:?}");
            assert_eq!(report.layers[2].status, Status::Skipped);
        }
        let report = call(&|change| {
            assert_eq!(change, Publication::AntigravityApplied("Fix auth"));
            ask_ok(change)
        });
        assert_eq!(report.layers[1].status, Status::Done);
        assert_eq!(report.layers[2].status, Status::Done);
    }

    #[test]
    fn antigravity_is_never_sent_to_a_remote_address() {
        let layer = set_antigravity_title(&antigravity_env("203.0.113.7:4000"), "x").unwrap_err();
        assert_eq!(layer.status, Status::Skipped);
        assert!(layer.detail.contains("not a loopback address"), "{layer:?}");
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = closed.local_addr().unwrap().to_string();
        drop(closed);
        let layer = set_antigravity_title(&antigravity_env(&address), "x").unwrap_err();
        assert_eq!(layer.status, Status::Failed);
    }

    // ——— orchestration ———

    fn cfg() -> SessionTitleConfig {
        SessionTitleConfig::default()
    }

    fn title(text: &str) -> Request {
        Request::Set(clean_title(text).unwrap())
    }

    fn ask_ok(_: Publication<'_>) -> Layer {
        Layer::done("askhuman", "updated claude:abcd1234: T")
    }

    #[test]
    fn every_layer_runs_and_the_report_lists_them_in_order() {
        let server = fake_language_server(&[]);
        let locals = Locals {
            container: ContainerEnv::default(),
            antigravity: Some(antigravity_env(&server.address)),
        };
        let report = apply(
            &title("Fix auth"),
            &cfg(),
            &locals,
            &|| Some(PathBuf::from("/dev/null")),
            Some(&ask_ok),
            true,
        );
        // Dry run: nothing is sent anywhere, the AskHuman layer says so.
        let names: Vec<_> = report.layers.iter().map(|l| l.name).collect();
        assert_eq!(names, ["terminal", "antigravity", "askhuman"]);
        assert_eq!(report.layers[2].status, Status::Skipped);
        assert!(server.request.try_recv().is_err());
    }

    #[test]
    fn the_two_sync_switches_gate_their_layers() {
        let locals = Locals {
            container: ContainerEnv::default(),
            antigravity: Some(antigravity_env("127.0.0.1:1")),
        };
        let off = SessionTitleConfig {
            sync_terminal: false,
            sync_native: false,
            ..cfg()
        };
        let report = apply(&title("T"), &off, &locals, &no_tty, Some(&ask_ok), false);
        assert_eq!(report.layers[0].detail, "terminal sync is off");
        assert_eq!(report.layers[1].detail, "native sync is off");
        assert_eq!(
            report.layers[2].status,
            Status::Done,
            "AskHuman layer is not gated"
        );
    }

    #[test]
    fn an_unidentified_caller_still_gets_the_local_layers() {
        let report = apply(
            &title("T"),
            &cfg(),
            &Locals::default(),
            &no_tty,
            None,
            false,
        );
        assert_eq!(report.layers.len(), 2);
        assert_eq!(report.layers[0].name, "terminal");
        assert_eq!(report.layers[1].detail, "caller not identified");
    }

    #[test]
    fn clear_reaches_only_the_askhuman_layer() {
        let locals = Locals {
            container: ContainerEnv {
                zellij: true,
                ..ContainerEnv::default()
            },
            antigravity: Some(antigravity_env("127.0.0.1:1")),
        };
        let report = apply(
            &Request::Clear,
            &cfg(),
            &locals,
            &no_tty,
            Some(&ask_ok),
            false,
        );
        assert_eq!(report.layers.len(), 1);
        assert_eq!(report.layers[0].name, "askhuman");
    }

    #[test]
    fn the_local_layers_run_while_the_daemon_call_is_in_flight() {
        // The ask closure waits for the terminal layer's tty probe; sequential execution would
        // deadlock this test.
        let (probed, probe_seen) = mpsc::channel::<()>();
        let probed = std::sync::Mutex::new(Some(probed));
        let tty = move || {
            if let Some(sender) = probed.lock().unwrap().take() {
                let _ = sender.send(());
            }
            None
        };
        let probe_seen = std::sync::Mutex::new(probe_seen);
        let ask = move |_: Publication<'_>| {
            let seen = probe_seen
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .is_ok();
            if seen {
                Layer::done("askhuman", "ok")
            } else {
                Layer::failed("askhuman", "the terminal layer never ran")
            }
        };
        let report = apply(
            &title("T"),
            &cfg(),
            &Locals::default(),
            &tty,
            Some(&ask),
            false,
        );
        assert_eq!(
            report.layers.last().unwrap().status,
            Status::Done,
            "{report:?}"
        );
    }

    #[test]
    fn the_daemons_answer_becomes_the_askhuman_layer() {
        use crate::client::SetSessionTitleOutcome as Outcome;
        let done = askhuman_layer(Outcome::Handled("updated claude:abcd1234: Fix".into()));
        assert_eq!(
            done,
            Layer::done("askhuman", "updated claude:abcd1234: Fix")
        );
        let skipped = askhuman_layer(Outcome::Handled(
            "skipped: no active session matched".into(),
        ));
        assert_eq!(skipped.status, Status::Skipped);
        assert_eq!(skipped.detail, "no active session matched");
        assert_eq!(
            askhuman_layer(Outcome::DaemonNotRunning).detail,
            "daemon not running"
        );
        let denied = askhuman_layer(Outcome::PermissionDenied(
            "Operation not permitted; access may be blocked by a sandbox".into(),
        ));
        assert_eq!(denied.status, Status::Failed);
        assert!(denied.detail.contains("blocked by a sandbox"));
        assert_eq!(
            askhuman_layer(Outcome::UnsupportedOrSilent).status,
            Status::Skipped
        );
    }

    #[test]
    fn the_report_renders_marks_and_the_shortening_note() {
        let report = Report {
            layers: vec![
                Layer::done("terminal", "renamed Rex window"),
                Layer::skipped("antigravity", "native sync is off"),
                Layer::failed("askhuman", "daemon not running"),
            ],
            truncated: true,
        };
        assert_eq!(
            report.lines(),
            [
                "✓ terminal: renamed Rex window",
                "– antigravity: native sync is off",
                "✗ askhuman: daemon not running",
                "note: the title was shortened to 64 characters",
            ]
        );
    }
}
