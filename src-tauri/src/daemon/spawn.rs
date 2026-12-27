//! Start the daemon through launchd or an enabled systemd user unit where available. Otherwise
//! detach it from the caller's terminal and send diagnostics to the daemon log.
//!
//! On macOS the daemon and its children need the current Aqua bootstrap namespace. A daemon
//! started between GUI sessions may still answer on its socket while AppKit and the login
//! keychain are unavailable. Retry through short login transitions and promote a genuinely
//! headless daemon once the GUI domain becomes available.

/// How to treat a daemon process that the platform service manager still reports as alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnPolicy {
    /// Leave an alive instance alone and report success; the caller polls the socket anyway.
    /// This is the normal path: the alive instance is usually one a sibling client just started.
    ReuseAlive,
    /// Tear the existing job down and start a fresh one even if its process is alive. Only for
    /// recovery from an instance that stays unresponsive.
    Replace,
}

/// Outcome of a daemon spawn request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnOutcome {
    /// Left an already-running managed job in place so the caller can wait for it or replace it if wedged.
    ReusedAlive { pid: Option<u32> },
    /// Started a new daemon under the platform service manager.
    StartedManaged { pid: Option<u32> },
    /// Spawned an unmanaged detached process (Linux, Windows, or macOS headless fallback).
    StartedDetached,
}

impl SpawnOutcome {
    pub fn pid(self) -> Option<u32> {
        match self {
            Self::ReusedAlive { pid } | Self::StartedManaged { pid } => pid,
            Self::StartedDetached => None,
        }
    }

    pub fn is_managed(self) -> bool {
        matches!(self, Self::ReusedAlive { .. } | Self::StartedManaged { .. })
    }
}

/// Classification of a managed daemon process that exited before becoming ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessExit {
    /// Exited with status 0 (for example, lost `daemon.lock` to a sibling or finished draining).
    Clean(String),
    /// Exited with a non-zero status/signal or disappeared from launchd.
    Failed(String),
}

pub async fn spawn_detached(
    policy: SpawnPolicy,
    spawn_lock: std::sync::Arc<crate::file_lock::FileLock>,
) -> std::io::Result<SpawnOutcome> {
    crate::development::routing::guard_fixture_program(
        crate::executable::launch_path()?.as_os_str(),
    )?;
    #[cfg(target_os = "macos")]
    {
        // Keep the lock held inside the blocking worker so cancelling the caller future cannot
        // release `spawn.lock` while `launchctl` is still running.
        spawn_blocking_holding_lock(spawn_lock, move || start_macos_daemon(policy)).await
    }
    #[cfg(not(target_os = "macos"))]
    let _ = policy;
    #[cfg(target_os = "linux")]
    {
        spawn_blocking_holding_lock(spawn_lock, || {
            match crate::integrations::login_item::start_systemd_daemon() {
                Ok(true) => return Ok(SpawnOutcome::StartedManaged { pid: None }),
                Ok(false) => {}
                Err(error) => {
                    eprintln!("askhuman: systemd start failed, launching directly: {error}")
                }
            }
            spawn_plain_detached().map(|()| SpawnOutcome::StartedDetached)
        })
        .await
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = spawn_lock;
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    {
        spawn_plain_detached().map(|()| SpawnOutcome::StartedDetached)
    }
    #[cfg(windows)]
    {
        spawn_windows_detached().map(|()| SpawnOutcome::StartedDetached)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "daemon spawning is unsupported on this platform",
        ))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
async fn spawn_blocking_holding_lock<T, F>(
    spawn_lock: std::sync::Arc<crate::file_lock::FileLock>,
    work: F,
) -> std::io::Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> std::io::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let _lock = spawn_lock;
        work()
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(windows)]
fn spawn_windows_detached() -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
        PROCESS_INFORMATION, STARTUPINFOW,
    };

    let exe = crate::executable::launch_path()?;
    let mut application: Vec<u16> = exe.as_os_str().encode_wide().collect();
    application.push(0);

    // `std::process::Command` must enable handle inheritance when it wires redirected stdio.
    // On Windows that can retain an unrelated caller pipeline in the daemon and its GUI children,
    // so a script capturing `AskHuman daemon start` never observes EOF. Create the background role
    // with inheritance explicitly disabled; `--background` makes the child append logs itself.
    let mut command_line = Vec::new();
    command_line.push(b'"' as u16);
    command_line.extend(exe.as_os_str().encode_wide());
    command_line.push(b'"' as u16);
    command_line.extend(" daemon run --background".encode_utf16());
    command_line.push(0);

    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    let environment = background_environment()?;
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            std::ptr::null(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(std::io::Error::last_os_error());
    }
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(())
}

#[cfg(windows)]
fn background_environment() -> std::io::Result<Vec<u16>> {
    use windows_sys::Win32::System::Environment::{
        FreeEnvironmentStringsW, GetEnvironmentStringsW,
    };
    // Preserve Windows' complete sorted block, including hidden drive-current-directory entries.
    unsafe {
        let block = GetEnvironmentStringsW();
        if block.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut pointer = block;
        let mut result = Vec::new();
        while *pointer != 0 {
            let mut length = 0;
            while *pointer.add(length) != 0 {
                length += 1;
            }
            let entry = std::slice::from_raw_parts(pointer, length);
            let name_end = entry
                .iter()
                .position(|ch| *ch == b'=' as u16)
                .unwrap_or(length);
            let name = String::from_utf16_lossy(&entry[..name_end]);
            if !crate::development::client_environment_key(&name) {
                result.extend_from_slice(entry);
                result.push(0);
            }
            pointer = pointer.add(length + 1);
        }
        FreeEnvironmentStringsW(block);
        result.push(0);
        if result.len() == 1 {
            result.push(0);
        }
        Ok(result)
    }
}

/// Prevent background roles from opening a second console while keeping ordinary CLI output.
pub fn configure_background(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// Spawn a GUI child without blocking the caller, and reap it when it exits on Unix.
// VERIFY: Exercise popup, warm popup, and GUI Host launch/exit on native macOS and Windows.
pub fn spawn_and_reap(command: &mut std::process::Command) -> std::io::Result<u32> {
    #[cfg(unix)]
    {
        let (sender, receiver) = std::sync::mpsc::channel::<std::process::Child>();
        // Allocate the waiter before spawning: a thread creation failure must not orphan a child.
        std::thread::Builder::new()
            .name("gui-child-reaper".into())
            .spawn(move || {
                if let Ok(mut child) = receiver.recv() {
                    let _ = child.wait();
                }
            })?;
        let child = command.spawn()?;
        let pid = child.id();
        if let Err(error) = sender.send(child) {
            // Recover ownership if the waiter unexpectedly disappears before receiving the child.
            let mut child = error.0;
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("GUI child reaper disconnected"));
        }
        Ok(pid)
    }
    #[cfg(not(unix))]
    {
        command.spawn().map(|child| child.id())
    }
}

/// 原始拉起方式：`setsid` 新建会话 + stdio 重定向到 daemon.log，直接继承当前会话上下文。
#[cfg(unix)]
fn spawn_plain_detached() -> std::io::Result<()> {
    use super::lifecycle;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let exe = crate::executable::launch_path()?;
    if let Some(dir) = lifecycle::log_path().parent() {
        std::fs::create_dir_all(dir)?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(lifecycle::log_path())?;
    let log_err = log.try_clone()?;

    let mut cmd = Command::new(exe);
    if let Some(home) = crate::development::routing::background_account_home() {
        cmd.env("HOME", home);
    }
    crate::development::clear_client_context(&mut cmd);
    cmd.arg("daemon")
        .arg("run")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    // 新建会话，彻底脱离调用方的控制终端 / 进程组（终端关闭不会带走 daemon）。
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn()?;
    Ok(())
}

// ===== macOS：经 GUI launchd 域拉起 =====

#[cfg(target_os = "macos")]
const DAEMON_LAUNCHD_LABEL: &str = "com.naituw.humaninloop.daemon";

#[cfg(target_os = "macos")]
pub(crate) fn is_macos_headless() -> bool {
    static HEADLESS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HEADLESS.get_or_init(|| {
        // The fallback calls setsid and disconnects stdin. Check the running process so a
        // surviving older CLI or MCP can start this binary without passing a new flag.
        let pid = std::process::id();
        if unsafe { libc::getsid(0) } != pid as libc::pid_t
            || unsafe { libc::isatty(libc::STDIN_FILENO) } == 1
        {
            return false;
        }
        let label = instance_launchd_label(&crate::paths::config_dir());
        launchd_job(&gui_domain(), &label)
            .as_deref()
            .and_then(launchd_print_pid)
            != Some(pid)
    })
}

#[cfg(target_os = "macos")]
fn gui_domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}

#[cfg(target_os = "macos")]
pub(super) fn macos_gui_available() -> std::io::Result<bool> {
    gui_domain_exists(&gui_domain())
}

#[cfg(target_os = "macos")]
fn gui_domain_exists(domain: &str) -> std::io::Result<bool> {
    let output = std::process::Command::new("/bin/launchctl")
        .args(["print", domain])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .output()?;
    match output.status.code() {
        Some(0) => Ok(true),
        // launchctl's "Could not find specified domain" status.
        Some(112) => Ok(false),
        _ => Err(launchctl_error("print GUI domain", &output)),
    }
}

#[cfg(target_os = "macos")]
fn launchctl_error(action: &str, output: &std::process::Output) -> std::io::Error {
    let stderr = String::from_utf8_lossy(&output.stderr[..output.stderr.len().min(1024)]);
    let detail = stderr.trim().replace('\n', " ");
    let message = format!("launchctl {action} failed ({}): {detail}", output.status);
    let permission_denied = output.status.code() == Some(13)
        || detail.contains("Permission denied")
        || detail.contains("Operation not permitted");
    if permission_denied {
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, message)
    } else {
        std::io::Error::other(message)
    }
}

#[cfg(target_os = "macos")]
fn start_macos_daemon(policy: SpawnPolicy) -> std::io::Result<SpawnOutcome> {
    use std::time::{Duration, Instant};

    let domain = gui_domain();
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut stage = LaunchStage::Prepare;
    let launched = retry_gui_launch_outcome(
        || {
            if !gui_domain_exists(&domain)? {
                return Ok(None);
            }
            spawn_via_gui_launchd(&domain, policy, false, &mut stage).map(Some)
        },
        || {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(250));
            true
        },
    )?;
    match launched {
        Some(outcome) => Ok(outcome),
        None => spawn_plain_detached().map(|()| SpawnOutcome::StartedDetached),
    }
}

#[cfg(target_os = "macos")]
fn retry_gui_launch_outcome<T>(
    mut attempt: impl FnMut() -> std::io::Result<Option<T>>,
    mut retry: impl FnMut() -> bool,
) -> std::io::Result<Option<T>> {
    loop {
        let result = attempt();
        let done = match &result {
            Ok(Some(_)) => true,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => true,
            _ => false,
        };
        if done || !retry() {
            return result;
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
fn retry_gui_launch(
    mut attempt: impl FnMut() -> std::io::Result<bool>,
    retry: impl FnMut() -> bool,
) -> std::io::Result<bool> {
    retry_gui_launch_outcome(|| attempt().map(|ready| ready.then_some(())), retry)
        .map(|ready| ready.is_some())
}

#[cfg(target_os = "macos")]
pub(super) fn start_macos_gui_successor() -> std::io::Result<()> {
    use std::time::{Duration, Instant};

    crate::development::routing::guard_fixture_program(
        crate::executable::launch_path()?.as_os_str(),
    )?;
    start_macos_gui_successor_with(&super::lifecycle::spawn_lock_path(), || {
        let domain = gui_domain();
        let config_dir = crate::paths::config_dir();
        let label = instance_launchd_label(&config_dir);
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut stage = LaunchStage::Prepare;
        let launched = retry_gui_launch_outcome(
            || {
                if !gui_domain_exists(&domain)? {
                    return Ok(None);
                }
                let outcome =
                    spawn_via_gui_launchd(&domain, SpawnPolicy::Replace, true, &mut stage)?;
                let pid = outcome.pid().or_else(|| {
                    launchd_job(&domain, &label)
                        .as_deref()
                        .and_then(launchd_print_pid)
                });
                Ok(Some(pid))
            },
            || {
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(250));
                true
            },
        )?;
        let Some(pid) = launched else {
            return Err(std::io::Error::other(
                "GUI launchd domain is unavailable for Aqua successor",
            ));
        };
        pid.ok_or_else(|| {
            std::io::Error::other("launchd did not report a PID for the Aqua successor")
        })
    })
}

#[cfg(target_os = "macos")]
fn start_macos_gui_successor_with(
    spawn_lock: &std::path::Path,
    mut launch: impl FnMut() -> std::io::Result<u32>,
) -> std::io::Result<()> {
    // Non-blocking lock: never hold daemon.lock while waiting on another starter.
    let Some(_guard) = crate::file_lock::FileLock::try_exclusive(spawn_lock)? else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "another process is already starting the daemon",
        ));
    };
    let pid = launch()?;
    if pid == 0 {
        return Err(std::io::Error::other(
            "launchd did not report a valid PID for the Aqua successor",
        ));
    }
    Ok(())
}

/// Inspect whether a managed daemon process has exited since launch (macOS) off the async thread.
pub(crate) async fn spawned_process_exited_async(expected_pid: Option<u32>) -> Option<ProcessExit> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(move || spawned_process_exited(expected_pid))
            .await
            .ok()
            .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = expected_pid;
        None
    }
}

#[cfg(target_os = "macos")]
fn spawned_process_exited(expected_pid: Option<u32>) -> Option<ProcessExit> {
    let domain = gui_domain();
    let label = instance_launchd_label(&crate::paths::config_dir());
    classify_process_exit(
        launchd_query_job(&domain, &label).ok().as_ref(),
        expected_pid,
    )
}

#[cfg(target_os = "macos")]
fn classify_process_exit(
    query: Option<&LaunchdJobQuery>,
    expected_pid: Option<u32>,
) -> Option<ProcessExit> {
    match query {
        Some(LaunchdJobQuery::NotLoaded) => Some(ProcessExit::Failed(
            "launchd job is no longer loaded".to_string(),
        )),
        Some(LaunchdJobQuery::Loaded(snap))
            if snap.pid.is_none()
                && snap.state.as_deref() == Some("not running")
                && (snap.runs.unwrap_or(0) >= 1 || expected_pid.is_some()) =>
        {
            if snap.last_exit_code.as_deref() == Some("0") {
                Some(ProcessExit::Clean(snap.format_summary()))
            } else {
                Some(ProcessExit::Failed(snap.format_summary()))
            }
        }
        _ => None,
    }
}

/// Collect a privacy-safe diagnostic summary of the managed service state off the async thread.
pub(crate) async fn startup_diagnostic_async() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            tokio::task::spawn_blocking(startup_diagnostic),
        )
        .await
        .ok()
        .and_then(|res| res.ok())
        .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn startup_diagnostic() -> Option<String> {
    let domain = gui_domain();
    let label = instance_launchd_label(&crate::paths::config_dir());
    let job_result = launchd_query_job(&domain, &label);
    let domain_listing = launchctl_print(&domain);
    match &job_result {
        Ok(job) => format_startup_diagnostic(Some(job), None, domain_listing.as_deref()),
        Err(error) => {
            format_startup_diagnostic(None, Some(error.kind()), domain_listing.as_deref())
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
enum LaunchdJobQuery {
    NotLoaded,
    Loaded(LaunchdJobSnapshot),
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LaunchdJobSnapshot {
    pid: Option<u32>,
    state: Option<String>,
    runs: Option<u64>,
    last_exit_code: Option<String>,
}

#[cfg(target_os = "macos")]
impl LaunchdJobSnapshot {
    fn is_pending_start(&self) -> bool {
        self.pid.is_none() && matches!(self.state.as_deref(), Some("spawn scheduled" | "submitted"))
    }

    fn format_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(state) = &self.state {
            parts.push(format!("state={state}"));
        }
        if let Some(pid) = self.pid {
            parts.push(format!("pid={pid}"));
        }
        if let Some(runs) = self.runs {
            parts.push(format!("runs={runs}"));
        }
        if let Some(exit_code) = &self.last_exit_code {
            parts.push(format!("last_exit_code={exit_code}"));
        }
        if parts.is_empty() {
            "state=unknown".to_string()
        } else {
            parts.join(" ")
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchStage {
    /// Inspect the existing service and, if rebuilding, write the plist and boot out any stale job.
    Prepare,
    /// Plist written and stale job booted out (if any); waiting for `launchctl bootstrap`.
    Bootstrap,
    /// Service is registered; waiting for explicit `launchctl kickstart -p`.
    Kickstart,
}

#[cfg(target_os = "macos")]
fn launchd_job_snapshot(text: &str) -> LaunchdJobSnapshot {
    let mut snap = LaunchdJobSnapshot::default();
    for line in text.lines() {
        // Top-level service properties are indented by exactly one tab; nested blocks use two+.
        if !line.starts_with('\t') || line.starts_with("\t\t") {
            continue;
        }
        let key_val = &line[1..];
        if snap.pid.is_none() {
            if let Some(v) = key_val.strip_prefix("pid = ") {
                snap.pid = v.trim().parse().ok();
                continue;
            }
        }
        if snap.state.is_none() {
            if let Some(v) = key_val.strip_prefix("state = ") {
                snap.state = Some(v.trim().to_string());
                continue;
            }
        }
        if snap.runs.is_none() {
            if let Some(v) = key_val.strip_prefix("runs = ") {
                snap.runs = v.trim().parse().ok();
                continue;
            }
        }
        if snap.last_exit_code.is_none() {
            if let Some(v) = key_val.strip_prefix("last exit code = ") {
                snap.last_exit_code = Some(v.trim().to_string());
            }
        }
    }
    snap
}

#[cfg(target_os = "macos")]
fn launchd_domain_on_demand_count(listing: &str) -> Option<u64> {
    for line in listing.lines() {
        if !line.starts_with('\t') || line.starts_with("\t\t") {
            continue;
        }
        if let Some(v) = line[1..].strip_prefix("on-demand count = ") {
            return v.trim().parse().ok();
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn parse_kickstart_pid(stdout: &str) -> Option<u32> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Newer macOS prints a bare PID ("62395"); earlier releases print a colon-prefixed line
    // ("service spawned with pid: 8675309" / "service already running: 1234").
    let candidate = if let Some((prefix, rest)) = trimmed.split_once(':') {
        if !prefix.trim_start().starts_with("service ") {
            return None;
        }
        rest.trim()
    } else {
        trimmed
    };
    candidate.parse::<u32>().ok().filter(|&pid| pid > 0)
}

#[cfg(target_os = "macos")]
fn format_startup_diagnostic(
    job: Option<&LaunchdJobQuery>,
    job_error: Option<std::io::ErrorKind>,
    domain_listing: Option<&str>,
) -> Option<String> {
    let mut parts = Vec::new();
    match job {
        Some(LaunchdJobQuery::NotLoaded) => parts.push("job=not loaded".to_string()),
        Some(LaunchdJobQuery::Loaded(snap)) => parts.push(snap.format_summary()),
        None => {
            if let Some(kind) = job_error {
                let label = match kind {
                    std::io::ErrorKind::PermissionDenied => "permission_denied",
                    _ => "query_failed",
                };
                parts.push(format!("launchctl_error={label}"));
            }
        }
    }
    if let Some(count) = domain_listing
        .and_then(launchd_domain_on_demand_count)
        .filter(|&n| n > 0)
    {
        parts.push(format!("on_demand_count={count}"));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(target_os = "macos")]
fn launch_gui_job_step(
    policy: SpawnPolicy,
    stage: &mut LaunchStage,
    query_job: &mut impl FnMut() -> std::io::Result<LaunchdJobQuery>,
    write_plist: &mut impl FnMut() -> std::io::Result<()>,
    bootout: &mut impl FnMut() -> std::io::Result<()>,
    bootstrap: &mut impl FnMut() -> std::io::Result<()>,
    kickstart: &mut impl FnMut() -> std::io::Result<Option<u32>>,
) -> std::io::Result<SpawnOutcome> {
    if *stage == LaunchStage::Prepare {
        let query = query_job()?;
        let needs_bootout = match (policy, query) {
            (SpawnPolicy::ReuseAlive, LaunchdJobQuery::Loaded(snap)) if snap.pid.is_some() => {
                return Ok(SpawnOutcome::ReusedAlive { pid: snap.pid });
            }
            (SpawnPolicy::ReuseAlive, LaunchdJobQuery::Loaded(snap)) if snap.is_pending_start() => {
                // Preserve the existing registration and satisfy on-demand launchd with an explicit kickstart.
                *stage = LaunchStage::Kickstart;
                false
            }
            (SpawnPolicy::ReuseAlive, LaunchdJobQuery::Loaded(snap))
                if snap.state.as_deref() != Some("not running") =>
            {
                let state = snap.state.as_deref().unwrap_or("unknown");
                return Err(std::io::Error::other(format!(
                    "launchd job is in transitional state '{state}'"
                )));
            }
            // Rebuild an inactive job under spawn.lock to refresh plist/env and clear launchd's
            // 10-second ThrottleInterval history.
            (SpawnPolicy::ReuseAlive | SpawnPolicy::Replace, LaunchdJobQuery::Loaded(_)) => true,
            (SpawnPolicy::ReuseAlive | SpawnPolicy::Replace, LaunchdJobQuery::NotLoaded) => false,
        };
        if *stage == LaunchStage::Prepare {
            write_plist()?;
            if needs_bootout {
                bootout()?;
            }
            *stage = LaunchStage::Bootstrap;
        }
    }

    if *stage == LaunchStage::Bootstrap {
        bootstrap()?;
        *stage = LaunchStage::Kickstart;
    }

    match kickstart() {
        Ok(pid) => Ok(SpawnOutcome::StartedManaged { pid }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // The service disappeared before kickstart ran; re-inspect and re-register on retry.
            *stage = LaunchStage::Prepare;
            Err(error)
        }
        Err(error) => Err(error),
    }
}

/// The account's home directory from the user database. Unlike `$HOME` it cannot be overridden
/// by a caller that wants a throwaway profile.
#[cfg(target_os = "macos")]
fn account_home() -> Option<std::path::PathBuf> {
    crate::paths::account::home().ok()
}

/// Whether two directories are the same place, looking through symlinks when both exist.
#[cfg(target_os = "macos")]
fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Whether the daemon of `config_dir` must not use the production launchd label.
///
/// That is every instance (a pinned Dev or isolated target), and also any process whose config directory is not
/// the account's own `~/.askhuman`, e.g. a sandbox that only overrides `$HOME`. The label is
/// global to the `gui/<uid>` domain, so sharing it would let such a daemon `bootout` the user's
/// real one. When the account's home is unknown the instance flag alone decides, as before.
#[cfg(target_os = "macos")]
fn needs_isolated_label(
    dev_instance: bool,
    config_dir: &std::path::Path,
    account_home: Option<&std::path::Path>,
) -> bool {
    if dev_instance {
        return true;
    }
    match account_home {
        Some(home) => !same_dir(config_dir, &home.join(".askhuman")),
        None => false,
    }
}

/// Production 沿用登录项的固定 label；Dev Instance 以及配置目录不是账户自己的 `~/.askhuman`
/// 的进程（例如只覆盖了 `$HOME` 的沙箱）按配置目录生成稳定后缀，避免多个工作树、沙箱以及
/// production daemon 在同一个 `gui/<uid>` domain 内互相 bootout。
#[cfg(target_os = "macos")]
fn launchd_label(config_dir: &std::path::Path, isolated: bool) -> String {
    if !isolated {
        return DAEMON_LAUNCHD_LABEL.to_string();
    }

    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    let digest = Sha256::digest(config_dir.to_string_lossy().as_bytes());
    let mut suffix = String::with_capacity(16);
    for byte in &digest[..8] {
        write!(&mut suffix, "{byte:02x}").expect("writing to String cannot fail");
    }
    format!("{}{suffix}", instance_label_prefix())
}

/// What every per-instance label starts with; the production label does not.
#[cfg(target_os = "macos")]
fn instance_label_prefix() -> String {
    format!("{DAEMON_LAUNCHD_LABEL}.instance.")
}

#[cfg(target_os = "macos")]
fn instance_launchd_label(config_dir: &std::path::Path) -> String {
    let isolated = needs_isolated_label(
        crate::dev_instance::is_dev_instance()
            || crate::development::routing::shared_writes_blocked(),
        config_dir,
        account_home().as_deref(),
    );
    launchd_label(config_dir, isolated)
}

/// Bootstraps and explicitly kickstarts a `daemon run` job in the `gui/<uid>` launchd domain so
/// the daemon lands in the Aqua session even when the domain is in on-demand-only mode.
///
/// Forwards HOME / TMPDIR / PATH and every `ASKHUMAN_*` environment variable (the pinned target,
/// mock API bases, ...), which keeps the semantics of perf and isolated callers.
#[cfg(target_os = "macos")]
fn spawn_via_gui_launchd(
    domain: &str,
    policy: SpawnPolicy,
    wait_for_handoff: bool,
    stage: &mut LaunchStage,
) -> std::io::Result<SpawnOutcome> {
    use super::lifecycle;

    let exe = crate::executable::launch_path()?;
    let log = lifecycle::log_path();
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }

    let config_dir = crate::paths::config_dir();
    let label = instance_launchd_label(&config_dir);
    let plist_path = config_dir.join("daemon-launchd.plist");

    // Forward isolation/configuration environment variables: HOME/TMPDIR/PATH + all ASKHUMAN_*.
    let mut env_xml = String::new();
    for key in ["HOME", "TMPDIR", "PATH"] {
        if key == "HOME" {
            if let Some(home) = crate::development::routing::background_account_home() {
                env_xml.push_str(&plist_env_entry(key, &home.to_string_lossy()));
                continue;
            }
        }
        if let Ok(v) = std::env::var(key) {
            env_xml.push_str(&plist_env_entry(key, &v));
        }
    }
    env_xml.push_str(&askhuman_env_xml(std::env::vars_os()));

    let plist = launchd_plist_contents(
        &exe.display().to_string(),
        &log.display().to_string(),
        &label,
        &env_xml,
        wait_for_handoff,
    );

    launch_gui_job_step(
        policy,
        stage,
        &mut || launchd_query_job(domain, &label),
        &mut || std::fs::write(&plist_path, &plist),
        &mut || launchd_bootout_checked(domain, &label),
        &mut || launchd_bootstrap(domain, &plist_path),
        &mut || launchd_kickstart(domain, &label),
    )
}

#[cfg(target_os = "macos")]
fn launchd_plist_contents(
    exe: &str,
    log: &str,
    label: &str,
    env_xml: &str,
    wait_for_handoff: bool,
) -> String {
    let handoff_arg = if wait_for_handoff {
        "\n        <string>--wait-for-gui-handoff</string>"
    } else {
        ""
    };
    // Omit RunAtLoad: macOS defers RunAtLoad when the GUI domain is in on-demand-only mode, and
    // pairing RunAtLoad with an explicit kickstart triggers a 10-second ThrottleInterval block if
    // the first run exits quickly. Always start the dynamic runtime job via explicit `kickstart`.
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>daemon</string>
        <string>run</string>{handoff_arg}
    </array>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
    <key>EnvironmentVariables</key>
    <dict>
{env_xml}    </dict>
</dict>
</plist>
"#,
        label = xml_escape(label),
        exe = xml_escape(exe),
        log = xml_escape(log),
    )
}

/// Every `ASKHUMAN_*` entry of `vars` as plist entries, in the given order. Non-Unicode entries
/// are skipped: `std::env::vars()` would panic on one (release builds abort), whichever variable
/// it belongs to, and a plist string cannot carry it.
#[cfg(target_os = "macos")]
fn askhuman_env_xml(
    vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> String {
    let mut xml = String::new();
    for (key, value) in vars {
        let (Some(key), Some(value)) = (key.to_str(), value.to_str()) else {
            continue;
        };
        if key.starts_with("ASKHUMAN_") && !crate::development::client_environment_key(key) {
            xml.push_str(&plist_env_entry(key, value));
        }
    }
    xml
}

/// 生成一条 plist `EnvironmentVariables` 子项（key/value 均做 XML 转义）。
#[cfg(target_os = "macos")]
fn plist_env_entry(key: &str, value: &str) -> String {
    format!(
        "        <key>{}</key>\n        <string>{}</string>\n",
        xml_escape(key),
        xml_escape(value)
    )
}

/// 最小 XML 转义（路径/值理论上可能含 & < >）。
#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Query `launchctl print <domain>/<label>`, distinguishing "not loaded" (exit 113) from
/// permission or other launchctl errors.
#[cfg(target_os = "macos")]
fn launchd_query_job(domain: &str, label: &str) -> std::io::Result<LaunchdJobQuery> {
    use std::process::{Command, Stdio};

    let output = Command::new("/bin/launchctl")
        .args(["print", &format!("{domain}/{label}")])
        .stdin(Stdio::null())
        .output()?;
    match output.status.code() {
        Some(0) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            Ok(LaunchdJobQuery::Loaded(launchd_job_snapshot(&stdout)))
        }
        // launchctl's "Could not find service" status.
        Some(113) => Ok(LaunchdJobQuery::NotLoaded),
        _ => Err(launchctl_error("print service", &output)),
    }
}

/// Register a plist with the user's GUI launchd domain.
#[cfg(target_os = "macos")]
fn launchd_bootstrap(domain: &str, plist_path: &std::path::Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};

    let output = Command::new("/bin/launchctl")
        .args(["bootstrap", domain])
        .arg(plist_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(launchctl_error("bootstrap GUI domain", &output))
    }
}

/// Remove a job from the domain, tolerating an already-absent service (113 / 3) while surfacing
/// permission or domain failures.
#[cfg(target_os = "macos")]
fn launchd_bootout_checked(domain: &str, label: &str) -> std::io::Result<()> {
    use std::process::{Command, Stdio};

    let output = Command::new("/bin/launchctl")
        .args(["bootout", &format!("{domain}/{label}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()?;
    match output.status.code() {
        // 0 = removed; 113 = Could not find service; 3 = No such process (already gone).
        Some(0 | 3 | 113) => Ok(()),
        _ => Err(launchctl_error("bootout service", &output)),
    }
}

/// Explicitly demand immediate execution of a registered service without killing a live process.
#[cfg(target_os = "macos")]
fn launchd_kickstart(domain: &str, label: &str) -> std::io::Result<Option<u32>> {
    use std::process::{Command, Stdio};

    let output = Command::new("/bin/launchctl")
        .args(["kickstart", "-p", &format!("{domain}/{label}")])
        .stdin(Stdio::null())
        .output()?;
    match output.status.code() {
        Some(0) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            Ok(parse_kickstart_pid(&stdout))
        }
        // launchctl's "Could not find service" status: signal the stage machine to re-register.
        Some(113) => {
            let error = launchctl_error("kickstart service", &output);
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                error.to_string(),
            ))
        }
        _ => Err(launchctl_error("kickstart service", &output)),
    }
}

/// `launchctl print <target>` for a domain or a service in it; `None` when launchd does not know the target.
#[cfg(target_os = "macos")]
fn launchctl_print(target: &str) -> Option<String> {
    use std::process::{Command, Stdio};

    let out = Command::new("/bin/launchctl")
        .args(["print", target])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "macos")]
fn launchd_job(domain: &str, label: &str) -> Option<String> {
    launchctl_print(&format!("{domain}/{label}"))
}

/// Remove a job from the domain, ending its process if it still runs. Whether launchd reported success;
/// a job that is not loaded is an error to `launchctl` and nothing to undo here.
#[cfg(target_os = "macos")]
fn launchd_bootout(domain: &str, label: &str) -> bool {
    use std::process::{Command, Stdio};

    Command::new("/bin/launchctl")
        .args(["bootout", &format!("{domain}/{label}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(target_os = "macos")]
fn launchd_print_pid(text: &str) -> Option<u32> {
    text.lines()
        .find_map(|line| line.strip_prefix("\tpid = ")?.trim().parse().ok())
}

/// The plist a job was loaded from (`path = …` at the job's top level).
#[cfg(target_os = "macos")]
fn launchd_print_path(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix("\tpath = ").map(str::trim))
}

/// Parse `launchctl print <service>` output. Only the service's own top-level `state = …` line
/// counts (endpoint sub-blocks also print `state = active`); an explicit `pid = …` line is the
/// strongest signal and appears only while the process exists.
#[cfg(target_os = "macos")]
fn launchd_print_reports_alive(text: &str) -> bool {
    if launchd_print_pid(text).is_some() {
        return true;
    }
    let mut top_level_state: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        // Top-level keys are indented by exactly one tab; nested blocks use two or more.
        if top_level_state.is_none() && line.starts_with('\t') && !line.starts_with("\t\t") {
            if let Some(value) = trimmed.strip_prefix("state = ") {
                top_level_state = Some(value.trim());
            }
        }
    }
    matches!(top_level_state, Some(state) if state != "not running")
}

// ===== Releasing the launchd jobs of instances that are gone =====
//
// launchd keeps a job registered after its process has exited. The only thing that ever removed one was the next spawn
// under the same label (`spawn_via_gui_launchd` boots the previous residue out first), and a throwaway instance has a label
// of its own that is never spawned again. Each one therefore left a dead job in the user's launchd domain until the next
// logout: hundreds after a stretch of testing. Two things release them now, and neither needs a timer or a retry:
// the stop commands unload the job of the instance they stopped, and the daemons a person works with sweep the jobs
// whose plist is gone for good.
//
// A stop is confirmed when the daemon's endpoint is gone, and launchd notices that the process has exited a few
// milliseconds later. A stop command that looks at the job right away can therefore still find the daemon it just
// stopped listed as running. It reads the pid of that daemon before it asks for the stop, and recognises the process
// when it looks again.

/// The process launchd runs as the daemon of this instance, for an instance that has a job of its own. Read before the
/// daemon is asked to stop and handed to [`release_stopped_instance_job`] afterwards.
pub fn instance_job_pid() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        instance_job_pid_in(&gui_domain())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn instance_job_pid_in(domain: &str) -> Option<u32> {
    let label = instance_launchd_label(&crate::paths::config_dir());
    if !label.starts_with(&instance_label_prefix()) {
        return None;
    }
    launchd_job(domain, &label)
        .as_deref()
        .and_then(launchd_print_pid)
}

/// Unload the launchd job of an instance whose daemon was just stopped on purpose (`daemon stop`, `dev disable`).
/// `stopped` is what [`instance_job_pid`] returned before the stop was asked for.
///
/// The production label is never touched: it is a single job that every start reuses. An instance's job goes only
/// when the daemon no longer accepts connections, nothing can be starting a daemon under the label (the spawn lock is
/// free), and the only process launchd still lists for the job, if any, is the daemon that was stopped. A job that
/// runs another process is a successor that a sibling client started right after the stop, and is left alone.
pub fn release_stopped_instance_job(stopped: Option<u32>) {
    #[cfg(target_os = "macos")]
    release_instance_job(&gui_domain(), stopped);
    #[cfg(not(target_os = "macos"))]
    let _ = stopped;
}

#[cfg(target_os = "macos")]
fn release_instance_job(domain: &str, stopped: Option<u32>) -> bool {
    let config_dir = crate::paths::config_dir();
    // Taking the lock would create a directory that is already gone, and the job of an instance that is gone is
    // swept anyway.
    if !config_dir.is_dir() {
        return false;
    }
    // A daemon that still accepts connections has not stopped, whatever launchd lists for it.
    if accepts_connections(&crate::ipc::transport::socket_path()) {
        return false;
    }
    release_idle_job(
        &instance_launchd_label(&config_dir),
        &super::lifecycle::spawn_lock_path(),
        stopped,
        |label| launchd_job(domain, label),
        |label| launchd_bootout(domain, label),
    )
}

/// Whether something is listening on the unix socket at `socket`. A daemon that is shutting down keeps its listener
/// until it has cleaned up, and a socket file that nobody listens on any more refuses the connection.
#[cfg(target_os = "macos")]
fn accepts_connections(socket: &std::path::Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

/// The decision behind [`release_stopped_instance_job`], with launchd behind two closures.
#[cfg(target_os = "macos")]
fn release_idle_job(
    label: &str,
    spawn_lock: &std::path::Path,
    stopped: Option<u32>,
    job: impl FnOnce(&str) -> Option<String>,
    bootout: impl FnOnce(&str) -> bool,
) -> bool {
    if !label.starts_with(&instance_label_prefix()) {
        return false;
    }
    // A starter holds this lock from before it writes the plist until its daemon answers or it gives up. The job it
    // is starting is the one that is wanted, so never wait for it: not getting the lock means leaving the job alone.
    let Ok(Some(_no_starter)) = crate::file_lock::FileLock::try_exclusive(spawn_lock) else {
        return false;
    };
    match job(label) {
        // Not loaded.
        None => false,
        // A process is (about to be) running under it, and it is not the daemon that was stopped.
        Some(text) if launchd_print_reports_alive(&text) && !lists_process(&text, stopped) => false,
        // Nothing runs under it, or only the daemon that was stopped, which is on its way out: unloading the job
        // ends that process if it is still there and waits for it.
        Some(_) => bootout(label),
    }
}

/// Whether `launchctl print <job>` lists the process `pid` as the job's own.
#[cfg(target_os = "macos")]
fn lists_process(text: &str, pid: Option<u32>) -> bool {
    pid.is_some() && launchd_print_pid(text) == pid
}

/// Whether this daemon looks after the jobs of instances that are gone: the ones a person works with do, the
/// production daemon and a Dev Instance. A throwaway sandbox does not. A test run starts many of those, and each would
/// repeat a scan that costs one `launchctl` call per job that is left.
#[cfg(target_os = "macos")]
pub(super) fn sweeps_orphaned_instance_jobs() -> bool {
    use crate::development::routing::{inherited, TargetKind};

    let dev_instance = inherited()
        .ok()
        .flatten()
        .is_some_and(|target| target.kind == TargetKind::Dev);
    sweeps_for(
        &instance_launchd_label(&crate::paths::config_dir()),
        dev_instance,
    )
}

#[cfg(target_os = "macos")]
fn sweeps_for(own_label: &str, dev_instance: bool) -> bool {
    dev_instance || !own_label.starts_with(&instance_label_prefix())
}

/// Unload every instance job that nothing can bring back, and say how many that was.
///
/// A job is released when it has no process and the plist it was loaded from no longer exists. Every spawn writes that
/// plist before it bootstraps, so no spawn can be about to use the label of a job like that. The one window is a
/// directory that is deleted and created again at the same path within the few milliseconds between two `launchctl`
/// calls.
#[cfg(target_os = "macos")]
pub(super) fn release_orphaned_instance_jobs() -> usize {
    let domain = gui_domain();
    let Some(listing) = launchctl_print(&domain) else {
        return 0;
    };
    release_orphaned_jobs(
        &listing,
        |label| launchd_job(&domain, label),
        path_is_gone,
        |label| launchd_bootout(&domain, label),
    )
}

/// The sweep behind [`release_orphaned_instance_jobs`], with launchd and the file system behind closures.
#[cfg(target_os = "macos")]
fn release_orphaned_jobs(
    listing: &str,
    job: impl Fn(&str) -> Option<String>,
    path_is_gone: impl Fn(&std::path::Path) -> bool,
    mut bootout: impl FnMut(&str) -> bool,
) -> usize {
    let mut released = 0;
    for label in idle_instance_labels(listing) {
        let orphaned = job(label).is_some_and(|text| job_is_orphaned(&text, &path_is_gone));
        if orphaned && bootout(label) {
            released += 1;
        }
    }
    released
}

/// The instance jobs that the services table of `launchctl print <domain>` shows without a process.
///
/// A row of that table is `<pid> <last exit status> <label>`, with a pid of 0 for a job that has no process.
#[cfg(target_os = "macos")]
fn idle_instance_labels(listing: &str) -> Vec<&str> {
    let prefix = instance_label_prefix();
    let mut labels = Vec::new();
    let mut in_table = false;
    for line in listing.lines() {
        if !in_table {
            in_table = line == "\tservices = {";
            continue;
        }
        if line == "\t}" {
            break;
        }
        let mut cells = line.split_whitespace();
        if let (Some("0"), Some(_status), Some(label)) = (cells.next(), cells.next(), cells.next())
        {
            if label.starts_with(&prefix) {
                labels.push(label);
            }
        }
    }
    labels
}

/// Whether `launchctl print <job>` describes a job that nothing can bring back: it has no process (a job that was just
/// bootstrapped counts as running, the same test the spawn path uses) and its plist is gone.
#[cfg(target_os = "macos")]
fn job_is_orphaned(text: &str, path_is_gone: impl Fn(&std::path::Path) -> bool) -> bool {
    !launchd_print_reports_alive(text)
        && launchd_print_path(text).is_some_and(|path| path_is_gone(std::path::Path::new(path)))
}

/// Whether `path` is known not to exist. Any other failure to look is not an answer.
#[cfg(target_os = "macos")]
fn path_is_gone(path: &std::path::Path) -> bool {
    matches!(std::fs::metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn production_and_isolated_launchd_labels_do_not_collide() {
        let production = launchd_label(Path::new("/Users/test/.askhuman"), false);
        let dev_a = launchd_label(Path::new("/work/a/.askhuman-dev/home"), true);
        let dev_a_again = launchd_label(Path::new("/work/a/.askhuman-dev/home"), true);
        let dev_b = launchd_label(Path::new("/work/b/.askhuman-dev/home"), true);

        assert_eq!(production, DAEMON_LAUNCHD_LABEL);
        assert_eq!(dev_a, dev_a_again);
        assert_ne!(dev_a, production);
        assert_ne!(dev_a, dev_b);
        assert!(dev_a.starts_with(&format!("{DAEMON_LAUNCHD_LABEL}.instance.")));
    }

    #[test]
    fn the_account_own_config_dir_keeps_the_production_label() {
        let home = Path::new("/Users/test");
        let config = home.join(".askhuman");
        assert!(!needs_isolated_label(false, &config, Some(home)));
        // A trailing slash or a `.` segment is the same place.
        assert!(!needs_isolated_label(
            false,
            Path::new("/Users/test/./.askhuman/"),
            Some(home)
        ));
    }

    #[test]
    fn a_home_only_sandbox_gets_its_own_label() {
        // `HOME=/tmp/sandbox` moves the config dir without pinning an instance target.
        let account = Path::new("/Users/test");
        let sandbox = Path::new("/tmp/sandbox/.askhuman");
        assert!(needs_isolated_label(false, sandbox, Some(account)));
        let production = launchd_label(&account.join(".askhuman"), false);
        let isolated = launchd_label(sandbox, true);
        assert_ne!(isolated, production);
        assert_ne!(
            isolated,
            launchd_label(Path::new("/tmp/other/.askhuman"), true)
        );
    }

    #[test]
    fn forwarded_askhuman_env_skips_non_unicode_entries() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let vars = vec![
            (
                OsString::from("ASKHUMAN_SAMPLE"),
                OsString::from("/tmp/a&b"),
            ),
            (OsString::from("UNRELATED"), OsString::from("x")),
            // A non-Unicode entry makes `std::env::vars()` panic, whichever variable holds it.
            (
                OsString::from("OTHER"),
                OsString::from_vec(b"caf\xff".to_vec()),
            ),
            (
                OsString::from("ASKHUMAN_BAD"),
                OsString::from_vec(b"caf\xff".to_vec()),
            ),
            (
                OsString::from_vec(b"ASKHUMAN_\xff".to_vec()),
                OsString::from("v"),
            ),
            (OsString::from("ASKHUMAN_MOCK"), OsString::from("1")),
        ];
        assert_eq!(
            askhuman_env_xml(vars.into_iter()),
            format!(
                "{}{}",
                plist_env_entry("ASKHUMAN_SAMPLE", "/tmp/a&b"),
                plist_env_entry("ASKHUMAN_MOCK", "1")
            )
        );
    }

    #[test]
    fn an_instance_is_isolated_even_in_the_default_directory() {
        let home = Path::new("/Users/test");
        assert!(needs_isolated_label(
            true,
            &home.join(".askhuman"),
            Some(home)
        ));
    }

    #[test]
    fn an_unknown_account_home_falls_back_to_the_instance_flag() {
        let config = Path::new("/tmp/sandbox/.askhuman");
        assert!(!needs_isolated_label(false, config, None));
        assert!(needs_isolated_label(true, config, None));
    }

    #[test]
    fn symlinked_spellings_of_the_default_dir_are_the_same_place() {
        let root = std::env::temp_dir().join(format!("ah-label-{}", uuid::Uuid::new_v4()));
        let real = root.join("real-home");
        std::fs::create_dir_all(real.join(".askhuman")).unwrap();
        let link = root.join("link-home");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(!needs_isolated_label(
            false,
            &link.join(".askhuman"),
            Some(&real)
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_account_home_is_read_from_the_user_database() {
        let home = account_home().expect("the test user has a passwd entry");
        assert!(home.is_absolute());
        assert!(home.is_dir());
    }

    #[test]
    fn launchd_plist_binds_daemon_to_interactive_gui_job() {
        let plist = launchd_plist_contents(
            "/Applications/A&B/AskHuman",
            "/Users/test/log<1>",
            DAEMON_LAUNCHD_LABEL,
            "        <key>ASKHUMAN_SAMPLE</key>\n        <string>/tmp/dev</string>\n",
            false,
        );

        assert!(plist.contains(&format!("<string>{DAEMON_LAUNCHD_LABEL}</string>")));
        assert!(plist.contains("<string>daemon</string>"));
        assert!(plist.contains("<string>run</string>"));
        assert!(
            !plist.contains("<key>RunAtLoad</key>"),
            "runtime dynamic plist must be started via explicit kickstart rather than RunAtLoad"
        );
        assert!(plist.contains("<string>Interactive</string>"));
        assert!(plist.contains("/Applications/A&amp;B/AskHuman"));
        assert!(plist.contains("/Users/test/log&lt;1&gt;"));
        assert!(plist.contains("<key>ASKHUMAN_SAMPLE</key>"));
        assert!(!plist.contains("<key>KeepAlive</key>"));
        assert!(!plist.contains("--wait-for-gui-handoff"));
        let successor = launchd_plist_contents("/test/AskHuman", "/test/log", "test", "", true);
        assert!(successor.contains("<string>--wait-for-gui-handoff</string>"));
    }

    #[test]
    fn gui_launch_waits_through_the_login_gap() {
        let mut results = [
            Ok(false),
            Err(std::io::Error::other("login bootstrap in progress")),
            Ok(true),
        ]
        .into_iter();
        let result = retry_gui_launch(|| results.next().unwrap(), || true);
        assert!(result.unwrap());
        assert!(results.next().is_none());
    }

    #[test]
    fn gui_launch_only_allows_headless_when_the_domain_is_missing() {
        let mut retries = 2;
        let result = retry_gui_launch(
            || Err(std::io::Error::other("launchd refused the GUI job")),
            || {
                retries -= 1;
                retries > 0
            },
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "launchd refused the GUI job"
        );
        assert_eq!(retries, 0);
        assert!(!retry_gui_launch(|| Ok(false), || false).unwrap());
    }

    #[test]
    fn launchd_print_running_job_is_alive() {
        let text = "com.naituw.humaninloop.daemon = {\n\tactive count = 1\n\tpath = /x.plist\n\tstate = running\n\n\tprogram = /x/AskHuman\n\tpid = 81380\n\tlast exit code = (never exited)\n\tendpoints = {\n\t\t\"a\" = {\n\t\t\tstate = active\n\t\t}\n\t}\n}\n";
        assert!(launchd_print_reports_alive(text));
        assert_eq!(launchd_print_pid(text), Some(81380));
    }

    #[test]
    fn launchd_print_exited_job_is_not_alive() {
        // Loaded but exited: no `pid =` line; nested endpoint `state = active` must not count.
        let text = "com.naituw.humaninloop.daemon = {\n\tactive count = 0\n\tstate = not running\n\n\tprogram = /x/AskHuman\n\tlast exit code = 0\n\tendpoints = {\n\t\t\"a\" = {\n\t\t\tstate = active\n\t\t}\n\t}\n}\n";
        assert!(!launchd_print_reports_alive(text));
        assert!(!launchd_print_reports_alive(""));
    }

    #[test]
    fn launchd_print_scheduled_job_counts_as_alive() {
        // Just bootstrapped by a sibling: process not yet forked, but tearing it down would race.
        let text = "com.naituw.humaninloop.daemon = {\n\tstate = spawn scheduled\n\tprogram = /x/AskHuman\n}\n";
        assert!(launchd_print_reports_alive(text));
    }

    const INSTANCE_A: &str = "com.naituw.humaninloop.daemon.instance.aaaaaaaaaaaaaaaa";
    const INSTANCE_B: &str = "com.naituw.humaninloop.daemon.instance.bbbbbbbbbbbbbbbb";
    const INSTANCE_C: &str = "com.naituw.humaninloop.daemon.instance.cccccccccccccccc";
    const INSTANCE_D: &str = "com.naituw.humaninloop.daemon.instance.dddddddddddddddd";

    /// What `launchctl print gui/<uid>` prints, cut down to the parts the sweep reads.
    fn domain_listing() -> String {
        format!(
            "gui/501 = {{\n\ttype = login\n\n\tservices = {{\n\
             \t\t       0      0 \t{INSTANCE_A}\n\
             \t\t   69318      - \t{INSTANCE_B}\n\
             \t\t       0    (pe) \t{INSTANCE_C}\n\
             \t\t       0      - \t{DAEMON_LAUNCHD_LABEL}\n\
             \t\t       0      0 \tcom.apple.example\n\
             \t}}\n\n\tendpoints = {{\n\
             \t\t       0      0 \t{INSTANCE_D}\n\
             \t}}\n}}\n"
        )
    }

    fn dead_job(plist: &str) -> String {
        format!("x = {{\n\tactive count = 0\n\tpath = {plist}\n\tstate = not running\n\n\tstdout path = /x/daemon.log\n}}\n")
    }

    #[test]
    fn the_sweep_lists_only_instance_jobs_without_a_process() {
        // The running instance, the production job, other services and rows after the table do not count.
        assert_eq!(
            idle_instance_labels(&domain_listing()),
            [INSTANCE_A, INSTANCE_C]
        );
        assert!(idle_instance_labels("gui/501 = {\n\ttype = login\n}\n").is_empty());
        assert!(idle_instance_labels("").is_empty());
    }

    #[test]
    fn a_jobs_plist_is_its_top_level_path() {
        let text = "x = {\n\tactive count = 0\n\tpath = /tmp/a/daemon-launchd.plist\n\tstate = not running\n\n\tstdout path = /tmp/a/daemon.log\n\tendpoints = {\n\t\t\"a\" = {\n\t\t\tpath = nested\n\t\t}\n\t}\n}\n";
        assert_eq!(
            launchd_print_path(text),
            Some("/tmp/a/daemon-launchd.plist")
        );
        assert_eq!(
            launchd_print_path("x = {\n\tstdout path = /tmp/a/daemon.log\n}\n"),
            None
        );
    }

    #[test]
    fn only_a_dead_job_without_its_plist_is_orphaned() {
        let gone = |_: &Path| true;
        let present = |_: &Path| false;
        assert!(job_is_orphaned(&dead_job("/gone"), gone));
        assert!(!job_is_orphaned(&dead_job("/there"), present));
        // A process, or a start that is about to happen, keeps the job even when the plist is gone.
        assert!(!job_is_orphaned(
            "x = {\n\tpath = /gone\n\tstate = running\n\tpid = 7\n}\n",
            gone
        ));
        assert!(!job_is_orphaned(
            "x = {\n\tpath = /gone\n\tstate = spawn scheduled\n}\n",
            gone
        ));
        // No plist to look for: not a reason to remove anything.
        assert!(!job_is_orphaned("x = {\n\tstate = not running\n}\n", gone));
    }

    #[test]
    fn a_missing_path_is_gone_and_an_unreadable_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("daemon-launchd.plist");
        assert!(path_is_gone(&file));
        std::fs::write(&file, "").unwrap();
        assert!(!path_is_gone(&file));
        // Looking *through* a file is a different failure than "not there".
        assert!(!path_is_gone(&file.join("inner")));
    }

    #[test]
    fn the_sweep_boots_out_only_the_orphans() {
        let job = |label: &str| match label {
            INSTANCE_A => Some(dead_job("/gone/a")),
            // C was just bootstrapped by a starter: its plist is the one in use.
            INSTANCE_C => {
                Some("x = {\n\tpath = /gone/c\n\tstate = spawn scheduled\n}\n".to_owned())
            }
            other => panic!("{other} must not be examined"),
        };
        let mut booted_out = Vec::new();
        let released = release_orphaned_jobs(
            &domain_listing(),
            job,
            |path| path.starts_with("/gone"),
            |label| {
                booted_out.push(label.to_owned());
                true
            },
        );
        assert_eq!(released, 1);
        assert_eq!(booted_out, [INSTANCE_A]);
    }

    #[test]
    fn a_job_that_is_not_loaded_or_will_not_go_is_not_counted() {
        let released = release_orphaned_jobs(
            &domain_listing(),
            |label| (label == INSTANCE_A).then(|| dead_job("/gone/a")),
            |_| true,
            |_| false,
        );
        assert_eq!(released, 0);
    }

    #[test]
    fn a_stopped_instances_idle_job_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("spawn.lock");
        let mut booted_out = None;
        let released = release_idle_job(
            INSTANCE_A,
            &lock,
            None,
            |_| Some(dead_job("/there")),
            |label| {
                booted_out = Some(label.to_owned());
                true
            },
        );
        assert!(released);
        assert_eq!(booted_out.as_deref(), Some(INSTANCE_A));
        // The lock was only held for the call.
        assert!(crate::file_lock::FileLock::try_exclusive(&lock)
            .unwrap()
            .is_some());
    }

    fn running_job(pid: u32) -> String {
        format!("x = {{\n\tpath = /there\n\tstate = running\n\tpid = {pid}\n}}\n")
    }

    #[test]
    fn the_daemon_that_was_stopped_is_released_while_launchd_still_lists_it() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("spawn.lock");
        let mut booted_out = false;
        // The stop is confirmed a few milliseconds before launchd sees the process exit.
        assert!(release_idle_job(
            INSTANCE_A,
            &lock,
            Some(7),
            |_| Some(running_job(7)),
            |_| {
                booted_out = true;
                true
            }
        ));
        assert!(booted_out);
    }

    #[test]
    fn a_job_that_cannot_be_released_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("spawn.lock");
        let never = |_: &str| -> bool { panic!("the job must stay") };

        // The production job is one label that every start reuses.
        assert!(!release_idle_job(
            DAEMON_LAUNCHD_LABEL,
            &lock,
            Some(7),
            |_| Some(dead_job("/there")),
            never
        ));
        // Not loaded.
        assert!(!release_idle_job(
            INSTANCE_A,
            &lock,
            Some(7),
            |_| None,
            never
        ));
        // A successor that is running, or about to run: another process than the one that was stopped, or no pid read
        // before the stop to recognise one by.
        for (text, stopped) in [
            (running_job(9), Some(7)),
            (running_job(7), None),
            (
                "x = {\n\tpath = /there\n\tstate = spawn scheduled\n}\n".to_owned(),
                Some(7),
            ),
        ] {
            assert!(!release_idle_job(
                INSTANCE_A,
                &lock,
                stopped,
                |_| Some(text.clone()),
                never
            ));
        }
        // A starter holds the spawn lock: its job is the one that is wanted, so the job is not even looked at.
        let _starter = crate::file_lock::FileLock::try_exclusive(&lock)
            .unwrap()
            .unwrap();
        assert!(!release_idle_job(
            INSTANCE_A,
            &lock,
            Some(7),
            |_| -> Option<String> { panic!("must not look while a starter holds the lock") },
            never
        ));
    }

    #[test]
    fn a_failed_unload_is_reported_as_not_released() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!release_idle_job(
            INSTANCE_A,
            &dir.path().join("spawn.lock"),
            None,
            |_| Some(dead_job("/there")),
            |_| false
        ));
    }

    #[test]
    fn only_a_socket_with_a_listener_accepts_connections() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("daemon.sock");
        assert!(!accepts_connections(&socket), "no file");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(accepts_connections(&socket), "a daemon is listening");
        // A daemon that died without cleaning up leaves its socket file behind.
        drop(listener);
        assert!(socket.exists());
        assert!(!accepts_connections(&socket), "a stale socket file");
    }

    #[test]
    fn sandboxes_do_not_sweep_and_the_daemons_a_person_uses_do() {
        let production = launchd_label(Path::new("/Users/test/.askhuman"), false);
        let instance = launchd_label(Path::new("/work/a/.askhuman-dev/home"), true);
        assert!(sweeps_for(&production, false));
        assert!(sweeps_for(&instance, true), "a Dev Instance sweeps");
        assert!(
            !sweeps_for(&instance, false),
            "a throwaway sandbox does not"
        );
        assert!(instance.starts_with(&instance_label_prefix()));
        assert!(!production.starts_with(&instance_label_prefix()));
    }

    fn loaded_snapshot(
        pid: Option<u32>,
        state: Option<&str>,
        runs: Option<u64>,
        last_exit_code: Option<&str>,
    ) -> LaunchdJobQuery {
        LaunchdJobQuery::Loaded(LaunchdJobSnapshot {
            pid,
            state: state.map(str::to_owned),
            runs,
            last_exit_code: last_exit_code.map(str::to_owned),
        })
    }

    #[test]
    fn not_loaded_job_bootstraps_and_explicitly_kickstarts() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let outcome = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(LaunchdJobQuery::NotLoaded)
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(4242))
            },
        )
        .unwrap();
        assert_eq!(outcome, SpawnOutcome::StartedManaged { pid: Some(4242) });
        assert_eq!(
            actions.into_inner(),
            ["query", "write", "bootstrap", "kickstart"]
        );
    }

    #[test]
    fn inactive_job_rebuilds_and_explicitly_kickstarts() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let outcome = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(loaded_snapshot(
                    None,
                    Some("not running"),
                    Some(1),
                    Some("0"),
                ))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(4343))
            },
        )
        .unwrap();
        assert_eq!(outcome, SpawnOutcome::StartedManaged { pid: Some(4343) });
        assert_eq!(
            actions.into_inner(),
            ["query", "write", "bootout", "bootstrap", "kickstart"]
        );
    }

    #[test]
    fn pending_scheduled_job_kickstarts_without_bootout_on_reuse() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let outcome = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(loaded_snapshot(
                    None,
                    Some("spawn scheduled"),
                    Some(0),
                    Some("(never exited)"),
                ))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(4444))
            },
        )
        .unwrap();
        assert_eq!(outcome, SpawnOutcome::StartedManaged { pid: Some(4444) });
        assert_eq!(actions.into_inner(), ["query", "kickstart"]);
    }

    #[test]
    fn running_job_with_pid_is_reused_without_bootout_or_kickstart() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let outcome = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(loaded_snapshot(Some(99), Some("running"), Some(1), None))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(100))
            },
        )
        .unwrap();
        assert_eq!(outcome, SpawnOutcome::ReusedAlive { pid: Some(99) });
        assert_eq!(actions.into_inner(), ["query"]);
    }

    #[test]
    fn query_error_stops_without_destructive_bootout() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let err = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "launchctl print service failed",
                ))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(1))
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(actions.into_inner(), ["query"]);
    }

    #[test]
    fn transitional_removing_state_returns_error_without_bootout_or_kickstart() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let err = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(loaded_snapshot(None, Some("removing"), Some(1), Some("0")))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(1))
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("removing"));
        assert_eq!(actions.into_inner(), ["query"]);
        assert_eq!(stage, LaunchStage::Prepare);
    }

    #[test]
    fn bootout_failure_stops_before_bootstrap() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let err = launch_gui_job_step(
            SpawnPolicy::Replace,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(loaded_snapshot(Some(99), Some("running"), Some(1), None))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "bootout refused",
                ))
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(1))
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(stage, LaunchStage::Prepare);
        assert_eq!(actions.into_inner(), ["query", "write", "bootout"]);
    }

    #[test]
    fn bootstrap_failure_retries_only_bootstrap_without_repeating_bootout() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let mut bootstrap_calls = 0;

        let first = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(loaded_snapshot(
                    None,
                    Some("not running"),
                    Some(1),
                    Some("0"),
                ))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                bootstrap_calls += 1;
                if bootstrap_calls == 1 {
                    Err(std::io::Error::other(
                        "Bootstrap failed: 5: Input/output error",
                    ))
                } else {
                    Ok(())
                }
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(5150))
            },
        );
        assert!(first.is_err());
        assert_eq!(stage, LaunchStage::Bootstrap);

        let second = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(LaunchdJobQuery::NotLoaded)
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                bootstrap_calls += 1;
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(5150))
            },
        )
        .unwrap();
        assert_eq!(second, SpawnOutcome::StartedManaged { pid: Some(5150) });
        assert_eq!(
            actions.into_inner(),
            [
                "query",
                "write",
                "bootout",
                "bootstrap",
                "bootstrap",
                "kickstart"
            ]
        );
    }

    #[test]
    fn kickstart_not_found_resets_stage_to_prepare_for_reregistration() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let mut kickstart_calls = 0;

        let first = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(LaunchdJobQuery::NotLoaded)
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                kickstart_calls += 1;
                if kickstart_calls == 1 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "Could not find service",
                    ))
                } else {
                    Ok(Some(7272))
                }
            },
        );
        assert_eq!(first.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(stage, LaunchStage::Prepare);

        let second = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(LaunchdJobQuery::NotLoaded)
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                kickstart_calls += 1;
                Ok(Some(7272))
            },
        )
        .unwrap();
        assert_eq!(second, SpawnOutcome::StartedManaged { pid: Some(7272) });
        assert_eq!(
            actions.into_inner(),
            [
                "query",
                "write",
                "bootstrap",
                "kickstart",
                "query",
                "write",
                "bootstrap",
                "kickstart"
            ]
        );
    }

    #[test]
    fn retry_gui_launch_stops_immediately_on_permission_denied() {
        let mut attempts = 0;
        let mut retries = 0;
        let err = retry_gui_launch_outcome::<()>(
            || {
                attempts += 1;
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "launchctl denied",
                ))
            },
            || {
                retries += 1;
                true
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(attempts, 1);
        assert_eq!(retries, 0);
    }

    #[test]
    fn gui_successor_refuses_to_launch_while_spawn_lock_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("spawn.lock");
        let _held = crate::file_lock::FileLock::try_exclusive(&lock_path)
            .unwrap()
            .unwrap();
        let mut launched = false;
        let err = start_macos_gui_successor_with(&lock_path, || {
            launched = true;
            Ok(777)
        })
        .unwrap_err();
        assert!(!launched);
        assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn gui_successor_fails_when_launch_reports_zero_pid() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("spawn.lock");
        let err = start_macos_gui_successor_with(&lock_path, || Ok(0)).unwrap_err();
        assert!(err.to_string().contains("valid PID"));
    }

    #[test]
    fn kickstart_pid_parser_handles_bare_and_prefixed_outputs() {
        assert_eq!(parse_kickstart_pid("62395\n"), Some(62395));
        assert_eq!(
            parse_kickstart_pid("service spawned with pid: 8675309\n"),
            Some(8675309)
        );
        assert_eq!(
            parse_kickstart_pid("service already running: 1234"),
            Some(1234)
        );
        assert_eq!(parse_kickstart_pid("0\n"), None);
        assert_eq!(parse_kickstart_pid(""), None);
        assert_eq!(parse_kickstart_pid("error code 5\n"), None);
        assert_eq!(parse_kickstart_pid("unexpected: 42\n"), None);
        assert_eq!(parse_kickstart_pid("service spawned with pid: 0\n"), None);
    }

    #[test]
    fn launchd_job_snapshot_extracts_top_level_fields_only() {
        let text = "com.naituw.humaninloop.daemon = {\n\tactive count = 0\n\tpath = /Users/secret/daemon-launchd.plist\n\tstate = not running\n\truns = 1\n\tlast exit code = 42\n\tendpoints = {\n\t\t\"a\" = {\n\t\t\tstate = active\n\t\t}\n\t}\n}\n";
        let snap = launchd_job_snapshot(text);
        assert_eq!(snap.pid, None);
        assert_eq!(snap.state.as_deref(), Some("not running"));
        assert_eq!(snap.runs, Some(1));
        assert_eq!(snap.last_exit_code.as_deref(), Some("42"));
    }

    #[test]
    fn classify_process_exit_distinguishes_clean_lock_contention_from_crash() {
        let clean = loaded_snapshot(None, Some("not running"), Some(1), Some("0"));
        assert!(matches!(
            classify_process_exit(Some(&clean), Some(10)),
            Some(ProcessExit::Clean(msg)) if msg.contains("last_exit_code=0")
        ));
        let crashed = loaded_snapshot(None, Some("not running"), Some(1), Some("42"));
        assert!(matches!(
            classify_process_exit(Some(&crashed), Some(10)),
            Some(ProcessExit::Failed(msg)) if msg.contains("last_exit_code=42")
        ));
        assert!(matches!(
            classify_process_exit(Some(&LaunchdJobQuery::NotLoaded), Some(10)),
            Some(ProcessExit::Failed(_))
        ));
        let running = loaded_snapshot(Some(10), Some("running"), Some(1), None);
        assert_eq!(classify_process_exit(Some(&running), Some(10)), None);
    }

    #[test]
    fn startup_diagnostic_summary_formats_safe_fields_and_on_demand_flag() {
        let job = loaded_snapshot(None, Some("not running"), Some(0), Some("(never exited)"));
        let domain = "gui/501 = {\n\ttype = login\n\ton-demand count = 1\n}\n";
        let diag = format_startup_diagnostic(Some(&job), None, Some(domain)).unwrap();
        assert!(diag.contains("state=not running"));
        assert!(diag.contains("runs=0"));
        assert!(diag.contains("last_exit_code=(never exited)"));
        assert!(diag.contains("on_demand_count=1"));
        assert!(!diag.contains("/Users"));

        // Error fallback emits only fixed tokens so raw stderr paths can never leak.
        let denied = format_startup_diagnostic(
            None,
            Some(std::io::ErrorKind::PermissionDenied),
            Some(domain),
        )
        .unwrap();
        assert_eq!(
            denied,
            "launchctl_error=permission_denied on_demand_count=1"
        );
        let other = format_startup_diagnostic(None, Some(std::io::ErrorKind::Other), None).unwrap();
        assert_eq!(other, "launchctl_error=query_failed");
    }

    #[test]
    fn replace_policy_rebuilds_live_job_and_kickstarts() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let outcome = launch_gui_job_step(
            SpawnPolicy::Replace,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(loaded_snapshot(Some(99), Some("running"), Some(1), None))
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                Ok(Some(100))
            },
        )
        .unwrap();
        assert_eq!(outcome, SpawnOutcome::StartedManaged { pid: Some(100) });
        assert_eq!(
            actions.into_inner(),
            ["query", "write", "bootout", "bootstrap", "kickstart"]
        );
    }

    #[test]
    fn kickstart_failure_retries_only_kickstart_without_re_bootstrapping() {
        let actions = std::cell::RefCell::new(Vec::new());
        let mut stage = LaunchStage::Prepare;
        let mut kickstart_calls = 0;

        let first = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(LaunchdJobQuery::NotLoaded)
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                kickstart_calls += 1;
                if kickstart_calls == 1 {
                    Err(std::io::Error::other("transient kickstart failure"))
                } else {
                    Ok(Some(6161))
                }
            },
        );
        assert!(first.is_err());
        assert_eq!(stage, LaunchStage::Kickstart);

        let second = launch_gui_job_step(
            SpawnPolicy::ReuseAlive,
            &mut stage,
            &mut || {
                actions.borrow_mut().push("query");
                Ok(LaunchdJobQuery::NotLoaded)
            },
            &mut || {
                actions.borrow_mut().push("write");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootout");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("bootstrap");
                Ok(())
            },
            &mut || {
                actions.borrow_mut().push("kickstart");
                kickstart_calls += 1;
                Ok(Some(6161))
            },
        )
        .unwrap();
        assert_eq!(second, SpawnOutcome::StartedManaged { pid: Some(6161) });
        assert_eq!(
            actions.into_inner(),
            ["query", "write", "bootstrap", "kickstart", "kickstart"]
        );
    }

    #[test]
    fn launchctl_error_marks_permission_failures_independently_by_code_and_message() {
        use std::os::unix::process::ExitStatusExt;
        // Exit code 13 (EACCES) alone triggers PermissionDenied even with empty stderr.
        let by_code = std::process::Output {
            status: std::process::ExitStatus::from_raw(13 << 8),
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        assert_eq!(
            launchctl_error("print service", &by_code).kind(),
            std::io::ErrorKind::PermissionDenied
        );

        // Non-13 exit code with explicit permission stderr also triggers PermissionDenied.
        let by_message = std::process::Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: b"Operation not permitted\n".to_vec(),
        };
        assert_eq!(
            launchctl_error("print service", &by_message).kind(),
            std::io::ErrorKind::PermissionDenied
        );

        let eio = std::process::Output {
            status: std::process::ExitStatus::from_raw(5 << 8),
            stdout: Vec::new(),
            stderr: b"Bootstrap failed: 5: Input/output error\n".to_vec(),
        };
        let err = launchctl_error("bootstrap GUI domain", &eio);
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        assert!(err.to_string().contains("Input/output error"));
    }

    #[tokio::test]
    async fn cancelling_spawn_future_keeps_spawn_lock_held_until_blocking_work_ends() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("spawn.lock");
        let lock = std::sync::Arc::new(
            crate::file_lock::FileLock::try_exclusive(&lock_path)
                .unwrap()
                .unwrap(),
        );
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel::<()>();

        let task = tokio::spawn(spawn_blocking_holding_lock(lock, move || {
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
            let _ = finished_tx.send(());
            Ok(())
        }));

        // Wait until the blocking worker is actively executing, then abort/drop the outer task.
        tokio::time::timeout(std::time::Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();
        task.abort();
        let _ = task.await;

        // The file lock must still be held while the blocking work has not returned.
        assert!(crate::file_lock::FileLock::try_exclusive(&lock_path)
            .unwrap()
            .is_none());

        // Once the blocking work completes, the lock is released cleanly.
        let _ = release_tx.send(());
        tokio::time::timeout(std::time::Duration::from_secs(2), finished_rx)
            .await
            .unwrap()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if crate::file_lock::FileLock::try_exclusive(&lock_path)
                .unwrap()
                .is_some()
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "lock should be released once blocking work ends"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[test]
    #[ignore = "exercises real macOS launchctl in the live gui/<uid> domain; run with -- --ignored"]
    fn real_launchctl_bootstraps_without_run_at_load_and_kickstarts_explicitly() {
        let domain = gui_domain();
        assert!(
            gui_domain_exists(&domain).expect("querying gui domain must succeed"),
            "GUI launchd domain {domain} must exist for live launchctl test"
        );
        let dir = tempfile::tempdir().unwrap();
        let label = format!(
            "{}test_{}",
            instance_label_prefix(),
            uuid::Uuid::new_v4().simple()
        );
        let plist_path = dir.path().join("daemon-launchd.plist");
        let log_path = dir.path().join("daemon.log");

        struct Cleanup {
            domain: String,
            label: String,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = launchd_bootout(&self.domain, &self.label);
            }
        }
        let _cleanup = Cleanup {
            domain: domain.clone(),
            label: label.clone(),
        };

        // Write a minimal plist mirroring our runtime template (no RunAtLoad) with `/bin/sleep`.
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>/bin/sleep</string>
        <string>5</string>
    </array>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
            label = xml_escape(&label),
            log = xml_escape(&log_path.display().to_string()),
        );
        std::fs::write(&plist_path, plist).unwrap();

        assert_eq!(
            launchd_query_job(&domain, &label).unwrap(),
            LaunchdJobQuery::NotLoaded
        );
        launchd_bootstrap(&domain, &plist_path).unwrap();

        // Without RunAtLoad, bootstrap registers the job in the exact inactive state seen under
        // macOS on-demand-only deferral (`not running`, `runs = 0`).
        match launchd_query_job(&domain, &label).unwrap() {
            LaunchdJobQuery::Loaded(snap) => {
                assert_eq!(snap.pid, None);
                assert_eq!(snap.state.as_deref(), Some("not running"));
                assert_eq!(snap.runs, Some(0));
            }
            LaunchdJobQuery::NotLoaded => panic!("job must be loaded after bootstrap"),
        }

        // Explicit kickstart without `-k` starts the job immediately and returns its PID.
        let pid = launchd_kickstart(&domain, &label)
            .unwrap()
            .expect("kickstart -p must report spawned PID");
        assert!(pid > 0);
        // Repeating plain kickstart while running is idempotent and keeps the same PID.
        let pid_again = launchd_kickstart(&domain, &label)
            .unwrap()
            .expect("idempotent kickstart -p must report running PID");
        assert_eq!(pid_again, pid);

        match launchd_query_job(&domain, &label).unwrap() {
            LaunchdJobQuery::Loaded(snap) => {
                assert_eq!(snap.pid, Some(pid));
                assert_eq!(snap.runs, Some(1));
            }
            LaunchdJobQuery::NotLoaded => panic!("job must stay loaded while running"),
        }
    }
}

#[cfg(all(test, unix))]
mod reaper_tests {
    use super::spawn_and_reap;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn assert_reaped(pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
            if result == -1 {
                assert_eq!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(libc::ESRCH)
                );
                #[cfg(target_os = "linux")]
                assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
                return;
            }
            assert!(Instant::now() < deadline, "child {pid} was not reaped");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn spawn_error_is_returned() {
        let error = spawn_and_reap(&mut Command::new("/nonexistent/askhuman-reaper-test"))
            .expect_err("missing executable must fail");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn immediately_exiting_child_is_reaped() {
        let pid =
            spawn_and_reap(Command::new("/bin/sh").args(["-c", "exit 0"])).expect("spawn shell");
        assert_reaped(pid);
    }

    #[test]
    fn running_child_does_not_block_and_is_eventually_reaped() {
        // The fixture exits on its own even if an assertion fails.
        let pid = spawn_and_reap(
            Command::new("/bin/sh")
                .args(["-c", "exec sleep 1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .expect("spawn sleeping child");
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0);
        assert_reaped(pid);
    }
}
