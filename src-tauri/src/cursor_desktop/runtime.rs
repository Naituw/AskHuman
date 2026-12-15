//! Current-user process discovery, authenticated bootstrap, and daemon-owned reconciliation.

use super::{
    molten_rpc::{self, queue},
    now_ms, status_path, Status, WindowStatus,
};
use crate::i18n::Lang;
use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    process::Command,
    time::timeout,
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

const RENDERER: &str = include_str!("renderer.js");
const PREFLIGHT: &str = include_str!("preflight.js");
const BRIDGE: &str = include_str!("bridge.js");
// The running-chat protection is an independent guard hosted by the same bridge.
const RETENTION: &str = include_str!("retention.js");
const RETENTION_PREFLIGHT: &str = include_str!("retention_preflight.js");
const RETENTION_KEY: &str = "__ASKHUMAN_CURSOR_RETENTION_V1__";
const STALL_POLICY: &str = include_str!("stall_policy.js");
const STALL_RENDERER: &str = include_str!("stall_renderer.js");
const STALL_HOST: &str = include_str!("stall_host.js");
const STALL_ATTACH: &str = include_str!("stall_attach.js");
const STALL_DISCOVERY: &str = include_str!("stall_discovery.js");
const ISOLATION_HOST: &str = include_str!("isolation_host.js");
const STALL_KEY: &str = "__ASKHUMAN_CURSOR_STALL_V1__";
const PORT: u16 = 9229;

pub(super) fn adapter_revision() -> String {
    static REVISION: OnceLock<String> = OnceLock::new();
    REVISION
        .get_or_init(|| {
            let mut hash = Sha256::new();
            hash.update(BRIDGE);
            hash.update(RENDERER);
            hash.update(PREFLIGHT);
            hash.update(RETENTION);
            hash.update(RETENTION_PREFLIGHT);
            hash.update(STALL_POLICY);
            hash.update(STALL_RENDERER);
            hash.update(STALL_HOST);
            hash.update(STALL_ATTACH);
            hash.update(STALL_DISCOVERY);
            hash.update(ISOLATION_HOST);
            format!("{:x}", hash.finalize())[..16].into()
        })
        .clone()
}

fn message_revision() -> String {
    let mut hash = Sha256::new();
    hash.update(BRIDGE);
    hash.update(include_str!("message_renderer.js"));
    hash.update(include_str!("message_dispatch.js"));
    format!("{:x}", hash.finalize())[..16].into()
}

// Keep the existing completion adapter byte-for-byte unchanged. Message attachment happens only
// on an explicit send and uses independent renderer state, revision, token, socket, and manifest.
fn message_bridge() -> String {
    BRIDGE
        .replace(
            "__ASKHUMAN_CURSOR_BRIDGE_",
            "__ASKHUMAN_CURSOR_MESSAGE_BRIDGE_",
        )
        .replace(
            "__ASKHUMAN_CURSOR_BACKGROUND_V1__",
            "__ASKHUMAN_CURSOR_MESSAGES_V1__",
        )
        .replace(
            "Buffer.byteLength(buffer) > 4096",
            "Buffer.byteLength(buffer) > 262144",
        )
        .replace(
            "else if (request.op === \"restore\")",
            &format!(
                "{}\n          else if (request.op === \"restore\")",
                include_str!("message_dispatch.js")
            ),
        )
}

/// The authenticated endpoint of the message bridge in the one running Cursor, attaching it first
/// when it is not there yet (or runs an older adapter).
async fn message_manifest() -> Result<Manifest> {
    let processes = discover().await?;
    if processes.len() != 1 {
        bail!("A single original Cursor process is required");
    }
    let process = processes.into_iter().next().unwrap();
    prepare_dirs()?;
    let path = manifests_dir().join(format!("messages-{}.json", process.pid));
    let saved = std::fs::symlink_metadata(&path)
        .ok()
        .filter(|meta| {
            meta.is_file() && meta.len() <= 8192 && meta.uid() == unsafe { libc::geteuid() }
        })
        .and_then(|_| std::fs::read(&path).ok())
        .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
        .filter(|manifest| {
            manifest.messages_only && manifest.process == process && manifest.owner == owner()
        });
    let manifest = saved.unwrap_or_else(|| {
        let mut manifest = new_manifest(process);
        manifest.messages_only = true;
        manifest.socket = socket_dir().join(format!("m{}.sock", manifest.process.pid));
        manifest
    });
    let ready = bridge_request(&manifest, "status")
        .await
        .is_ok_and(|status| {
            status["enabled"] == true && status["adapterRevision"] == message_revision()
        });
    if !ready {
        bootstrap(&manifest).await?;
        write_private(&path, &manifest)?;
    }
    Ok(manifest)
}

pub(super) async fn send_message(session_id: &str, id: &str, text: &str) -> super::MessageResult {
    if super::molten_rpc::is_available_blocking()
        && (super::molten_rpc::session_exists_on_disk(session_id)
            || matches!(single_process_inspector_available(), Some(false)))
    {
        return super::molten_rpc::send_message(session_id, id, text).await;
    }
    let setup = message_manifest().await;
    let Ok(manifest) = setup else {
        return super::MessageResult::Rejected("nativeUnavailable".into());
    };
    match bridge_message(
        &manifest,
        json!({"op":"message", "operation":{"sessionId":session_id,"id":id,"text":text}}),
    )
    .await
    {
        Ok(result) if result["status"] == "started" => result["turnId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|id| super::MessageResult::Started(id.into()))
            .unwrap_or(super::MessageResult::Unknown),
        Ok(result) if result["status"] == "rejected" => super::MessageResult::Rejected(
            result["reason"]
                .as_str()
                .unwrap_or("nativeUnavailable")
                .into(),
        ),
        _ => super::MessageResult::Unknown,
    }
}

/// One ask of the Agents window's creation code. A failure before the request is written says
/// the task cannot have reached Cursor; any later one leaves that open.
async fn bridge_create(
    manifest: &Manifest,
    operation: Value,
) -> std::result::Result<Value, super::create::SendError> {
    use super::create::SendError;
    let clip = |error: &anyhow::Error| error.to_string().chars().take(160).collect::<String>();
    check_endpoint(manifest).map_err(|error| SendError::NotSent(clip(&error)))?;
    bridge_message(manifest, json!({"op": "create", "operation": operation}))
        .await
        .map_err(|error| SendError::Unclear(clip(&error)))
}

/// Creates a task in the Agents window and waits for its final answer (see `create::poll`).
pub(super) async fn create(request: Value, deadline: Instant) -> super::create::Reply {
    use super::create::{poll, Reply};
    if !single_process_inspector_available().unwrap_or(true)
        && super::molten_rpc::is_available_blocking()
    {
        return super::molten_rpc::create(request, deadline).await;
    }
    let manifest = match message_manifest().await {
        Ok(manifest) => manifest,
        Err(error) => {
            return Reply::Rejected {
                reason: "nativeUnavailable".into(),
                detail: Some(error.to_string().chars().take(160).collect()),
            }
        }
    };
    poll(
        |operation| bridge_create(&manifest, operation),
        request,
        deadline,
        Duration::from_millis(250),
    )
    .await
}

fn processes_of(text: &str) -> usize {
    parse_processes(text, unsafe { libc::geteuid() }).len()
}

/// Original Cursor Desktop processes of this user, for the cheap availability check.
pub(super) async fn process_count() -> Result<usize> {
    Ok(processes_of(
        &output("/bin/ps", &["-axo", "pid=,uid=,lstart=,comm="]).await?,
    ))
}

fn discover_blocking() -> Result<Vec<Process>> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,uid=,lstart=,comm="])
        .output()
        .context("Process inspection failed")?;
    if !output.status.success() || output.stdout.len() > 4 * 1024 * 1024 {
        bail!("Process inspection failed");
    }
    Ok(parse_processes(
        &String::from_utf8_lossy(&output.stdout),
        unsafe { libc::geteuid() },
    ))
}

/// [`process_count`] for a caller that is not async (the new-task form's status line).
pub(super) fn process_count_blocking() -> Result<usize> {
    Ok(discover_blocking()?.len())
}

fn app_bundle_dir(executable: &Path) -> Option<&Path> {
    executable
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
}

fn app_package_json(executable: &Path) -> Option<PathBuf> {
    let package = app_bundle_dir(executable)?.join("Contents/Resources/app/package.json");
    package.is_file().then_some(package)
}

fn read_package_version(package: &Path) -> Option<String> {
    let bytes = std::fs::read(package).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// What keeps Cursor's sessions from being protected, as the Cursor page of Settings shows it (in
/// the status file's `error`). Each one is something the user can act on, so each has a text in both
/// interface languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProtectionIssue {
    /// This Cursor build disables Inspector attachment, and the lifecycle hooks that protect it
    /// instead are off or not installed.
    LifecycleHooksOff,
    LifecycleHooksOutdated,
    RulesOrHooksOutdated,
    /// An enabled extra config directory still has outdated rules or hooks.
    ProfileOutdated,
    /// The adapter in a Cursor window could not be taken out again.
    RestoreFailed,
}

impl ProtectionIssue {
    fn text(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::LifecycleHooksOff, Lang::Zh) => {
                "当前 Cursor 版本已禁用临时 Inspector 挂载；请启用 AskHuman 的 Cursor 生命周期 Hook，改由 Hook 提供防护"
            }
            (Self::LifecycleHooksOff, Lang::En) => {
                "Cursor disables temporary Inspector attachment; enable AskHuman's Cursor lifecycle hooks to use hook-backed protection"
            }
            (Self::LifecycleHooksOutdated, Lang::Zh) => {
                "Cursor 的生命周期 Hook 已过期；请在「设置 → Agents」中更新 Cursor（或运行 AskHuman agents update cursor）"
            }
            (Self::LifecycleHooksOutdated, Lang::En) => {
                "Cursor lifecycle hooks are outdated; update Cursor in Settings -> Agents (or run AskHuman agents update cursor)"
            }
            (Self::RulesOrHooksOutdated, Lang::Zh) => {
                "Cursor 的规则或 Hook 已过期；请在「设置 → Agents」中更新 Cursor（或运行 AskHuman agents update cursor）"
            }
            (Self::RulesOrHooksOutdated, Lang::En) => {
                "Cursor rules or hooks are outdated; update Cursor in Settings -> Agents (or run AskHuman agents update cursor)"
            }
            (Self::ProfileOutdated, Lang::Zh) => {
                "已启用的 Cursor 额外配置目录里有过期的规则或 Hook；请在「设置 → Agents」中更新"
            }
            (Self::ProfileOutdated, Lang::En) => {
                "An enabled Cursor profile has outdated rules or hooks; update it in Settings -> Agents"
            }
            (Self::RestoreFailed, Lang::Zh) => {
                "未能还原某个 Cursor 窗口中的后台完成续跑拦截；请重新加载受影响的窗口或关闭 Cursor"
            }
            (Self::RestoreFailed, Lang::En) => {
                "Could not restore a Cursor completion adapter; reload the affected window or close Cursor"
            }
        }
    }
}

/// Why hook-backed protection cannot stand in for Inspector attachment on a Cursor build that
/// disables it; `None` when it can.
fn hook_backed_protection_issue() -> Option<ProtectionIssue> {
    use crate::integrations::{
        agent_lifecycle,
        agent_mode::{self, Mode},
        agent_profiles,
        agent_rules::AgentTarget,
        cursor_hook,
    };

    let lifecycle = agent_lifecycle::status(crate::agents::AgentKind::Cursor);
    if !lifecycle.enabled || !lifecycle.installed {
        return Some(ProtectionIssue::LifecycleHooksOff);
    }
    if lifecycle.outdated {
        return Some(ProtectionIssue::LifecycleHooksOutdated);
    }
    let mode = agent_mode::current(AgentTarget::Cursor);
    if mode != Mode::None {
        let updates = agent_mode::artifact_updates(AgentTarget::Cursor);
        let timeout_outdated = cursor_hook::is_installed() && cursor_hook::needs_update();
        if updates.rule || updates.hook || updates.mcp || timeout_outdated {
            return Some(ProtectionIssue::RulesOrHooksOutdated);
        }
        if agent_profiles::statuses_for_agent(AgentTarget::Cursor, mode)
            .into_iter()
            .any(|p| p.enabled && p.needs_update)
        {
            return Some(ProtectionIssue::ProfileOutdated);
        }
    }
    None
}
/// Return whether the single running Cursor Desktop process allows temporary Inspector attachment.
pub(super) fn single_process_inspector_available() -> Option<bool> {
    let processes = discover_blocking().ok()?;
    if processes.len() != 1 {
        return None;
    }
    let package = app_package_json(&processes[0].executable)?;
    inspector_fuse_enabled(&package).ok()
}

fn scan_inspector_fuse(mut reader: impl Read) -> Result<bool> {
    const SENTINEL: &[u8] = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX";
    let mut found = false;
    let mut tail = Vec::new();
    let mut chunk = [0_u8; 64 * 1024];
    let mut total = 0_usize;
    loop {
        let length = reader.read(&mut chunk)?;
        total += length;
        if total > 512 * 1024 * 1024 {
            bail!("Cursor Electron framework exceeds the inspection limit");
        }
        tail.extend_from_slice(&chunk[..length]);
        for (index, bytes) in tail.windows(SENTINEL.len()).enumerate() {
            if bytes != SENTINEL {
                continue;
            }
            let header = index + SENTINEL.len();
            if header + 6 > tail.len() {
                if length == 0 {
                    return Ok(false);
                }
                continue;
            }
            if tail[header] != 1
                || tail[header + 1] < 4
                || tail[header + 1] > 64
                || tail[header + 2 + 3] != b'1'
            {
                return Ok(false);
            }
            found = true;
        }
        if length == 0 {
            return Ok(found);
        }
        let keep = tail.len().saturating_sub(SENTINEL.len() + 6);
        tail.drain(..keep);
    }
}

fn inspector_fuse_enabled(package: &Path) -> Result<bool> {
    type CachedFuse = (u64, u64, std::time::SystemTime, bool);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedFuse>>> = OnceLock::new();
    let app = package
        .ancestors()
        .nth(4)
        .context("Invalid Cursor package path")?;
    let framework =
        app.join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");
    let metadata = std::fs::metadata(&framework)?;
    let fingerprint = (metadata.ino(), metadata.len(), metadata.modified()?);
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(&(inode, length, modified, enabled)) = cache.lock().unwrap().get(&framework) {
        if (inode, length, modified) == fingerprint {
            return Ok(enabled);
        }
    }
    let enabled = scan_inspector_fuse(std::fs::File::open(&framework)?)?;
    cache.lock().unwrap().insert(
        framework,
        (fingerprint.0, fingerprint.1, fingerprint.2, enabled),
    );
    Ok(enabled)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Process {
    pid: u32,
    started: String,
    executable: PathBuf,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    process: Process,
    socket: PathBuf,
    token: String,
    owner: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    messages_only: bool,
}

#[derive(Default)]
struct Retry {
    attempts: u32,
    next: Option<Instant>,
    error: Option<String>,
}

impl Retry {
    fn fail(&mut self, error: &anyhow::Error) {
        self.attempts = self.attempts.saturating_add(1);
        self.next = Some(
            Instant::now()
                + Duration::from_secs(2_u64.pow(self.attempts.saturating_sub(1).min(5)).min(30)),
        );
        self.error = Some(error.to_string().chars().take(240).collect());
    }

    fn ready(&self) -> bool {
        self.next.is_none_or(|at| Instant::now() >= at)
    }
}

fn owner() -> String {
    let digest = Sha256::digest(crate::paths::config_dir().to_string_lossy().as_bytes());
    format!("{:x}", digest)[..12].into()
}

fn manifests_dir() -> PathBuf {
    crate::paths::state_dir().join("cursor-desktop")
}

fn manifest_path(pid: u32) -> PathBuf {
    manifests_dir().join(format!("{pid}.json"))
}

fn socket_dir() -> PathBuf {
    PathBuf::from("/tmp")
        .join(format!("ah-cursor-{}", unsafe { libc::geteuid() }))
        .join(owner())
}

fn private_dir(path: &Path) -> Result<()> {
    if !path.exists() {
        let mut builder = std::fs::DirBuilder::new();
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700).create(path)?;
    }
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        bail!("Cursor bridge directory has an unexpected owner or type");
    }
    if meta.mode() & 0o777 != 0o700 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn prepare_dirs() -> Result<()> {
    // config/state are managed by AskHuman; the socket's /tmp parents are checked individually.
    std::fs::create_dir_all(crate::paths::state_dir())?;
    private_dir(&manifests_dir())?;
    let sockets = socket_dir();
    private_dir(sockets.parent().context("Missing socket parent")?)?;
    private_dir(&sockets)?;
    Ok(())
}

fn write_private(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("Missing state directory")?;
    private_dir(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    use std::io::Write;
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    serde_json::to_writer(&mut file, value)?;
    file.flush()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

async fn output(program: &str, args: &[&str]) -> Result<String> {
    let output = timeout(
        Duration::from_secs(3),
        Command::new(program).args(args).kill_on_drop(true).output(),
    )
    .await
    .context("Process inspection timed out")??;
    if !(output.status.success()
        || (program == "/usr/sbin/lsof"
            && output.status.code() == Some(1)
            && output.stderr.is_empty()))
    {
        bail!("Process inspection failed");
    }
    if output.stdout.len() > 4 * 1024 * 1024 {
        bail!("Process inspection output exceeds its limit");
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_processes(text: &str, uid: u32) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.len() < 8 || parts[1].parse::<u32>().ok()? != uid {
                return None;
            }
            let executable = PathBuf::from(parts[7..].join(" "));
            if !executable.is_absolute()
                || !(executable.ends_with("Cursor.app/Contents/MacOS/Cursor")
                    || executable.ends_with("Grok Build.app/Contents/MacOS/Cursor"))
            {
                return None;
            }
            Some(Process {
                pid: parts[0].parse().ok()?,
                started: parts[2..7].join(" "),
                executable,
            })
        })
        .collect()
}

async fn discover() -> Result<Vec<Process>> {
    let text = output("/bin/ps", &["-axo", "pid=,uid=,lstart=,comm="]).await?;
    Ok(parse_processes(&text, unsafe { libc::geteuid() }))
}

async fn inspector_owners() -> Result<HashSet<u32>> {
    let text = output(
        "/usr/sbin/lsof",
        &["-nP", "-t", "-iTCP:9229", "-sTCP:LISTEN"],
    )
    .await?;
    Ok(text.lines().filter_map(|line| line.parse().ok()).collect())
}

async fn inspect_process(process: &Process) -> Result<PathBuf> {
    if !discover().await?.contains(process) {
        bail!("Cursor process identity changed");
    }
    let app = process
        .executable
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .context("Invalid Cursor bundle path")?;
    let info = app.join("Contents/Info.plist");
    let id = output(
        "/usr/libexec/PlistBuddy",
        &["-c", "Print :CFBundleIdentifier", &info.to_string_lossy()],
    )
    .await?;
    if id.trim() != "com.todesktop.230313mzl4w4u92" {
        bail!("Process is not the supported Cursor Desktop application");
    }
    let package = app.join("Contents/Resources/app/package.json");
    if !package.is_file() {
        bail!("Cursor Electron runtime is missing");
    }
    Ok(package)
}

async fn bridge_request(manifest: &Manifest, op: &str) -> Result<Value> {
    bridge_message(manifest, json!({"op": op})).await
}

/// The endpoint is this user's own authenticated socket; nothing is written to it here.
fn check_endpoint(manifest: &Manifest) -> Result<()> {
    if manifest.owner != owner()
        || manifest.socket
            != socket_dir().join(format!(
                "{}{}.sock",
                if manifest.messages_only { "m" } else { "p" },
                manifest.process.pid
            ))
        || manifest.token.len() != 64
    {
        bail!("Cursor bridge manifest identity is invalid");
    }
    let meta = std::fs::symlink_metadata(&manifest.socket)?;
    use std::os::unix::fs::FileTypeExt;
    if !meta.file_type().is_socket()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o777 != 0o600
    {
        bail!("Cursor bridge endpoint permissions are invalid");
    }
    Ok(())
}

async fn bridge_message(manifest: &Manifest, mut request: Value) -> Result<Value> {
    check_endpoint(manifest)?;
    timeout(Duration::from_secs(8), async {
        let mut socket = UnixStream::connect(&manifest.socket).await?;
        request["token"] = json!(manifest.token);
        let mut request = serde_json::to_vec(&request)?;
        request.push(b'\n');
        socket.write_all(&request).await?;
        let mut reader = BufReader::new(socket);
        let mut bytes = Vec::new();
        // A capped reader prevents a corrupted/foreign endpoint from allocating an arbitrary line.
        tokio::io::AsyncReadExt::take(&mut reader, 128 * 1024)
            .read_until(b'\n', &mut bytes)
            .await?;
        if bytes.last() != Some(&b'\n') {
            bail!("Cursor bridge response exceeds its limit");
        }
        let response: Value = serde_json::from_slice(&bytes)?;
        if response["ok"] != true {
            bail!("Cursor bridge rejected the operation");
        }
        Ok(response["result"].clone())
    })
    .await
    .context("Cursor bridge request timed out")?
}

fn bootstrap_source(manifest: &Manifest, package: &Path, close_inspector: bool) -> String {
    let revision = if manifest.messages_only {
        message_revision()
    } else {
        adapter_revision()
    };
    let mut config = json!({
        "socket": manifest.socket, "owner": manifest.owner,
        "token": manifest.token, "appPackage": package,
        "revision": revision,
    });
    if !manifest.messages_only {
        // The message bridge hosts only its own renderer. Other guards ride with the completion
        // bridge and report their status alongside it.
        config["stallDiscovery"] = json!(STALL_DISCOVERY);
        config["stallAttach"] = json!(STALL_ATTACH);
        config["isolationHost"] = json!(ISOLATION_HOST);
        config["stallHost"] =
            json!(STALL_HOST.replacen("__ASKHUMAN_STALL_POLICY__", STALL_POLICY, 1));
        config["guards"] = json!([{
            "name": "retention",
            "key": RETENTION_KEY,
            "source": RETENTION
                .replacen("__ASKHUMAN_RETENTION_PREFLIGHT__", RETENTION_PREFLIGHT, 1)
                .replace("__ASKHUMAN_OWNER__", &json!(manifest.owner).to_string())
                .replace("__ASKHUMAN_REVISION__", &json!(revision).to_string()),
        }, {
            "name": "stall",
            "key": STALL_KEY,
            "source": STALL_RENDERER
                .replacen("__ASKHUMAN_STALL_POLICY__", STALL_POLICY, 1)
                .replace("__ASKHUMAN_OWNER__", &json!(manifest.owner).to_string())
                .replace("__ASKHUMAN_REVISION__", &json!(revision).to_string()),
        }]);
    }
    let renderer = if manifest.messages_only {
        include_str!("message_renderer.js")
    } else {
        RENDERER
    }
    .replacen("__ASKHUMAN_PREFLIGHT__", PREFLIGHT, 1)
    .replace("__ASKHUMAN_OWNER__", &json!(manifest.owner).to_string())
    .replace("__ASKHUMAN_REVISION__", &json!(revision).to_string());
    let bridge_template = if manifest.messages_only {
        message_bridge()
    } else {
        BRIDGE.into()
    };
    let bridge = bridge_template
        .replacen("__ASKHUMAN_RENDERER__", &json!(renderer).to_string(), 1)
        .replacen("__ASKHUMAN_CONFIG__", &config.to_string(), 1);
    format!(
        "(async()=>{{try{{return await ({bridge});}}finally{{if({close_inspector})setTimeout(()=>process.getBuiltinModule('inspector').close(),100);}}}})()"
    )
}

async fn inspector_url() -> Result<String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let mut response = client
        .get(format!("http://127.0.0.1:{PORT}/json/list"))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 128 * 1024 {
            bail!("Inspector target list exceeds its limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    let targets: Vec<Value> = serde_json::from_slice(&bytes)?;
    let url = targets
        .iter()
        .find(|t| t["type"] == "node")
        .and_then(|t| t["webSocketDebuggerUrl"].as_str())
        .context("Cursor Node inspector target is unavailable")?;
    let parsed = reqwest::Url::parse(url)?;
    if parsed.scheme() != "ws"
        || parsed.host_str() != Some("127.0.0.1")
        || parsed.port() != Some(PORT)
        || parsed.username() != ""
        || parsed.password().is_some()
    {
        bail!("Inspector target is not the expected local endpoint");
    }
    Ok(url.into())
}

type Inspector =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn evaluate(socket: &mut Inspector, id: u32, expression: &str) -> Result<Value> {
    timeout(Duration::from_secs(10), async {
        socket
            .send(Message::Text(
                json!({"id": id, "method": "Runtime.evaluate", "params": {
                    "expression": expression, "awaitPromise": true, "returnByValue": true,
                }})
                .to_string()
                .into(),
            ))
            .await?;
        while let Some(message) = socket.next().await {
            let message = message?;
            if message.len() > 256 * 1024 {
                bail!("Inspector response exceeds its limit");
            }
            let Message::Text(text) = message else {
                continue;
            };
            let response: Value = serde_json::from_str(&text)?;
            if response["id"] != id {
                continue;
            }
            if response.get("error").is_some()
                || response["result"].get("exceptionDetails").is_some()
            {
                bail!("Cursor rejected the adapter bootstrap");
            }
            return Ok(response["result"]["result"]["value"].clone());
        }
        bail!("Cursor inspector disconnected");
    })
    .await
    .context("Cursor inspector command timed out")?
}

async fn bootstrap(manifest: &Manifest) -> Result<Value> {
    let package = inspect_process(&manifest.process).await?;
    let owners = inspector_owners().await?;
    if owners.iter().any(|pid| *pid != manifest.process.pid) {
        bail!("Local inspector port 9229 is already in use by another process");
    }
    let opened = owners.is_empty();
    let result = async {
        if opened {
            if !inspector_fuse_enabled(&package)? {
                bail!("Cursor does not allow temporary Inspector attachment");
            }
            // Recheck immediately before signaling; never send this signal to a helper or CLI.
            inspect_process(&manifest.process).await?;
            if unsafe { libc::kill(manifest.process.pid as i32, libc::SIGUSR1) } != 0 {
                bail!("Could not open Cursor's temporary inspector");
            }
            for _ in 0..20 {
                if inspector_owners().await?.contains(&manifest.process.pid) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        if inspector_owners().await? != HashSet::from([manifest.process.pid]) {
            bail!("Cursor's temporary inspector did not become available");
        }
        bootstrap_connected(manifest, &package, opened).await
    }
    .await;
    if opened {
        if let Err(error) = close_owned_inspector(manifest.process.pid).await {
            return Err(error.context("Could not close Cursor's temporary inspector"));
        }
    }
    result
}

async fn bootstrap_connected(manifest: &Manifest, package: &Path, opened: bool) -> Result<Value> {
    let (mut socket, _) = timeout(
        Duration::from_secs(3),
        connect_async(inspector_url().await?),
    )
    .await
    .context("Cursor inspector connection timed out")??;
    let mut verified = false;
    let result = async {
        if evaluate(&mut socket, 1, "process.pid").await? != manifest.process.pid {
            bail!("Inspector process identity does not match Cursor");
        }
        verified = true;
        evaluate(&mut socket, 2, &bootstrap_source(manifest, package, opened)).await
    }
    .await;
    if opened && verified {
        // Also try cleanup if evaluating the wrapper failed before its finally block ran.
        let _ = evaluate(
            &mut socket,
            3,
            "setTimeout(()=>process.getBuiltinModule('inspector').close(),100);true",
        )
        .await;
    }
    let _ = socket.close(None).await;
    result
}

async fn close_owned_inspector(pid: u32) -> Result<()> {
    // The successful bootstrap schedules closure itself. Give that a bounded chance before
    // opening a recovery connection for failures before the script could enter its finally.
    for _ in 0..5 {
        let owners = inspector_owners().await?;
        if owners.is_empty() {
            return Ok(());
        }
        if owners != HashSet::from([pid]) {
            bail!("Inspector ownership changed during cleanup");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (mut socket, _) = timeout(
        Duration::from_secs(3),
        connect_async(inspector_url().await?),
    )
    .await
    .context("Inspector cleanup connection timed out")??;
    let result = async {
        if evaluate(&mut socket, 1, "process.pid").await? != pid {
            bail!("Inspector cleanup process identity changed");
        }
        evaluate(
            &mut socket,
            2,
            "setTimeout(()=>process.getBuiltinModule('inspector').close(),100);true",
        )
        .await?;
        Ok(())
    }
    .await;
    let _ = socket.close(None).await;
    result?;
    for _ in 0..10 {
        if !inspector_owners().await?.contains(&pid) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("Temporary inspector remained open");
}

fn load_manifests() -> HashMap<u32, Manifest> {
    load_manifests_for(false)
}

fn load_manifests_for(messages_only: bool) -> HashMap<u32, Manifest> {
    std::fs::read_dir(manifests_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let stem = path.file_name()?.to_str()?.strip_suffix(".json")?;
            let stem = if messages_only {
                stem.strip_prefix("messages-")?
            } else {
                stem
            };
            let file_pid = stem.parse::<u32>().ok()?;
            let meta = std::fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() || meta.len() > 8192 || meta.uid() != unsafe { libc::geteuid() } {
                return None;
            }
            let manifest: Manifest = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
            (manifest.owner == owner()
                && manifest.process.pid == file_pid
                && manifest.messages_only == messages_only)
                .then_some((manifest.process.pid, manifest))
        })
        .collect()
}

pub(super) fn has_managed_bridges() -> bool {
    !load_manifests().is_empty()
}

fn new_manifest(process: Process) -> Manifest {
    Manifest {
        socket: socket_dir().join(format!("p{}.sock", process.pid)),
        process,
        token: format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ),
        owner: owner(),
        messages_only: false,
    }
}

fn remove_manifest(manifest: &Manifest, remove_socket: bool) {
    let path = if manifest.messages_only {
        manifests_dir().join(format!("messages-{}.json", manifest.process.pid))
    } else {
        manifest_path(manifest.process.pid)
    };
    let _ = std::fs::remove_file(path);
    if remove_socket
        && manifest.socket
            == socket_dir().join(format!(
                "{}{}.sock",
                if manifest.messages_only { "m" } else { "p" },
                manifest.process.pid
            ))
    {
        let _ = std::fs::remove_file(&manifest.socket);
    }
}

pub(super) fn has_message_bridges() -> bool {
    !load_manifests_for(true).is_empty()
}

async fn restore_disabled_messages() {
    if super::messages_enabled() {
        return;
    }
    for manifest in load_manifests_for(true).values() {
        let restored = bridge_request(manifest, "restore")
            .await
            .is_ok_and(|result| result["restored"] == true);
        let dead = unsafe { libc::kill(manifest.process.pid as i32, 0) } != 0;
        if restored || !manifest.socket.exists() || dead {
            remove_manifest(manifest, dead);
        }
    }
}

pub(super) async fn run() {
    let mut manifests = load_manifests();
    let mut queue_guard = queue::Guard::default();
    let mut retries = HashMap::<u32, Retry>::new();
    let mut last_error = None;
    loop {
        restore_disabled_messages().await;
        let config = crate::config::AppConfig::load_without_secrets();
        let enabled = super::active(&config.cursor_desktop);
        let mut status = Status {
            supported: true,
            adapter_version: env!("CARGO_PKG_VERSION").into(),
            adapter_revision: adapter_revision(),
            preference_enabled: config
                .cursor_desktop
                .suppress_background_completion_follow_up,
            enabled,
            phase: if enabled { "waiting" } else { "disabled" }.into(),
            daemon_pid: std::process::id(),
            updated_at: now_ms(),
            ..Status::default()
        };
        let result = reconcile(
            enabled,
            &mut manifests,
            &mut retries,
            &mut status,
            &mut queue_guard,
        )
        .await;
        if let Err(error) = result {
            status.error = Some(error.to_string().chars().take(240).collect());
            status.phase = "error".into();
        }
        if status.error != last_error {
            if let Some(error) = &status.error {
                eprintln!("[askhuman-daemon] Cursor Desktop attachment: {error}");
            }
            last_error = status.error.clone();
        }
        status.updated_at = now_ms();
        if enabled || status_path().exists() {
            let _ = write_private(&status_path(), &status);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn reconcile(
    enabled: bool,
    manifests: &mut HashMap<u32, Manifest>,
    retries: &mut HashMap<u32, Retry>,
    status: &mut Status,
    queue_guard: &mut queue::Guard,
) -> Result<()> {
    if !enabled {
        queue_guard.sync(None);
    }
    if !enabled && manifests.is_empty() {
        return Ok(());
    }
    prepare_dirs()?;
    let processes = discover().await?;
    let identities: HashMap<_, _> = processes.iter().map(|p| (p.pid, p)).collect();
    for pid in manifests.keys().copied().collect::<Vec<_>>() {
        let manifest = &manifests[&pid];
        if identities.get(&pid).copied() != Some(&manifest.process) {
            // A PID reused by a new live process must not have its endpoint unlinked.
            let process_alive = unsafe { libc::kill(pid as i32, 0) } == 0;
            remove_manifest(manifest, !process_alive);
            manifests.remove(&pid);
            retries.remove(&pid);
        } else if !enabled {
            let result = bridge_request(manifest, "restore").await;
            if result.as_ref().is_ok_and(|value| value["restored"] == true)
                || !manifest.socket.exists()
            {
                remove_manifest(manifest, false);
                manifests.remove(&pid);
                retries.remove(&pid);
            } else {
                status.error = Some(ProtectionIssue::RestoreFailed.text(Lang::current()).into());
                status.phase = "error".into();
            }
        }
    }
    if !enabled {
        return Ok(());
    }
    status.processes = processes.len();
    let mut all_active = !processes.is_empty();
    let mut queue_state = None;
    for process in processes {
        if let Some(package) = app_package_json(&process.executable) {
            if matches!(inspector_fuse_enabled(&package), Ok(false)) {
                let state = *queue_state
                    .get_or_insert_with(|| queue_guard.sync(molten_rpc::discover_endpoint()));
                if let Some(stale) = manifests.remove(&process.pid) {
                    remove_manifest(&stale, false);
                } else {
                    let _ = std::fs::remove_file(manifest_path(process.pid));
                }
                let retry = retries.entry(process.pid).or_default();
                if let Some(issue) = hook_backed_protection_issue() {
                    all_active = false;
                    let err = anyhow::anyhow!("{}", issue.text(Lang::current()));
                    retry.fail(&err);
                    status.error = retry.error.clone();
                } else {
                    *retry = Retry::default();
                    if let Some(version) = read_package_version(&package) {
                        if !status.cursor_versions.iter().any(|known| known == &version) {
                            status.cursor_versions.push(version);
                        }
                    }
                    use queue::Phase::{Live, Starting, Unavailable};
                    let (phase, error) = match (state.queue, state.turns) {
                        (Live, Live) => ("active", None),
                        (Starting, _) | (_, Starting) => ("attaching", None),
                        (Live, Unavailable) => ("error", Some(match Lang::current() {
                            Lang::Zh => "仍可撤销排队通知，但无法在回合结束时静默停止后台 Shell。",
                            Lang::En => "Queued notifications can still be removed, but background shells cannot be stopped silently at turn end.",
                        }.into())),
                        (Unavailable, Live) => ("error", Some(match Lang::current() {
                            Lang::Zh => "回合结束时仍可静默停止后台 Shell，但无法撤销排队通知。",
                            Lang::En => "Background shells can still be stopped silently at turn end, but queued notifications cannot be removed.",
                        }.into())),
                        (Unavailable, Unavailable) => ("error", Some(match Lang::current() {
                            Lang::Zh => "命令防护仍有效，但无法撤销排队通知或静默停止后台 Shell。",
                            Lang::En => "Command protection remains active, but queue cancellation and silent shell stops are unavailable.",
                        }.into())),
                    };
                    status.windows.push(WindowStatus {
                        pid: process.pid,
                        id: 0,
                        phase: phase.into(),
                        surface: Some("molten".into()),
                        suppressed: state.suppressed,
                        verified: phase == "active",
                        checks: 6,
                        error,
                        retention: Some(super::RetentionStatus {
                            state: "notApplicable".into(),
                            checks: 6,
                            ..Default::default()
                        }),
                        stall: Some(super::StallStatus {
                            state: "notApplicable".into(),
                            timeout_ms: Some(0),
                            ..Default::default()
                        }),
                        isolation: Some(super::IsolationStatus {
                            state: "active".into(),
                            error: None,
                        }),
                    });
                }
                continue;
            }
        }
        let manifest = manifests
            .entry(process.pid)
            .or_insert_with(|| new_manifest(process));
        let retry = retries.entry(manifest.process.pid).or_default();
        if !retry.ready() {
            all_active = false;
            status.error = retry.error.clone();
            continue;
        }
        let attached = async {
            let value = match bridge_request(manifest, "status").await {
                Ok(value)
                    if value["adapterRevision"] == adapter_revision()
                        && value["enabled"] == true =>
                {
                    Ok(value)
                }
                Ok(value) => {
                    if value["pid"] != manifest.process.pid || value["protocol"] != 1 {
                        bail!("Cursor bridge returned an unexpected process identity");
                    }
                    let restored = bridge_request(manifest, "restore").await?;
                    if restored["restored"] != true {
                        bail!(
                        "Could not replace the previous Cursor adapter; reload the affected window"
                    );
                    }
                    for _ in 0..20 {
                        if !manifest.socket.exists() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    if manifest.socket.exists() {
                        bail!("Previous Cursor bridge is still closing");
                    }
                    bootstrap(manifest).await
                }
                Err(_) => {
                    // Persist before bootstrap so an unknown outcome can be recovered with the same token.
                    write_private(&manifest_path(manifest.process.pid), manifest)?;
                    bootstrap(manifest).await
                }
            }?;
            if value["pid"] != manifest.process.pid
                || value["protocol"] != 1
                || value["enabled"] != true
                || value["adapterRevision"] != adapter_revision()
            {
                bail!("Cursor bridge returned an unexpected identity or adapter version");
            }
            let windows: Vec<WindowStatus> = serde_json::from_value(value["windows"].clone())?;
            Ok::<_, anyhow::Error>((value, windows))
        }
        .await;
        match attached {
            Ok((value, windows)) => {
                *retry = Retry::default();
                if let Some(version) = value["version"].as_str() {
                    if !status.cursor_versions.iter().any(|known| known == version) {
                        status.cursor_versions.push(version.into());
                    }
                }
                // Every window's guards are judged together below; here a process only needs to
                // have produced windows at all.
                all_active &= !windows.is_empty();
                for mut window in windows {
                    window.pid = manifest.process.pid;
                    status.windows.push(window);
                }
            }
            Err(error) => {
                all_active = false;
                retry.fail(&error);
                status.error = retry.error.clone();
            }
        }
    }
    if queue_state.is_none() {
        queue_guard.sync(None);
    }
    // A window's guards are judged independently. An unavailable guard leaves other guards working.
    let (active, phase) = super::overall(all_active, status.error.is_some(), &status.windows);
    status.active = active;
    status.phase = phase.into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_bootstrap_has_independent_identity_and_never_changes_the_completion_revision() {
        let bridge = message_bridge();
        assert_eq!(bridge.matches("request.op === \"message\"").count(), 1);
        assert_eq!(bridge.matches("request.op === \"restore\"").count(), 1);
        assert!(!bridge.contains("__ASKHUMAN_CURSOR_BACKGROUND_V1__"));
        assert!(bridge.contains("__ASKHUMAN_CURSOR_MESSAGES_V1__"));
        assert!(!BRIDGE.contains("request.op === \"message\""));
        assert_ne!(adapter_revision(), message_revision());
    }

    #[test]
    fn signaling_requires_a_known_enabled_inspector_fuse() {
        let wire = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX\x01\x09101100011";
        assert!(scan_inspector_fuse(&wire[..]).unwrap());
        let mut disabled = wire.to_vec();
        disabled[32 + 2 + 3] = b'0';
        assert!(!scan_inspector_fuse(&disabled[..]).unwrap());
        let mut mixed = wire.to_vec();
        mixed.extend_from_slice(&disabled);
        assert!(!scan_inspector_fuse(&mixed[..]).unwrap());
        assert!(!scan_inspector_fuse(&wire[..33]).unwrap());
        assert!(!scan_inspector_fuse(&b"unknown runtime"[..]).unwrap());
        let mut boundary = vec![0_u8; 65520];
        boundary.extend_from_slice(wire);
        assert!(scan_inspector_fuse(&boundary[..]).unwrap());
    }

    #[test]
    fn every_protection_issue_is_worded_in_both_interface_languages() {
        use ProtectionIssue::*;
        let is_han = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
        for issue in [
            LifecycleHooksOff,
            LifecycleHooksOutdated,
            RulesOrHooksOutdated,
            ProfileOutdated,
            RestoreFailed,
        ] {
            let (en, zh) = (issue.text(Lang::En), issue.text(Lang::Zh));
            assert!(en.is_ascii() && !en.is_empty(), "{issue:?}: {en}");
            assert!(zh.chars().any(is_han), "{issue:?}: {zh}");
        }
        // The ones that tell the user to update name the same place and the same command.
        for issue in [LifecycleHooksOutdated, RulesOrHooksOutdated] {
            assert!(issue.text(Lang::En).contains("Settings -> Agents"));
            assert!(issue.text(Lang::Zh).contains("「设置 → Agents」"));
            for lang in [Lang::En, Lang::Zh] {
                assert!(issue.text(lang).contains("AskHuman agents update cursor"));
            }
        }
    }

    #[test]
    fn discovery_accepts_only_current_user_desktop_main_processes() {
        let processes = parse_processes(
            "12 501 Tue Oct 13 08:00:00 2026 /Applications/Cursor.app/Contents/MacOS/Cursor\n\
             13 502 Tue Oct 13 08:00:00 2026 /Applications/Cursor.app/Contents/MacOS/Cursor\n\
             14 501 Tue Oct 13 08:00:00 2026 /Applications/Cursor.app/Contents/MacOS/Cursor Helper\n\
             15 501 Tue Oct 13 08:00:00 2026 /Users/me/.local/bin/cursor-agent\n\
             16 501 Tue Oct 13 08:00:00 2026 /Users/me/My Apps/Cursor.app/Contents/MacOS/Cursor\n\
             17 501 Tue Oct 13 08:00:00 2026 /Applications/Grok Build.app/Contents/MacOS/Cursor",
            501,
        );
        assert_eq!(
            processes.iter().map(|p| p.pid).collect::<Vec<_>>(),
            [12, 16, 17]
        );
        assert_eq!(processes[0].started, "Tue Oct 13 08:00:00 2026");
    }

    #[test]
    fn bootstrap_quotes_paths_and_keeps_the_renderer_owner_exact() {
        let manifest = new_manifest(Process {
            pid: 42,
            started: "a".into(),
            executable: "/Applications/Cursor.app/Contents/MacOS/Cursor".into(),
        });
        let source = bootstrap_source(&manifest, Path::new("/tmp/a'\"b/package.json"), true);
        assert!(!source.contains("__ASKHUMAN_CONFIG__"));
        assert!(!source.contains("__ASKHUMAN_RENDERER__"));
        assert!(!source.contains("__ASKHUMAN_OWNER__"));
        assert!(!source.contains("__ASKHUMAN_PREFLIGHT__"));
        assert!(!source.contains("__ASKHUMAN_RETENTION_PREFLIGHT__"));
        assert!(source.contains("finally"));
        assert!(manifest.socket.as_os_str().len() < 100);
        assert_eq!(manifest.token.len(), 64);
    }

    fn process() -> Process {
        Process {
            pid: 42,
            started: "a".into(),
            executable: "/Applications/Cursor.app/Contents/MacOS/Cursor".into(),
        }
    }

    #[test]
    fn the_protection_guard_ships_with_the_completion_bridge_only() {
        let package = Path::new("/tmp/package.json");
        let manifest = new_manifest(process());
        let completion = bootstrap_source(&manifest, package, false);
        assert!(completion.contains(RETENTION_KEY));
        assert!(completion.contains("\"name\":\"retention\""));
        // The guard's own owner and revision are filled in exactly (as JSON string literals).
        assert!(completion.contains(&format!("const owner = \\\"{}\\\";", manifest.owner)));
        assert!(completion.contains(&format!("const revision = \\\"{}\\\";", adapter_revision())));
        // The lease is the bridge's to fill at runtime; the preflight is embedded once.
        assert!(completion.contains("__ASKHUMAN_LEASE__"));
        assert!(!completion.contains("__ASKHUMAN_RETENTION_PREFLIGHT__"));
        assert_eq!(completion.matches("function verifyRetention").count(), 1);

        let mut messages = new_manifest(process());
        messages.messages_only = true;
        let message_source = bootstrap_source(&messages, package, false);
        assert!(!message_source.contains(RETENTION_KEY));
        assert!(!message_source.contains("\"guards\""));
        assert!(!message_source.contains("function verifyRetention"));
    }

    #[test]
    fn the_revision_covers_every_source_the_bridge_ships() {
        let mut every = Sha256::new();
        for part in [
            BRIDGE,
            RENDERER,
            PREFLIGHT,
            RETENTION,
            RETENTION_PREFLIGHT,
            STALL_POLICY,
            STALL_RENDERER,
            STALL_HOST,
            STALL_ATTACH,
            STALL_DISCOVERY,
            ISOLATION_HOST,
        ] {
            every.update(part);
        }
        assert_eq!(adapter_revision(), format!("{:x}", every.finalize())[..16]);
        // A guard update must reach already attached bridges, so it cannot keep the old revision.
        let mut legacy = Sha256::new();
        for part in [BRIDGE, RENDERER, PREFLIGHT] {
            legacy.update(part);
        }
        assert_ne!(adapter_revision(), format!("{:x}", legacy.finalize())[..16]);
        assert_ne!(adapter_revision(), message_revision());
    }

    /// The assembled bootstrap is what Cursor's main process evaluates, so a quoting or
    /// placeholder mistake in the assembly would only show up there. Skipped without Node.
    #[test]
    fn the_assembled_bootstraps_are_valid_javascript_when_node_is_available() {
        if std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let package = Path::new("/tmp/a'\"b/package.json");
        let completion = new_manifest(process());
        let mut messages = new_manifest(process());
        messages.messages_only = true;
        for (name, manifest) in [("completion", completion), ("messages", messages)] {
            let path = directory.path().join(format!("{name}.js"));
            std::fs::write(&path, bootstrap_source(&manifest, package, true)).unwrap();
            let checked = std::process::Command::new("node")
                .arg("--check")
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                checked.status.success(),
                "{name} bootstrap is not valid JavaScript: {}",
                String::from_utf8_lossy(&checked.stderr)
            );
        }
    }

    #[test]
    fn stall_renderer_supports_both_agent_host_and_legacy_topologies_when_node_is_available() {
        if std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("stall_renderer_test.js");
        let rendered = STALL_RENDERER
            .replace("__ASKHUMAN_OWNER__", "\"owner-1\"")
            .replace("__ASKHUMAN_REVISION__", "\"rev-1\"")
            .replace("__ASKHUMAN_LEASE__", "\"lease-1\"")
            .replace("__ASKHUMAN_STALL_POLICY__", STALL_POLICY)
            .replace("__ASKHUMAN_STALL_BINDING__", "globalThis.__testBinding");
        let harness = format!(
            r#""use strict";
const assert = require("assert");
const policy = {STALL_POLICY};
const origRunner = function(options) {{
  return {{ stallRetryElapsedMs: 0, classify: options?.hooks?.classify }};
}};
const origEncoder = function(options) {{
  return {{
    stallFailTimeoutMs: options?.stallDetectorConfig?.failTimeoutMs,
    stallAdvisoryTimeoutMs: options?.stallDetectorConfig?.advisoryTimeoutMs,
    getType() {{
      return {{
        typeName: "agent.v1.AgentHostTurnOptions",
        fields: {{ list: () => [] }},
        runtime: {{
          bin: {{
            listUnknownFields(m) {{ return m._u ?? []; }},
            discardUnknownFields(m) {{ m._u = []; }},
            onUnknownField(m, no, wt, data) {{ (m._u ??= []).push({{ no, wireType: wt, data }}); }},
          }},
        }},
      }};
    }},
    clone() {{
      const copy = origEncoder(options);
      copy._u = [...(this._u ?? [])];
      return copy;
    }},
  }};
}};
const origClassifier = function(_err, opts, ctx) {{
  if (!ctx.retriesEnabled || ctx.transportErrorRetries >= opts.transportCap || ctx.stallRetryElapsedMs >= 180000) {{
    return {{ action: "throw" }};
  }}
  return {{ action: "retry", stall: true }};
}};
class ReaderProto {{
  getStallDetectorTimeoutConfig() {{
    return this.experimentService.getDynamicConfig("nal_stall_detector_timeout_config");
  }}
}}
class HostProto {{
  _noteTurnPrewarmTemplate(_s, req) {{ return req.turnOptions.clone(); }}
}}
let currentRunner = origRunner;
let currentEncoder = origEncoder;
globalThis.__testBinding = {{
  reader: ReaderProto.prototype,
  host: HostProto.prototype,
  classifier: origClassifier,
  nativeRetryWindow: 180000,
  runner: () => currentRunner,
  setRunner: v => {{ currentRunner = v; }},
  encoder: () => currentEncoder,
  setEncoder: v => {{ currentEncoder = v; }},
}};
let agentHostEnabled = false;
let hosts = [{{
  pid: 41343,
  containsExtension: id => id === "anysphere.cursor-always-local",
}}];
const experiments = {{
  getDynamicConfig: () => ({{ failTimeoutMs: 90000, advisoryTimeoutMs: 30000 }}),
}};
const chat = {{
  _environmentService: {{ isGlass: true }},
  _cursorAgentHostEnablementService: {{ isCursorAgentHostEnabled: () => agentHostEnabled }},
  _instantiationService: {{
    _services: {{
      _entries: [
        ["extensionService", {{ _getExtensionHostManagers: () => hosts }}],
        ["experimentService", experiments],
      ],
    }},
  }},
}};
const runGuard = () => Function("return " + {rendered:?}).call(chat);

// 1. Legacy topology (isCursorAgentHostEnabled() === false):
// Activates immediately in the renderer and reports the cursor-always-local transport PID.
const legacy = runGuard();
assert.strictEqual(legacy.state, "active");
assert.strictEqual(legacy.hostPid, 41343);
assert.strictEqual(legacy.hostExtension, "cursor-always-local");
assert.strictEqual(legacy.timeoutMs, 300000);
assert.strictEqual(legacy.retryWindowMs, 600000);
const legacyCfg = ReaderProto.prototype.getStallDetectorTimeoutConfig.call({{
  environmentService: {{}},
  experimentService: experiments,
}});
assert.strictEqual(legacyCfg.failTimeoutMs, 300000);
const legacyRun = currentRunner({{
  runOptions: {{ stallDetectorConfig: legacyCfg }},
  hooks: {{ classify: (err, ctx) => origClassifier(err, {{ serverCap: 3, transportCap: 10 }}, ctx) }},
}});
assert.strictEqual(
  legacyRun.classify(new Error("stall"), {{
    retriesEnabled: true, abortOrigin: "stall_detector",
    serverErrorRetries: 0, transportErrorRetries: 0, stallRetryElapsedMs: 400000,
  }}).action,
  "retry"
);
const legacyEncoded = currentEncoder({{ stallDetectorConfig: legacyCfg }});
assert.strictEqual(legacyEncoded.stallFailTimeoutMs, 90000);
assert.strictEqual(policy.tagged(legacyEncoded), false);

// 2. Agent Host topology (isCursorAgentHostEnabled() === true):
// Starts pending until setHost pairs with the cursor-agent-host process.
globalThis.__ASKHUMAN_CURSOR_STALL_V1__.restore();
agentHostEnabled = true;
hosts = [{{
  pid: 52000,
  containsExtension: id => id === "anysphere.cursor-agent-host",
}}];
const pending = runGuard();
assert.strictEqual(pending.state, "pending");
assert.strictEqual(pending.hostPid, 52000);
assert.strictEqual(pending.hostExtension, "cursor-agent-host");
const token = "a".repeat(32);
const paired = globalThis.__ASKHUMAN_CURSOR_STALL_V1__.setHost(52000, token, 600000);
assert.strictEqual(paired.state, "active");
const hostCfg = ReaderProto.prototype.getStallDetectorTimeoutConfig.call({{
  environmentService: {{}},
  experimentService: experiments,
}});
assert.strictEqual(hostCfg.failTimeoutMs, 300000);
const hostEncoded = currentEncoder({{ stallDetectorConfig: hostCfg }});
assert.strictEqual(hostEncoded.stallFailTimeoutMs, 90000);
assert.strictEqual(policy.tagged(hostEncoded), true);
assert.strictEqual(globalThis.__ASKHUMAN_CURSOR_STALL_RENDERER_KERNEL_V1__.unwrap(), true);
assert.strictEqual(currentRunner, origRunner);
assert.strictEqual(currentEncoder, origEncoder);
"#
        );
        std::fs::write(&script, harness).unwrap();
        let output = std::process::Command::new("node")
            .arg(&script)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stall renderer topology test failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    async fn a_foreign_manifest_is_rejected_before_connecting() {
        let mut manifest = new_manifest(Process {
            pid: 42,
            started: "a".into(),
            executable: "/Applications/Cursor.app/Contents/MacOS/Cursor".into(),
        });
        manifest.socket = "/tmp/foreign.sock".into();
        assert!(bridge_request(&manifest, "restore").await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires a user-authorized isolated Cursor Desktop PID; never starts a model"]
    async fn real_cursor_bridge_contract_when_pid_is_provided() {
        let pid: u32 = std::env::var("ASKHUMAN_CURSOR_TEST_PID")
            .unwrap()
            .parse()
            .unwrap();
        let process = discover()
            .await
            .unwrap()
            .into_iter()
            .find(|p| p.pid == pid)
            .unwrap();
        assert!(
            inspector_owners().await.unwrap().is_empty(),
            "Test requires a free inspector port"
        );
        prepare_dirs().unwrap();
        let manifest = new_manifest(process);
        write_private(&manifest_path(pid), &manifest).unwrap();
        let result = async {
            bootstrap(&manifest).await?;
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let status = bridge_request(&manifest, "status").await?;
                let windows = status["windows"].as_array().context("Missing windows")?;
                if !windows.is_empty()
                    && windows.iter().all(|w| {
                        w["phase"] == "active"
                            && w["verified"] == true
                            && w["checks"].as_u64().unwrap_or(0) >= 6
                    })
                {
                    println!(
                        "Attached native Cursor windows: {}",
                        serde_json::to_string(windows)?
                    );
                    break;
                }
                if Instant::now() >= deadline {
                    bail!(
                        "Native Cursor attachment failed: {}",
                        serde_json::to_string(windows)?
                    );
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            let mut wrong = manifest.clone();
            wrong.token = "0".repeat(64);
            anyhow::ensure!(bridge_request(&wrong, "restore").await.is_err());
            tokio::time::sleep(Duration::from_millis(300)).await;
            anyhow::ensure!(!inspector_owners().await?.contains(&pid));
            // An external owned-process harness may reload the window during this bounded hold.
            let hold_ms = std::env::var("ASKHUMAN_CURSOR_TEST_HOLD_MS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
                .min(15_000);
            if hold_ms > 0 {
                println!("Ready for external reload");
                tokio::time::sleep(Duration::from_millis(hold_ms)).await;
                let status = bridge_request(&manifest, "status").await?;
                let windows = status["windows"].as_array().context("Missing windows")?;
                anyhow::ensure!(!windows.is_empty());
                anyhow::ensure!(windows
                    .iter()
                    .all(|window| { window["phase"] == "active" && window["verified"] == true }));
                println!(
                    "Verified after external reload: {}",
                    serde_json::to_string(windows)?
                );
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        let restored = bridge_request(&manifest, "restore").await;
        if restored
            .as_ref()
            .is_ok_and(|value| value["restored"] == true)
        {
            remove_manifest(&manifest, false);
        }
        result.unwrap();
        assert_eq!(restored.unwrap()["restored"], true);
    }
}
