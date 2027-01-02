//! Secure Terminal launch bridge for tasks created from IM.
//!
//! IM data is stored in a private one-time record. AppleScript and the login shell only receive
//! the absolute AskHuman executable plus an opaque UUID token.

use super::launch_command::{self, CommandPlatform, LaunchCommandError, ResolvedLaunchCommand};
use crate::agents::model_catalog::ModelChoice;
use crate::agents::AgentKind;
use crate::config::{AgentTaskPermission, AppConfig};
use crate::integrations::agent_rules::{self, AgentTarget};
use crate::integrations::mcp_config;
use crate::integrations::{agent_lifecycle, agent_mode};
use crate::paths;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::collections::HashSet;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
#[cfg(test)]
use std::thread::ThreadId;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::tmux_helper_env;

const RECORD_TTL_SECS: u64 = 5 * 60;
pub(crate) const MAX_TASK_CHARS: usize = 3000;
pub(crate) const MAX_LAUNCH_PROMPT_CHARS: usize = 16000;
/// How long the user's interactive login shell may take to answer one `command -v`. It sources the
/// whole rc (nvm, conda, completions, endpoint-security scans), which on a cold or busy machine
/// routinely takes more than two seconds; a short limit turned those slow starts into a false
/// "not installed". The phone waits 15 s for the new-task options and the version probe below runs
/// after this one, so the two together stay well inside that.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(6);
/// Limit for `<agent> --version` / `--help`, which go through the login shell as well.
const HELP_TIMEOUT: Duration = Duration::from_secs(3);
/// How long an answer is reused: an executable that was found, or a shell that ran to completion
/// and found nothing.
const PROBE_CACHE_TTL: Duration = Duration::from_secs(60);
/// How long an answer is reused when the lookup itself did not complete (timeout, shell that would
/// not start). The next caller asks again soon instead of living with a guess for a minute.
const INCOMPLETE_PROBE_TTL: Duration = Duration::from_secs(5);
/// Every line the lookup script prints starts with this; whatever else the rc writes to stdout is
/// dropped as it is read.
#[cfg(unix)]
const MARKER_PREFIX: &str = "__ASKHUMAN_";
#[cfg(unix)]
const BIN_MARKER: &str = "__ASKHUMAN_BIN__";
#[cfg(unix)]
const PATH_MARKER: &str = "__ASKHUMAN_PATH__";
/// Longest stdout line read in one piece; a longer one is split, which only ever matters for noise.
#[cfg(unix)]
const MAX_LINE_BYTES: u64 = 64 * 1024;
/// Marker lines kept from one run.
#[cfg(unix)]
const MAX_MARKER_LINES: usize = 16;
pub const LAUNCH_ID_ENV: &str = "ASKHUMAN_AGENT_TASK_LAUNCH_ID";
pub const PI_MINIMUM_VERSION: &str = "0.82.0";
const PI_MINIMUM: (u64, u64, u64) = (0, 82, 0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchPermission {
    AgentDefault,
    Yolo,
}

/// The one-time launch protocol is shared by fresh tasks and native session forks. Missing fields
/// in records written by older AskHuman versions deserialize as `New`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum LaunchMode {
    #[default]
    New,
    Test,
    Fork {
        source_session_id: String,
    },
}

impl LaunchMode {
    pub(crate) fn source_session_id(&self) -> Option<String> {
        match self {
            Self::New | Self::Test => None,
            Self::Fork { source_session_id } => Some(source_session_id.clone()),
        }
    }
}

impl TryFrom<AgentTaskPermission> for LaunchPermission {
    type Error = anyhow::Error;

    fn try_from(value: AgentTaskPermission) -> Result<Self> {
        match value {
            AgentTaskPermission::AgentDefault => Ok(Self::AgentDefault),
            AgentTaskPermission::Yolo => Ok(Self::Yolo),
            AgentTaskPermission::Ask => Err(anyhow!("permission choice is still required")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchSource {
    pub channel: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRecord {
    pub id: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub source: LaunchSource,
    pub task: String,
    pub task_sha256: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub payload_sha256: String,
    pub cwd: String,
    pub kind: AgentKind,
    pub permission: LaunchPermission,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_open_on_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctrl_socket_path: Option<String>,
    pub executable: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefix_args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub launch_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_launch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub powershell_executable: Option<String>,
    pub askhuman_executable: String,
    #[serde(default)]
    pub launch_mode: LaunchMode,
    /// The model picked for this task. `None` (and absent in records from older versions) leaves
    /// the choice to the Agent. Covered by `payload_sha256` whenever it is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The reasoning effort picked for this task; same rules as `model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<crate::agents::model_catalog::TaskSpeed>,
    /// Cursor's Max mode (docs/specs/cursor-max-control.md §4). `Some(false)`: the launch keeps Max
    /// off and the helper turns the CLI's persisted toggles off before it starts; `Some(true)`: the
    /// user allowed Max for this task; `None` (also in records from older versions): not handled.
    /// Covered by `payload_sha256` whenever it is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_max: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approve_workspace: bool,
    /// One-time shell command launch (e.g. `whats_next.handoff_cmd`) instead of an Agent CLI.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub raw_command: bool,
}

/// A Cursor launch was refused because its model cannot run without Max mode and the task does
/// not allow Max. Callers recognise it with `downcast_ref` to show the reason and the way out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaxRequired {
    /// The model that needs Max (its id; `None` when it is Cursor's default).
    pub model: Option<String>,
    /// How that model is named for the user.
    pub label: Option<String>,
}

impl MaxRequired {
    /// The reason code iOS and the GUI act on.
    pub const REASON: &'static str = "maxRequired";

    /// What a surface without its own wording (IM, the Agents-window route) tells the user.
    pub fn guidance(&self, lang: crate::i18n::Lang) -> String {
        use crate::i18n::Lang;
        let name = self.label.as_deref().or(self.model.as_deref());
        match lang {
            Lang::Zh => format!(
                "未启动：{}需要 Cursor 的 Max 模式（旧计划中按 API 费率计费）。请改用不需要 Max 的模型；\
                 或在本机或手机上新建任务时打开「允许 Max」；也可以在设置里把 Cursor 的 Max 策略改为「沿用 Cursor 当前设置」。",
                name.map_or("Cursor 当前默认模型".to_string(), |name| format!("模型 {name} "))
            ),
            Lang::En => format!(
                "Not started: {} needs Cursor's Max mode (billed at API rates on the request-based plan). \
                 Pick a model that does not need Max, allow Max when you create the task on this device or the phone, \
                 or set Cursor's Max policy to \"Follow Cursor's current settings\" in Settings.",
                name.map_or("Cursor's current default model".to_string(), |name| format!("model {name}"))
            ),
        }
    }
}

impl std::fmt::Display for MaxRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self
            .label
            .as_deref()
            .or(self.model.as_deref())
            .unwrap_or("The model Cursor would use by default");
        write!(
            f,
            "{name} needs Cursor's Max mode, which is billed at API rates on the request-based plan. \
             Allow Max for this task, or pick a model that does not need it."
        )
    }
}

impl std::error::Error for MaxRequired {}

impl LaunchRecord {
    fn new(
        source: LaunchSource,
        cwd: &Path,
        kind: AgentKind,
        permission: LaunchPermission,
        task: &str,
        launch_mode: LaunchMode,
        executable: String,
    ) -> Result<Self> {
        let created_at = epoch_secs();
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            created_at,
            expires_at: created_at + RECORD_TTL_SECS,
            source,
            task: task.into(),
            task_sha256: sha256(task.as_bytes()),
            files: Vec::new(),
            warnings: Vec::new(),
            payload_sha256: String::new(),
            cwd: cwd.to_string_lossy().into_owned(),
            kind,
            permission,
            executable,
            prefix_args: Vec::new(),
            launch_env: BTreeMap::new(),
            custom_launch: false,
            read_only: false,
            keep_open_on_error: false,
            control_token: None,
            ctrl_socket_path: None,
            powershell_executable: None,
            askhuman_executable: crate::development::routing::program_path()
                .context("failed to resolve AskHuman executable")?
                .to_string_lossy()
                .into_owned(),
            launch_mode,
            model: None,
            effort: None,
            speed: None,
            allow_max: None,
            approve_workspace: false,
            raw_command: false,
        })
    }

    /// SHA-256 of the trimmed prompt submitted to the Agent (including any attachment/warning
    /// suffix that `assemble_command` appends), used to match hooks from shared hosts.
    pub fn submitted_prompt_sha256(&self) -> String {
        if self.files.is_empty() && self.warnings.is_empty() {
            return self.task_sha256.clone();
        }
        let submitted = task_with_attachments(&self.task, &self.files, &self.warnings);
        sha256(submitted.trim().as_bytes())
    }

    fn requires_v2(&self) -> bool {
        self.read_only
            || self.approve_workspace
            || self.raw_command
            || self.keep_open_on_error
            || self.control_token.is_some()
            || self.ctrl_socket_path.is_some()
            || self.custom_launch
            || self.powershell_executable.is_some()
            || !self.prefix_args.is_empty()
            || !self.launch_env.is_empty()
            || self.launch_mode == LaunchMode::Test
    }

    fn payload_sha256(&self) -> String {
        let choice = self.choice();
        let hash = if self.requires_v2() {
            let payload = serde_json::to_vec(&(
                "launch-v2",
                &self.task,
                &self.files,
                &self.warnings,
                &self.launch_mode,
                &choice,
                self.allow_max,
                &self.executable,
                &self.prefix_args,
                &self.launch_env,
                self.custom_launch,
                &self.kind,
                &self.permission,
                &self.cwd,
                &self.powershell_executable,
            ))
            .expect("launch payload serializes");
            sha256(&payload)
        } else {
            payload_sha256(
                &self.task,
                &self.files,
                &self.warnings,
                &self.launch_mode,
                &choice,
                self.allow_max,
            )
        };
        let hash = if self.read_only || self.keep_open_on_error {
            sha256(
                format!(
                    "spawn-v1:{hash}:{}:{}",
                    self.read_only, self.keep_open_on_error
                )
                .as_bytes(),
            )
        } else {
            hash
        };
        let hash = if self.control_token.is_some() || self.ctrl_socket_path.is_some() {
            sha256(
                &serde_json::to_vec(&(
                    "control-v1",
                    hash,
                    &self.control_token,
                    &self.ctrl_socket_path,
                ))
                .expect("control fields serialize"),
            )
        } else {
            hash
        };
        let hash = if self.approve_workspace {
            sha256(format!("approve-v1:{hash}:true").as_bytes())
        } else {
            hash
        };
        let hash = if self.raw_command {
            sha256(format!("raw-command-v1:{hash}:true").as_bytes())
        } else {
            hash
        };
        bind_development_hash(hash, &self.source)
    }

    // Keep the canonical path for claim validation. Only the terminal and child need
    // the drive-letter spelling that cmd.exe accepts as its working directory.
    #[cfg(windows)]
    fn windows_cwd(&self) -> &Path {
        dunce::simplified(Path::new(&self.cwd))
    }

    /// The model and effort this record carries.
    pub fn choice(&self) -> ModelChoice {
        ModelChoice {
            speed: self.speed,
            ..ModelChoice::new(self.model.clone(), self.effort.clone())
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkReadiness {
    pub kind: AgentKind,
    pub ready: bool,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentReadiness {
    pub kind: AgentKind,
    pub label: String,
    pub command: String,
    pub executable: Option<String>,
    pub custom_command_active: bool,
    pub custom_command_via_powershell: bool,
    pub custom_command_env_keys: Vec<String>,
    pub custom_command_error: Option<String>,
    pub version: Option<String>,
    pub binary_ready: bool,
    pub lifecycle_ready: bool,
    pub integration_ready: bool,
    pub integration_mode: String,
    pub ready: bool,
    /// Whether this family can be started by New Task / Fork. Readiness still reports every
    /// family so Settings and doctor can explain unsupported integrations.
    pub launch_supported: bool,
    pub diagnostics: Vec<String>,
    /// Codex only: the oldest version that can receive the interaction protocol through its
    /// SessionStart hook (spec `codex-delegated-run-silence` D11). Informational: it never affects
    /// `binary_ready` / `ready`.
    pub protocol_minimum_version: Option<String>,
    /// `false` only when this is a Codex whose detected version is below the protocol floor.
    pub protocol_supported: bool,
}

/// What the login shell answered when asked where an Agent command lives.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Lookup {
    /// An absolute, canonical path of an executable file.
    Found(String),
    /// The shell ran to completion without handing back a usable executable. `detail` says what it
    /// answered instead when that is known (a shell alias or function, a path that is not an
    /// executable file, ...); `None` is a plain "no such command".
    NotFound { detail: Option<String> },
    /// The lookup did not complete: the shell timed out, would not start, or died. This says
    /// nothing about whether the Agent is installed.
    Failed(String),
}

impl Lookup {
    fn executable(&self) -> Option<&str> {
        match self {
            Lookup::Found(path) => Some(path),
            _ => None,
        }
    }

    fn not_found() -> Self {
        Lookup::NotFound { detail: None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BinaryProbe {
    lookup: Lookup,
    pi_version: Option<(u64, u64, u64)>,
    codex_version: Option<(u64, u64, u64)>,
}

struct ProbeCache {
    values: HashMap<AgentKind, CommandEntry<BinaryProbe>>,
    /// The latest probe per Agent that produced a usable executable. It outlives `values` so a
    /// later lookup that does not complete can fall back to it (see `recover`).
    last_good: HashMap<AgentKind, BinaryProbe>,
    inflight: HashMap<AgentKind, Arc<Mutex<()>>>,
}

fn probe_cache() -> &'static Mutex<ProbeCache> {
    static CACHE: OnceLock<Mutex<ProbeCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(ProbeCache {
            values: HashMap::new(),
            last_good: HashMap::new(),
            inflight: HashMap::new(),
        })
    })
}

#[cfg(test)]
struct BinaryProbeTestHarness {
    lock: Mutex<()>,
    threads: Mutex<HashSet<ThreadId>>,
    r#override: Mutex<Option<BinaryProbe>>,
    hits: AtomicUsize,
}

#[cfg(test)]
fn binary_probe_test_harness() -> &'static BinaryProbeTestHarness {
    static HARNESS: OnceLock<BinaryProbeTestHarness> = OnceLock::new();
    HARNESS.get_or_init(|| BinaryProbeTestHarness {
        lock: Mutex::new(()),
        threads: Mutex::new(HashSet::new()),
        r#override: Mutex::new(None),
        hits: AtomicUsize::new(0),
    })
}

pub fn readiness(kind: AgentKind) -> AgentReadiness {
    readiness_with(kind, false)
}

pub(crate) fn catalog_executable(kind: AgentKind) -> Option<String> {
    native_binary_probe(kind, false)
        .lookup
        .executable()
        .map(str::to_owned)
}

/// Whether a new task can be started on this family by some route: the CLI in a terminal or,
/// for Codex, Cursor and Antigravity, their app. Every family has one. Forking is judged
/// separately by [`fork_readiness`]; Antigravity has no headless fork on either route.
pub fn launch_supported(_kind: AgentKind) -> bool {
    true
}

/// Whether a task on this family comes with the choice between the Agent's default permissions
/// and YOLO. Pi has no such choice. Antigravity has it on both routes: `agy` takes
/// `--dangerously-skip-permissions`, and the App's YOLO sidecar grants everything.
pub fn permission_choice(kind: AgentKind) -> bool {
    !matches!(kind, AgentKind::Pi)
}

pub fn readiness_fresh(kind: AgentKind) -> AgentReadiness {
    readiness_with(kind, true)
}

// Keep only the latest command per Agent so edits also evict previous environment values.
struct CommandCache<T> {
    entries: Mutex<HashMap<AgentKind, CommandEntry<T>>>,
}

struct CommandEntry<T> {
    command: Option<String>,
    at: Instant,
    value: T,
}

impl<T: Clone> CommandCache<T> {
    fn new() -> Self {
        Self {
            entries: Mutex::default(),
        }
    }

    fn forget_custom(&self, kind: AgentKind) {
        let mut entries = self.entries.lock().unwrap();
        if entries
            .get(&kind)
            .is_some_and(|entry| entry.command.is_some())
        {
            entries.remove(&kind);
        }
    }

    fn probe(
        &self,
        kind: AgentKind,
        command: Option<&str>,
        force: bool,
        probe: impl FnOnce() -> T,
    ) -> T {
        if !force {
            if let Some(hit) = self.entries.lock().unwrap().get(&kind) {
                if hit.command.as_deref() == command && hit.at.elapsed() < PROBE_CACHE_TTL {
                    return hit.value.clone();
                }
            }
        }
        let value = probe();
        self.entries.lock().unwrap().insert(
            kind,
            CommandEntry {
                command: command.map(str::to_owned),
                at: Instant::now(),
                value: value.clone(),
            },
        );
        value
    }
}

type CustomProbe = Result<ResolvedLaunchCommand, LaunchCommandError>;

static CUSTOM_PROBES: LazyLock<CommandCache<CustomProbe>> = LazyLock::new(CommandCache::new);
static FORK_PROBES: LazyLock<CommandCache<ForkReadiness>> = LazyLock::new(CommandCache::new);

fn custom_probe(kind: AgentKind, raw: Option<&str>, force: bool) -> Option<CustomProbe> {
    let Some(raw) = raw else {
        CUSTOM_PROBES.forget_custom(kind);
        FORK_PROBES.forget_custom(kind);
        return None;
    };
    Some(CUSTOM_PROBES.probe(kind, Some(raw), force, || {
        launch_command::resolve_custom_command(raw)?.ok_or(LaunchCommandError::MissingExecutable)
    }))
}

fn readiness_with(kind: AgentKind, force: bool) -> AgentReadiness {
    let cfg = AppConfig::load_without_secrets();
    readiness_for(kind, cfg.agent_tasks.launch_command(kind), force).0
}

/// Resolve once so a launch freezes the same command whose readiness was checked.
fn readiness_for(
    kind: AgentKind,
    raw: Option<&str>,
    force: bool,
) -> (AgentReadiness, Option<ResolvedLaunchCommand>) {
    let mut diagnostics = Vec::new();
    let mut custom_command_error = None;
    let mut custom = None;
    let (executable, pi_version, codex_version) =
        if let Some(result) = custom_probe(kind, raw, force) {
            match result {
                Ok(resolved) => custom = Some(resolved),
                Err(error) => {
                    custom_command_error = Some(error.to_string());
                    diagnostics.push(format!("{} custom launch command: {error}", kind.label()));
                }
            }
            (
                custom.as_ref().map(|cmd| cmd.executable.clone()),
                None,
                None,
            )
        } else {
            let probe = native_probe_excluding(kind, force, None);
            diagnostics.extend(binary_diagnostic(kind, &probe.lookup, probe.pi_version));
            (
                probe.lookup.executable().map(str::to_owned),
                probe.pi_version,
                probe.codex_version,
            )
        };
    let binary_ready = executable.is_some()
        && (custom.is_some()
            || kind != AgentKind::Pi
            || pi_version.is_some_and(pi_version_supported));
    let target = target(kind);
    let mode = agent_mode::current(target);
    let lifecycle = agent_lifecycle::status_for_mode(kind, mode);
    let integration_ready = !integration_unavailable(target, mode);
    let lifecycle_ready =
        lifecycle.supported && lifecycle.enabled && lifecycle.installed && !lifecycle.outdated;
    if !lifecycle_ready {
        diagnostics.push(format!(
            "{} lifecycle tracking is missing or outdated",
            kind.label()
        ));
    }
    if !integration_ready {
        diagnostics.push(format!(
            "{} AskHuman integration is disabled or unavailable",
            kind.label()
        ));
    }
    let status = AgentReadiness {
        kind,
        label: kind.label().to_string(),
        command: command_name(kind).to_string(),
        executable,
        custom_command_active: raw.is_some(),
        custom_command_via_powershell: custom.as_ref().is_some_and(|cmd| cmd.via_powershell),
        custom_command_env_keys: custom
            .as_ref()
            .map(|cmd| cmd.env.keys().cloned().collect())
            .unwrap_or_default(),
        custom_command_error,
        version: pi_version
            .or(codex_version)
            .map(|(major, minor, patch)| format!("{major}.{minor}.{patch}")),
        binary_ready,
        lifecycle_ready,
        integration_ready,
        integration_mode: mode.as_str().to_string(),
        ready: binary_ready && lifecycle_ready && integration_ready,
        launch_supported: launch_supported(kind),
        diagnostics,
        protocol_minimum_version: (kind == AgentKind::Codex)
            .then(|| super::codex_protocol::MINIMUM_VERSION.to_string()),
        protocol_supported: kind != AgentKind::Codex
            || super::codex_protocol::version_supported(codex_version),
    };
    (status, custom)
}

/// Why the Agent's CLI itself is not usable, or `None` when the binary side is fine. A lookup that
/// did not complete says so rather than claiming the CLI is missing: the phone shows this line, and
/// "not found" sends people off to reinstall something that is there.
fn binary_diagnostic(
    kind: AgentKind,
    lookup: &Lookup,
    pi_version: Option<(u64, u64, u64)>,
) -> Option<String> {
    let label = kind.label();
    match lookup {
        Lookup::Failed(reason) => Some(format!("{label} CLI lookup did not complete: {reason}")),
        Lookup::NotFound { detail: None } => {
            Some(format!("{label} CLI was not found in the login shell"))
        }
        Lookup::NotFound {
            detail: Some(detail),
        } => Some(format!(
            "{label} CLI was not found in the login shell ({detail})"
        )),
        Lookup::Found(_) if kind == AgentKind::Pi => match pi_version {
            Some(version) if pi_version_supported(version) => None,
            Some((major, minor, patch)) => Some(format!(
                "Pi {major}.{minor}.{patch} is unsupported; AskHuman requires Pi >= {PI_MINIMUM_VERSION}"
            )),
            None => Some(format!(
                "Pi version could not be detected; AskHuman requires Pi >= {PI_MINIMUM_VERSION}"
            )),
        },
        Lookup::Found(_) => None,
    }
}

/// Installed Codex version from the cached binary probe (a login-shell lookup on first use).
/// `None` when Codex is not installed or its version cannot be read; callers treat that as
/// "supported" so a probing failure never blocks the integration.
pub fn codex_version() -> Option<(u64, u64, u64)> {
    native_binary_probe(AgentKind::Codex, false).codex_version
}

/// Cache the Grok feature probe without invoking Cursor or loading any agent session.
/// Tests pin the version in `agent_lifecycle::events`, so only production builds probe it.
#[cfg(not(test))]
pub fn grok_version() -> Option<(u64, u64, u64)> {
    type VersionCache = Option<(String, Instant, Option<(u64, u64, u64)>)>;
    static CACHE: OnceLock<Mutex<VersionCache>> = OnceLock::new();
    let probe = native_binary_probe(AgentKind::Grok, false);
    let executable = probe.lookup.executable()?;
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some((path, at, version)) = cache.as_ref() {
        if path == executable && at.elapsed() < PROBE_CACHE_TTL {
            return *version;
        }
    }
    let version = detect_version(executable);
    *cache = Some((executable.to_owned(), Instant::now(), version));
    version
}

fn active_custom_executable(kind: AgentKind, force: bool) -> Option<String> {
    let cfg = AppConfig::load_without_secrets();
    custom_probe(kind, cfg.agent_tasks.launch_command(kind), force)?
        .ok()
        .map(|cmd| cmd.executable)
}

fn native_binary_probe(kind: AgentKind, force: bool) -> BinaryProbe {
    let custom = active_custom_executable(kind, force);
    native_probe_excluding(kind, force, custom.as_deref())
}

// A wrapper can have the native name on PATH. Key the probe by the excluded canonical
// path too, so enabling or clearing an override takes effect even on a warm cache.
fn native_probe_excluding(kind: AgentKind, force: bool, custom: Option<&str>) -> BinaryProbe {
    if !force {
        if let Some(hit) = cached_probe(kind, custom) {
            return hit;
        }
    }
    let gate = {
        let mut cache = probe_cache().lock().unwrap();
        cache
            .inflight
            .entry(kind)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _guard = gate.lock().unwrap();
    if !force {
        if let Some(hit) = cached_probe(kind, custom) {
            return hit;
        }
    }
    let shadowed =
        |path: &str| custom.is_some_and(|wrapper| crate::path_identity::equivalent(path, wrapper));
    let mut value = recover(kind, binary_probe_uncached(kind, shadowed));
    // A failed lookup can recover an earlier executable. Apply the same exclusion to it.
    if value.lookup.executable().is_some_and(shadowed) {
        value = BinaryProbe {
            lookup: Lookup::not_found(),
            pi_version: None,
            codex_version: None,
        };
    }
    probe_cache().lock().unwrap().values.insert(
        kind,
        CommandEntry {
            command: custom.map(str::to_owned),
            at: Instant::now(),
            value: value.clone(),
        },
    );
    value
}

fn cached_probe(kind: AgentKind, custom: Option<&str>) -> Option<BinaryProbe> {
    let cache = probe_cache().lock().unwrap();
    let entry = cache.values.get(&kind)?;
    (entry.command.as_deref() == custom && entry.at.elapsed() < probe_ttl(kind, &entry.value))
        .then(|| entry.value.clone())
}

/// How long `probe` may be reused. An answer that does not settle anything (the lookup did not
/// complete, or Pi was found but its version could not be read) is asked again soon.
fn probe_ttl(kind: AgentKind, probe: &BinaryProbe) -> Duration {
    let unsettled = matches!(probe.lookup, Lookup::Failed(_))
        || (kind == AgentKind::Pi
            && probe.lookup.executable().is_some()
            && probe.pi_version.is_none());
    if unsettled {
        INCOMPLETE_PROBE_TTL
    } else {
        PROBE_CACHE_TTL
    }
}

/// Keeps one slow or broken moment from turning an installed Agent into a missing one.
///
/// - A lookup that did not complete falls back to the executable found earlier, as long as that
///   file is still there: the CLI is evidently installed, the shell was just late.
/// - A version probe that did not complete falls back to the version read earlier from the very
///   same executable.
/// - A shell that ran to completion and found nothing is the answer: the earlier path is forgotten.
fn recover(kind: AgentKind, fresh: BinaryProbe) -> BinaryProbe {
    let mut cache = probe_cache().lock().unwrap();
    match &fresh.lookup {
        Lookup::Failed(_) => {
            let earlier = cache.last_good.get(&kind).filter(|previous| {
                previous
                    .lookup
                    .executable()
                    .is_some_and(|path| is_executable(Path::new(path)))
            });
            match earlier {
                Some(previous) => previous.clone(),
                None => fresh,
            }
        }
        Lookup::NotFound { .. } => {
            cache.last_good.remove(&kind);
            fresh
        }
        Lookup::Found(_) => {
            let mut probe = fresh;
            if let Some(previous) = cache.last_good.get(&kind) {
                if previous.lookup == probe.lookup {
                    probe.pi_version = probe.pi_version.or(previous.pi_version);
                    probe.codex_version = probe.codex_version.or(previous.codex_version);
                }
            }
            if kind != AgentKind::Pi || probe.pi_version.is_some() {
                cache.last_good.insert(kind, probe.clone());
            }
            probe
        }
    }
}

fn binary_probe_uncached(kind: AgentKind, shadowed: impl Fn(&str) -> bool) -> BinaryProbe {
    #[cfg(test)]
    {
        let harness = binary_probe_test_harness();
        let participating = harness
            .threads
            .lock()
            .unwrap()
            .contains(&std::thread::current().id());
        if participating {
            harness.hits.fetch_add(1, Ordering::SeqCst);
            if let Some(value) = harness.r#override.lock().unwrap().clone() {
                return value;
            }
        }
    }
    let lookup = match lookup_executable(command_name(kind)) {
        Lookup::Found(path) if shadowed(&path) => Lookup::not_found(),
        lookup => lookup,
    };
    let pi_version = (kind == AgentKind::Pi)
        .then(|| lookup.executable().and_then(detect_version))
        .flatten();
    let codex_version = (kind == AgentKind::Codex)
        .then(|| lookup.executable().and_then(detect_version))
        .flatten();
    BinaryProbe {
        lookup,
        pi_version,
        codex_version,
    }
}

#[cfg(test)]
fn reset_binary_probe_test_state() {
    let harness = binary_probe_test_harness();
    harness.threads.lock().unwrap().clear();
    *harness.r#override.lock().unwrap() = None;
    harness.hits.store(0, Ordering::SeqCst);
    let mut cache = probe_cache().lock().unwrap();
    cache.values.clear();
    cache.last_good.clear();
    cache.inflight.clear();
}

#[cfg(test)]
pub(crate) fn with_binary_probe_test_state<R>(f: impl FnOnce() -> R) -> R {
    let harness = binary_probe_test_harness();
    let _guard = harness.lock.lock().unwrap();
    reset_binary_probe_test_state();
    let result = f();
    reset_binary_probe_test_state();
    result
}

/// For tests outside this module whose code under test probes the Agent CLIs (`agent_mode::set`
/// for Codex asks for its version): every Agent answers "not found" at once, so no login shell
/// and no Agent binary ever runs.
#[cfg(test)]
pub(crate) fn with_no_agent_installed<R>(f: impl FnOnce() -> R) -> R {
    with_binary_probe_test_state(|| {
        participate_in_binary_probe_test();
        set_binary_probe_test_override(BinaryProbe {
            lookup: Lookup::not_found(),
            pi_version: None,
            codex_version: None,
        });
        f()
    })
}

#[cfg(test)]
pub(crate) fn binary_probe_test_count() -> usize {
    binary_probe_test_harness().hits.load(Ordering::SeqCst)
}

#[cfg(test)]
fn set_binary_probe_test_override(value: BinaryProbe) {
    let harness = binary_probe_test_harness();
    *harness.r#override.lock().unwrap() = Some(value);
}

#[cfg(test)]
pub(crate) fn participate_in_binary_probe_test() {
    binary_probe_test_harness()
        .threads
        .lock()
        .unwrap()
        .insert(std::thread::current().id());
}

/// Task readiness requires the active AskHuman transport to exist and be current. Prompt text and
/// Subagent Guard drift stay visible in integration settings but do not block `/new`.
fn integration_unavailable(target: AgentTarget, mode: agent_mode::Mode) -> bool {
    integration_unavailable_from(
        mode,
        agent_rules::is_installed(target),
        agent_mode::timeout_hook_supported(target),
        agent_mode::timeout_hook_is_installed(target),
        agent_mode::timeout_hook_needs_update(target),
        mcp_config::is_installed(target),
        mcp_config::needs_update(target),
    )
}

fn integration_unavailable_from(
    mode: agent_mode::Mode,
    rule_installed: bool,
    timeout_supported: bool,
    timeout_installed: bool,
    timeout_outdated: bool,
    mcp_installed: bool,
    mcp_outdated: bool,
) -> bool {
    match mode {
        agent_mode::Mode::None => true,
        agent_mode::Mode::Cli => {
            !rule_installed || (timeout_supported && (!timeout_installed || timeout_outdated))
        }
        agent_mode::Mode::Mcp => !rule_installed || !mcp_installed || mcp_outdated,
    }
}

pub fn all_readiness() -> Vec<AgentReadiness> {
    collect_readiness(None, false)
}

pub fn collect_readiness(kind: Option<AgentKind>, force: bool) -> Vec<AgentReadiness> {
    let kinds: Vec<AgentKind> = kind
        .map(|kind| vec![kind])
        .unwrap_or_else(|| AgentKind::ALL.to_vec());
    readiness_of(kinds, force)
}

/// The families New Task / Fork can start. [`all_readiness`] also reports the ones that cannot so
/// Settings and doctor can explain them, but pickers (phone, IM `/new`) must neither offer them
/// nor list their diagnostics: the user cannot fix an unsupported family.
fn launchable_kinds() -> Vec<AgentKind> {
    AgentKind::ALL
        .into_iter()
        .filter(|kind| launch_supported(*kind))
        .collect()
}

/// Readiness of [`launchable_kinds`] only; see there for why pickers use this instead of
/// [`all_readiness`].
pub fn launchable_readiness() -> Vec<AgentReadiness> {
    readiness_of(launchable_kinds(), false)
}

fn readiness_of(kinds: Vec<AgentKind>, force: bool) -> Vec<AgentReadiness> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = kinds
            .into_iter()
            .map(|kind| scope.spawn(move || readiness_with(kind, force)))
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    })
}

/// A custom command can carry native fork arguments, but must never be run to discover them.
pub fn fork_readiness(kind: AgentKind) -> ForkReadiness {
    let cfg = AppConfig::load_without_secrets();
    fork_readiness_for(kind, cfg.agent_tasks.launch_command(kind))
}

/// One list shares the launch settings and probes only the families it actually needs.
pub(crate) fn fork_probe() -> impl FnMut(AgentKind) -> bool {
    let tasks = std::cell::LazyCell::new(|| AppConfig::load_without_secrets().agent_tasks);
    let mut ready = HashMap::new();
    move |kind| {
        *ready.entry(kind).or_insert_with(|| {
            fork_unsupported_reason(kind).is_none()
                && fork_readiness_for(kind, tasks.launch_command(kind)).ready
        })
    }
}

fn fork_unsupported_reason(kind: AgentKind) -> Option<&'static str> {
    match kind {
        AgentKind::Claude | AgentKind::Codex | AgentKind::Grok | AgentKind::Pi => None,
        AgentKind::Antigravity => Some("Antigravity has no native session fork"),
        AgentKind::Cursor => Some("Cursor Agent CLI does not support native session fork"),
        AgentKind::Dsh => Some("DeepSeek Harness has no command-line session fork"),
    }
}

#[cfg(test)]
thread_local! {
    static FORK_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn fork_readiness_for(kind: AgentKind, raw: Option<&str>) -> ForkReadiness {
    #[cfg(test)]
    FORK_CHECKS.set(FORK_CHECKS.get() + 1);
    if let Some(reason) = fork_unsupported_reason(kind) {
        return ForkReadiness {
            kind,
            ready: false,
            diagnostics: vec![reason.into()],
        };
    }
    let (base, _) = readiness_for(kind, raw, false);
    if !base.ready {
        return ForkReadiness {
            kind,
            ready: false,
            diagnostics: base.diagnostics,
        };
    }
    // Cache only the capability probe. A refreshed or disabled integration takes effect
    // immediately even while the native help text is still cached.
    FORK_PROBES.probe(kind, raw, false, || {
        let executable = if base.custom_command_active {
            native_probe_excluding(kind, false, base.executable.as_deref())
                .lookup
                .executable()
                .map(str::to_owned)
        } else {
            base.executable
        };
        match executable {
            Some(executable) => native_fork_readiness(kind, &executable),
            // The custom command is ready, and there is no native CLI to ask.
            None => ForkReadiness {
                kind,
                ready: true,
                diagnostics: Vec::new(),
            },
        }
    })
}

fn native_fork_readiness(kind: AgentKind, executable: &str) -> ForkReadiness {
    let probe = match kind {
        AgentKind::Claude | AgentKind::Grok => {
            probe_help(executable, &["--help"]).is_some_and(|text| text.contains("--fork-session"))
        }
        AgentKind::Codex => probe_help(executable, &["fork", "--help"]).is_some_and(|text| {
            text.contains("SESSION_ID") && text.to_ascii_lowercase().contains("fork")
        }),
        AgentKind::Cursor | AgentKind::Antigravity | AgentKind::Dsh => false,
        AgentKind::Pi => {
            probe_help(executable, &["--help"]).is_some_and(|text| text.contains("--fork"))
        }
    };
    ForkReadiness {
        kind,
        ready: probe,
        diagnostics: (!probe)
            .then(|| format!("{} CLI does not expose native session fork", kind.label()))
            .into_iter()
            .collect(),
    }
}

pub fn all_fork_readiness() -> Vec<ForkReadiness> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = AgentKind::ALL
            .into_iter()
            .map(|kind| scope.spawn(move || fork_readiness(kind)))
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    })
}

#[cfg(target_os = "macos")]
pub fn terminal_available_for(terminal: crate::config::AgentTaskTerminal) -> bool {
    match terminal {
        crate::config::AgentTaskTerminal::System => [
            "/System/Applications/Utilities/Terminal.app",
            "/Applications/Utilities/Terminal.app",
        ]
        .into_iter()
        .any(|path| Path::new(path).exists()),
        crate::config::AgentTaskTerminal::Rex => crate::integrations::rex::is_available(),
    }
}

#[cfg(target_os = "macos")]
pub fn terminal_available() -> bool {
    let terminal = crate::config::AppConfig::load_without_secrets()
        .agent_tasks
        .terminal;
    terminal_available_for(terminal)
}

#[cfg(target_os = "windows")]
pub fn terminal_available_for(_terminal: crate::config::AgentTaskTerminal) -> bool {
    true
}

#[cfg(target_os = "windows")]
pub fn terminal_available() -> bool {
    true
}

#[cfg(target_os = "linux")]
pub fn terminal_available_for(_terminal: crate::config::AgentTaskTerminal) -> bool {
    terminal_available()
}

#[cfg(target_os = "linux")]
pub fn terminal_available() -> bool {
    linux::resolve().is_some()
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn terminal_available_for(_terminal: crate::config::AgentTaskTerminal) -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn terminal_available() -> bool {
    false
}

/// Open a harmless platform terminal self-check without resolving or starting an Agent binary.
#[cfg(target_os = "macos")]
pub fn test_terminal() -> Result<()> {
    let terminal = crate::config::AppConfig::load_without_secrets()
        .agent_tasks
        .terminal;
    if terminal == crate::config::AgentTaskTerminal::Rex {
        return crate::integrations::rex::test_terminal();
    }
    let script = r#"tell application "Terminal"
activate
do script "printf '\\nAskHuman Terminal test succeeded.\\n'"
end tell"#;
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .status()
        .context("failed to ask Terminal.app to open a test window")?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| anyhow!("Terminal.app rejected the test"))
}

/// Open a harmless Windows Terminal tab (or a system console window when `wt.exe` is unavailable)
/// using only fixed arguments.
#[cfg(target_os = "windows")]
pub fn test_terminal() -> Result<()> {
    if let Some(terminal) = resolve_windows_terminal() {
        return test_windows_terminal_with_wt(&terminal);
    }
    test_windows_terminal_in_console()
}

#[cfg(target_os = "windows")]
fn test_windows_terminal_with_wt(terminal: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

    let status = Command::new(terminal)
        .args([
            "-w",
            "new",
            "new-tab",
            "--title",
            "AskHuman Test",
            "cmd.exe",
            "/d",
            "/k",
            "echo AskHuman Terminal test succeeded.",
        ])
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("failed to ask Windows Terminal to open a test window")?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| anyhow!("Windows Terminal rejected the test"))
}

#[cfg(target_os = "windows")]
fn test_windows_terminal_in_console() -> Result<()> {
    let cmd = resolve_windows_cmd()
        .ok_or_else(|| anyhow!("Windows command prompt (cmd.exe) is unavailable"))?;
    spawn_windows_console(
        &cmd,
        &[
            "/d",
            "/k",
            "echo",
            "AskHuman",
            "Terminal",
            "test",
            "succeeded.",
        ],
        None,
        Some("AskHuman Test"),
        true,
    )
    .context("failed to open a Windows console test window")
}

#[cfg(target_os = "linux")]
pub fn test_terminal() -> Result<()> {
    linux::open(None).map(|_| ())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn test_terminal() -> Result<()> {
    Err(anyhow!(
        "Agent task terminal launch is unsupported on this platform"
    ))
}

pub fn cleanup_expired_records() {
    let dir = paths::agent_launch_dir();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = epoch_secs();
    for entry in entries.flatten() {
        let path = entry.path();
        let keep = path.extension().and_then(|value| value.to_str()) == Some("json")
            && fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<LaunchRecord>(&bytes).ok())
                .is_some_and(|record| record.expires_at >= now);
        if !keep {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
pub fn create_record(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    task: &str,
) -> Result<LaunchRecord> {
    create_record_with_files(source, cwd, kind, permission, task, &[], &[])
}

#[cfg(test)]
pub fn create_record_with_files(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    task: &str,
    files: &[String],
    warnings: &[String],
) -> Result<LaunchRecord> {
    create_record_with_choice(
        source,
        cwd,
        kind,
        permission,
        task,
        files,
        warnings,
        &ModelChoice::default(),
    )
}

/// [`create_record_with_files`] for a task that also picks the model and/or reasoning effort. A
/// default `choice` is the same as not passing one: the Agent is started with no such flag.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn create_record_with_choice(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    task: &str,
    files: &[String],
    warnings: &[String],
    choice: &ModelChoice,
) -> Result<LaunchRecord> {
    create_record_with_options(
        source, cwd, kind, permission, task, files, warnings, choice, false,
    )
}

/// [`create_record_with_choice`] for an entry that can also let the user allow Cursor's Max mode
/// for this one task. Every other entry point passes `false`: Max is never allowed implicitly.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn create_record_with_options(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    task: &str,
    files: &[String],
    warnings: &[String],
    choice: &ModelChoice,
    allow_max: bool,
) -> Result<LaunchRecord> {
    create_record_with_workspace_trust(
        source, cwd, kind, permission, task, files, warnings, choice, allow_max, false,
    )
}

pub(crate) const HANDOFF_SOURCE_CHANNEL: &str = "whats_next_handoff";

/// Remove an unclaimed launch record after opening its terminal fails.
pub(crate) fn discard_record(id: &str) {
    if validate_token(id).is_ok() {
        let _ = fs::remove_file(record_path(id));
    }
}

fn resolve_handoff_shell_invocation(cmd: &str) -> Result<(String, Vec<String>)> {
    #[cfg(unix)]
    {
        let shell = fs::canonicalize("/bin/sh").context("failed to resolve /bin/sh")?;
        if !is_executable(&shell) {
            return Err(anyhow!("/bin/sh is not executable"));
        }
        return Ok((
            shell.to_string_lossy().into_owned(),
            vec!["-c".into(), cmd.to_string()],
        ));
    }
    #[cfg(windows)]
    {
        let host = resolve_windows_cmd()
            .or_else(resolve_windows_shell)
            .ok_or_else(|| anyhow!("no Windows command shell is available"))?;
        let canonical = fs::canonicalize(&host)
            .with_context(|| format!("failed to resolve shell {}", host.display()))?;
        let is_cmd = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("cmd.exe"));
        let args = if is_cmd {
            vec!["/C".into(), cmd.to_string()]
        } else {
            vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-Command".into(),
                cmd.to_string(),
            ]
        };
        return Ok((canonical.to_string_lossy().into_owned(), args));
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = cmd;
        Err(anyhow!("handoff_cmd is unsupported on this platform"))
    }
}

/// Create a private one-time launch record for a custom `whats_next.handoff_cmd`.
pub(crate) fn create_handoff_command_record(
    request_id: &str,
    cwd: &Path,
    agent_kind: Option<AgentKind>,
    raw_cmd: &str,
    prompt_file: Option<&Path>,
) -> Result<LaunchRecord> {
    let cmd = raw_cmd.trim();
    if cmd.is_empty() {
        return Err(anyhow!("handoff_cmd must not be empty"));
    }
    if cmd.contains('\0') {
        return Err(anyhow!("handoff_cmd contains unsupported NUL byte"));
    }
    let cwd = fs::canonicalize(cwd)
        .with_context(|| format!("handoff workspace is unavailable: {}", cwd.display()))?;
    if !cwd.is_dir() {
        return Err(anyhow!(
            "handoff workspace is not a directory: {}",
            cwd.display()
        ));
    }
    let (executable, prefix_args) = resolve_handoff_shell_invocation(cmd)?;
    let mut record = LaunchRecord::new(
        LaunchSource {
            channel: HANDOFF_SOURCE_CHANNEL.into(),
            target: request_id.into(),
        },
        &cwd,
        agent_kind.unwrap_or(AgentKind::Codex),
        LaunchPermission::AgentDefault,
        "",
        LaunchMode::New,
        executable,
    )?;
    record.prefix_args = prefix_args;
    record.raw_command = true;
    if let Some(path) = prompt_file {
        record.launch_env.insert(
            "ASKHUMAN_HANDOFF_PROMPT_FILE".into(),
            path.to_string_lossy().into_owned(),
        );
    }
    write_private_record(record)
}

/// Creates a launch record with explicit workspace approval. Only Pi receives `--approve`.
#[allow(clippy::too_many_arguments)]
pub fn create_record_with_workspace_trust(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    task: &str,
    files: &[String],
    warnings: &[String],
    choice: &ModelChoice,
    allow_max: bool,
    approve_workspace: bool,
) -> Result<LaunchRecord> {
    let mut record = prepare_record(
        source,
        cwd,
        kind,
        permission,
        task,
        files,
        warnings,
        LaunchMode::New,
        choice,
        allow_max,
    )?;
    record.approve_workspace = approve_workspace;
    persist_task_record(record)
}

/// The daemon adds lineage and exit options before open_spawn_terminal persists this record.
pub fn create_spawn_record(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: crate::agents::collab::SpawnPermission,
    task: &str,
    choice: &ModelChoice,
) -> Result<LaunchRecord> {
    use crate::agents::collab::SpawnPermission;
    let launch_permission = match permission {
        SpawnPermission::Yolo => LaunchPermission::Yolo,
        SpawnPermission::AgentDefault | SpawnPermission::ReadOnly => LaunchPermission::AgentDefault,
    };
    let mut record = prepare_record(
        source,
        cwd,
        kind,
        launch_permission,
        task,
        &[],
        &[],
        LaunchMode::New,
        choice,
        false,
    )?;
    record.read_only = permission == SpawnPermission::ReadOnly;
    record.keep_open_on_error = true;
    #[cfg(unix)]
    if kind != AgentKind::Dsh {
        record.control_token = Some(super::launch_ctrl::generate_token());
        record.ctrl_socket_path = Some(
            paths::agent_launch_ctrl_socket_path(&record.id)
                .to_string_lossy()
                .into_owned(),
        );
    }
    Ok(record)
}

pub(super) fn write_spawn_record(record: &LaunchRecord) -> Result<()> {
    let mut record = record.clone();
    // The daemon chooses keep-open after constructing the record. Direct exec has no wrapper.
    if !record.keep_open_on_error || record.kind == AgentKind::Dsh {
        record.control_token = None;
        record.ctrl_socket_path = None;
    }
    if let Some(token) = &record.control_token {
        super::launch_ctrl::save_token(&record.id, token)?;
    }
    persist_task_record(record).map(|_| ())
}

pub(crate) fn validate_task_body(body: &str, has_skills: bool) -> Result<(), String> {
    if !has_skills && body.trim().is_empty() {
        return Err("Task must not be empty".into());
    }
    if body.contains('\0') {
        return Err("Task must not contain NUL characters".into());
    }
    if body.chars().count() > MAX_TASK_CHARS {
        return Err(format!("Task exceeds {MAX_TASK_CHARS} characters"));
    }
    Ok(())
}

pub fn create_fork_record(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    source_session_id: &str,
    task: &str,
) -> Result<LaunchRecord> {
    create_fork_record_with_files(source, cwd, kind, permission, source_session_id, task, &[])
}

pub fn create_fork_record_with_files(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    source_session_id: &str,
    task: &str,
    files: &[String],
) -> Result<LaunchRecord> {
    validate_source_session_id(source_session_id)?;
    if let Some(profile) = crate::development::session::for_native(kind, source_session_id) {
        return create_development_record_with_files(
            &profile,
            permission,
            task,
            LaunchMode::Fork {
                source_session_id: source_session_id.to_string(),
            },
            files,
        );
    }
    if crate::agents::transcript_full::transcript_mtime(kind, source_session_id).is_none() {
        return Err(anyhow!("source session transcript is unavailable"));
    }
    prepare_record(
        source,
        cwd,
        kind,
        permission,
        task,
        files,
        &[],
        LaunchMode::Fork {
            source_session_id: source_session_id.to_string(),
        },
        // A fork keeps the model of the session it continues.
        &ModelChoice::default(),
        false,
    )
    .and_then(persist_task_record)
}

#[allow(clippy::too_many_arguments)]
fn prepare_record(
    source: LaunchSource,
    cwd: &Path,
    kind: AgentKind,
    permission: LaunchPermission,
    task: &str,
    files: &[String],
    warnings: &[String],
    launch_mode: LaunchMode,
    choice: &ModelChoice,
    allow_max: bool,
) -> Result<LaunchRecord> {
    let source =
        if let Some(profile) = crate::development::session::active().map_err(anyhow::Error::msg)? {
            if profile.kind != kind {
                return Err(anyhow!(
                    "a development child task must keep its isolated client profile"
                ));
            }
            LaunchSource {
                channel: crate::development::session::SOURCE_CHANNEL.into(),
                target: profile.id,
            }
        } else {
            if crate::development::session::requires_test_profile()
                && source.channel != crate::development::session::SOURCE_CHANNEL
            {
                return Err(anyhow!(
                    "start an isolated Dev test profile before creating native child tasks"
                ));
            }
            source
        };
    if kind == AgentKind::Pi && permission != LaunchPermission::AgentDefault {
        return Err(anyhow!(
            "Pi does not expose a built-in permission mode; use AgentDefault"
        ));
    }
    // Checked before any readiness probe or file write, like the task boundaries below.
    choice.check_for(kind).map_err(|error| anyhow!(error))?;
    if allow_max && kind != AgentKind::Cursor {
        return Err(anyhow!("only Cursor has a Max mode"));
    }
    if matches!(launch_mode, LaunchMode::Fork { .. }) && !choice.is_default() {
        return Err(anyhow!("a forked session keeps its own model"));
    }
    let task = task.trim();
    if task.is_empty() {
        return Err(anyhow!("task must not be empty"));
    }
    let limit = match launch_mode {
        LaunchMode::New => MAX_LAUNCH_PROMPT_CHARS,
        LaunchMode::Fork { .. } => MAX_TASK_CHARS,
        LaunchMode::Test => unreachable!("test launches have no task"),
    };
    if task.chars().count() > limit {
        return Err(anyhow!("task exceeds {limit} characters"));
    }
    if files.len() > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO {
        return Err(anyhow!("too many task attachments"));
    }
    if files
        .iter()
        .chain(warnings.iter())
        .any(|value| value.contains(['\0', '\r']))
    {
        return Err(anyhow!(
            "attachment payload contains unsupported control characters"
        ));
    }
    let cwd = fs::canonicalize(cwd).context("failed to resolve workspace")?;
    if !cwd.is_dir() {
        return Err(anyhow!("workspace is not a directory"));
    }
    // Before the (slow) readiness probe and before anything is written: a model that cannot run
    // without Max is refused here, for every entry point alike.
    let allow_max_record = decide_max(kind, &launch_mode, choice, allow_max)?;
    let cfg = AppConfig::load_without_secrets();
    let raw = if source.channel == crate::development::session::SOURCE_CHANNEL {
        None
    } else {
        cfg.agent_tasks.launch_command(kind)
    };
    let (status, custom) = readiness_for(kind, raw, false);
    if !status.ready {
        return Err(anyhow!(status.diagnostics.join("; ")));
    }
    let executable = status
        .executable
        .ok_or_else(|| anyhow!("Agent executable unavailable"))?;
    if matches!(launch_mode, LaunchMode::Fork { .. }) {
        let fork = fork_readiness_for(kind, raw);
        if !fork.ready {
            return Err(anyhow!(fork.diagnostics.join("; ")));
        }
    }
    let mut record = LaunchRecord::new(
        source,
        &cwd,
        kind,
        permission,
        task,
        launch_mode,
        executable,
    )?;
    record.files = files.to_vec();
    record.warnings = warnings.to_vec();
    record.model = choice.model.clone();
    record.effort = choice.effort.clone();
    record.speed = choice.speed;
    record.allow_max = allow_max_record;
    apply_custom_launch(&mut record, custom);
    Ok(record)
}

fn apply_custom_launch(record: &mut LaunchRecord, custom: Option<ResolvedLaunchCommand>) {
    if let Some(custom) = custom {
        record.prefix_args = custom.prefix_args;
        record.launch_env = custom.env;
        record.powershell_executable = custom.powershell_executable;
        record.custom_launch = true;
    }
}

fn persist_task_record(record: LaunchRecord) -> Result<LaunchRecord> {
    let record = write_private_record(record)?;
    if !record.raw_command && record.kind == AgentKind::Dsh && record.launch_mode == LaunchMode::New
    {
        // `dsh web` takes no prompt: the task is written down for the host that is about to
        // start, and the daemon creates it there once the host has connected.
        if let Err(error) = crate::dsh_host::stage(&record) {
            let _ = fs::remove_file(record_path(&record.id));
            return Err(error.context("failed to write down the task for DeepSeek Harness"));
        }
    }
    Ok(record)
}

/// What a new record says about Cursor's Max mode: `Some(false)` keeps it off, `Some(true)`
/// records that the user allowed it, `None` leaves it alone. Refuses a model that cannot run
/// without Max when Max is not allowed.
fn decide_max(
    kind: AgentKind,
    mode: &LaunchMode,
    choice: &ModelChoice,
    allow_max: bool,
) -> Result<Option<bool>> {
    if kind != AgentKind::Cursor {
        return Ok(None);
    }
    let request = crate::agents::cursor_max::Request {
        target: crate::agents::cursor_max::Target::Cli,
        model: choice.model.as_deref(),
        allow_max,
    };
    max_decision(
        &crate::agents::cursor_max::assess(&request),
        mode,
        allow_max,
    )
}

/// [`decide_max`] for an assessment that was already made.
fn max_decision(
    assessment: &crate::agents::cursor_max::Assessment,
    mode: &LaunchMode,
    allow_max: bool,
) -> Result<Option<bool>> {
    use crate::agents::cursor_max::Outcome;
    match assessment.outcome {
        Outcome::Untouched => Ok(allow_max.then_some(true)),
        Outcome::ForceOff { .. } => Ok(Some(false)),
        // A fork continues the session's own model, which is not known here: Max stays off, but
        // the fork is never refused for a model that was not picked.
        Outcome::Blocked if *mode != LaunchMode::New => Ok(Some(false)),
        Outcome::Blocked => Err(anyhow::Error::new(MaxRequired {
            model: assessment.model.clone(),
            label: assessment.label.clone(),
        })),
    }
}

fn bind_development_hash(hash: String, source: &LaunchSource) -> String {
    if source.channel == crate::development::session::SOURCE_CHANNEL {
        sha256(format!("askhuman-dev-launch-v1\0{}\0{hash}", source.target).as_bytes())
    } else {
        hash
    }
}

pub(crate) fn create_development_record(
    profile: &crate::development::session::Profile,
    permission: LaunchPermission,
    task: &str,
    mode: LaunchMode,
) -> Result<LaunchRecord> {
    create_development_record_with_files(profile, permission, task, mode, &[])
}

fn create_development_record_with_files(
    profile: &crate::development::session::Profile,
    permission: LaunchPermission,
    task: &str,
    mode: LaunchMode,
    files: &[String],
) -> Result<LaunchRecord> {
    if task.trim().is_empty() || task.chars().count() > MAX_TASK_CHARS {
        return Err(anyhow!(
            "development task must contain 1..={MAX_TASK_CHARS} characters"
        ));
    }
    if profile.kind == AgentKind::Pi && permission != LaunchPermission::AgentDefault {
        return Err(anyhow!("Pi does not expose a built-in permission mode"));
    }
    if files.len() > crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO {
        return Err(anyhow!("too many task attachments"));
    }
    if files.iter().any(|value| value.contains(['\0', '\r'])) {
        return Err(anyhow!(
            "attachment payload contains unsupported control characters"
        ));
    }
    let source = LaunchSource {
        channel: crate::development::session::SOURCE_CHANNEL.into(),
        target: profile.id.clone(),
    };
    let mut record = LaunchRecord::new(
        source,
        &profile.worktree,
        profile.kind,
        permission,
        task,
        mode,
        profile.executable.clone(),
    )?;
    record.files = files.to_vec();
    write_private_record(record)
}

/// Start the CLI alone, even before tracking or integration has been configured.
pub fn create_test_record(
    kind: AgentKind,
    raw_command_override: Option<&str>,
) -> Result<LaunchRecord> {
    let cfg;
    let raw = match raw_command_override {
        Some(raw) => raw,
        None => {
            cfg = AppConfig::load_without_secrets();
            cfg.agent_tasks.launch_command(kind).unwrap_or_default()
        }
    };
    // An explicitly cleared editor tests the native CLI even while the saved command
    // still points at a wrapper. This is a launch, so no version probe is needed.
    let custom = if raw.trim().is_empty() {
        None
    } else {
        launch_command::resolve_custom_command(raw)?
    };
    let executable = match &custom {
        Some(cmd) => cmd.executable.clone(),
        None => lookup_executable(command_name(kind))
            .executable()
            .map(str::to_owned)
            .ok_or_else(|| LaunchCommandError::ExecutableNotFound(command_name(kind).into()))?,
    };
    let cwd = match dirs::home_dir() {
        Some(home) => home,
        None => std::env::current_dir()?,
    }
    .canonicalize()
    .context("failed to resolve test working directory")?;
    let mut record = LaunchRecord::new(
        LaunchSource {
            channel: "gui-test".into(),
            target: String::new(),
        },
        &cwd,
        kind,
        LaunchPermission::AgentDefault,
        "",
        LaunchMode::Test,
        executable,
    )?;
    apply_custom_launch(&mut record, custom);
    write_private_record(record)
}

/// Open a new terminal window/tab for an existing launch record (Terminal.app or Rex on macOS).
/// This never starts an Agent in the current process; the one-time helper in the new terminal
/// claims the record first.
pub fn open_terminal(record: &LaunchRecord) -> Result<()> {
    open_terminal_named(record).map(|_| ())
}

#[cfg(target_os = "macos")]
const TERMINAL_SDEF_PATHS: [&str; 2] = [
    "/System/Applications/Utilities/Terminal.app/Contents/Resources/Terminal.sdef",
    "/Applications/Utilities/Terminal.app/Contents/Resources/Terminal.sdef",
];

/// Pure check on Terminal.app's scripting dictionary (`Terminal.sdef`) for the native
/// `do script in new tab ... next to` command (AppleEvent code `trmxdstb`).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn terminal_sdef_supports_new_tab(sdef: &str) -> bool {
    sdef.contains("do script in new tab") || sdef.contains("trmxdstb")
}

/// Cached runtime probe: true when the installed Terminal.app exposes `do script in new tab`.
#[cfg(target_os = "macos")]
pub(crate) fn terminal_supports_new_tab() -> bool {
    static SUPPORTS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTS.get_or_init(|| {
        TERMINAL_SDEF_PATHS
            .iter()
            .find_map(|path| std::fs::read_to_string(path).ok())
            .is_some_and(|sdef| terminal_sdef_supports_new_tab(&sdef))
    })
}

// `do script <command>` can inject before a newly created login shell has finished enabling
// job control. A long-running TUI may then be treated as a background job and receive SIGTTOU
// on its first terminal write. Create the tab first and wait for its startup command to become
// idle before sending the one-time helper command.
#[cfg(any(target_os = "macos", test))]
const LEGACY_TERMINAL_LAUNCH_SCRIPT: &str = r#"on run argv
tell application "Terminal"
  set launchTab to do script ""
  if (count of argv) > 1 then
    try
      set custom title of launchTab to (item 2 of argv)
    end try
  end if
  set attempts to 0
  repeat while busy of launchTab and attempts < 200
    delay 0.05
    set attempts to attempts + 1
  end repeat
  delay 0.1
  do script (item 1 of argv) in launchTab
end tell
end run"#;

#[cfg(any(target_os = "macos", test))]
const NEW_TAB_TERMINAL_LAUNCH_SCRIPT_FOCUS: &str = r#"on run argv
set wasRunning to (application "Terminal" is running)
tell application "Terminal"
  set targetWin to missing value
  if wasRunning then
    repeat with w in windows
      try
        if class of w is window and (count of tabs of w) > 0 then
          if frontmost of w then
            set targetWin to w
            exit repeat
          end if
          if targetWin is missing value then set targetWin to w
        end if
      end try
    end repeat
  end if
  if targetWin is not missing value then
    set launchTab to do script in new tab "" next to targetWin
  else
    set launchTab to do script ""
  end if
  if (count of argv) > 1 then
    try
      set custom title of launchTab to (item 2 of argv)
    end try
  end if
  set attempts to 0
  repeat while busy of launchTab and attempts < 200
    delay 0.05
    set attempts to attempts + 1
  end repeat
  delay 0.1
  do script (item 1 of argv) in launchTab
end tell
end run"#;

#[cfg(any(target_os = "macos", test))]
const NEW_TAB_TERMINAL_LAUNCH_SCRIPT_BACKGROUND: &str = r#"on run argv
set wasRunning to (application "Terminal" is running)
tell application "Terminal"
  set targetWin to missing value
  set prevWinId to missing value
  set prevTab to missing value
  if wasRunning then
    repeat with w in windows
      try
        if class of w is window and (count of tabs of w) > 0 then
          if frontmost of w then
            set targetWin to w
            set prevWinId to id of w
            try
              set prevTab to selected tab of w
            end try
            exit repeat
          end if
          if targetWin is missing value then
            set targetWin to w
            set prevWinId to id of w
            try
              set prevTab to selected tab of w
            end try
          end if
        end if
      end try
    end repeat
  end if
  if targetWin is not missing value then
    set launchTab to do script in new tab "" next to targetWin
    if prevTab is not missing value then
      try
        set selected of prevTab to true
      end try
    end if
    if prevWinId is not missing value then
      try
        set frontmost of window id prevWinId to true
      end try
    end if
  else
    set launchTab to do script ""
  end if
  if (count of argv) > 1 then
    try
      set custom title of launchTab to (item 2 of argv)
    end try
  end if
  set attempts to 0
  repeat while busy of launchTab and attempts < 200
    delay 0.05
    set attempts to attempts + 1
  end repeat
  delay 0.1
  do script (item 1 of argv) in launchTab
end tell
end run"#;

#[cfg(any(target_os = "macos", test))]
fn terminal_launch_script(supports_new_tab: bool, focus: bool) -> &'static str {
    if !supports_new_tab {
        LEGACY_TERMINAL_LAUNCH_SCRIPT
    } else if focus {
        NEW_TAB_TERMINAL_LAUNCH_SCRIPT_FOCUS
    } else {
        NEW_TAB_TERMINAL_LAUNCH_SCRIPT_BACKGROUND
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn rex_launch_focus(record: &LaunchRecord) -> crate::integrations::rex::RexLaunchFocus {
    use crate::integrations::rex::RexLaunchFocus;
    if record.launch_mode == LaunchMode::Test {
        RexLaunchFocus::ActivateApp
    } else if record.source.channel == "gui" {
        RexLaunchFocus::SelectInPlace
    } else {
        RexLaunchFocus::Background
    }
}

#[cfg(target_os = "macos")]
pub fn open_terminal_named(record: &LaunchRecord) -> Result<&'static str> {
    let agent_tasks = crate::config::AppConfig::load_without_secrets().agent_tasks;
    if agent_tasks.terminal == crate::config::AgentTaskTerminal::Rex {
        crate::integrations::rex::open_task_terminal(
            record,
            agent_tasks.rex_session_mode,
            rex_launch_focus(record),
        )?;
        return Ok("Rex");
    }
    open_apple_terminal(record)
}

#[cfg(target_os = "macos")]
pub(super) fn open_apple_terminal(record: &LaunchRecord) -> Result<&'static str> {
    // Remote launches (iOS / IM / Dev) open a background tab silently; local Mac GUI launches
    // select the new tab inside Terminal.app without activating it over AskHuman.
    let focus = record.source.channel == "gui"
        || record.source.channel == HANDOFF_SOURCE_CHANNEL
        || record.launch_mode == LaunchMode::Test;
    let command = terminal_helper_command(&record.askhuman_executable, &record.id);
    let script = terminal_launch_script(terminal_supports_new_tab(), focus);
    let title = if record.launch_mode == LaunchMode::Test {
        "Test · AskHuman"
    } else if record.source.channel == HANDOFF_SOURCE_CHANNEL {
        "Handoff · AskHuman"
    } else if record.source.channel == crate::development::session::SOURCE_CHANNEL {
        "Dev · AskHuman"
    } else {
        "AskHuman"
    };
    // osascript prints the new tab reference ("tab 1 of window id N"). Keep it off stdout so a
    // caller that reads a JSON receipt (`dev session`) does not take it for part of the receipt.
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", script, &command, title])
        .stdout(Stdio::null())
        .status()
        .context("failed to ask Terminal.app to open a window")?;
    if !status.success() {
        return Err(anyhow!("Terminal.app rejected the launch request"));
    }
    Ok("Terminal.app")
}

/// Open a uniquely named Windows Terminal window when `wt.exe` is available, or fall back to a
/// dedicated native system console window (`CREATE_NEW_CONSOLE`) on machines without Windows
/// Terminal (such as Windows 10 or LTSC). Only the trusted AskHuman executable and opaque launch
/// token are passed.
#[cfg(target_os = "windows")]
pub fn open_terminal_named(record: &LaunchRecord) -> Result<&'static str> {
    if let Some(terminal) = resolve_windows_terminal() {
        open_terminal_with_wt(&terminal, record)?;
        return Ok("Windows Terminal");
    }
    open_terminal_in_console(record)?;
    Ok("Windows Console")
}

#[cfg(target_os = "windows")]
fn open_terminal_with_wt(terminal: &str, record: &LaunchRecord) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

    let (window_name, tab_title) =
        super::terminal_focus::windows_terminal_identity(&record.id).map_err(anyhow::Error::msg)?;
    let mut command = Command::new(terminal);
    command
        .args(["-w", &window_name, "new-tab", "--title", &tab_title])
        .arg("--suppressApplicationTitle")
        .arg("--startingDirectory")
        .arg(record.windows_cwd())
        .arg(&record.askhuman_executable)
        .arg("__agent-launch")
        .arg(&record.id)
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = command
        .status()
        .context("failed to ask Windows Terminal to open a window")?;
    if !status.success() {
        return Err(anyhow!("Windows Terminal rejected the launch request"));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn open_terminal_in_console(record: &LaunchRecord) -> Result<()> {
    let (_, window_title) =
        super::terminal_focus::windows_terminal_identity(&record.id).map_err(anyhow::Error::msg)?;
    spawn_windows_console(
        Path::new(&record.askhuman_executable),
        &["__agent-launch", &record.id, "--console-host"],
        Some(record.windows_cwd()),
        Some(&window_title),
        false,
    )
    .context("failed to open a Windows console window for the Agent task")
}

pub(crate) fn terminal_helper_command(askhuman_executable: &str, launch_id: &str) -> String {
    // Terminal.app can accept the second `do script` during the short handoff from the login
    // shell to its line editor. In that race it may discard the first injected character. Keep
    // sacrificial shell whitespace ahead of the quoted executable so either outcome is valid.
    format!(
        "  {} __agent-launch {}",
        shell_quote(askhuman_executable),
        shell_quote(launch_id)
    )
}

#[cfg(target_os = "linux")]
pub fn open_terminal_named(record: &LaunchRecord) -> Result<&'static str> {
    linux::open(Some(record))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn open_terminal_named(_record: &LaunchRecord) -> Result<&'static str> {
    Err(anyhow!("IM Agent launch is unsupported on this platform"))
}

pub(crate) fn development_terminal_available() -> bool {
    terminal_available()
}

pub(crate) fn open_development_terminal(record: &LaunchRecord) -> Result<()> {
    open_terminal(record)
}

/// Only the formal instance shares the user's ordinary tmux server.
#[cfg(any(target_os = "macos", target_os = "linux", all(test, unix)))]
pub(crate) fn tmux_socket_name() -> Option<String> {
    crate::dev_instance::is_dev_instance_context().then(|| {
        let digest = sha256(paths::config_dir().as_os_str().as_encoded_bytes());
        format!("askhuman-{}", &digest[..16])
    })
}

/// Run the selected Agent on the terminal's real TTY, optionally retaining a failure shell.
pub fn run_helper(args: &[String]) -> Result<()> {
    let token = args
        .first()
        .ok_or_else(|| anyhow!("missing launch token"))?;
    let mut record = claim_record(token)?;
    let result = run_claimed(
        &mut record,
        token,
        #[cfg(windows)]
        args.get(1).is_some_and(|arg| arg == "--console-host"),
    );
    #[cfg(windows)]
    if record.launch_mode == LaunchMode::Test {
        if let Err(error) = &result {
            eprintln!("AskHuman: {error:#}\nPress Enter to close...");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }
    result
}

#[cfg(unix)]
fn run_wrapped(
    record: &mut LaunchRecord,
    mut command: Command,
) -> std::io::Result<super::launch_ctrl::ManagedExit> {
    use super::launch_ctrl::{self, ManagedExit};
    let Some(secret) = record
        .control_token
        .as_deref()
        .filter(|_| record.kind != AgentKind::Dsh)
    else {
        return command.status().map(ManagedExit::Natural);
    };
    let setup = || -> Result<(tokio::runtime::Runtime, launch_ctrl::BoundCtrlSocket)> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let bound = {
            let _guard = runtime.enter();
            launch_ctrl::bind_ctrl_socket(&record.id)?
        };
        Ok((runtime, bound))
    };
    match setup() {
        Ok((runtime, bound)) => runtime.block_on(launch_ctrl::run_managed_child(
            bound, command, &record.id, secret,
        )),
        Err(error) => {
            record.ctrl_socket_path = None;
            eprintln!("AskHuman: launch control unavailable: {error}");
            command.status().map(ManagedExit::Natural)
        }
    }
}

#[cfg(unix)]
const TERMINAL_RESET_SEQUENCE: &[u8] = concat!(
    "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l",
    "\x1b[?1004l\x1b[?2004l\x1b[?2031l",
    "\x1b[>4m\x1b[<u\x1b[=0u",
    "\x1b[?1049l\x1b[?25h\x1b[0m",
)
.as_bytes();

/// Saved TTY state captured before running a wrapped Agent TUI so abnormal exit can restore cooked
/// line discipline and reset terminal modes before handing the pane to an interactive login shell.
#[cfg(unix)]
struct SavedTerminal {
    termios: Option<(libc::c_int, libc::termios)>,
    stdin_flags: Option<libc::c_int>,
    stdout_flags: Option<libc::c_int>,
    stdout_is_tty: bool,
}

#[cfg(unix)]
impl SavedTerminal {
    fn capture() -> Self {
        Self::capture_fds(libc::STDIN_FILENO, libc::STDOUT_FILENO)
    }

    fn capture_fds(stdin_fd: libc::c_int, stdout_fd: libc::c_int) -> Self {
        // SAFETY: `isatty`, `tcgetattr`, and `fcntl(F_GETFL)` inspect file descriptors without
        // taking ownership; invalid or non-TTY descriptors return 0 / -1 cleanly.
        let stdin_is_tty = unsafe { libc::isatty(stdin_fd) } != 0;
        let stdout_is_tty = unsafe { libc::isatty(stdout_fd) } != 0;
        let termios = [
            stdin_is_tty.then_some(stdin_fd),
            stdout_is_tty.then_some(stdout_fd),
        ]
        .into_iter()
        .flatten()
        .find_map(|fd| {
            let mut saved: libc::termios = unsafe { std::mem::zeroed() };
            (unsafe { libc::tcgetattr(fd, &mut saved) } == 0).then_some((fd, saved))
        });
        let get_flags = |fd: libc::c_int, is_tty: bool| -> Option<libc::c_int> {
            if !is_tty {
                return None;
            }
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            (flags >= 0).then_some(flags)
        };
        Self {
            termios,
            stdin_flags: get_flags(stdin_fd, stdin_is_tty),
            stdout_flags: get_flags(stdout_fd, stdout_is_tty),
            stdout_is_tty,
        }
    }

    fn restore(&self) {
        self.restore_fds(libc::STDIN_FILENO, libc::STDOUT_FILENO);
    }

    fn restore_fds(&self, stdin_fd: libc::c_int, stdout_fd: libc::c_int) {
        // SAFETY: restore saved descriptor status flags and termios on the same TTY descriptors
        // captured earlier before emitting terminal reset sequences or printing diagnostics.
        if let Some(flags) = self.stdin_flags {
            unsafe {
                libc::fcntl(stdin_fd, libc::F_SETFL, flags);
            }
        }
        if let Some(flags) = self.stdout_flags {
            unsafe {
                libc::fcntl(stdout_fd, libc::F_SETFL, flags);
            }
        }
        if let Some((fd, saved)) = self.termios {
            unsafe {
                libc::tcsetattr(fd, libc::TCSANOW, &saved);
            }
        }
        if self.stdout_is_tty {
            write_all_fd(stdout_fd, TERMINAL_RESET_SEQUENCE);
        }
    }
}

#[cfg(unix)]
fn write_all_fd(fd: libc::c_int, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        // SAFETY: `bytes` is a valid slice for `bytes.len()` bytes; `write` does not retain the
        // pointer or take ownership of `fd`.
        let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if written > 0 {
            bytes = &bytes[written as usize..];
        } else if written < 0
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
        {
            continue;
        } else {
            break;
        }
    }
}

fn run_claimed(
    record: &mut LaunchRecord,
    token: &str,
    #[cfg(windows)] console_host: bool,
) -> Result<()> {
    let development = if record.source.channel == crate::development::session::SOURCE_CHANNEL {
        Some(
            crate::development::session::restore_for_launch(&record.source.target)
                .map_err(anyhow::Error::msg)?,
        )
    } else {
        None
    };
    let powershell = validate_claim(record, token)?;
    enforce_max(record)?;
    #[cfg(windows)]
    {
        let action =
            if super::terminal_focus::register_windows_terminal_window(&record.id, console_host)
                .is_ok()
            {
                "window_registered"
            } else {
                "window_registration_failed"
            };
        crate::daemon::lifecycle::log_runtime_event("windows_terminal", action, None);
    }
    #[cfg(not(windows))]
    std::env::set_current_dir(&record.cwd).context("failed to enter workspace")?;
    let mut command = assemble_command(record, development.as_ref(), powershell.as_deref())?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if record.keep_open_on_error {
            use super::launch_ctrl::ManagedExit;
            let saved_terminal = SavedTerminal::capture();
            match run_wrapped(record, command) {
                Ok(ManagedExit::ControlledShutdown) => return Ok(()),
                Ok(ManagedExit::Natural(status)) if status.success() => return Ok(()),
                Ok(ManagedExit::Natural(status)) => {
                    saved_terminal.restore();
                    eprintln!("AskHuman: Agent exited with {status}");
                }
                Err(error) => {
                    saved_terminal.restore();
                    eprintln!("AskHuman: failed to start Agent: {error}");
                }
            }
            return Err(Command::new(login_shell()).arg("-i").exec())
                .context("failed to open interactive shell");
        }
        Err(command.exec()).context("failed to start Agent")
    }
    #[cfg(windows)]
    {
        let status = command.status().context("failed to start Agent")?;
        anyhow::ensure!(status.success(), "Agent exited with {status}");
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    Err(anyhow!("Agent launch is unsupported on this platform"))
}

/// The last line of defence for a Cursor launch that must keep Max off (docs/specs/cursor-max-control.md
/// §4.3), run in the terminal right before the Agent starts: the decision is made again from fresh
/// data, and the CLI's persisted Max toggles are turned off.
fn enforce_max(record: &LaunchRecord) -> Result<()> {
    if record.kind != AgentKind::Cursor || record.allow_max != Some(false) {
        return Ok(());
    }
    let request = crate::agents::cursor_max::Request {
        target: crate::agents::cursor_max::Target::Cli,
        model: record.model.as_deref(),
        allow_max: false,
    };
    let assessment = crate::agents::cursor_max::assess(&request);
    enforce_max_with(
        record,
        &assessment,
        crate::agents::cursor_max::cli_config::config_path(),
        &paths::state_dir().join("cursor-max.lock"),
    )
}

fn enforce_max_with(
    record: &LaunchRecord,
    assessment: &crate::agents::cursor_max::Assessment,
    config: Option<PathBuf>,
    lock: &Path,
) -> Result<()> {
    use crate::agents::cursor_max::{cli_config, Outcome};
    match assessment.outcome {
        // The settings were relaxed after the launch was requested: nothing to enforce.
        Outcome::Untouched => return Ok(()),
        Outcome::Blocked if record.launch_mode == LaunchMode::New => {
            return Err(anyhow::Error::new(MaxRequired {
                model: assessment.model.clone(),
                label: assessment.label.clone(),
            }));
        }
        Outcome::Blocked | Outcome::ForceOff { .. } => {}
    }
    // No config yet: the CLI writes its own, with Max off.
    let Some(path) = config.filter(|path| path.is_file()) else {
        return Ok(());
    };
    match cli_config::force_off(&path, lock) {
        Ok(cli_config::ForceOff::Turned) => {
            crate::daemon::lifecycle::log_runtime_event(
                "cursor_max",
                "persisted_max_turned_off",
                None,
            );
        }
        Ok(cli_config::ForceOff::Unchanged) => {}
        // Not fatal: the launcher keeps watching the config after the start and says so if Max is on.
        Err(error) => {
            crate::daemon::lifecycle::log_runtime_event("cursor_max", "turn_off_failed", None);
            eprintln!(
                "AskHuman: could not turn Cursor's Max mode off in {}: {error}",
                path.display()
            );
        }
    }
    Ok(())
}

// cmd.exe silently switches to the Windows directory when the cwd still starts with
// two backslashes after simplification. Refuse batch launches before staging the task.
#[cfg(any(windows, test))]
fn check_windows_batch_cwd(cwd: &Path, executable: &Path) -> Result<()> {
    if cwd.as_os_str().as_encoded_bytes().starts_with(br"\\")
        && executable
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        use crate::i18n::Lang;
        return Err(anyhow!(match Lang::current() {
            Lang::Zh => "cmd.exe 无法在此项目目录启动 Agent。请使用较短的本地盘符路径或使用 .exe 启动器。",
            Lang::En => "cmd.exe cannot start the Agent in this project directory. Use a shorter local drive path or an .exe launcher.",
        }));
    }
    Ok(())
}

fn write_private_record(mut record: LaunchRecord) -> Result<LaunchRecord> {
    record.payload_sha256 = record.payload_sha256();
    #[cfg(windows)]
    check_windows_batch_cwd(record.windows_cwd(), Path::new(&record.executable))?;
    super::hook_edit::atomic_write_private(
        &record_path(&record.id),
        &serde_json::to_vec(&record)?,
    )?;
    Ok(record)
}

fn claim_record(token: &str) -> Result<LaunchRecord> {
    validate_token(token)?;
    let source = record_path(token);
    let claimed = paths::agent_launch_dir().join(format!("{token}.claimed"));
    fs::rename(&source, &claimed).context("launch record is missing or already claimed")?;
    let bytes = fs::read(&claimed)?;
    let _ = fs::remove_file(&claimed);
    serde_json::from_slice(&bytes).context("invalid launch record")
}

fn verified_powershell(
    record: &LaunchRecord,
    executable: &Path,
    platform: CommandPlatform,
) -> Result<Option<PathBuf>> {
    if platform != CommandPlatform::Windows
        || !record.custom_launch
        || !launch_command::is_windows_ps1(executable)
    {
        anyhow::ensure!(
            record.powershell_executable.is_none(),
            "unexpected PowerShell host"
        );
        return Ok(None);
    }
    let frozen = record
        .powershell_executable
        .as_deref()
        .ok_or(LaunchCommandError::PowerShellUnavailable)?;
    let host = fs::canonicalize(frozen).context("PowerShell host is unavailable")?;
    anyhow::ensure!(
        is_windows_launchable(&host)
            && crate::path_identity::equivalent(&host.to_string_lossy(), frozen),
        "PowerShell host changed after launch was requested"
    );
    Ok(Some(host))
}

/// Return the verified PowerShell host, if this invocation needs one.
fn validate_claim(record: &LaunchRecord, token: &str) -> Result<Option<PathBuf>> {
    if record.id != token || epoch_secs() > record.expires_at {
        return Err(anyhow!("launch record expired or mismatched"));
    }
    if sha256(record.task.as_bytes()) != record.task_sha256 {
        return Err(anyhow!("launch record task hash mismatch"));
    }
    let choice = record.choice();
    if record.launch_mode == LaunchMode::Test {
        if !record.task.is_empty()
            || !record.files.is_empty()
            || !record.warnings.is_empty()
            || record.permission != LaunchPermission::AgentDefault
            || !choice.is_default()
            || record.allow_max.is_some()
            || record.raw_command
        {
            return Err(anyhow!("invalid test launch record"));
        }
    } else if record.raw_command {
        if record.source.channel != HANDOFF_SOURCE_CHANNEL
            || record.launch_mode != LaunchMode::New
            || !record.task.is_empty()
            || !record.files.is_empty()
            || !record.warnings.is_empty()
            || record.permission != LaunchPermission::AgentDefault
            || !choice.is_default()
            || record.allow_max.is_some()
            || record.prefix_args.is_empty()
            || record.prefix_args.iter().any(|arg| arg.contains('\0'))
        {
            return Err(anyhow!("invalid handoff command launch record"));
        }
    } else if record.task.trim().is_empty() {
        return Err(anyhow!("task must not be empty"));
    }
    for key in record.launch_env.keys() {
        launch_command::check_env_key(key)?;
    }
    if choice.speed.is_some() && record.payload_sha256.is_empty() {
        return Err(anyhow!("launch record speed requires a payload hash"));
    }
    if record.allow_max.is_some()
        && (record.payload_sha256.is_empty() || record.kind != AgentKind::Cursor)
    {
        return Err(anyhow!("launch record carries an invalid Max decision"));
    }
    if record.requires_v2() || !record.payload_sha256.is_empty() {
        let matches_legacy = || {
            !record.requires_v2()
                && record.launch_mode == LaunchMode::New
                && record.source.channel != crate::development::session::SOURCE_CHANNEL
                && choice.is_default()
                && record.allow_max.is_none()
                && record.payload_sha256
                    == legacy_payload_sha256(&record.task, &record.files, &record.warnings)
        };
        if record.payload_sha256 != record.payload_sha256() && !matches_legacy() {
            return Err(anyhow!("launch record payload hash mismatch"));
        }
    }
    // The values below reach an argv; refuse anything creation would not have written.
    choice
        .check_for(record.kind)
        .map_err(|_| anyhow!("launch record carries an invalid model choice"))?;
    if record.launch_mode != LaunchMode::New && !choice.is_default() {
        return Err(anyhow!("launch record carries an invalid model choice"));
    }
    if let LaunchMode::Fork { source_session_id } = &record.launch_mode {
        validate_source_session_id(source_session_id)?;
        if crate::agents::transcript_full::transcript_mtime(record.kind, source_session_id)
            .is_none()
        {
            return Err(anyhow!("source session transcript is unavailable"));
        }
        if record.custom_launch {
            if let Some(reason) = fork_unsupported_reason(record.kind) {
                return Err(anyhow!(reason));
            }
        } else {
            let fork = if record.source.channel == crate::development::session::SOURCE_CHANNEL {
                fork_readiness_for(record.kind, None)
            } else {
                fork_readiness(record.kind)
            };
            if !fork.ready {
                return Err(anyhow!(fork.diagnostics.join("; ")));
            }
        }
    }
    let cwd = fs::canonicalize(&record.cwd).context("workspace is no longer available")?;
    if !crate::path_identity::equivalent(&cwd.to_string_lossy(), &record.cwd) {
        return Err(anyhow!("workspace path changed after launch was requested"));
    }
    let executable =
        fs::canonicalize(&record.executable).context("Agent executable is unavailable")?;
    let powershell = verified_powershell(record, &executable, CommandPlatform::current())?;
    let launchable = if powershell.is_some() {
        executable.is_file()
    } else {
        is_executable(&executable)
    };
    if !crate::path_identity::equivalent(&executable.to_string_lossy(), &record.executable)
        || !launchable
    {
        return Err(anyhow!(
            "Agent executable changed after launch was requested"
        ));
    }
    let current = crate::development::routing::program_path()?;
    if !crate::path_identity::equivalent(&current.to_string_lossy(), &record.askhuman_executable) {
        return Err(anyhow!(
            "AskHuman executable changed after launch was requested"
        ));
    }
    Ok(powershell)
}

fn payload_sha256(
    task: &str,
    files: &[String],
    warnings: &[String],
    launch_mode: &LaunchMode,
    choice: &ModelChoice,
    allow_max: Option<bool>,
) -> String {
    // A record without a model or effort hashes exactly as it did before they existed, so one
    // written by an older build still claims and nothing changes for tasks that pick nothing.
    // The same goes for the Max decision: it only enters the hash once a record carries one.
    let payload = if let Some(allow_max) = allow_max {
        serde_json::to_vec(&(
            "cursor-max-v1",
            task,
            files,
            warnings,
            launch_mode,
            &choice.model,
            &choice.effort,
            choice.speed,
            allow_max,
        ))
    } else if choice.speed.is_some() {
        serde_json::to_vec(&(
            task,
            files,
            warnings,
            launch_mode,
            &choice.model,
            &choice.effort,
            choice.speed,
        ))
    } else if choice.is_default() {
        serde_json::to_vec(&(task, files, warnings, launch_mode))
    } else {
        serde_json::to_vec(&(
            task,
            files,
            warnings,
            launch_mode,
            &choice.model,
            &choice.effort,
        ))
    };
    sha256(&payload.unwrap_or_default())
}

fn legacy_payload_sha256(task: &str, files: &[String], warnings: &[String]) -> String {
    let payload = serde_json::to_vec(&(task, files, warnings)).unwrap_or_default();
    sha256(&payload)
}

fn validate_source_session_id(session_id: &str) -> Result<()> {
    if session_id.is_empty()
        || session_id.len() > 256
        || session_id
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(anyhow!("invalid source session id"));
    }
    Ok(())
}

/// Only the verified host may precede the frozen script path. Apply launch overrides before
/// restoring AskHuman's own environment, even on Windows where names are case-insensitive.
fn assemble_invocation_spec(record: &LaunchRecord, powershell: Option<&Path>) -> Command {
    let mut command = if let Some(host) = powershell {
        let mut command = Command::new(host);
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &record.executable,
        ]);
        command
    } else {
        Command::new(&record.executable)
    };
    #[cfg(windows)]
    command.current_dir(record.windows_cwd());
    command.envs(&record.launch_env);
    command.env_remove(crate::development::routing::TARGET_ENV);
    command.env(LAUNCH_ID_ENV, &record.id);
    command.args(&record.prefix_args);
    command
}

/// Build the invocation without starting it. Profile options must precede the prompt delimiter.
fn assemble_command(
    record: &LaunchRecord,
    development: Option<&crate::development::session::Profile>,
    powershell: Option<&Path>,
) -> Result<Command> {
    let mut command = assemble_invocation_spec(record, powershell);
    if record.raw_command {
        return Ok(command);
    }
    if let Some(profile) = development {
        if profile.kind != record.kind || profile.executable != record.executable {
            return Err(anyhow!(
                "development launch does not match its client profile"
            ));
        }
        crate::development::session::configure_agent_command(&mut command, profile)
            .map_err(anyhow::Error::msg)?;
        command.env(LAUNCH_ID_ENV, &record.id);
    }
    let permission = if record.read_only {
        match record.kind {
            AgentKind::Codex => {
                command.args(["--sandbox", "read-only"]);
            }
            AgentKind::Claude => {
                command.args(["--permission-mode", "plan"]);
            }
            _ => {}
        }
        LaunchPermission::AgentDefault
    } else {
        record.permission
    };
    if record.kind == AgentKind::Pi
        && record.approve_workspace
        && record.launch_mode != LaunchMode::Test
    {
        command.arg("--approve");
    }
    let mut args = agent_args(
        record.kind,
        permission,
        &record.launch_mode,
        &record.choice(),
        &task_with_attachments(&record.task, &record.files, &record.warnings),
    );
    if record.kind == AgentKind::Cursor
        && permission == LaunchPermission::Yolo
        && args.first().map(String::as_str) == Some("--yolo")
    {
        args[0] = cursor_effective_yolo_flag(record).into();
    }
    command.args(args);
    Ok(command)
}

/// The flags that select a model and reasoning effort for a new task (none for a default
/// choice). The values were checked by `ModelChoice::check_for`; they are passed as separate
/// argv elements, never through a shell.
fn model_flags(kind: AgentKind, choice: &ModelChoice) -> Vec<String> {
    let mut flags = Vec::new();
    // `dsh web` has no model flags: the task's model and effort are applied to its session
    // through the host link once the session exists.
    if kind == AgentKind::Dsh {
        return flags;
    }
    if let Some(speed) = choice.speed {
        flags.extend([
            "-c".to_string(),
            format!("service_tier=\"{}\"", speed.service_tier()),
        ]);
    }
    if let Some(model) = &choice.model {
        flags.extend(["--model".to_string(), model.clone()]);
    }
    if let Some(effort) = &choice.effort {
        match kind {
            AgentKind::Claude => flags.extend(["--effort".to_string(), effort.clone()]),
            AgentKind::Codex => flags.extend([
                "-c".to_string(),
                format!("model_reasoning_effort=\"{effort}\""),
            ]),
            AgentKind::Grok => flags.extend(["--reasoning-effort".to_string(), effort.clone()]),
            AgentKind::Pi => flags.extend(["--thinking".to_string(), effort.clone()]),
            // Folded into the model id; `check_for` rejects the combination before this point.
            AgentKind::Cursor => {}
            // `agy` has `--effort`, but the model catalog folds the level into the model id and
            // `check_for` rejects an effort for Antigravity before this point.
            AgentKind::Antigravity => {}
            // Returned early above.
            AgentKind::Dsh => {}
        }
    }
    flags
}

fn agent_args(
    kind: AgentKind,
    permission: LaunchPermission,
    mode: &LaunchMode,
    choice: &ModelChoice,
    prompt: &str,
) -> Vec<String> {
    if kind == AgentKind::Dsh {
        // `dsh web` takes neither a prompt nor a permission flag: the host starts bare and the
        // task is created on it once it is up. It has no command-line fork.
        return match mode {
            LaunchMode::New | LaunchMode::Test => vec!["web".into()],
            LaunchMode::Fork { .. } => Vec::new(),
        };
    }
    let mut args = Vec::new();
    match mode {
        LaunchMode::Test => return args,
        LaunchMode::New => {
            if permission == LaunchPermission::Yolo {
                args.push(yolo_flag(kind).into());
            }
            args.extend(model_flags(kind, choice));
            if matches!(kind, AgentKind::Codex | AgentKind::Pi) {
                args.push("--".into());
            }
            if kind == AgentKind::Antigravity {
                // `-i` runs the prompt and keeps the session interactive; the prompt is the
                // flag's own value, one argv element, whatever it starts with.
                args.push("-i".into());
            }
            args.push(prompt.into());
        }
        LaunchMode::Fork { source_session_id } => match kind {
            AgentKind::Antigravity | AgentKind::Dsh => return Vec::new(),
            AgentKind::Claude | AgentKind::Grok => {
                if permission == LaunchPermission::Yolo {
                    args.push(yolo_flag(kind).into());
                }
                args.extend([
                    "--resume".into(),
                    source_session_id.clone(),
                    "--fork-session".into(),
                    "--".into(),
                    prompt.into(),
                ]);
            }
            AgentKind::Codex => {
                args.push("fork".into());
                if permission == LaunchPermission::Yolo {
                    args.push(yolo_flag(kind).into());
                }
                args.extend(["--".into(), source_session_id.clone(), prompt.into()]);
            }
            AgentKind::Cursor => {
                // Creation rejects this mode through `fork_readiness`; keep helper fail-closed.
            }
            AgentKind::Pi => {
                args.extend([
                    "--fork".into(),
                    source_session_id.clone(),
                    "--".into(),
                    prompt.into(),
                ]);
            }
        },
    }
    args
}

fn probe_direct(executable: &str, args: &[&str]) -> Option<String> {
    if !Path::new(executable).is_file() {
        return None;
    }
    let mut cmd = Command::new(executable);
    cmd.args(args);
    let bytes = capture_command_output(cmd, HELP_TIMEOUT, false, true)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn probe_help(executable: &str, args: &[&str]) -> Option<String> {
    // GUI hosts often have a sparse PATH. Homebrew/npm Agent entrypoints may be scripts with an
    // `#!/usr/bin/env node` shebang, so probing the canonical script directly can fail even though
    // the login shell can launch it. `login_shell_command` prepends `exec` so timeouts kill the
    // target process directly, and `capture_command_output` drains both pipes concurrently so
    // large `--help` outputs (>64 KiB) never deadlock on pipe buffer limits.
    let bytes = capture_command_output(
        login_shell_command(executable, args),
        HELP_TIMEOUT,
        false,
        true,
    )?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The most output of a listing command that is kept.
const LISTING_MAX_BYTES: usize = 1024 * 1024;

/// A command that runs `executable args...` the way [`probe_help`] runs an Agent: in the user's
/// login shell on Unix (GUI hosts have a sparse PATH, and Agent entrypoints may be scripts that
/// need the PATH the login shell builds), directly on Windows. `exec` makes the Agent the process
/// that is waited for and killed, not a shell around it. The caller sets up the pipes.
///
/// Only a previously resolved executable and fixed arguments may be passed in: both are quoted,
/// but they are meant to be known words, never user input.
pub(crate) fn login_shell_command(executable: &str, args: &[&str]) -> Command {
    #[cfg(unix)]
    {
        let script = ["exec".to_string(), shell_quote(executable)]
            .into_iter()
            .chain(args.iter().map(|arg| shell_quote(arg)))
            .collect::<Vec<_>>()
            .join(" ");
        let mut command = Command::new(login_shell());
        command.args(["-lc", &script]);
        command
    }
    #[cfg(not(unix))]
    {
        let mut command = Command::new(executable);
        command.args(args);
        command
    }
}

/// What `executable args...` prints (stdout, then stderr), for the model catalogs.
///
/// Run like [`probe_help`] runs an Agent, in the user's login shell, but for output that can be
/// long: both pipes are drained while the command runs (a long list must not fill a pipe and
/// stall it), at most [`LISTING_MAX_BYTES`] are kept, and the exit status is ignored, because a
/// CLI that is not signed in may still print a usable list while the parsers accept only
/// well-formed lines. `None`: the command could not be started, was not done within `timeout`
/// (it is killed) or printed nothing.
///
/// Only the previously resolved executable and fixed listing arguments reach the shell. `exec`
/// makes the Agent the process that is waited for and killed, not a shell around it.
pub fn run_listing(executable: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let bytes = capture_listing(login_shell_command(executable, args), timeout, false)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

pub(crate) fn run_json_listing(
    command: Command,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let bytes = capture_listing(command, timeout, true)
        .ok_or("Catalog command failed, timed out, or exceeded the output limit")?;
    serde_json::from_slice(&bytes).map_err(|error| format!("Invalid catalog output: {error}"))
}

fn capture_listing(command: Command, timeout: Duration, stdout_only: bool) -> Option<Vec<u8>> {
    capture_command_output(command, timeout, stdout_only, stdout_only)
}

fn capture_command_output(
    mut command: Command,
    timeout: Duration,
    stdout_only: bool,
    require_success: bool,
) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::sync::mpsc;

    /// What one pipe has delivered so far, and a signal for "the pipe is closed".
    struct Drained {
        kept: Arc<Mutex<Vec<u8>>>,
        closed: mpsc::Receiver<()>,
    }

    impl Drained {
        fn start(mut pipe: impl Read + Send + 'static, limit: usize) -> Self {
            let kept = Arc::new(Mutex::new(Vec::new()));
            let (closed_tx, closed) = mpsc::channel();
            let sink = kept.clone();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                let complete = loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) => break true,
                        Err(_) => break false,
                        Ok(read) => {
                            // Keep reading past the cap: a full pipe would stall the command.
                            let mut kept = sink.lock().unwrap();
                            let room = limit.saturating_sub(kept.len());
                            kept.extend_from_slice(&chunk[..read.min(room)]);
                        }
                    }
                };
                if complete {
                    let _ = closed_tx.send(());
                }
            });
            Self { kept, closed }
        }

        /// Whatever arrived, after giving the pipe `grace` to close.
        fn collect(self, grace: Duration) -> (Vec<u8>, bool) {
            let closed = self.closed.recv_timeout(grace).is_ok();
            (std::mem::take(&mut *self.kept.lock().unwrap()), closed)
        }
    }

    let started = std::time::Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if stdout_only {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .spawn()
        .ok()?;
    let stdout = Drained::start(
        child.stdout.take()?,
        LISTING_MAX_BYTES + usize::from(stdout_only),
    );
    let stderr = child
        .stderr
        .take()
        .map(|pipe| Drained::start(pipe, LISTING_MAX_BYTES));
    loop {
        match child.try_wait() {
            Ok(Some(status)) if !require_success || status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    if stdout_only {
        let (bytes, closed) = stdout.collect(timeout.saturating_sub(started.elapsed()));
        return (closed && bytes.len() <= LISTING_MAX_BYTES).then_some(bytes);
    }
    // A background process the command left behind may hold a pipe open: wait a moment for the
    // pipes to close, then take what has arrived.
    let grace = Duration::from_millis(500);
    let (mut bytes, _) = stdout.collect(grace);
    if let Some(stderr) = stderr {
        bytes.extend(stderr.collect(grace).0);
    }
    Some(bytes)
}

pub fn task_with_attachments(task: &str, files: &[String], warnings: &[String]) -> String {
    task_with_attachment_separator(task, files, warnings, "\n\n")
}

pub(crate) fn task_with_attachment_separator(
    task: &str,
    files: &[String],
    warnings: &[String],
    separator: &str,
) -> String {
    let mut output = task.to_string();
    let (available, missing): (Vec<_>, Vec<_>) = files
        .iter()
        .partition(|path| Path::new(path.as_str()).is_file());
    let mut runtime_warnings = warnings.to_vec();
    for path in missing {
        runtime_warnings.push(format!("Attachment became unavailable: {path}"));
    }
    if !available.is_empty() {
        output.push_str(separator);
        output.push_str("Attachments (local file paths):\n");
        for path in available {
            let quoted = serde_json::to_string(path).unwrap_or_else(|_| format!("\"{path}\""));
            output.push_str("- ");
            output.push_str(&quoted);
            output.push('\n');
        }
        output.push_str("Open and use these files as inputs for this task.");
    }
    if let Some(block) = crate::todo_attachments::warning_block(&runtime_warnings) {
        output.push_str(if output.len() == task.len() {
            separator
        } else {
            "\n\n"
        });
        output.push_str(&block);
    }
    output
}

pub(super) fn lookup_program(name: &str) -> Option<PathBuf> {
    lookup_executable(name).executable().map(PathBuf::from)
}

/// Where the user's own shell says the Agent command lives. Unix asks the interactive login shell
/// (so the rc runs exactly as in a Terminal window); Windows resolves it from the system PATH.
fn lookup_executable(name: &str) -> Lookup {
    #[cfg(windows)]
    {
        match resolve_windows_executable(name) {
            Some(path) => Lookup::Found(path),
            None => Lookup::not_found(),
        }
    }
    #[cfg(unix)]
    {
        lookup_in_login_shell(&login_shell(), name, RESOLVE_TIMEOUT)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = name;
        Lookup::not_found()
    }
}

/// Outcome of asking the user's login shell where one command lives, for the setup wizard's
/// environment check (which only needs "found / missing / could not tell").
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnvLookup {
    /// An absolute, canonical path of an executable file.
    Found(String),
    /// The shell ran and the command is not on its PATH.
    Missing,
    /// The lookup did not complete (timeout, shell would not start); says nothing either way.
    Unknown(String),
}

/// Where the login shell finds `name` (a fixed command name, never user input) together with the
/// `PATH` that shell came up with (empty when unknown). Unix asks the interactive login shell the
/// same way [`lookup_executable`] does; Windows resolves with `where.exe` and reports this
/// process's own `PATH`, which is the one a new terminal gets.
pub(crate) fn lookup_with_login_path(name: &'static str) -> (EnvLookup, String) {
    #[cfg(unix)]
    {
        let shell = login_shell();
        match run_login_shell(&shell, &lookup_script(&shell, name), RESOLVE_TIMEOUT) {
            Ok(run) => {
                let path = marked_line(&run.markers, PATH_MARKER).unwrap_or_default();
                let lookup = match interpret_lookup(&shell, RESOLVE_TIMEOUT, &run) {
                    Lookup::Found(found) => EnvLookup::Found(found),
                    Lookup::NotFound { .. } => EnvLookup::Missing,
                    Lookup::Failed(reason) => EnvLookup::Unknown(reason),
                };
                (lookup, path)
            }
            Err(error) => (
                EnvLookup::Unknown(format!("could not start the login shell {shell}: {error}")),
                String::new(),
            ),
        }
    }
    #[cfg(windows)]
    {
        let path = std::env::var("PATH").unwrap_or_default();
        match resolve_windows_executable(name) {
            Some(found) => (EnvLookup::Found(found), path),
            None => (EnvLookup::Missing, path),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = name;
        (
            EnvLookup::Unknown("unsupported platform".to_string()),
            String::new(),
        )
    }
}

/// A Linux user service can start before login, without the account's shell in its environment.
#[cfg(unix)]
fn login_shell() -> String {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|value| Path::new(value).is_absolute());
    #[cfg(target_os = "linux")]
    {
        shell
            .or_else(crate::paths::account::shell)
            .unwrap_or_else(|| "/bin/sh".into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        shell.unwrap_or_else(|| "/bin/zsh".into())
    }
}

/// What one run of the login shell produced.
#[cfg(unix)]
struct ShellRun {
    /// `None`: the shell was still running at the deadline and was killed.
    status: Option<std::process::ExitStatus>,
    /// The lines of stdout that start with [`MARKER_PREFIX`], in order.
    markers: Vec<String>,
    elapsed: Duration,
}

/// Runs `shell -lic script` with a deadline and keeps the marker lines it prints.
#[cfg(unix)]
fn run_login_shell(shell: &str, script: &str, timeout: Duration) -> std::io::Result<ShellRun> {
    use std::io::{BufRead, BufReader, Read};
    use std::sync::mpsc;

    let started = Instant::now();
    let mut child = Command::new(shell)
        .args(["-lic", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pipe = child.stdout.take().expect("stdout is piped");
    let (lines, received) = mpsc::channel::<String>();
    // Drained while the shell runs so a chatty rc cannot fill the pipe and stall it. Never joined:
    // a background process the rc started (an agent, a daemon) may keep the pipe open long after
    // the shell itself is gone.
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut line = Vec::new();
        let mut sent = 0;
        loop {
            line.clear();
            match (&mut reader)
                .take(MAX_LINE_BYTES)
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.starts_with(MARKER_PREFIX) && sent < MAX_MARKER_LINES {
                sent += 1;
                if lines.send(text.to_string()).is_err() {
                    break;
                }
            }
        }
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    };
    // Whatever the shell printed is already in the pipe. The short grace lets the reader hand it
    // over without waiting for a pipe that some other process still holds open (or keeps writing to).
    let mut markers = Vec::new();
    let drain_deadline = Instant::now() + Duration::from_millis(300);
    while let Some(left) = drain_deadline.checked_duration_since(Instant::now()) {
        let Ok(line) = received.recv_timeout(left.min(Duration::from_millis(100))) else {
            break;
        };
        markers.push(line);
    }
    Ok(ShellRun {
        status,
        markers,
        elapsed: started.elapsed(),
    })
}

/// Asks `shell` (an interactive login shell) where the command `name` lives.
///
/// The script also prints the PATH the shell came up with, for diagnosis only: when a Terminal
/// window finds an Agent and this process does not, that PATH is where the difference shows.
#[cfg(unix)]
fn lookup_in_login_shell(shell: &str, name: &str, timeout: Duration) -> Lookup {
    if name.chars().any(char::is_control) {
        return Lookup::not_found();
    }
    let (lookup, login_path, elapsed) =
        match run_login_shell(shell, &lookup_script(shell, name), timeout) {
            Ok(run) => (
                interpret_lookup(shell, timeout, &run),
                marked_line(&run.markers, PATH_MARKER).unwrap_or_default(),
                Some(run.elapsed),
            ),
            Err(error) => (
                Lookup::Failed(format!("could not start the login shell {shell}: {error}")),
                String::new(),
                None,
            ),
        };
    if lookup.executable().is_none() {
        note_lookup_miss(name, shell, &lookup, &login_path, elapsed);
    }
    lookup
}

/// The command line the login shell runs: print the PATH it came up with, then ask where `name`
/// lives. A custom program name is always one quoted operand.
///
/// A command that is not there ends the shell with status 1 whichever shell it is. Left to
/// itself, `command -v` fails with 1 in bash and zsh but with 127 in dash, and [`interpret_lookup`]
/// reads 127 as a broken shell rather than as a missing command.
#[cfg(unix)]
fn lookup_script(shell: &str, name: &str) -> String {
    let lookup = if Path::new(shell)
        .file_name()
        .is_some_and(|file| file == "fish")
    {
        // Fish uses a list for PATH and recognises escaped backslashes inside single quotes.
        let name = shell_quote(&name.replace('\\', "\\\\"));
        format!("set -l p (command -s -- {name}); or exit 1")
    } else {
        format!("p=$(command -v -- {}) || exit 1", shell_quote(name))
    };
    format!(
        "printf '\\n{PATH_MARKER}%s\\n' \"$PATH\"; {lookup}; printf '\\n{BIN_MARKER}%s\\n' \"$p\""
    )
}

/// The text after `marker` on the first marker line that starts with it.
#[cfg(unix)]
fn marked_line(markers: &[String], marker: &str) -> Option<String> {
    markers
        .iter()
        .find_map(|line| line.strip_prefix(marker).map(str::to_string))
}

/// Turns one finished (or killed) login-shell run into a [`Lookup`].
#[cfg(unix)]
fn interpret_lookup(shell: &str, timeout: Duration, run: &ShellRun) -> Lookup {
    let shell_name = Path::new(shell).file_name().map_or_else(
        || shell.to_string(),
        |name| name.to_string_lossy().to_string(),
    );
    // A marker means `command -v` ran and succeeded, whatever the rc did to the exit status after.
    if let Some(printed) = marked_line(&run.markers, BIN_MARKER) {
        return classify_printed(&printed);
    }
    let Some(status) = run.status else {
        return Lookup::Failed(format!(
            "the login shell ({shell_name}) did not answer within {}",
            describe_wait(timeout)
        ));
    };
    match status.code() {
        // `command -v` found nothing.
        Some(1) => Lookup::not_found(),
        // The shell ended cleanly without ever running the lookup: the rc left (`exit`, `exec`).
        Some(0) => Lookup::NotFound {
            detail: Some(format!(
                "the login shell ({shell_name}) ended before running the lookup"
            )),
        },
        Some(code) => Lookup::Failed(format!(
            "the login shell ({shell_name}) exited with status {code}"
        )),
        None => Lookup::Failed(format!(
            "the login shell ({shell_name}) was killed by a signal"
        )),
    }
}

/// What `command -v` printed: a path to an executable file, or something the Agent cannot be
/// launched through (an alias, a function, a path that does not lead to an executable).
#[cfg(unix)]
fn classify_printed(printed: &str) -> Lookup {
    let printed = printed.trim();
    if printed.is_empty() {
        return Lookup::not_found();
    }
    let path = Path::new(printed);
    if !path.is_absolute() {
        // Aliases print their definition, functions and builtins print their bare name.
        let what = if printed.starts_with("alias ") {
            "a shell alias"
        } else {
            "a shell function or builtin"
        };
        return Lookup::NotFound {
            detail: Some(format!(
                "the login shell resolves it to {what}, not to an executable file"
            )),
        };
    }
    match fs::canonicalize(path) {
        Ok(real) if is_executable(&real) => Lookup::Found(real.to_string_lossy().to_string()),
        Ok(_) => Lookup::NotFound {
            detail: Some("the path it resolves to is not an executable file".to_string()),
        },
        Err(error) => Lookup::NotFound {
            detail: Some(format!("the path it resolves to cannot be opened: {error}")),
        },
    }
}

/// `6 s`, `0.3 s`.
#[cfg(unix)]
fn describe_wait(timeout: Duration) -> String {
    if timeout.subsec_millis() == 0 {
        format!("{} s", timeout.as_secs())
    } else {
        format!("{:.1} s", timeout.as_secs_f32())
    }
}

/// Whether a lookup that found nothing leaves a line in the process log. The daemon switches this
/// on: it is the process whose environment differs from a Terminal window's, and the phone only
/// shows the one-line reason.
static LOG_LOOKUP_MISSES: AtomicBool = AtomicBool::new(false);

pub fn log_lookup_misses(enabled: bool) {
    LOG_LOOKUP_MISSES.store(enabled, Ordering::Relaxed);
}

/// One line per lookup that did not find the Agent: what the shell said, how long it took, and
/// the PATH the login shell ended up with next to the PATH this process inherited. Lookups are
/// cached, so this stays at a few lines per minute at most.
#[cfg(unix)]
fn note_lookup_miss(
    name: &str,
    shell: &str,
    lookup: &Lookup,
    login_path: &str,
    elapsed: Option<Duration>,
) {
    if !LOG_LOOKUP_MISSES.load(Ordering::Relaxed) {
        return;
    }
    let outcome = match lookup {
        Lookup::Found(_) => return,
        Lookup::NotFound { detail: None } => "not found".to_string(),
        Lookup::NotFound {
            detail: Some(detail),
        } => format!("not found ({detail})"),
        Lookup::Failed(reason) => format!("lookup did not complete ({reason})"),
    };
    let took = elapsed.map_or_else(
        || "-".to_string(),
        |elapsed| elapsed.as_millis().to_string(),
    );
    let inherited = std::env::var("PATH").unwrap_or_default();
    eprintln!(
        "[agent-lookup] {name}: {outcome}; shell={shell}; took={took}ms; login-shell PATH={login_path}; inherited PATH={inherited}"
    );
}

#[cfg(windows)]
pub(crate) fn resolve_windows_terminal() -> Option<String> {
    // Microsoft Store execution aliases are zero-byte reparse points. Rust canonicalization can
    // reject them even though CreateProcess resolves them correctly, so prefer the fixed per-user
    // WindowsApps alias instead of treating it like a regular Agent executable.
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let alias = local_app_data
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");
        if fs::symlink_metadata(&alias).is_ok() {
            return Some(alias.to_string_lossy().to_string());
        }
    }
    resolve_windows_executable("wt.exe")
}

#[cfg(windows)]
pub(crate) fn resolve_windows_shell() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let pwsh = launch_command::windows_host_on_path("pwsh.exe", &path);
    let system_root = std::env::var_os("SystemRoot").map(PathBuf::from);
    let comspec = std::env::var_os("ComSpec").map(PathBuf::from);
    select_windows_directory_shell_in(pwsh.as_deref(), system_root.as_deref(), comspec.as_deref())
        .or_else(|| launch_command::windows_host_on_path("powershell.exe", &path))
        .or_else(|| launch_command::windows_host_on_path("cmd.exe", &path))
}

#[cfg(windows)]
fn resolve_windows_cmd() -> Option<PathBuf> {
    let system_root = std::env::var_os("SystemRoot").map(PathBuf::from);
    let comspec = std::env::var_os("ComSpec").map(PathBuf::from);
    select_windows_cmd_in(system_root.as_deref(), comspec.as_deref()).or_else(|| {
        launch_command::windows_host_on_path(
            "cmd.exe",
            &std::env::var_os("PATH").unwrap_or_default(),
        )
    })
}

/// Prefer PowerShell 7 (`pwsh.exe`), then built-in Windows PowerShell 5.1, then `cmd.exe`.
#[cfg_attr(not(windows), allow(dead_code))]
fn select_windows_directory_shell_in(
    pwsh: Option<&Path>,
    system_root: Option<&Path>,
    comspec: Option<&Path>,
) -> Option<PathBuf> {
    launch_command::select_windows_powershell_in(pwsh, system_root)
        .or_else(|| select_windows_cmd_in(system_root, comspec))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn select_windows_cmd_in(system_root: Option<&Path>, comspec: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = comspec.filter(|path| is_windows_launchable(path)) {
        return Some(path.to_path_buf());
    }
    if let Some(root) = system_root {
        let cmd = root.join("System32").join("cmd.exe");
        if is_windows_launchable(&cmd) {
            return Some(cmd);
        }
    }
    None
}

/// Quote an executable and argument vector for Win32 `CreateProcessW` following
/// `CommandLineToArgvW` rules. Rejects NULs everywhere and quotes in the executable path.
#[cfg_attr(not(windows), allow(dead_code))]
fn encode_windows_command_line(executable: &str, args: &[&str]) -> Result<String> {
    if executable.is_empty() || executable.contains('\0') || executable.contains('"') {
        return Err(anyhow!("invalid Windows executable path"));
    }
    let mut line = String::with_capacity(executable.len() + 2);
    line.push('"');
    line.push_str(executable);
    line.push('"');
    for &arg in args {
        if arg.contains('\0') {
            return Err(anyhow!("Windows command argument cannot contain NUL"));
        }
        line.push(' ');
        append_windows_arg(&mut line, arg);
    }
    Ok(line)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn append_windows_arg(out: &mut String, arg: &str) {
    let needs_quotes = arg.is_empty() || arg.chars().any(|c| matches!(c, ' ' | '\t' | '"'));
    if !needs_quotes {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..backslashes * 2 + 1 {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..backslashes * 2 {
        out.push('\\');
    }
    out.push('"');
}

/// Launch a Windows console process in a fresh visible console window with handle inheritance
/// disabled (`bInheritHandles = FALSE`, `STARTF_USESTDHANDLES` unset) so the child always receives
/// its own live `CONIN$`/`CONOUT$` TTY even when started from a redirected background daemon.
#[cfg(windows)]
pub(crate) fn spawn_windows_console(
    executable: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    title: Option<&str>,
    scrub_external_env: bool,
) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_NEW_CONSOLE, CREATE_NEW_PROCESS_GROUP, CREATE_UNICODE_ENVIRONMENT,
        PROCESS_INFORMATION, STARTUPINFOW,
    };

    let simplified_exe = dunce::simplified(executable);
    let exe_str = simplified_exe.to_string_lossy();
    let command_line_str = encode_windows_command_line(&exe_str, args)?;
    let mut application: Vec<u16> = simplified_exe.as_os_str().encode_wide().collect();
    application.push(0);
    let mut command_line: Vec<u16> = command_line_str.encode_utf16().collect();
    command_line.push(0);
    let cwd_wide = cwd.map(|dir| {
        let mut wide: Vec<u16> = dunce::simplified(dir).as_os_str().encode_wide().collect();
        wide.push(0);
        wide
    });
    let mut title_wide = title.map(|text| {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        wide
    });
    let environment = if scrub_external_env {
        Some(windows_scrubbed_environment()?)
    } else {
        None
    };

    let mut startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    if let Some(title) = title_wide.as_mut() {
        startup.lpTitle = title.as_mut_ptr();
    }
    let creation_flags = CREATE_NEW_CONSOLE
        | CREATE_NEW_PROCESS_GROUP
        | if environment.is_some() {
            CREATE_UNICODE_ENVIRONMENT
        } else {
            0
        };
    let mut process = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            creation_flags,
            environment
                .as_ref()
                .map_or(std::ptr::null(), |block| block.as_ptr().cast()),
            cwd_wide
                .as_ref()
                .map_or(std::ptr::null(), |dir| dir.as_ptr()),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn build_windows_scrubbed_environment<'a>(entries: impl Iterator<Item = &'a [u16]>) -> Vec<u16> {
    let mut result = Vec::new();
    for entry in entries {
        let name_end = entry
            .iter()
            .position(|ch| *ch == b'=' as u16)
            .unwrap_or(entry.len());
        let name = String::from_utf16_lossy(&entry[..name_end]);
        let drop_var = name.eq_ignore_ascii_case(crate::development::routing::TARGET_ENV)
            || name.eq_ignore_ascii_case(crate::executable::INTERNAL_LAUNCH_ENTRY_ENV)
            || crate::development::client_environment_key(&name);
        if !drop_var {
            result.extend_from_slice(entry);
            result.push(0);
        }
    }
    result.push(0);
    if result.len() == 1 {
        result.push(0);
    }
    result
}

#[cfg(windows)]
fn windows_scrubbed_environment() -> std::io::Result<Vec<u16>> {
    use windows_sys::Win32::System::Environment::{
        FreeEnvironmentStringsW, GetEnvironmentStringsW,
    };
    unsafe {
        let block = GetEnvironmentStringsW();
        if block.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut entries = Vec::new();
        let mut pointer = block;
        while *pointer != 0 {
            let mut length = 0;
            while *pointer.add(length) != 0 {
                length += 1;
            }
            entries.push(std::slice::from_raw_parts(pointer, length));
            pointer = pointer.add(length + 1);
        }
        let result = build_windows_scrubbed_environment(entries.into_iter());
        FreeEnvironmentStringsW(block);
        Ok(result)
    }
}

#[cfg(windows)]
fn resolve_windows_executable(name: &str) -> Option<String> {
    if let Some(found) = launch_command::where_windows_executable(name) {
        return Some(found.to_string_lossy().into_owned());
    }
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    windows_known_executable_in(name, local_app_data.as_deref())
        .and_then(|path| fs::canonicalize(path).ok())
        .filter(|path| is_windows_launchable(path))
        .map(|path| path.to_string_lossy().to_string())
}

/// Official Windows installer fallback when `PATH` has not been refreshed yet (for example right
/// after `antigravity.google/cli/install.ps1` without restarting the daemon).
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_known_executable_in(name: &str, local_app_data: Option<&Path>) -> Option<PathBuf> {
    if name == "agy" {
        let candidate = local_app_data?.join("agy").join("bin").join("agy.exe");
        if is_windows_launchable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn target(kind: AgentKind) -> AgentTarget {
    match kind {
        AgentKind::Claude => AgentTarget::ClaudeCode,
        AgentKind::Codex => AgentTarget::Codex,
        AgentKind::Cursor => AgentTarget::Cursor,
        AgentKind::Grok => AgentTarget::Grok,
        AgentKind::Pi => AgentTarget::Pi,
        AgentKind::Antigravity => AgentTarget::Antigravity,
        AgentKind::Dsh => AgentTarget::Dsh,
    }
}

fn command_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Cursor => "cursor-agent",
        AgentKind::Grok => "grok",
        AgentKind::Pi => "pi",
        AgentKind::Antigravity => "agy",
        AgentKind::Dsh => "dsh",
    }
}

pub(crate) fn yolo_flag(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "--dangerously-skip-permissions",
        AgentKind::Codex => "--dangerously-bypass-approvals-and-sandbox",
        AgentKind::Cursor => "--yolo",
        AgentKind::Grok => "--always-approve",
        AgentKind::Antigravity => "--dangerously-skip-permissions",
        // No flag: Pi has no permission prompts, and `dsh web` takes the choice per session.
        AgentKind::Pi | AgentKind::Dsh => "",
    }
}

fn select_cursor_yolo_flag_from_help(help_text: Option<&str>) -> &'static str {
    match help_text {
        Some(text) if text.contains("--always-approve") && !text.contains("--yolo") => {
            "--always-approve"
        }
        _ => "--yolo",
    }
}

/// Cursor 3.33+ (`grokBuildBrand`) may symlink `cursor-agent` to `Grok Build TUI` (`agent-host`),
/// whose auto-approve flag is `--always-approve` rather than `--yolo`. Cache the `--help` probe
/// per executable path so repeated launches do not re-probe.
fn cursor_effective_yolo_flag(record: &LaunchRecord) -> &'static str {
    if record.custom_launch {
        return catalog_executable(AgentKind::Cursor)
            .as_deref()
            .filter(|path| !crate::path_identity::equivalent(path, &record.executable))
            .map(cursor_yolo_flag_for)
            .unwrap_or("--yolo");
    }
    if active_custom_executable(AgentKind::Cursor, false)
        .is_some_and(|path| crate::path_identity::equivalent(&path, &record.executable))
    {
        return "--yolo";
    }
    cursor_yolo_flag_for(&record.executable)
}

fn cursor_yolo_flag_for(executable: &str) -> &'static str {
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(&cached) = cache.lock().unwrap().get(executable) {
        return cached;
    }
    let help =
        probe_direct(executable, &["--help"]).or_else(|| probe_help(executable, &["--help"]));
    let flag = select_cursor_yolo_flag_from_help(help.as_deref());
    cache.lock().unwrap().insert(executable.to_string(), flag);
    flag
}

/// `<executable> --version` parsed as `major.minor[.patch]` (Pi prints `pi 0.82.0`, Codex
/// `codex-cli 0.163.0`).
fn detect_version(executable: &str) -> Option<(u64, u64, u64)> {
    let output = probe_help(executable, &["--version"])?;
    parse_pi_version(&output)
}

fn parse_pi_version(output: &str) -> Option<(u64, u64, u64)> {
    output
        .split(|ch: char| !(ch.is_ascii_digit() || ch == '.'))
        .filter(|part| !part.is_empty())
        .find_map(|part| {
            let mut numbers = part.split('.').map(str::parse::<u64>);
            let major = numbers.next()?.ok()?;
            let minor = numbers.next()?.ok()?;
            let patch = numbers.next().transpose().ok()?.unwrap_or(0);
            Some((major, minor, patch))
        })
}

fn pi_version_supported(version: (u64, u64, u64)) -> bool {
    version >= PI_MINIMUM
}

fn record_path(token: &str) -> PathBuf {
    paths::agent_launch_dir().join(format!("{token}.json"))
}

fn validate_token(token: &str) -> Result<()> {
    uuid::Uuid::parse_str(token).context("invalid launch token")?;
    Ok(())
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(unix)]
pub(crate) fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file() && fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

pub(super) fn is_windows_launchable(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "exe" | "com" | "cmd" | "bat"
                )
            })
}

#[cfg(windows)]
pub(crate) fn is_executable(path: &Path) -> bool {
    is_windows_launchable(path)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(all(test, unix))]
mod listing_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn registry_probes_fork_support_once_per_family_and_list() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "registry_probes_fork_support_once_per_family_and_list",
            );
        }
        let home = testutil::throwaway_home();
        let agents = crate::agents::registry::AgentRegistry::new();
        for n in 0..17 {
            for kind in [AgentKind::Codex, AgentKind::Claude, AgentKind::Antigravity] {
                let id = format!("{}-{n}", kind.as_str());
                agents.upsert_working(kind, &id, None, Some(home.to_string_lossy().into_owned()));
            }
        }
        with_no_agent_installed(|| {
            let phone = agents.snapshot_without_forks();
            assert_eq!(phone.as_array().unwrap().len(), 51);
            assert!(phone[0].get("forkReady").is_none());
            assert_eq!(FORK_CHECKS.get(), 0);
            assert_eq!(agents.snapshot()[0]["forkReady"], false);
            assert_eq!(FORK_CHECKS.get(), 2);
            assert_eq!(agents.tray_agent_entries().len(), 51);
            assert_eq!(FORK_CHECKS.get(), 4);
        });
    }

    #[test]
    fn codex_new_tasks_keep_option_like_and_multiline_text_as_one_argument() {
        for prompt in [
            "ordinary task",
            "-x",
            "--help",
            "--bad-option\nquotes ' \" $HOME $(touch /tmp/never) `echo test`",
        ] {
            assert_eq!(
                agent_args(
                    AgentKind::Codex,
                    LaunchPermission::AgentDefault,
                    &LaunchMode::New,
                    &ModelChoice::default(),
                    prompt
                ),
                vec!["--", prompt]
            );
            assert_eq!(
                agent_args(
                    AgentKind::Codex,
                    LaunchPermission::Yolo,
                    &LaunchMode::New,
                    &ModelChoice::default(),
                    prompt
                ),
                vec!["--dangerously-bypass-approvals-and-sandbox", "--", prompt]
            );
            assert_eq!(
                agent_args(
                    AgentKind::Claude,
                    LaunchPermission::AgentDefault,
                    &LaunchMode::New,
                    &ModelChoice::default(),
                    prompt
                ),
                vec![prompt]
            );
        }
    }

    fn choice(model: Option<&str>, effort: Option<&str>) -> ModelChoice {
        ModelChoice::new(model.map(str::to_string), effort.map(str::to_string))
    }

    #[test]
    fn a_default_choice_leaves_every_agent_argv_as_it_was() {
        let prompt = "task";
        let default = ModelChoice::default();
        let argv =
            |kind, permission| agent_args(kind, permission, &LaunchMode::New, &default, prompt);
        for kind in AgentKind::ALL {
            let plain = match kind {
                AgentKind::Codex | AgentKind::Pi => vec!["--", prompt],
                // The prompt is the value of the flag that runs it and keeps the session open.
                AgentKind::Antigravity => vec!["-i", prompt],
                // `dsh web` takes neither the prompt nor a flag: the task is created on the host
                // once it is up.
                AgentKind::Dsh => vec!["web"],
                _ => vec![prompt],
            };
            assert_eq!(
                argv(kind, LaunchPermission::AgentDefault),
                plain,
                "{kind:?}"
            );
            if kind == AgentKind::Dsh {
                // The permission is part of the task the host creates, not of the command line.
                assert_eq!(argv(kind, LaunchPermission::Yolo), plain, "{kind:?}");
            } else if kind != AgentKind::Pi {
                let mut yolo = vec![yolo_flag(kind)];
                yolo.extend(plain);
                assert_eq!(argv(kind, LaunchPermission::Yolo), yolo, "{kind:?}");
            }
        }
    }

    #[test]
    fn model_and_effort_become_fixed_flags_ahead_of_the_prompt() {
        let prompt = "--model\nnot a flag $(touch /tmp/never)";
        let new = |kind, permission, choice: &ModelChoice| {
            agent_args(kind, permission, &LaunchMode::New, choice, prompt)
        };
        let both = choice(Some("model-a"), Some("high"));

        assert_eq!(
            new(AgentKind::Claude, LaunchPermission::AgentDefault, &both),
            vec!["--model", "model-a", "--effort", "high", prompt]
        );
        assert_eq!(
            new(AgentKind::Codex, LaunchPermission::AgentDefault, &both),
            vec![
                "--model",
                "model-a",
                "-c",
                "model_reasoning_effort=\"high\"",
                "--",
                prompt
            ]
        );
        assert_eq!(
            new(AgentKind::Grok, LaunchPermission::AgentDefault, &both),
            vec!["--model", "model-a", "--reasoning-effort", "high", prompt]
        );
        assert_eq!(
            new(AgentKind::Pi, LaunchPermission::AgentDefault, &both),
            vec!["--model", "model-a", "--thinking", "high", "--", prompt]
        );
        // Cursor has no effort switch: only the model id is passed.
        assert_eq!(
            new(
                AgentKind::Cursor,
                LaunchPermission::AgentDefault,
                &choice(Some("model-a"), None)
            ),
            vec!["--model", "model-a", prompt]
        );

        // Either half on its own, and after the permission flag.
        assert_eq!(
            new(
                AgentKind::Claude,
                LaunchPermission::AgentDefault,
                &choice(Some("opus"), None)
            ),
            vec!["--model", "opus", prompt]
        );
        assert_eq!(
            new(
                AgentKind::Claude,
                LaunchPermission::AgentDefault,
                &choice(None, Some("max"))
            ),
            vec!["--effort", "max", prompt]
        );
        assert_eq!(
            new(AgentKind::Codex, LaunchPermission::Yolo, &both),
            vec![
                "--dangerously-bypass-approvals-and-sandbox",
                "--model",
                "model-a",
                "-c",
                "model_reasoning_effort=\"high\"",
                "--",
                prompt
            ]
        );
        assert_eq!(
            new(AgentKind::Grok, LaunchPermission::Yolo, &both),
            vec![
                "--always-approve",
                "--model",
                "model-a",
                "--reasoning-effort",
                "high",
                prompt
            ]
        );
    }

    #[test]
    fn pi_approval_like_prompt_stays_after_the_option_delimiter() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = stub_record(dir.path(), AgentKind::Pi, &ModelChoice::default());
        record.task = "--approve".into();
        assert!(!record.approve_workspace);
        for mode in [
            LaunchMode::New,
            LaunchMode::Fork {
                source_session_id: "source-123".into(),
            },
        ] {
            record.launch_mode = mode;
            let command = assemble_command(&record, None, None).unwrap();
            let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
            assert!(args.ends_with(&["--", "--approve"]));
            assert!(!args[..args.len() - 2].contains(&"--approve"));
        }
    }

    #[test]
    fn workspace_approval_is_bound_to_the_payload_and_only_passed_to_pi() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = stub_record(
            dir.path(),
            AgentKind::Pi,
            &choice(Some("model-a"), Some("high")),
        );
        let argv = |record: &LaunchRecord| {
            assemble_command(record, None, None)
                .unwrap()
                .get_args()
                .map(|arg| arg.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert!(!record.approve_workspace);
        let old = serde_json::to_value(&record).unwrap();
        assert!(old.get("approveWorkspace").is_none());
        let legacy: LaunchRecord = serde_json::from_value(old).unwrap();
        assert!(!legacy.approve_workspace);
        assert_eq!(legacy.payload_sha256(), record.payload_sha256);
        assert_eq!(record.payload_sha256(), record.payload_sha256);
        assert_eq!(
            argv(&record),
            [
                "--model",
                "model-a",
                "--thinking",
                "high",
                "--",
                "write a haiku"
            ]
        );
        record.approve_workspace = true;
        assert!(record.requires_v2());
        assert_ne!(record.payload_sha256(), record.payload_sha256);
        assert!(validate_claim(&record, &record.id).is_err());
        assert_eq!(
            argv(&record),
            [
                "--approve",
                "--model",
                "model-a",
                "--thinking",
                "high",
                "--",
                "write a haiku"
            ]
        );
        for kind in AgentKind::ALL {
            if kind != AgentKind::Pi {
                record.kind = kind;
                assert!(!argv(&record).iter().any(|arg| arg == "--approve"));
            }
        }
        record.kind = AgentKind::Pi;
        record.launch_mode = LaunchMode::Fork {
            source_session_id: "source-123".into(),
        };
        assert_eq!(
            argv(&record),
            ["--approve", "--fork", "source-123", "--", "write a haiku"]
        );
        record.launch_mode = LaunchMode::Test;
        assert!(argv(&record).is_empty());
        let approved = record.payload_sha256();
        record.approve_workspace = false;
        assert_ne!(record.payload_sha256(), approved);
    }

    #[test]
    fn a_fork_never_takes_a_model_flag() {
        let fork = LaunchMode::Fork {
            source_session_id: "source-123".into(),
        };
        // Creation refuses the combination; the argv builder ignores a choice in this mode too.
        assert_eq!(
            agent_args(
                AgentKind::Claude,
                LaunchPermission::AgentDefault,
                &fork,
                &choice(Some("model-a"), Some("high")),
                "go"
            ),
            agent_args(
                AgentKind::Claude,
                LaunchPermission::AgentDefault,
                &fork,
                &ModelChoice::default(),
                "go"
            )
        );
    }

    #[test]
    fn every_family_can_start_a_task_but_antigravity_cannot_fork() {
        for kind in AgentKind::ALL {
            assert!(launch_supported(kind), "{kind:?}");
        }
        // Phone and IM pickers probe, offer and explain every family that can launch.
        let launchable = launchable_kinds();
        assert!(launchable.contains(&AgentKind::Antigravity));
        assert_eq!(launchable.len(), AgentKind::ALL.len());
        // Starting a task does not make a fork possible, on either route.
        let fork = fork_readiness_for(AgentKind::Antigravity, None);
        assert_eq!(
            select_cursor_yolo_flag_from_help(Some("Options:\n  --yolo  Auto approve")),
            "--yolo"
        );
        assert_eq!(
            select_cursor_yolo_flag_from_help(Some(
                "Grok Build TUI\nOptions:\n  --always-approve  Auto-approve all tool executions"
            )),
            "--always-approve"
        );
        assert_eq!(select_cursor_yolo_flag_from_help(None), "--yolo");
        assert!(!fork.ready);
        assert!(fork
            .diagnostics
            .iter()
            .any(|line| line.contains("no native session fork")));
    }

    #[test]
    fn yolo_flags_are_fixed() {
        assert_eq!(
            yolo_flag(AgentKind::Claude),
            "--dangerously-skip-permissions"
        );
        assert_eq!(
            yolo_flag(AgentKind::Codex),
            "--dangerously-bypass-approvals-and-sandbox"
        );
        assert_eq!(yolo_flag(AgentKind::Cursor), "--yolo");
        assert_eq!(yolo_flag(AgentKind::Grok), "--always-approve");
        assert_eq!(
            yolo_flag(AgentKind::Antigravity),
            "--dangerously-skip-permissions"
        );
        assert_eq!(yolo_flag(AgentKind::Pi), "");
    }

    #[test]
    fn an_antigravity_task_is_the_value_of_dash_i_and_one_argv() {
        let prompt = "-$(touch /tmp/never)\nsecond line";
        let default = ModelChoice::default();
        assert_eq!(
            agent_args(
                AgentKind::Antigravity,
                LaunchPermission::AgentDefault,
                &LaunchMode::New,
                &default,
                prompt
            ),
            vec!["-i", prompt]
        );
        // YOLO and a model come before `-i`, so the prompt stays last.
        let model = ModelChoice {
            model: Some("gemini-3.8-flash-low".into()),
            ..ModelChoice::default()
        };
        assert_eq!(
            agent_args(
                AgentKind::Antigravity,
                LaunchPermission::Yolo,
                &LaunchMode::New,
                &model,
                prompt
            ),
            vec![
                "--dangerously-skip-permissions",
                "--model",
                "gemini-3.8-flash-low",
                "-i",
                prompt
            ]
        );
        // A fork is refused at creation; the helper stays closed too.
        assert!(agent_args(
            AgentKind::Antigravity,
            LaunchPermission::AgentDefault,
            &LaunchMode::Fork {
                source_session_id: "s".into()
            },
            &default,
            prompt
        )
        .is_empty());
    }

    #[test]
    fn windows_known_executable_finds_the_official_agy_installer_location() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(windows_known_executable_in("agy", Some(dir.path())), None);
        assert_eq!(
            windows_known_executable_in("claude", Some(dir.path())),
            None
        );
        let agy = dir.path().join("agy").join("bin").join("agy.exe");
        fs::create_dir_all(agy.parent().unwrap()).unwrap();
        fs::write(&agy, b"").unwrap();
        assert_eq!(
            windows_known_executable_in("agy", Some(dir.path())),
            Some(agy)
        );
        assert_eq!(windows_known_executable_in("agy", None), None);
    }

    #[test]
    fn windows_command_line_encoding_follows_argv_quoting_rules() {
        assert_eq!(
            encode_windows_command_line(
                r"C:\Program Files\AskHuman\AskHuman.exe",
                &["__agent-launch", "abc-123", "--console-host"],
            )
            .unwrap(),
            r#""C:\Program Files\AskHuman\AskHuman.exe" __agent-launch abc-123 --console-host"#
        );
        assert_eq!(
            encode_windows_command_line(
                r"C:\Windows\System32\cmd.exe",
                &["", "two words", r#"a"b"#, r#"c\"d"#, r"C:\path with space\"],
            )
            .unwrap(),
            r#""C:\Windows\System32\cmd.exe" "" "two words" "a\"b" "c\\\"d" "C:\path with space\\""#
        );
        assert!(encode_windows_command_line("", &[]).is_err());
        assert!(encode_windows_command_line(r#"C:\bad"path.exe"#, &[]).is_err());
        assert!(encode_windows_command_line("C:\\bad\0.exe", &[]).is_err());
        assert!(encode_windows_command_line(r"C:\ok.exe", &["bad\0arg"]).is_err());
    }

    #[test]
    fn windows_directory_shell_prefers_pwsh_then_powershell_then_cmd() {
        let dir = tempfile::tempdir().unwrap();
        let system_root = dir.path().join("Windows");
        let cmd = system_root.join("System32").join("cmd.exe");
        let custom_cmd = dir.path().join("custom-cmd.exe");
        let powershell = system_root
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let pwsh = dir.path().join("pwsh").join("pwsh.exe");
        let non_launchable = dir.path().join("pwsh.txt");
        fs::write(&non_launchable, b"").unwrap();

        assert_eq!(
            select_windows_directory_shell_in(
                Some(&non_launchable),
                Some(&system_root),
                Some(&custom_cmd),
            ),
            None
        );

        fs::create_dir_all(cmd.parent().unwrap()).unwrap();
        fs::write(&cmd, b"").unwrap();
        assert_eq!(
            select_windows_directory_shell_in(None, Some(&system_root), None),
            Some(cmd.clone())
        );
        assert_eq!(
            select_windows_cmd_in(Some(&system_root), None),
            Some(cmd.clone())
        );

        fs::write(&custom_cmd, b"").unwrap();
        assert_eq!(
            select_windows_directory_shell_in(None, Some(&system_root), Some(&custom_cmd)),
            Some(custom_cmd.clone())
        );
        assert_eq!(
            select_windows_cmd_in(Some(&system_root), Some(&custom_cmd)),
            Some(custom_cmd.clone())
        );

        fs::create_dir_all(powershell.parent().unwrap()).unwrap();
        fs::write(&powershell, b"").unwrap();
        assert_eq!(
            select_windows_directory_shell_in(None, Some(&system_root), Some(&custom_cmd)),
            Some(powershell.clone())
        );

        fs::create_dir_all(pwsh.parent().unwrap()).unwrap();
        fs::write(&pwsh, b"").unwrap();
        assert_eq!(
            select_windows_directory_shell_in(Some(&pwsh), Some(&system_root), Some(&custom_cmd)),
            Some(pwsh)
        );
    }

    #[test]
    fn windows_scrubbed_environment_drops_internal_vars_and_keeps_drive_entries() {
        let raw = [
            r"=C:=C:\Users\me".to_string(),
            r"PATH=C:\Windows\System32".to_string(),
            format!(
                "{}={}",
                crate::development::routing::TARGET_ENV.to_ascii_lowercase(),
                "secret-target"
            ),
            format!("{}=1", crate::executable::INTERNAL_LAUNCH_ENTRY_ENV),
            format!("{}=dev", crate::development::session::PROFILE_ENV),
            "USERPROFILE=C:\\Users\\me".to_string(),
        ];
        let wide: Vec<Vec<u16>> = raw
            .iter()
            .map(|entry| entry.encode_utf16().collect())
            .collect();
        let block = build_windows_scrubbed_environment(wide.iter().map(Vec::as_slice));
        assert!(block.ends_with(&[0, 0]));
        let decoded: Vec<String> = block[..block.len() - 2]
            .split(|ch| *ch == 0)
            .map(String::from_utf16_lossy)
            .collect();
        assert_eq!(
            decoded,
            vec![
                r"=C:=C:\Users\me",
                r"PATH=C:\Windows\System32",
                r"USERPROFILE=C:\Users\me",
            ]
        );
        assert_eq!(
            build_windows_scrubbed_environment(std::iter::empty()),
            vec![0, 0]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_console_fallback_spawns_isolated_console_with_cwd_and_tty() {
        let dir = tempfile::tempdir().unwrap();
        let work_dir = dir.path().join("space dir");
        fs::create_dir_all(&work_dir).unwrap();
        let script = work_dir.join("check.cmd");
        let result_file = work_dir.join("result.txt");
        fs::write(
            &script,
            "@echo off\r\n> result.tmp echo CD=%CD%\r\nmode con >nul 2>&1\r\nif errorlevel 1 (>> result.tmp echo TTY=0) else (>> result.tmp echo TTY=1)\r\nmove /y result.tmp result.txt >nul\r\n",
        )
        .unwrap();

        let cmd = resolve_windows_cmd().expect("cmd.exe must exist on Windows");
        spawn_windows_console(
            &cmd,
            &["/d", "/c", "check.cmd"],
            Some(&work_dir),
            Some("AskHuman Console Test"),
            true,
        )
        .expect("spawn_windows_console should launch cmd.exe");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let content = loop {
            if let Ok(text) = fs::read_to_string(&result_file) {
                break text;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for console child to write {}",
                result_file.display()
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let expected_cwd = fs::canonicalize(&work_dir).unwrap();
        let raw_cwd = content
            .lines()
            .find_map(|line| line.strip_prefix("CD="))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| panic!("missing CD= line in console child output: {content:?}"));
        let observed_cwd = fs::canonicalize(raw_cwd).unwrap_or_else(|error| {
            panic!("failed to canonicalize observed cwd {raw_cwd:?}: {error} (raw: {content:?})")
        });
        assert_eq!(
            observed_cwd,
            expected_cwd,
            "expected cwd {}, got {} (raw: {content:?})",
            expected_cwd.display(),
            observed_cwd.display()
        );
        assert!(
            content.lines().any(|line| line.trim() == "TTY=1"),
            "expected live console TTY in child, got: {content:?}"
        );
    }

    #[test]
    fn every_family_but_pi_offers_the_permission_choice() {
        for kind in AgentKind::ALL {
            assert_eq!(permission_choice(kind), kind != AgentKind::Pi, "{kind:?}");
        }
    }

    #[test]
    fn fork_arguments_are_fixed_and_keep_prompt_as_one_argv() {
        let prompt = "-$(touch /tmp/never)\nsecond line";
        let fork = LaunchMode::Fork {
            source_session_id: "source-123".into(),
        };
        let default = ModelChoice::default();
        assert_eq!(
            agent_args(
                AgentKind::Claude,
                LaunchPermission::AgentDefault,
                &fork,
                &default,
                prompt
            ),
            vec!["--resume", "source-123", "--fork-session", "--", prompt]
        );
        assert_eq!(
            agent_args(
                AgentKind::Codex,
                LaunchPermission::Yolo,
                &fork,
                &default,
                prompt
            ),
            vec![
                "fork",
                "--dangerously-bypass-approvals-and-sandbox",
                "--",
                "source-123",
                prompt,
            ]
        );
        assert_eq!(
            agent_args(
                AgentKind::Grok,
                LaunchPermission::Yolo,
                &fork,
                &default,
                prompt
            ),
            vec![
                "--always-approve",
                "--resume",
                "source-123",
                "--fork-session",
                "--",
                prompt,
            ]
        );
        assert!(agent_args(
            AgentKind::Cursor,
            LaunchPermission::AgentDefault,
            &fork,
            &default,
            prompt
        )
        .is_empty());
        assert_eq!(
            agent_args(
                AgentKind::Pi,
                LaunchPermission::AgentDefault,
                &fork,
                &default,
                prompt
            ),
            vec!["--fork", "source-123", "--", prompt]
        );
    }

    #[test]
    fn pi_version_gate_accepts_082_and_newer() {
        assert_eq!(parse_pi_version("pi 0.82.0"), Some((0, 82, 0)));
        assert_eq!(parse_pi_version("v1.3.4\n"), Some((1, 3, 4)));
        assert_eq!(parse_pi_version("pi version 0.81"), Some((0, 81, 0)));
        assert!(pi_version_supported((0, 82, 0)));
        assert!(pi_version_supported((0, 83, 0)));
        assert!(!pi_version_supported((0, 81, 99)));
        assert_eq!(parse_pi_version("unknown"), None);
    }

    #[test]
    fn binary_probe_cache_reuses_until_force() {
        with_binary_probe_test_state(|| {
            participate_in_binary_probe_test();
            set_binary_probe_test_override(BinaryProbe {
                lookup: Lookup::Found("/tmp/pi-test".into()),
                pi_version: Some((0, 82, 0)),
                codex_version: None,
            });
            let first = native_binary_probe(AgentKind::Pi, false);
            let second = native_binary_probe(AgentKind::Pi, false);
            assert_eq!(first, second);
            assert_eq!(binary_probe_test_count(), 1);
            let _forced = native_binary_probe(AgentKind::Pi, true);
            assert_eq!(binary_probe_test_count(), 2);
        });
    }

    #[test]
    fn binary_probe_single_flight_shares_one_uncached_call() {
        with_binary_probe_test_state(|| {
            set_binary_probe_test_override(BinaryProbe {
                lookup: Lookup::Found("/tmp/grok-test".into()),
                pi_version: None,
                codex_version: None,
            });
            std::thread::scope(|scope| {
                let first = scope.spawn(|| {
                    participate_in_binary_probe_test();
                    native_binary_probe(AgentKind::Grok, false)
                });
                let second = scope.spawn(|| {
                    participate_in_binary_probe_test();
                    native_binary_probe(AgentKind::Grok, false)
                });
                first.join().unwrap();
                second.join().unwrap();
            });
            assert_eq!(binary_probe_test_count(), 1);
        });
    }

    fn probe(lookup: Lookup) -> BinaryProbe {
        BinaryProbe {
            lookup,
            pi_version: None,
            codex_version: None,
        }
    }

    #[test]
    fn only_unsettled_answers_are_asked_again_soon() {
        let found = probe(Lookup::Found("/x/claude".into()));
        assert_eq!(probe_ttl(AgentKind::Claude, &found), PROBE_CACHE_TTL);
        assert_eq!(
            probe_ttl(AgentKind::Claude, &probe(Lookup::not_found())),
            PROBE_CACHE_TTL
        );
        assert_eq!(
            probe_ttl(AgentKind::Claude, &probe(Lookup::Failed("late".into()))),
            INCOMPLETE_PROBE_TTL
        );
        // Pi is only usable with a readable version, so "found, version unknown" is unsettled too.
        assert_eq!(probe_ttl(AgentKind::Pi, &found), INCOMPLETE_PROBE_TTL);
        let pi = BinaryProbe {
            pi_version: Some((0, 82, 0)),
            ..found
        };
        assert_eq!(probe_ttl(AgentKind::Pi, &pi), PROBE_CACHE_TTL);
    }

    #[test]
    fn diagnostics_say_what_the_lookup_actually_found_out() {
        let label = AgentKind::Claude.label();
        assert_eq!(
            binary_diagnostic(AgentKind::Claude, &Lookup::not_found(), None),
            Some(format!("{label} CLI was not found in the login shell"))
        );
        assert_eq!(
            binary_diagnostic(
                AgentKind::Claude,
                &Lookup::NotFound {
                    detail: Some("the login shell resolves it to a shell alias".into())
                },
                None
            ),
            Some(format!(
                "{label} CLI was not found in the login shell (the login shell resolves it to a shell alias)"
            ))
        );
        // A lookup that never finished must not claim the CLI is missing.
        assert_eq!(
            binary_diagnostic(
                AgentKind::Claude,
                &Lookup::Failed("the login shell (zsh) did not answer within 6 s".into()),
                None
            ),
            Some(format!(
                "{label} CLI lookup did not complete: the login shell (zsh) did not answer within 6 s"
            ))
        );
        let found = Lookup::Found("/x/claude".into());
        assert_eq!(binary_diagnostic(AgentKind::Claude, &found, None), None);
        let pi = Lookup::Found("/x/pi".into());
        assert_eq!(
            binary_diagnostic(AgentKind::Pi, &pi, Some((0, 82, 0))),
            None
        );
        assert!(binary_diagnostic(AgentKind::Pi, &pi, Some((0, 81, 0)))
            .is_some_and(|text| text.contains("0.81.0 is unsupported")));
        assert!(binary_diagnostic(AgentKind::Pi, &pi, None)
            .is_some_and(|text| text.contains("could not be detected")));
    }

    #[cfg(unix)]
    fn executable_file(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    #[cfg(unix)]
    fn an_incomplete_lookup_keeps_the_executable_found_earlier() {
        with_binary_probe_test_state(|| {
            participate_in_binary_probe_test();
            let dir = tempfile::tempdir().unwrap();
            let path = executable_file(dir.path(), "cursor-agent");
            let found = probe(Lookup::Found(path.to_string_lossy().to_string()));

            set_binary_probe_test_override(found.clone());
            assert_eq!(native_binary_probe(AgentKind::Cursor, true), found);

            // The shell is late next time: the CLI is evidently still installed.
            set_binary_probe_test_override(probe(Lookup::Failed("late".into())));
            assert_eq!(native_binary_probe(AgentKind::Cursor, true), found);

            // A shell that ran to completion and found nothing is the answer, and the earlier
            // path is forgotten with it.
            set_binary_probe_test_override(probe(Lookup::not_found()));
            assert_eq!(
                native_binary_probe(AgentKind::Cursor, true).lookup,
                Lookup::not_found()
            );
            set_binary_probe_test_override(probe(Lookup::Failed("late".into())));
            assert_eq!(
                native_binary_probe(AgentKind::Cursor, true).lookup,
                Lookup::Failed("late".into())
            );
        });
    }

    #[test]
    #[cfg(unix)]
    fn an_earlier_executable_that_is_gone_is_not_resurrected() {
        with_binary_probe_test_state(|| {
            participate_in_binary_probe_test();
            let dir = tempfile::tempdir().unwrap();
            let path = executable_file(dir.path(), "cursor-agent");

            set_binary_probe_test_override(probe(Lookup::Found(
                path.to_string_lossy().to_string(),
            )));
            native_binary_probe(AgentKind::Cursor, true);
            fs::remove_file(&path).unwrap();

            set_binary_probe_test_override(probe(Lookup::Failed("late".into())));
            assert_eq!(
                native_binary_probe(AgentKind::Cursor, true).lookup,
                Lookup::Failed("late".into())
            );
        });
    }

    #[test]
    fn a_version_probe_that_did_not_complete_keeps_the_version_read_earlier() {
        with_binary_probe_test_state(|| {
            participate_in_binary_probe_test();
            let with_version = BinaryProbe {
                pi_version: Some((0, 82, 0)),
                ..probe(Lookup::Found("/x/pi".into()))
            };
            set_binary_probe_test_override(with_version.clone());
            assert_eq!(native_binary_probe(AgentKind::Pi, true), with_version);

            // `pi --version` timed out this time, for the same executable.
            set_binary_probe_test_override(probe(Lookup::Found("/x/pi".into())));
            assert_eq!(native_binary_probe(AgentKind::Pi, true), with_version);

            // A different executable has not been read yet, so nothing is carried over.
            set_binary_probe_test_override(probe(Lookup::Found("/y/pi".into())));
            assert_eq!(native_binary_probe(AgentKind::Pi, true).pi_version, None);
        });
    }

    #[test]
    #[cfg(unix)]
    fn waits_are_described_in_seconds() {
        assert_eq!(describe_wait(Duration::from_secs(6)), "6 s");
        assert_eq!(describe_wait(Duration::from_millis(300)), "0.3 s");
        assert_eq!(describe_wait(Duration::from_millis(2500)), "2.5 s");
    }

    /// A stand-in for the login shell. The script only runs for `-lic`, so the warm-up exec below
    /// returns at once.
    #[cfg(unix)]
    fn fake_login_shell(dir: &Path, name: &str, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(
            &path,
            format!("#!/bin/sh\n[ \"$1\" = \"-lic\" ] || exit 0\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        // A fork in another test can briefly hold the write handle, which fails the first exec
        // with ETXTBSY. Get past that here rather than inside the code under test.
        for _ in 0..50 {
            let status = Command::new(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            match status {
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => break,
            }
        }
        path.to_string_lossy().to_string()
    }

    #[test]
    #[cfg(unix)]
    fn the_lookup_script_prints_the_path_and_the_command_it_found() {
        let dir = tempfile::tempdir().unwrap();
        let pi = executable_file(dir.path(), "pi");
        let search = format!("{}:/usr/bin:/bin", dir.path().display());
        // Every one of these that is installed: dash fails a missing `command -v` with 127 where
        // bash says 1, and a Linux runner's /bin/sh is dash while a Mac's is bash. (zsh is left
        // out: it reads ~/.zshenv even for `-c`, which can change the PATH the test compares.)
        let shells: Vec<&str> = ["/bin/sh", "/bin/bash", "/bin/dash"]
            .into_iter()
            .filter(|shell| Path::new(shell).exists())
            .collect();
        assert!(!shells.is_empty());

        for shell in shells {
            let run = |name: &str| {
                Command::new(shell)
                    .args(["-c", &lookup_script(shell, name)])
                    .env("PATH", &search)
                    .output()
                    .unwrap()
            };

            let found = run("pi");
            let printed = String::from_utf8_lossy(&found.stdout).to_string();
            assert!(found.status.success(), "{shell}: {printed}");
            assert!(
                printed.contains(&format!("{PATH_MARKER}{search}")),
                "{shell}: {printed}"
            );
            assert!(
                printed.contains(&format!("{BIN_MARKER}{}", pi.display())),
                "{shell}: {printed}"
            );

            // A command that does not exist ends with status 1 and no answer line, but the PATH
            // line is still there for diagnosis.
            let missing = run("askhuman-no-such-command");
            let printed = String::from_utf8_lossy(&missing.stdout).to_string();
            assert_eq!(missing.status.code(), Some(1), "{shell}");
            assert!(printed.contains(PATH_MARKER), "{shell}: {printed}");
            assert!(!printed.contains(BIN_MARKER), "{shell}: {printed}");

            // One literal operand even when the user quoted shell syntax in Settings.
            let unusual = "a'b; printf unexpected; $(printf unsafe)";
            let path = executable_file(dir.path(), unusual);
            let found = run(unusual);
            assert!(found.status.success(), "{shell}");
            assert!(String::from_utf8_lossy(&found.stdout)
                .contains(&format!("{BIN_MARKER}{}", path.display())));
        }
        assert_eq!(
            lookup_in_login_shell("/no-such-shell", "bad\tname", Duration::ZERO),
            Lookup::not_found()
        );
    }

    #[test]
    #[cfg(unix)]
    fn login_shell_lookup_returns_the_canonical_executable() {
        let dir = tempfile::tempdir().unwrap();
        let real = executable_file(dir.path(), "claude-2.1.0");
        let link = dir.path().join("claude");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let shell = fake_login_shell(
            dir.path(),
            "found-shell",
            &format!(
                "echo '{PATH_MARKER}/usr/bin'\necho '{BIN_MARKER}{}'",
                link.display()
            ),
        );
        assert_eq!(
            lookup_in_login_shell(&shell, "claude", Duration::from_secs(10)),
            Lookup::Found(
                fs::canonicalize(&real)
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            )
        );
    }

    #[test]
    #[cfg(unix)]
    fn login_shell_lookup_reports_a_command_that_is_not_there() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fake_login_shell(
            dir.path(),
            "empty-shell",
            &format!("echo '{PATH_MARKER}/usr/bin'\nexit 1"),
        );
        assert_eq!(
            lookup_in_login_shell(&shell, "pi", Duration::from_secs(10)),
            Lookup::not_found()
        );
        // An rc that ends the shell before the lookup ran says nothing about the command.
        let left_early = fake_login_shell(dir.path(), "left-early-shell", "exit 0");
        let lookup = lookup_in_login_shell(&left_early, "pi", Duration::from_secs(10));
        assert!(
            matches!(&lookup, Lookup::NotFound { detail: Some(detail) } if detail.contains("ended before running the lookup")),
            "{lookup:?}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn login_shell_lookup_explains_answers_that_are_not_executable_files() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain-file");
        fs::write(&plain, "not a program").unwrap();
        let cases = [
            (
                "alias claude=/opt/claude/bin/claude".to_string(),
                "a shell alias",
            ),
            ("claude".to_string(), "a shell function or builtin"),
            (plain.display().to_string(), "is not an executable file"),
            (
                dir.path().join("missing").display().to_string(),
                "cannot be opened",
            ),
        ];
        for (index, (printed, expected)) in cases.into_iter().enumerate() {
            let shell = fake_login_shell(
                dir.path(),
                &format!("answer-shell-{index}"),
                &format!("echo '{BIN_MARKER}{printed}'"),
            );
            let lookup = lookup_in_login_shell(&shell, "claude", Duration::from_secs(10));
            assert!(
                matches!(&lookup, Lookup::NotFound { detail: Some(detail) } if detail.contains(expected)),
                "{printed}: {lookup:?}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn login_shell_lookup_gives_up_on_a_shell_that_does_not_answer() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fake_login_shell(dir.path(), "slow-shell", "sleep 5");
        let started = Instant::now();
        let lookup = lookup_in_login_shell(&shell, "claude", Duration::from_millis(300));
        assert_eq!(
            lookup,
            Lookup::Failed("the login shell (slow-shell) did not answer within 0.3 s".to_string())
        );
        // The orphaned `sleep` keeps the pipe open for five seconds; the lookup must not wait.
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    #[cfg(unix)]
    fn login_shell_lookup_reports_a_shell_that_cannot_run_or_start() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fake_login_shell(dir.path(), "broken-shell", "exit 127");
        assert_eq!(
            lookup_in_login_shell(&shell, "claude", Duration::from_secs(10)),
            Lookup::Failed("the login shell (broken-shell) exited with status 127".to_string())
        );
        let lookup = lookup_in_login_shell(
            "/nonexistent/askhuman-shell",
            "claude",
            Duration::from_secs(10),
        );
        assert!(
            matches!(&lookup, Lookup::Failed(reason) if reason.starts_with("could not start the login shell /nonexistent/askhuman-shell")),
            "{lookup:?}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn login_shell_lookup_survives_a_noisy_rc_and_lingering_children() {
        let dir = tempfile::tempdir().unwrap();
        let real = executable_file(dir.path(), "claude");
        // 4000 lines is well past a pipe buffer; the background `sleep` keeps the pipe open after
        // the shell has exited; the answer comes with an odd exit status.
        let shell = fake_login_shell(
            dir.path(),
            "noisy-shell",
            &format!(
                "(sleep 3 &)\ni=0\nwhile [ $i -lt 4000 ]; do echo 'rc noise rc noise rc noise rc noise rc noise rc noise'; i=$((i+1)); done\necho '{PATH_MARKER}/usr/bin'\necho '{BIN_MARKER}{}'\nexit 3",
                real.display()
            ),
        );
        let started = Instant::now();
        assert_eq!(
            lookup_in_login_shell(&shell, "claude", Duration::from_secs(10)),
            Lookup::Found(
                fs::canonicalize(&real)
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            )
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn legacy_launch_record_defaults_to_new_mode() {
        let value = serde_json::json!({
            "id": "4f37c6d8-7397-458c-8203-65a165395dae",
            "createdAt": 1,
            "expiresAt": 2,
            "source": { "channel": "popup", "target": "" },
            "task": "continue",
            "taskSha256": "hash",
            "cwd": "/tmp",
            "kind": "claude",
            "permission": "agent-default",
            "executable": "/usr/bin/claude",
            "askhumanExecutable": "/usr/bin/AskHuman"
        });
        let record: LaunchRecord = serde_json::from_value(value).unwrap();
        assert_eq!(record.launch_mode, LaunchMode::New);
        assert!(
            !record.custom_launch && record.launch_env.is_empty() && record.prefix_args.is_empty()
        );
        assert!(!record.requires_v2());
    }

    #[test]
    fn shell_quote_handles_apostrophes() {
        assert_eq!(shell_quote("/tmp/it's"), "'/tmp/it'\\''s'");
    }

    #[test]
    fn terminal_helper_command_has_sacrificial_whitespace() {
        assert_eq!(
            terminal_helper_command("/tmp/Ask Human", "launch-id"),
            "  '/tmp/Ask Human' __agent-launch 'launch-id'"
        );
    }

    #[test]
    fn windows_launchable_paths_reject_posix_npm_shims() {
        let temp = tempfile::tempdir().unwrap();
        let posix_shim = temp.path().join("codex");
        let command_shim = temp.path().join("codex.CMD");
        let executable = temp.path().join("codex.exe");
        let powershell = temp.path().join("codex.ps1");
        for path in [&posix_shim, &command_shim, &executable, &powershell] {
            fs::write(path, b"placeholder").unwrap();
        }
        assert!(!is_windows_launchable(&posix_shim));
        assert!(is_windows_launchable(&command_shim));
        assert!(is_windows_launchable(&executable));
        assert!(!is_windows_launchable(&powershell));
    }

    #[test]
    fn only_batch_launchers_reject_a_cwd_that_still_needs_a_unc_prefix() {
        for cwd in [
            r"\\server\share\repo",
            r"\\?\UNC\server\share\repo",
            r"\\?\F:\repo.",
        ] {
            for launcher in ["agent.CMD", "agent.bat"] {
                let error =
                    check_windows_batch_cwd(Path::new(cwd), Path::new(launcher)).unwrap_err();
                assert!(error.to_string().contains("cmd.exe"));
            }
            check_windows_batch_cwd(Path::new(cwd), Path::new("agent.exe")).unwrap();
        }
        check_windows_batch_cwd(Path::new(r"F:\my project"), Path::new("agent.cmd")).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_cmd_launcher_runs_in_the_selected_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("my project");
        fs::create_dir(&workspace).unwrap();
        let record = stub_record(&workspace, AgentKind::Codex, &ModelChoice::default());
        validate_claim(&record, &record.id).unwrap();
        let expected = Path::new(record.cwd.strip_prefix(r"\\?\").unwrap());
        assert_eq!(record.windows_cwd(), expected);
        check_windows_batch_cwd(record.windows_cwd(), Path::new(&record.executable)).unwrap();
        let mut command = assemble_command(&record, None, None).unwrap();
        assert_eq!(command.get_current_dir(), Some(expected));
        let output = command.env("EXPECTED_CWD", expected).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    /// Task boundary validation happens before any filesystem/readiness side effect
    /// (spec gui-agent-task-launch §2.5 shares this path with IM /new).
    #[test]
    fn create_record_validates_task_boundaries_first() {
        let source = || LaunchSource {
            channel: "test".to_string(),
            target: String::new(),
        };
        let cwd = Path::new("/nonexistent-askhuman-test-dir");
        let err = create_record(
            source(),
            cwd,
            AgentKind::Claude,
            LaunchPermission::AgentDefault,
            "   ",
        )
        .unwrap_err();
        assert!(err.to_string().contains("must not be empty"));

        let over = "a".repeat(MAX_LAUNCH_PROMPT_CHARS + 1);
        let err = create_record(
            source(),
            cwd,
            AgentKind::Claude,
            LaunchPermission::AgentDefault,
            &over,
        )
        .unwrap_err();
        assert!(err.to_string().contains("exceeds"));

        // Exactly at the limit passes length validation: with a nonexistent cwd the
        // next check (workspace resolution) fails instead, with no record written.
        let exact = "a".repeat(MAX_LAUNCH_PROMPT_CHARS);
        let err = create_record(
            source(),
            cwd,
            AgentKind::Claude,
            LaunchPermission::AgentDefault,
            &exact,
        )
        .unwrap_err();
        assert!(err.to_string().contains("workspace"));
    }

    #[test]
    fn pi_rejects_permission_override_before_launch_side_effects() {
        let error = create_record(
            LaunchSource {
                channel: "test".into(),
                target: String::new(),
            },
            Path::new("/nonexistent-askhuman-test-dir"),
            AgentKind::Pi,
            LaunchPermission::Yolo,
            "task",
        )
        .unwrap_err();
        assert!(error.to_string().contains("built-in permission mode"));
    }

    #[test]
    fn a_bad_model_choice_is_rejected_before_any_side_effect() {
        let attempt = |kind, choice: &ModelChoice| {
            create_record_with_choice(
                LaunchSource {
                    channel: "test".into(),
                    target: String::new(),
                },
                Path::new("/nonexistent-askhuman-test-dir"),
                kind,
                LaunchPermission::AgentDefault,
                "task",
                &[],
                &[],
                choice,
            )
            .unwrap_err()
            .to_string()
        };
        assert!(
            attempt(AgentKind::Claude, &choice(Some("--yolo"), None)).contains("invalid model id")
        );
        assert!(attempt(AgentKind::Codex, &choice(Some("a b"), None)).contains("invalid model id"));
        assert!(attempt(AgentKind::Claude, &choice(None, Some("HIGH")))
            .contains("invalid reasoning effort"));
        assert!(attempt(AgentKind::Cursor, &choice(None, Some("high")))
            .contains("no separate reasoning effort"));
        // A well-formed choice gets as far as the next check: the workspace does not exist.
        assert!(
            attempt(AgentKind::Claude, &choice(Some("opus"), Some("high"))).contains("workspace")
        );
        assert!(attempt(AgentKind::Cursor, &choice(Some("auto"), None)).contains("workspace"));
    }

    #[test]
    fn the_payload_hash_covers_a_choice_only_when_there_is_one() {
        let files = vec!["/tmp/a b.md".to_string()];
        let warnings = vec!["warning".to_string()];
        let hash = |mode: &LaunchMode, choice: &ModelChoice| {
            payload_sha256("task", &files, &warnings, mode, choice, None)
        };

        // No choice: byte-for-byte what it was before model and effort existed.
        let before =
            sha256(&serde_json::to_vec(&("task", &files, &warnings, &LaunchMode::New)).unwrap());
        assert_eq!(hash(&LaunchMode::New, &ModelChoice::default()), before);

        let model = hash(&LaunchMode::New, &choice(Some("a"), None));
        let effort = hash(&LaunchMode::New, &choice(None, Some("a")));
        let both = hash(&LaunchMode::New, &choice(Some("a"), Some("high")));
        let other = hash(&LaunchMode::New, &choice(Some("b"), Some("high")));
        let all = [&before, &model, &effort, &both, &other];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn spawn_flags_preserve_old_payloads_and_precede_the_prompt() {
        let dir = tempfile::tempdir().unwrap();
        for (kind, flags) in [
            (AgentKind::Codex, &["--sandbox", "read-only"][..]),
            (AgentKind::Claude, &["--permission-mode", "plan"][..]),
            (AgentKind::Pi, &["--"][..]),
        ] {
            let mut record = stub_record(dir.path(), kind, &ModelChoice::default());
            let old = serde_json::to_value(&record).unwrap();
            assert!(old.get("readOnly").is_none() && old.get("keepOpenOnError").is_none());
            assert!(old.get("controlToken").is_none() && old.get("ctrlSocketPath").is_none());
            let legacy: LaunchRecord = serde_json::from_value(old).unwrap();
            assert_eq!(legacy.payload_sha256(), record.payload_sha256);
            record.keep_open_on_error = true;
            let hash = record.payload_sha256();
            assert_ne!(hash, record.payload_sha256);
            record.read_only = true;
            assert_ne!(hash, record.payload_sha256());
            let command = assemble_command(&record, None, None).unwrap();
            let args: Vec<_> = command
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect();
            assert!(args.starts_with(flags));
            assert_eq!(args.last().copied(), Some(record.task.as_str()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn wrapper_credentials_stay_in_private_records_and_out_of_agent_commands() {
        use crate::integrations::launch_ctrl;
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "wrapper_credentials_stay_in_private_records_and_out_of_agent_commands",
            );
        }
        let home = testutil::throwaway_home();
        let mut record = stub_record(&home, AgentKind::Claude, &ModelChoice::default());
        let secret = launch_ctrl::generate_token();
        let socket = paths::agent_launch_ctrl_socket_path(&record.id)
            .to_string_lossy()
            .into_owned();
        record.control_token = Some(secret.clone());
        record.ctrl_socket_path = Some(socket.clone());
        record.keep_open_on_error = true;
        write_spawn_record(&record).unwrap();
        let claimed = claim_record(&record.id).unwrap();
        assert_eq!(claimed.payload_sha256, claimed.payload_sha256());
        assert_eq!(launch_ctrl::load_token(&record.id), Some(secret.clone()));
        assert_eq!(claimed.ctrl_socket_path, Some(socket.clone()));
        let command = assemble_command(&claimed, None, None).unwrap();
        for value in command
            .get_args()
            .chain(command.get_envs().filter_map(|(_, v)| v))
        {
            assert!(!value.to_string_lossy().contains(&secret));
            assert!(!value.to_string_lossy().contains(&socket));
        }
        launch_ctrl::remove_token(&record.id);
        record.keep_open_on_error = false;
        write_spawn_record(&record).unwrap();
        let claimed = claim_record(&record.id).unwrap();
        assert!(claimed.control_token.is_none() && claimed.ctrl_socket_path.is_none());
        assert!(launch_ctrl::load_token(&record.id).is_none());
    }

    /// A claimable record with a local stand-in for the Agent.
    #[cfg(any(unix, windows))]
    fn stub_record(dir: &Path, kind: AgentKind, choice: &ModelChoice) -> LaunchRecord {
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("never-run-agent");
            fs::write(&path, b"#!/bin/sh\nexit 1\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        #[cfg(windows)]
        let executable = {
            let path = dir.join("check-cwd.cmd");
            fs::write(
                &path,
                b"@echo off\r\ncd\r\nif /i not \"%CD%\"==\"%EXPECTED_CWD%\" exit /b 1\r\nexit /b 0\r\n",
            )
            .unwrap();
            path
        };
        let task = "write a haiku";
        let created_at = epoch_secs();
        LaunchRecord {
            id: uuid::Uuid::new_v4().to_string(),
            created_at,
            expires_at: created_at + RECORD_TTL_SECS,
            source: LaunchSource {
                channel: "test".into(),
                target: String::new(),
            },
            task: task.into(),
            task_sha256: sha256(task.as_bytes()),
            files: Vec::new(),
            warnings: Vec::new(),
            payload_sha256: payload_sha256(task, &[], &[], &LaunchMode::New, choice, None),
            cwd: fs::canonicalize(dir).unwrap().to_string_lossy().into(),
            kind,
            permission: LaunchPermission::AgentDefault,
            prefix_args: Vec::new(),
            launch_env: BTreeMap::new(),
            custom_launch: false,
            read_only: false,
            keep_open_on_error: false,
            control_token: None,
            ctrl_socket_path: None,
            powershell_executable: None,
            executable: fs::canonicalize(&executable)
                .unwrap()
                .to_string_lossy()
                .into(),
            askhuman_executable: std::env::current_exe().unwrap().to_string_lossy().into(),
            launch_mode: LaunchMode::New,
            model: choice.model.clone(),
            effort: choice.effort.clone(),
            speed: choice.speed,
            allow_max: None,
            approve_workspace: false,
            raw_command: false,
        }
    }

    #[test]
    fn submitted_prompt_sha256_reflects_attachments_without_altering_task_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        fs::write(&file, "hello").unwrap();
        let mut record = stub_record(dir.path(), AgentKind::Codex, &ModelChoice::default());
        assert_eq!(record.submitted_prompt_sha256(), record.task_sha256);

        record.files.push(file.to_string_lossy().into_owned());
        let expected = sha256(
            task_with_attachments(&record.task, &record.files, &record.warnings)
                .trim()
                .as_bytes(),
        );
        assert_ne!(record.submitted_prompt_sha256(), record.task_sha256);
        assert_eq!(record.submitted_prompt_sha256(), expected);
    }

    #[test]
    fn custom_launch_v2_rejects_tampering_missing_hashes_and_reserved_env() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = stub_record(dir.path(), AgentKind::Codex, &ModelChoice::default());
        let v1 = record.payload_sha256.clone();
        record.custom_launch = true;
        record.prefix_args = vec!["--profile".into(), "dev".into()];
        record.launch_env.insert("NAME".into(), "value".into());
        record.payload_sha256 = record.payload_sha256();
        validate_claim(&record, &record.id).unwrap();
        let edits: [fn(&mut LaunchRecord); 9] = [
            |r| r.kind = AgentKind::Claude,
            |r| r.permission = LaunchPermission::Yolo,
            |r| r.cwd.push('x'),
            |r| r.powershell_executable = Some("other.exe".into()),
            |r| r.executable.push('x'),
            |r| r.prefix_args.reverse(),
            |r| r.launch_env.clear(),
            |r| r.custom_launch = false,
            |r| r.payload_sha256.clear(),
        ];
        for edit in edits {
            let mut modified = record.clone();
            edit(&mut modified);
            assert!(validate_claim(&modified, &modified.id)
                .unwrap_err()
                .to_string()
                .contains("hash"));
        }
        for hash in [v1, legacy_payload_sha256(&record.task, &[], &[])] {
            record.payload_sha256 = hash;
            assert!(validate_claim(&record, &record.id).is_err());
        }
        record
            .launch_env
            .insert(LAUNCH_ID_ENV.to_ascii_lowercase(), "override".into());
        record.payload_sha256 = record.payload_sha256();
        assert!(validate_claim(&record, &record.id)
            .unwrap_err()
            .downcast_ref::<LaunchCommandError>()
            .is_some());
    }

    #[test]
    fn custom_launch_powershell_argv_and_environment_preserve_the_launch_boundary() {
        use crate::development::routing::TARGET_ENV;
        let dir = tempfile::tempdir().unwrap();
        let mut record = stub_record(dir.path(), AgentKind::Codex, &ModelChoice::default());
        record.custom_launch = true;
        record.executable = r"C:\Program Files\agent.PS1".into();
        record.prefix_args = vec!["--profile".into(), "two words".into()];
        record.launch_env = BTreeMap::from([
            ("EXAMPLE".into(), "a b".into()),
            (LAUNCH_ID_ENV.into(), "override".into()),
            (TARGET_ENV.into(), "override".into()),
        ]);
        let host = dir.path().join("pwsh.exe");
        fs::write(&host, "").unwrap();
        let host = host.canonicalize().unwrap();
        let verify = |record: &LaunchRecord| {
            verified_powershell(
                record,
                Path::new(&record.executable),
                CommandPlatform::Windows,
            )
        };
        assert!(verify(&record).is_err());
        record.powershell_executable = Some(host.to_string_lossy().into_owned());
        let verified = verify(&record).unwrap();
        let cmd = assemble_command(&record, None, verified.as_deref()).unwrap();
        fs::remove_file(&host).unwrap();
        assert!(verify(&record).is_err());
        assert_eq!(cmd.get_program(), host);
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "-NoLogo",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &record.executable,
                "--profile",
                "two words",
                "--",
                &record.task,
            ]
        );
        let env: BTreeMap<_, _> = cmd
            .get_envs()
            .map(|(key, value)| (key.to_str().unwrap(), value.map(|v| v.to_str().unwrap())))
            .collect();
        assert_eq!(env["EXAMPLE"], Some("a b"));
        assert_eq!(env[TARGET_ENV], None);
        assert_eq!(env[LAUNCH_ID_ENV], Some(record.id.as_str()));
    }

    #[cfg(unix)]
    #[test]
    fn custom_launch_cursor_flag_uses_native_help_and_leaves_prefix_intact() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = stub_record(dir.path(), AgentKind::Cursor, &ModelChoice::default());
        record.custom_launch = true;
        record.prefix_args = vec!["--yolo".into(), "value".into()];
        record.permission = LaunchPermission::Yolo;
        fs::write(&record.executable, "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
        let check = |flag: &str| {
            let cmd = assemble_command(&record, None, None).unwrap();
            assert_eq!(
                cmd.get_args().collect::<Vec<_>>(),
                ["--yolo", "value", flag, &record.task]
            );
            assert!(!dir.path().join("never-run-agent.ran").exists());
        };
        with_no_agent_installed(|| check("--yolo"));
        with_binary_probe_test_state(|| {
            participate_in_binary_probe_test();
            set_binary_probe_test_override(probe(Lookup::Found(record.executable.clone())));
            check("--yolo");
        });
        with_binary_probe_test_state(|| {
            participate_in_binary_probe_test();
            let native = executable_file(dir.path(), "fake-cursor");
            fs::write(&native, "#!/bin/sh\necho --always-approve\n").unwrap();
            set_binary_probe_test_override(probe(Lookup::Found(
                native.to_string_lossy().into_owned(),
            )));
            check("--always-approve");
        });
    }

    #[cfg(unix)]
    #[test]
    fn pi_skill_attachment_prompt_survives_record_validation_and_argv_assembly() {
        use crate::agents::skill_catalog::{
            compose_terminal_task, SkillEntry, SkillOrigin, SkillScope,
        };

        let dir = tempfile::tempdir().unwrap();
        let mut record = stub_record(dir.path(), AgentKind::Pi, &ModelChoice::default());
        let file = dir.path().join("attachment.md");
        fs::write(&file, "Attachment").unwrap();
        let skill = SkillEntry {
            name: "check".into(),
            invoke_name: "check".into(),
            display_name: None,
            description: None,
            scope: SkillScope::Project,
            origin: SkillOrigin::SkillMd,
            path: dir.path().join("SKILL.md"),
        };
        let mut delivery = crate::todo_attachments::TodoDelivery {
            files: vec![file.to_string_lossy().into_owned()],
            ..Default::default()
        };

        record.task = compose_terminal_task(AgentKind::Pi, &[skill], String::new(), &mut delivery);
        assert!(delivery.files.is_empty());
        record.task_sha256 = sha256(record.task.as_bytes());
        record.payload_sha256 = payload_sha256(
            &record.task,
            &delivery.files,
            &delivery.warnings,
            &record.launch_mode,
            &record.choice(),
            None,
        );
        validate_claim(&record, &record.id).unwrap();
        let command = assemble_command(&record, None, None).unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["--", record.task.as_str()]
        );
        assert!(record.task.starts_with("/skill:check Attachments"));
        record.task.push_str("modified");
        assert!(validate_claim(&record, &record.id)
            .unwrap_err()
            .to_string()
            .contains("task hash"));
    }

    #[cfg(unix)]
    #[test]
    fn the_helper_builds_the_command_for_the_recorded_choice() {
        let dir = tempfile::tempdir().unwrap();
        let record = stub_record(
            dir.path(),
            AgentKind::Codex,
            &choice(Some("model-a"), Some("high")),
        );
        validate_claim(&record, &record.id).unwrap();

        let command = assemble_command(&record, None, None).unwrap();
        assert_eq!(command.get_program(), record.executable.as_str());
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "--model",
                "model-a",
                "-c",
                "model_reasoning_effort=\"high\"",
                "--",
                "write a haiku"
            ]
        );
        assert!(command.get_envs().any(|(key, value)| {
            key == LAUNCH_ID_ENV && value == Some(std::ffi::OsStr::new(&record.id))
        }));

        // Without a choice the command is the plain one.
        let plain = stub_record(dir.path(), AgentKind::Claude, &ModelChoice::default());
        validate_claim(&plain, &plain.id).unwrap();
        assert_eq!(
            assemble_command(&plain, None, None)
                .unwrap()
                .get_args()
                .collect::<Vec<_>>(),
            ["write a haiku"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_helper_starts_agy_with_the_task_as_the_value_of_dash_i() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = stub_record(
            dir.path(),
            AgentKind::Antigravity,
            &choice(Some("gemini-3.8-flash-low"), None),
        );
        record.permission = LaunchPermission::Yolo;
        validate_claim(&record, &record.id).unwrap();

        let command = assemble_command(&record, None, None).unwrap();
        assert_eq!(command.get_program(), record.executable.as_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--dangerously-skip-permissions",
                "--model",
                "gemini-3.8-flash-low",
                "-i",
                "write a haiku"
            ]
        );
        // The conversation's first hook carries this id back, which pairs it with the launch.
        assert!(command.get_envs().any(|(key, value)| {
            key == LAUNCH_ID_ENV && value == Some(std::ffi::OsStr::new(&record.id))
        }));
    }

    #[cfg(unix)]
    #[test]
    fn development_profile_options_precede_new_and_fork_prompt_delimiters() {
        use crate::development::{build::BuildInfo, session::Profile};
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let private = root.join(".askhuman-dev");
        let home = private.join("home");
        fs::create_dir_all(private.join("bin")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(private.join("enabled"), "fixture").unwrap();
        let binary = private.join("bin/AskHuman");
        fs::write(&binary, "never executed").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let neutral = temp.path().join("neutral");
        fs::create_dir_all(&neutral).unwrap();
        for (kind, mode) in [
            (AgentKind::Codex, LaunchMode::New),
            (
                AgentKind::Codex,
                LaunchMode::Fork {
                    source_session_id: "codex-source".into(),
                },
            ),
            (
                AgentKind::Grok,
                LaunchMode::Fork {
                    source_session_id: "grok-source".into(),
                },
            ),
        ] {
            let mut record = stub_record(&root, kind, &ModelChoice::default());
            record.launch_mode = mode;
            let profile = Profile {
                version: 1,
                id: uuid::Uuid::new_v4().to_string(),
                kind,
                worktree: root.clone(),
                directory: private.join("clients").join(kind.as_str()),
                neutral_workspace: neutral.clone(),
                executable: record.executable.clone(),
                build: BuildInfo {
                    version: 1,
                    worktree: root.clone(),
                    binary: binary.clone(),
                    source_fingerprint: "fixture".into(),
                    binary_fingerprint: "fixture".into(),
                    git_commit: None,
                    created_at_ms: 0,
                },
                prepared: true,
            };
            let command = assemble_command(&record, Some(&profile), None).unwrap();
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(command.get_current_dir(), Some(neutral.as_path()));
            if kind == AgentKind::Grok {
                // Grok 1.0.70 fails to create a session that has extra directories ("a session
                // works only in its cwd"), so the neutral workspace is its only directory.
                assert!(
                    !args.iter().any(|arg| *arg == "--add-dir"),
                    "Grok must not be given extra directories: {args:?}"
                );
                continue;
            }
            let option = args.iter().position(|arg| *arg == "--add-dir").unwrap();
            let delimiter = args.iter().position(|arg| *arg == "--").unwrap();
            assert!(
                option < delimiter,
                "profile options must be parsed as options: {args:?}"
            );
            assert_eq!(args[option + 1], root.as_os_str());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_record_that_no_longer_matches_its_hash_or_names_a_bad_choice_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let claim = |record: &LaunchRecord| validate_claim(record, &record.id);
        let chosen = choice(Some("model-a"), Some("high"));

        // Edited after the hash was taken.
        let mut edited = stub_record(dir.path(), AgentKind::Claude, &chosen);
        edited.model = Some("model-b".into());
        assert!(claim(&edited).unwrap_err().to_string().contains("hash"));
        let mut stripped = stub_record(dir.path(), AgentKind::Claude, &chosen);
        stripped.effort = None;
        assert!(claim(&stripped).unwrap_err().to_string().contains("hash"));

        let mut speed_record = stub_record(
            dir.path(),
            AgentKind::Codex,
            &ModelChoice {
                speed: Some(crate::agents::model_catalog::TaskSpeed::Standard),
                ..Default::default()
            },
        );
        claim(&speed_record).unwrap();
        speed_record.speed = Some(crate::agents::model_catalog::TaskSpeed::Fast);
        assert!(claim(&speed_record)
            .unwrap_err()
            .to_string()
            .contains("hash"));

        speed_record.payload_sha256.clear();
        assert!(claim(&speed_record)
            .unwrap_err()
            .to_string()
            .contains("hash"));

        // The pre-launch-mode hash vouches for a plain task only.
        let mut legacy = stub_record(dir.path(), AgentKind::Claude, &ModelChoice::default());
        legacy.payload_sha256 =
            legacy_payload_sha256(&legacy.task, &legacy.files, &legacy.warnings);
        claim(&legacy).unwrap();
        legacy.model = Some("model-a".into());
        assert!(claim(&legacy).unwrap_err().to_string().contains("hash"));

        // A hash that matches does not make a malformed choice acceptable.
        for (kind, bad) in [
            (AgentKind::Claude, choice(Some("--yolo"), None)),
            (AgentKind::Codex, choice(Some("a b"), None)),
            (AgentKind::Grok, choice(None, Some("-x"))),
            (AgentKind::Cursor, choice(None, Some("high"))),
        ] {
            let record = stub_record(dir.path(), kind, &bad);
            assert!(
                claim(&record)
                    .unwrap_err()
                    .to_string()
                    .contains("invalid model choice"),
                "{kind:?} {bad:?}"
            );
        }

        // A continued session keeps its own model, whatever the record says.
        let mut fork = stub_record(dir.path(), AgentKind::Claude, &chosen);
        fork.launch_mode = LaunchMode::Fork {
            source_session_id: "source-123".into(),
        };
        fork.payload_sha256 =
            payload_sha256(&fork.task, &[], &[], &fork.launch_mode, &chosen, None);
        assert!(claim(&fork)
            .unwrap_err()
            .to_string()
            .contains("invalid model choice"));
    }

    #[cfg(unix)]
    #[test]
    fn launch_records_with_and_without_a_choice_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let plain = stub_record(dir.path(), AgentKind::Claude, &ModelChoice::default());
        let mut value = serde_json::to_value(&plain).unwrap();
        // The fields are absent when unused, so a record is what an older build wrote.
        assert!(value.get("model").is_none() && value.get("effort").is_none());
        let back: LaunchRecord = serde_json::from_value(value.clone()).unwrap();
        assert!(back.choice().is_default());

        let chosen = stub_record(
            dir.path(),
            AgentKind::Claude,
            &choice(Some("model-a"), Some("high")),
        );
        value = serde_json::to_value(&chosen).unwrap();
        assert_eq!(value["model"], "model-a");
        assert_eq!(value["effort"], "high");
        let back: LaunchRecord = serde_json::from_value(value).unwrap();
        assert_eq!(back.choice(), choice(Some("model-a"), Some("high")));
    }

    fn assessment(
        outcome: crate::agents::cursor_max::Outcome,
    ) -> crate::agents::cursor_max::Assessment {
        use crate::agents::cursor_max::{Assessment, Need, Plan};
        Assessment {
            plan: Plan::Legacy,
            plan_known: true,
            need: Need::Required,
            model: Some("model-x".into()),
            label: Some("Model X".into()),
            outcome,
        }
    }

    #[test]
    fn the_max_decision_follows_the_assessment() {
        use crate::agents::cursor_max::Outcome;
        let decide =
            |outcome, mode: &LaunchMode, allow| max_decision(&assessment(outcome), mode, allow);
        let new = LaunchMode::New;
        assert_eq!(
            decide(Outcome::ForceOff { unknown: false }, &new, false).unwrap(),
            Some(false)
        );
        assert_eq!(
            decide(Outcome::ForceOff { unknown: true }, &new, false).unwrap(),
            Some(false)
        );
        // Nothing to enforce: only an explicit allowance is recorded.
        assert_eq!(decide(Outcome::Untouched, &new, false).unwrap(), None);
        assert_eq!(decide(Outcome::Untouched, &new, true).unwrap(), Some(true));

        let refused = decide(Outcome::Blocked, &new, false).unwrap_err();
        let refused = refused.downcast_ref::<MaxRequired>().expect("typed error");
        assert_eq!(refused.model.as_deref(), Some("model-x"));
        assert!(refused
            .to_string()
            .contains("Model X needs Cursor's Max mode"));

        // A continued session keeps its own model: Max stays off, but it is never refused.
        let fork = LaunchMode::Fork {
            source_session_id: "s".into(),
        };
        assert_eq!(decide(Outcome::Blocked, &fork, false).unwrap(), Some(false));
    }

    #[test]
    fn only_cursor_has_a_max_decision_and_other_kinds_cannot_allow_it() {
        let attempt = |kind, allow_max| {
            create_record_with_options(
                LaunchSource {
                    channel: "test".into(),
                    target: String::new(),
                },
                Path::new("/nonexistent-askhuman-test-dir"),
                kind,
                LaunchPermission::AgentDefault,
                "task",
                &[],
                &[],
                &ModelChoice::default(),
                allow_max,
            )
            .unwrap_err()
            .to_string()
        };
        assert!(attempt(AgentKind::Claude, true).contains("only Cursor has a Max mode"));
        // Without the flag a non-Cursor launch goes on to the next check, as before.
        assert!(attempt(AgentKind::Claude, false).contains("workspace"));
        // For Cursor the workspace is checked before anything about Max is read.
        assert!(attempt(AgentKind::Cursor, true).contains("workspace"));
        assert!(attempt(AgentKind::Cursor, false).contains("workspace"));
    }

    #[cfg(unix)]
    #[test]
    fn a_max_decision_is_covered_by_the_hash_and_belongs_to_cursor_only() {
        let dir = tempfile::tempdir().unwrap();
        let claim = |record: &LaunchRecord| validate_claim(record, &record.id);
        let plain = ModelChoice::default();
        let rehash = |record: &mut LaunchRecord| {
            record.payload_sha256 = payload_sha256(
                &record.task,
                &record.files,
                &record.warnings,
                &record.launch_mode,
                &record.choice(),
                record.allow_max,
            );
        };

        let mut record = stub_record(dir.path(), AgentKind::Cursor, &plain);
        let before = record.payload_sha256.clone();
        record.allow_max = Some(false);
        rehash(&mut record);
        assert_ne!(record.payload_sha256, before);
        claim(&record).unwrap();

        // Flipping or dropping the decision after the hash was taken is caught...
        let mut flipped = record.clone();
        flipped.allow_max = Some(true);
        assert!(claim(&flipped).unwrap_err().to_string().contains("hash"));
        let mut dropped = record.clone();
        dropped.allow_max = None;
        assert!(claim(&dropped).unwrap_err().to_string().contains("hash"));
        // ...even when the old plain-task hash is put back.
        let mut legacy = record.clone();
        legacy.allow_max = Some(false);
        legacy.payload_sha256 =
            legacy_payload_sha256(&legacy.task, &legacy.files, &legacy.warnings);
        assert!(claim(&legacy).unwrap_err().to_string().contains("hash"));
        // A decision needs a hash at all.
        let mut unhashed = record.clone();
        unhashed.payload_sha256.clear();
        assert!(claim(&unhashed)
            .unwrap_err()
            .to_string()
            .contains("Max decision"));
        // Allowed and kept off hash differently.
        let mut allowed = record.clone();
        allowed.allow_max = Some(true);
        rehash(&mut allowed);
        assert_ne!(allowed.payload_sha256, record.payload_sha256);
        claim(&allowed).unwrap();

        // Another Agent cannot carry one.
        let mut claude = stub_record(dir.path(), AgentKind::Claude, &plain);
        claude.allow_max = Some(false);
        rehash(&mut claude);
        assert!(claim(&claude)
            .unwrap_err()
            .to_string()
            .contains("Max decision"));

        // An old record has no such field and still claims.
        let old = stub_record(dir.path(), AgentKind::Cursor, &plain);
        let value = serde_json::to_value(&old).unwrap();
        assert!(value.get("allowMax").is_none());
        let back: LaunchRecord = serde_json::from_value(value).unwrap();
        assert_eq!(back.allow_max, None);
        claim(&back).unwrap();
        let mut value = serde_json::to_value(&record).unwrap();
        assert_eq!(value["allowMax"], false);
        value["allowMax"] = serde_json::Value::Null;
        let back: LaunchRecord = serde_json::from_value(value).unwrap();
        assert_eq!(back.allow_max, None);
    }

    #[cfg(unix)]
    #[test]
    fn the_helper_keeps_the_persisted_max_toggles_off_and_never_touches_other_files() {
        use crate::agents::cursor_max::Outcome;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("cli-config.json");
        let lock = dir.path().join("cursor-max.lock");
        let body = r#"{ "maxMode": true, "model": { "maxMode": true } }"#;
        let record = stub_record(dir.path(), AgentKind::Cursor, &ModelChoice::default());
        let run = |outcome, record: &LaunchRecord, path: Option<PathBuf>| {
            enforce_max_with(record, &assessment(outcome), path, &lock)
        };
        let on = || {
            crate::agents::cursor_max::cli_config::read_state_at(&config)
                .unwrap()
                .persisted_max()
        };

        // Max is allowed or the settings were relaxed since: nothing is touched.
        fs::write(&config, body).unwrap();
        run(Outcome::Untouched, &record, Some(config.clone())).unwrap();
        assert!(on());
        assert_eq!(fs::read_to_string(&config).unwrap(), body);

        // A model that needs Max is refused here too, with the file left alone.
        let error = run(Outcome::Blocked, &record, Some(config.clone())).unwrap_err();
        assert!(error.downcast_ref::<MaxRequired>().is_some());
        assert!(on());

        // The ordinary case: both toggles go off.
        run(
            Outcome::ForceOff { unknown: false },
            &record,
            Some(config.clone()),
        )
        .unwrap();
        assert!(!on());
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            r#"{ "maxMode": false, "model": { "maxMode": false } }"#
        );

        // A fork cannot be refused, but its toggles are turned off all the same.
        fs::write(&config, body).unwrap();
        let mut fork = record.clone();
        fork.launch_mode = LaunchMode::Fork {
            source_session_id: "s".into(),
        };
        run(Outcome::Blocked, &fork, Some(config.clone())).unwrap();
        assert!(!on());

        // No config, no config directory, or one that cannot be understood: the launch goes on.
        run(Outcome::ForceOff { unknown: true }, &record, None).unwrap();
        run(
            Outcome::ForceOff { unknown: true },
            &record,
            Some(dir.path().join("missing.json")),
        )
        .unwrap();
        let odd = r#"{"maxMode":true,"maxMode":true}"#;
        fs::write(&config, odd).unwrap();
        run(
            Outcome::ForceOff { unknown: true },
            &record,
            Some(config.clone()),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), odd);
    }

    #[test]
    fn task_hash_is_stable() {
        assert_eq!(
            sha256(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn attachment_prompt_quotes_paths_and_reports_files_that_disappear() {
        let temp = tempfile::tempdir().unwrap();
        let existing = temp.path().join("a file.md");
        fs::write(&existing, b"x").unwrap();
        let missing = temp.path().join("gone.md");
        let prompt = task_with_attachments(
            "review",
            &[
                existing.to_string_lossy().into_owned(),
                missing.to_string_lossy().into_owned(),
            ],
            &["Earlier warning".into()],
        );
        assert!(prompt.contains("Attachments (local file paths):"));
        assert!(prompt.contains(&serde_json::to_string(&existing).unwrap()));
        assert!(prompt.contains("Earlier warning"));
        assert!(prompt.contains("Attachment became unavailable"));
    }

    #[test]
    fn readiness_ignores_prompt_and_guard_freshness_but_requires_transport() {
        assert!(!integration_unavailable_from(
            agent_mode::Mode::Cli,
            true,
            true,
            true,
            false,
            false,
            false,
        ));
        assert!(!integration_unavailable_from(
            agent_mode::Mode::Mcp,
            true,
            false,
            false,
            false,
            true,
            false,
        ));
        assert!(integration_unavailable_from(
            agent_mode::Mode::Cli,
            true,
            true,
            false,
            false,
            false,
            false,
        ));
        assert!(integration_unavailable_from(
            agent_mode::Mode::Mcp,
            true,
            false,
            false,
            false,
            true,
            true,
        ));
    }

    /// Local installation contract probe. Ignored in CI because the Codex binary/integration is
    /// optional; run explicitly when diagnosing a reported `forkReady=false`.
    #[test]
    #[ignore]
    fn real_codex_fork_help_when_available() {
        let executable = lookup_executable("codex")
            .executable()
            .expect("Codex is not installed")
            .to_string();
        let help =
            probe_help(&executable, &["fork", "--help"]).expect("Codex fork help probe failed");
        assert!(help.contains("SESSION_ID"), "{help}");
    }
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agents::model_catalog::TaskSpeed;

    #[test]
    fn a_speed_only_choice_emits_an_explicit_override_before_the_prompt() {
        for (speed, tier) in [(TaskSpeed::Standard, "default"), (TaskSpeed::Fast, "fast")] {
            let pick = ModelChoice {
                speed: Some(speed),
                ..Default::default()
            };
            assert_eq!(
                agent_args(
                    AgentKind::Codex,
                    LaunchPermission::AgentDefault,
                    &LaunchMode::New,
                    &pick,
                    "task"
                ),
                vec!["-c", &format!("service_tier=\"{tier}\""), "--", "task"]
            );
        }
    }

    #[test]
    fn speed_is_integrity_protected_and_old_model_hashes_are_unchanged() {
        let pick = ModelChoice::new(Some("a".into()), Some("high".into()));
        let old = sha256(
            &serde_json::to_vec(&(
                "task",
                Vec::<String>::new(),
                Vec::<String>::new(),
                LaunchMode::New,
                &pick.model,
                &pick.effort,
            ))
            .unwrap(),
        );
        assert_eq!(
            payload_sha256("task", &[], &[], &LaunchMode::New, &pick, None),
            old
        );
        let standard = ModelChoice {
            speed: Some(TaskSpeed::Standard),
            ..pick.clone()
        };
        let fast = ModelChoice {
            speed: Some(TaskSpeed::Fast),
            ..pick
        };
        let hash = |pick| payload_sha256("task", &[], &[], &LaunchMode::New, pick, None);
        assert_ne!(hash(&standard), old);
        assert_ne!(hash(&standard), hash(&fast));
    }
}

#[cfg(all(test, unix))]
mod custom_launch_tests {
    use super::*;
    use crate::onboarding::testutil;
    use std::os::unix::fs::PermissionsExt;

    fn wrapper(dir: &Path) -> String {
        let path = dir.join("my cli");
        fs::write(&path, "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path.canonicalize().unwrap().to_string_lossy().into_owned()
    }

    fn args(command: &Command) -> Vec<&str> {
        command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect()
    }

    #[test]
    fn native_cache_and_lookup_recovery_respect_new_wrapper_exclusions() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "native_cache_and_lookup_recovery_respect_new_wrapper_exclusions",
            );
        }
        let home = testutil::throwaway_home();
        let path = wrapper(&home);
        let kind = AgentKind::Codex;
        let mut cfg = AppConfig::default();
        cfg.agent_tasks
            .launch_commands
            .insert(kind, format!("'{path}' --flag"));
        with_binary_probe_test_state(|| {
            participate_in_binary_probe_test();
            let native = BinaryProbe {
                lookup: Lookup::Found(path.clone()),
                pi_version: None,
                codex_version: Some((1, 0, 0)),
            };
            set_binary_probe_test_override(native.clone());
            assert_eq!(codex_version(), Some((1, 0, 0)));
            cfg.save_to(&paths::config_file()).unwrap();
            set_binary_probe_test_override(BinaryProbe {
                lookup: Lookup::Failed("timeout".into()),
                pi_version: None,
                codex_version: None,
            });
            assert_eq!(codex_version(), None);
            assert!(catalog_executable(kind).is_none());
            AppConfig::default().save_to(&paths::config_file()).unwrap();
            set_binary_probe_test_override(native);
            assert_eq!(catalog_executable(kind), Some(path));
        });
    }

    #[test]
    fn resetting_a_custom_command_forgets_the_old_symlink_target() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "resetting_a_custom_command_forgets_the_old_symlink_target",
            );
        }
        let home = testutil::throwaway_home();
        let first = wrapper(&home);
        let other_dir = home.join("other");
        fs::create_dir(&other_dir).unwrap();
        let second = wrapper(&other_dir);
        let link = home.join("pi-link");
        std::os::unix::fs::symlink(&first, &link).unwrap();
        let kind = AgentKind::Pi;
        let mut cfg = AppConfig::default();
        cfg.agent_tasks
            .launch_commands
            .insert(kind, "A=local ~/pi-link".into());
        with_no_agent_installed(|| {
            cfg.save_to(&paths::config_file()).unwrap();
            assert_eq!(readiness(kind).executable, Some(first));
            AppConfig::default().save_to(&paths::config_file()).unwrap();
            assert!(!readiness(kind).custom_command_active);
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&second, &link).unwrap();
            cfg.save_to(&paths::config_file()).unwrap();
            assert_eq!(readiness(kind).executable, Some(second));
        });
    }

    #[test]
    fn a_custom_command_is_frozen_and_rechecked_without_running_the_wrapper() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "a_custom_command_is_frozen_and_rechecked_without_running_the_wrapper",
            );
        }
        let home = testutil::throwaway_home();
        let path = wrapper(&home);
        let mut cfg = AppConfig::default();
        let kind = AgentKind::Pi;
        let save = |cfg: &mut AppConfig, raw: &str| {
            cfg.agent_tasks.launch_commands.insert(kind, raw.into());
            cfg.save_to(&paths::config_file()).unwrap();
        };
        let raw = format!(" A=hidden '{}' 'one two' ", path);
        save(&mut cfg, &raw);
        with_no_agent_installed(|| {
            agent_mode::set(AgentTarget::Pi, agent_mode::Mode::Cli).unwrap();
            let status = readiness(kind);
            assert!(
                status.ready && status.binary_ready && status.custom_command_active,
                "{status:?}"
            );
            assert_eq!(status.custom_command_env_keys, ["A"]);
            assert!(!serde_json::to_string(&status).unwrap().contains("hidden"));
            assert!(catalog_executable(kind).is_none());
            assert!(fork_readiness(kind).ready);
            fs::create_dir_all(paths::pi_sessions_dir()).unwrap();
            let transcript = paths::pi_sessions_dir().join("sample.jsonl");
            fs::write(&transcript, r#"{"type":"session","id":"sample"}"#).unwrap();
            let fork = create_fork_record(
                LaunchSource {
                    channel: "gui".into(),
                    target: String::new(),
                },
                &home,
                kind,
                LaunchPermission::AgentDefault,
                "sample",
                "continue",
            )
            .unwrap();
            let record = create_record(
                LaunchSource {
                    channel: "gui".into(),
                    target: String::new(),
                },
                &home,
                kind,
                LaunchPermission::AgentDefault,
                "hello",
            )
            .unwrap();
            save(&mut cfg, "B=other /missing/askhuman-test-cli");
            let failed = readiness(kind);
            assert!(!failed.binary_ready && failed.custom_command_active);
            assert!(failed.diagnostics[0].contains(failed.custom_command_error.as_deref().unwrap()));
            assert!(!fork_readiness(kind).ready);
            let fork = claim_record(&fork.id).unwrap();
            validate_claim(&fork, &fork.id).unwrap();
            fs::remove_file(transcript).unwrap();
            assert!(validate_claim(&fork, &fork.id).is_err());
            let claimed = claim_record(&record.id).unwrap();
            assert!(claimed.custom_launch);
            assert_eq!(claimed.executable, path);
            let host = validate_claim(&claimed, &record.id).unwrap();
            let command = assemble_command(&claimed, None, host.as_deref()).unwrap();
            assert_eq!(args(&command), ["one two", "--", "hello"]);
            assert_eq!(claimed.launch_env["A"], "hidden");
            assert!(!home.join("my cli.ran").exists());

            save(&mut cfg, &raw);
            assert!(readiness(kind).binary_ready);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(readiness(kind).binary_ready);
            assert!(fork_readiness(kind).ready);
            assert!(!readiness_fresh(kind).binary_ready);
            assert!(!fork_readiness(kind).ready);
            save(&mut cfg, " ");
            assert!(!readiness(kind).custom_command_active);
        });
    }

    #[test]
    fn test_launch_uses_the_override_or_saved_command_without_integration_or_staging() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "test_launch_uses_the_override_or_saved_command_without_integration_or_staging",
            );
        }
        let home = testutil::throwaway_home();
        let path = wrapper(&home);
        let mut cfg = AppConfig::default();
        cfg.agent_tasks
            .launch_commands
            .insert(AgentKind::Dsh, format!("'{}' --saved", path));
        cfg.save_to(&paths::config_file()).unwrap();
        let saved = create_test_record(AgentKind::Dsh, None).unwrap();
        assert_eq!(saved.cwd, home.to_string_lossy());
        assert_eq!(saved.source.channel, "gui-test");
        assert!(saved.task.is_empty() && saved.choice().is_default());
        assert_eq!(saved.launch_mode, LaunchMode::Test);
        assert_eq!(
            serde_json::to_value(&saved).unwrap()["launchMode"]["type"],
            "test"
        );
        assert_eq!(
            crate::integrations::rex::tab_label_for_record(&saved),
            "Test · DeepSeek Harness"
        );
        assert!(!paths::dsh_launches_dir().exists());
        assert_eq!(
            fs::metadata(record_path(&saved.id))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let claimed = claim_record(&saved.id).unwrap();
        validate_claim(&claimed, &saved.id).unwrap();
        assert_eq!(
            args(&assemble_command(&claimed, None, None).unwrap()),
            ["--saved", "web"]
        );
        for kind in AgentKind::ALL {
            let record = create_test_record(kind, Some(&format!("'{}' --draft", path))).unwrap();
            let cmd = assemble_command(&record, None, None).unwrap();
            if kind == AgentKind::Dsh {
                assert_eq!(args(&cmd), ["--draft", "web"]);
            } else {
                assert_eq!(args(&cmd), ["--draft"]);
            }
        }
        let shell = home.join("shell");
        fs::write(
            &shell,
            "#!/bin/sh\nPATH=\"$HOME/bin:/usr/bin:/bin\" exec /bin/sh -c \"$2\"\n",
        )
        .unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("SHELL", &shell);
        assert!(create_test_record(AgentKind::Dsh, Some(" "))
            .unwrap_err()
            .to_string()
            .contains("dsh"));
        fs::create_dir_all(home.join("bin")).unwrap();
        std::os::unix::fs::symlink(&path, home.join("bin/dsh")).unwrap();
        for raw in ["", "  \t", "\n"] {
            let native = create_test_record(AgentKind::Dsh, Some(raw)).unwrap();
            assert!(!native.custom_launch && native.prefix_args.is_empty());
            assert_eq!(native.executable, path);
            validate_claim(&native, &native.id).unwrap();
            let mut bad = native.clone();
            bad.payload_sha256.clear();
            assert!(validate_claim(&bad, &bad.id).is_err());
            bad = native;
            bad.permission = LaunchPermission::Yolo;
            assert!(validate_claim(&bad, &bad.id).is_err());
        }
        assert!(!home.join("my cli.ran").exists());
    }

    #[test]
    fn terminal_sdef_probe_and_launch_scripts_match_capabilities() {
        assert!(terminal_sdef_supports_new_tab(
            r#"<command name="do script in new tab" code="trmxdstb">"#
        ));
        assert!(terminal_sdef_supports_new_tab(r#"code="trmxdstb""#));
        assert!(!terminal_sdef_supports_new_tab(
            r#"<command name="do script" code="trmxdosc">"#
        ));
        assert!(!terminal_sdef_supports_new_tab(""));

        let legacy = terminal_launch_script(false, false);
        assert!(!legacy.contains("do script in new tab"));
        assert!(legacy.contains(r#"set launchTab to do script """#));
        assert!(legacy.contains("attempts < 200"));
        assert!(legacy.contains("delay 0.1"));

        let focus = terminal_launch_script(true, true);
        assert!(focus.contains(r#"application "Terminal" is running"#));
        assert!(focus.contains(r#"do script in new tab "" next to targetWin"#));
        assert!(!focus.contains("set frontmost of window id prevWinId to true"));

        let background = terminal_launch_script(true, false);
        assert!(background.contains(r#"application "Terminal" is running"#));
        assert!(background.contains(r#"do script in new tab "" next to targetWin"#));
        assert!(background.contains("set frontmost of window id prevWinId to true"));
        assert!(background.contains("count of tabs of w"));

        for script in [legacy, focus, background] {
            for forbidden in ["System Events", "keystroke", "activate"] {
                assert!(!script.contains(forbidden), "{forbidden} in script");
            }
        }
    }

    #[test]
    fn rex_launch_focus_keeps_gui_new_and_fork_in_place_without_activating_app() {
        use crate::integrations::rex::RexLaunchFocus;
        let make = |channel: &str, mode: LaunchMode| {
            LaunchRecord::new(
                LaunchSource {
                    channel: channel.into(),
                    target: String::new(),
                },
                Path::new("/Users/me/SampleApp"),
                AgentKind::Codex,
                LaunchPermission::AgentDefault,
                "check focus",
                mode,
                "/usr/local/bin/codex".into(),
            )
            .unwrap()
        };

        assert_eq!(
            rex_launch_focus(&make("gui", LaunchMode::New)),
            RexLaunchFocus::SelectInPlace
        );
        assert_eq!(
            rex_launch_focus(&make(
                "gui",
                LaunchMode::Fork {
                    source_session_id: "sess-1".into(),
                }
            )),
            RexLaunchFocus::SelectInPlace
        );
        assert_eq!(
            rex_launch_focus(&make("gui", LaunchMode::Test)),
            RexLaunchFocus::ActivateApp
        );
        assert_eq!(
            rex_launch_focus(&make("ios", LaunchMode::New)),
            RexLaunchFocus::Background
        );
        assert_eq!(
            rex_launch_focus(&make("feishu", LaunchMode::New)),
            RexLaunchFocus::Background
        );
        assert_eq!(
            rex_launch_focus(&make(
                crate::development::session::SOURCE_CHANNEL,
                LaunchMode::New
            )),
            RexLaunchFocus::Background
        );
    }

    #[cfg(unix)]
    #[test]
    fn saved_terminal_restores_termios_flags_and_resets_tui_modes_on_pty() {
        use std::io::Read;
        use std::os::fd::{AsRawFd, FromRawFd};

        let mut master_fd: libc::c_int = -1;
        let mut slave_fd: libc::c_int = -1;
        // SAFETY: `openpty` writes valid master/slave descriptors when it returns 0.
        let rc = unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0, "openpty failed");
        // SAFETY: both descriptors were created by `openpty` above and are owned by these Files.
        let mut master = unsafe { std::fs::File::from_raw_fd(master_fd) };
        let slave = unsafe { std::fs::File::from_raw_fd(slave_fd) };
        let sfd = slave.as_raw_fd();

        let saved = SavedTerminal::capture_fds(sfd, sfd);
        let (_, initial) = saved.termios.expect("PTY termios captured");
        let initial_flags = saved.stdout_flags.expect("PTY flags captured");
        assert!(saved.stdout_is_tty);

        // Simulate a crashed TUI leaving raw mode (-opost/-icanon/-echo) and O_NONBLOCK behind.
        let mut raw = initial;
        unsafe {
            libc::cfmakeraw(&mut raw);
            assert_eq!(libc::tcsetattr(sfd, libc::TCSANOW, &raw), 0);
            assert_eq!(
                libc::fcntl(sfd, libc::F_SETFL, initial_flags | libc::O_NONBLOCK),
                0
            );
        }
        let mut mutated: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(sfd, &mut mutated) }, 0);
        assert_eq!(mutated.c_oflag & libc::OPOST, 0);
        assert_eq!(mutated.c_lflag & libc::ICANON, 0);
        assert_ne!(
            unsafe { libc::fcntl(sfd, libc::F_GETFL) } & libc::O_NONBLOCK,
            0
        );

        saved.restore_fds(sfd, sfd);

        let mut restored: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(sfd, &mut restored) }, 0);
        assert_eq!(restored.c_iflag, initial.c_iflag);
        assert_eq!(restored.c_oflag, initial.c_oflag);
        assert_eq!(restored.c_cflag, initial.c_cflag);
        // BSD/macOS PTY drivers set kernel-internal `PENDIN` when transitioning back to canonical mode.
        assert_eq!(
            restored.c_lflag & !libc::PENDIN,
            initial.c_lflag & !libc::PENDIN
        );
        assert_ne!(restored.c_oflag & libc::OPOST, 0);
        assert_ne!(restored.c_lflag & libc::ICANON, 0);
        assert_ne!(restored.c_lflag & libc::ECHO, 0);
        assert_eq!(
            unsafe { libc::fcntl(sfd, libc::F_GETFL) } & libc::O_NONBLOCK,
            initial_flags & libc::O_NONBLOCK
        );

        let mut buf = vec![0u8; TERMINAL_RESET_SEQUENCE.len()];
        master.read_exact(&mut buf).unwrap();
        assert_eq!(buf, TERMINAL_RESET_SEQUENCE);
        let text = std::str::from_utf8(&buf).unwrap();
        for seq in [
            "\x1b[?1000l",
            "\x1b[?1002l",
            "\x1b[?1003l",
            "\x1b[?1005l",
            "\x1b[?1006l",
            "\x1b[?1015l",
            "\x1b[?1016l",
            "\x1b[?1004l",
            "\x1b[?2004l",
            "\x1b[?2031l",
            "\x1b[>4m",
            "\x1b[<u",
            "\x1b[=0u",
            "\x1b[?1049l",
            "\x1b[?25h",
            "\x1b[0m",
        ] {
            assert!(text.contains(seq), "missing reset sequence {seq:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn saved_terminal_is_safe_noop_on_non_tty_descriptors() {
        use std::io::Read;
        use std::os::fd::{AsRawFd, FromRawFd};

        let mut fds = [-1 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: both descriptors were created by `pipe` above and are owned by these Files.
        let mut reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
        let writer = unsafe { std::fs::File::from_raw_fd(fds[1]) };
        let rfd = reader.as_raw_fd();
        let wfd = writer.as_raw_fd();

        let flags = unsafe { libc::fcntl(rfd, libc::F_GETFL) };
        assert!(flags >= 0);
        assert_eq!(
            unsafe { libc::fcntl(rfd, libc::F_SETFL, flags | libc::O_NONBLOCK) },
            0
        );

        let saved = SavedTerminal::capture_fds(rfd, wfd);
        assert!(saved.termios.is_none());
        assert!(saved.stdin_flags.is_none());
        assert!(saved.stdout_flags.is_none());
        assert!(!saved.stdout_is_tty);

        saved.restore_fds(rfd, wfd);

        let mut byte = [0u8; 1];
        let err = reader.read(&mut byte).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn raw_command_handoff_record_validates_assembles_and_rejects_tampering() {
        if !crate::onboarding::testutil::in_child() {
            return crate::onboarding::testutil::run_in_child(
                module_path!(),
                "raw_command_handoff_record_validates_assembles_and_rejects_tampering",
            );
        }
        let home = crate::onboarding::testutil::throwaway_home();
        let workspace = home.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let prompt_file = home.join("handoff.md");
        fs::write(&prompt_file, "Continue phase 2").unwrap();

        let record = create_handoff_command_record(
            "req-1",
            &workspace,
            Some(AgentKind::Claude),
            "echo next",
            Some(&prompt_file),
        )
        .unwrap();
        assert!(record.raw_command);
        assert_eq!(record.source.channel, HANDOFF_SOURCE_CHANNEL);
        assert_eq!(
            record.launch_env.get("ASKHUMAN_HANDOFF_PROMPT_FILE"),
            Some(&prompt_file.to_string_lossy().into_owned())
        );

        let powershell = validate_claim(&record, &record.id).unwrap();
        let cmd = assemble_command(&record, None, powershell.as_deref()).unwrap();
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        #[cfg(unix)]
        assert_eq!(args, vec!["-c", "echo next"]);
        #[cfg(windows)]
        assert!(args.last().map(String::as_str) == Some("echo next"));

        let mut bad_channel = record.clone();
        bad_channel.source.channel = "gui".into();
        bad_channel.payload_sha256 = bad_channel.payload_sha256();
        assert!(validate_claim(&bad_channel, &bad_channel.id).is_err());

        let mut bad_args = record.clone();
        bad_args.prefix_args.clear();
        bad_args.payload_sha256 = bad_args.payload_sha256();
        assert!(validate_claim(&bad_args, &bad_args.id).is_err());

        let mut tampered_flag = record.clone();
        tampered_flag.raw_command = false;
        assert!(validate_claim(&tampered_flag, &tampered_flag.id).is_err());

        let mut with_nul = record.clone();
        with_nul.prefix_args = vec!["-c".into(), "echo\0bad".into()];
        with_nul.payload_sha256 = with_nul.payload_sha256();
        assert!(validate_claim(&with_nul, &with_nul.id).is_err());

        discard_record(&record.id);
        assert!(!record_path(&record.id).exists());
    }
}
