//! Extra config directory ("multi-profile") management for all 7 integrated agents
//! (spec `docs/specs/agent-profiles-and-host-guards.md`, L2).
//!
//! Primary integration directories (`~/.gemini`, `~/.codex`, `~/.claude`, `~/.cursor`, `~/.grok`,
//! `~/.pi/agent`, `~/.dsh`) remain the canonical owner of each agent's integration mode
//! (`None / Cli / Mcp`) and capability preferences. Users may additionally enroll extra config
//! directories — either discovered from the isolated Antigravity homes an external host creates
//! (one per configured provider instance, see `host_providers_dir_in`) or added manually for any
//! agent (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `GROK_HOME`, `PI_CODING_AGENT_DIR`,
//! `CURSOR_CONFIG_DIR`, `GEMINI_HOME`, `DSH_HOME`).
//!
//! Invariants:
//! - AskHuman never writes into a discovered directory until the user explicitly opts in (D3).
//! - Missing extra profile roots are never recreated (`mkdir -p` is refused; reported as
//!   `rootMissing`, P2).
//! - Primary is reconciled first; each enabled extra profile is reconciled independently so a
//!   missing or conflicting extra profile never blocks primary or other healthy profiles (P4).
//! - Switching to `Mode::None` uninstalls managed artifacts from primary and enabled extra
//!   profiles while retaining the saved profile list (P3).
//! - Dev test profiles (`development::session::directory_for`) stay completely isolated and never
//!   read or mutate extra profiles.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::agent_mode::{self, Mode};
use super::agent_rules::{self, AgentTarget, Variant};
use super::{
    agent_ask_question, agent_lifecycle, agent_permission, agent_stop, antigravity_plugin,
    codex_protocol, hook_edit, mcp_config, mutation_lock,
};
use crate::agents::AgentKind;
use crate::paths;

const STORE_VERSION: u32 = 1;
const MAX_DISCOVERY_ENTRIES: usize = 64;

/// Where an enrolled directory came from. Only informational (it picks the default label), so a
/// value this build does not know is read as `Manual` instead of failing the whole store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileSource {
    Discovered,
    #[serde(other)]
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileEntry {
    pub id: String,
    pub agent: String,
    pub root: String,
    pub label: String,
    pub source: ProfileSource,
    pub enabled: bool,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DismissedEntry {
    pub agent: String,
    pub root: String,
    #[serde(default)]
    pub dismissed_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Store {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    profiles: Vec<ProfileEntry>,
    #[serde(default)]
    dismissed: Vec<DismissedEntry>,
}

fn default_version() -> u32 {
    STORE_VERSION
}

/// Un-enrolled isolated directory discovered on disk (currently an external host's isolated
/// Antigravity homes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredProfile {
    pub agent: String,
    pub root: String,
    #[serde(default)]
    pub display_root: String,
    pub label: String,
    pub source: ProfileSource,
}

/// Live status of one configured extra profile for Settings UI, CLI, and `doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraProfileStatus {
    pub id: String,
    pub agent: String,
    pub root: String,
    #[serde(default)]
    pub display_root: String,
    pub label: String,
    pub source: ProfileSource,
    pub enabled: bool,
    /// `"synced" | "outdated" | "notInstalled" | "conflict" | "rootMissing" | "disabled"`
    pub state: String,
    /// Observed on-disk mode in this profile (`"none" | "cli" | "mcp"`).
    pub mode: String,
    pub needs_update: bool,
    pub error: Option<String>,
    pub host_plugin_disabled: bool,
    pub mcp_grant: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct ProfileFailure {
    pub id: String,
    pub label: String,
    pub root: String,
    pub error: String,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn dev_isolated(kind: AgentKind) -> bool {
    crate::development::session::directory_for(kind).is_some()
}

pub(crate) fn kind_for_target(target: AgentTarget) -> AgentKind {
    agent_mode::kind_for_target(target)
}

/// Primary configuration root of `kind` under the user's integration home.
pub fn primary_root(kind: AgentKind) -> PathBuf {
    let home = paths::integration_home();
    let raw = match kind {
        AgentKind::Cursor => home.join(".cursor"),
        AgentKind::Claude => home.join(".claude"),
        AgentKind::Codex => home.join(".codex"),
        AgentKind::Grok => home.join(".grok"),
        AgentKind::Pi => home.join(".pi").join("agent"),
        AgentKind::Antigravity => home.join(".gemini"),
        AgentKind::Dsh => home.join(".dsh"),
    };
    agent_rules::physical_root(raw)
}

/// Deterministic, filename-safe ID for `(kind, canonical_root)`.
pub fn profile_id(kind: AgentKind, canonical_root: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_str().as_bytes());
    hasher.update(b":");
    hasher.update(canonical_root.to_string_lossy().as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    format!("{}-{}", kind.as_str(), &hex[..16])
}

fn strip_antigravity_config_suffix(kind: AgentKind, path: PathBuf) -> PathBuf {
    // P1: If the user pasted `<gemini_root>/config` for Antigravity, normalize to `<gemini_root>`.
    if kind == AgentKind::Antigravity && path.file_name().and_then(|n| n.to_str()) == Some("config")
    {
        if let Some(parent) = path.parent() {
            let looks_like_gemini_root = parent.join("antigravity-acp").is_dir()
                || parent.join("antigravity").is_dir()
                || parent.join("antigravity-cli").is_dir()
                || parent
                    .parent()
                    .and_then(|gp| gp.file_name())
                    .and_then(|n| n.to_str())
                    == Some("antigravity");
            if looks_like_gemini_root {
                return parent.to_path_buf();
            }
        }
    }
    path
}

fn normalize_lookup_path(kind: AgentKind, raw: &str) -> PathBuf {
    let expanded = expand_tilde(raw.trim());
    let physical = agent_rules::physical_root(expanded);
    strip_antigravity_config_suffix(kind, physical)
}

/// Normalize and validate an extra profile root before enrollment.
pub fn normalize_root_for_add(kind: AgentKind, raw: &Path) -> Result<PathBuf> {
    if kind == AgentKind::Antigravity && !cfg!(any(unix, windows)) {
        bail!("Antigravity integration is not supported on this platform");
    }
    let raw_str = raw.to_string_lossy();
    if raw_str.trim().is_empty() || raw_str.contains('\0') {
        bail!("profile directory path cannot be empty");
    }
    let expanded = expand_tilde(raw_str.trim());
    if !expanded.is_absolute() {
        bail!(
            "profile directory must be an absolute path: {}",
            expanded.display()
        );
    }
    if expanded
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        bail!(
            "profile directory must not contain '..': {}",
            expanded.display()
        );
    }
    if !expanded.is_dir() {
        bail!("profile directory does not exist: {}", expanded.display());
    }

    let normalized = strip_antigravity_config_suffix(kind, agent_rules::physical_root(expanded));

    let primary = primary_root(kind);
    if crate::path_identity::equivalent(&normalized.to_string_lossy(), &primary.to_string_lossy()) {
        bail!(
            "{} is already the primary directory for {}",
            normalized.display(),
            kind.label()
        );
    }

    Ok(normalized)
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return paths::integration_home();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return paths::integration_home().join(rest);
    }
    PathBuf::from(raw)
}

fn default_label(kind: AgentKind, root: &Path, source: ProfileSource) -> String {
    let tail = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(kind.as_str());
    match source {
        // A discovered home is named by a hash: the first characters are enough to tell it apart.
        ProfileSource::Discovered => tail.chars().take(8).collect(),
        ProfileSource::Manual => tail.to_string(),
    }
}

fn load_store_from(path: &Path) -> Result<Store> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let store: Store = serde_json::from_slice(&bytes)
                .with_context(|| format!("failed to parse {}", path.display()))?;
            Ok(store)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Store {
            version: STORE_VERSION,
            profiles: Vec::new(),
            dismissed: Vec::new(),
        }),
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn load_store_lenient() -> Store {
    load_store_from(&paths::agent_profiles_file()).unwrap_or_else(|_| Store {
        version: STORE_VERSION,
        profiles: Vec::new(),
        dismissed: Vec::new(),
    })
}

fn save_store_to(path: &Path, store: &Store) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(store)?;
    bytes.push(b'\n');
    hook_edit::atomic_write(path, &bytes)
}

fn same_root(a: &str, b: &str) -> bool {
    crate::path_identity::equivalent(a, b)
}

#[cfg(unix)]
fn is_user_owned_real_dir(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    meta.uid() == unsafe { libc::geteuid() }
}

#[cfg(windows)]
fn is_user_owned_real_dir(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    !meta.file_type().is_symlink() && (meta.file_attributes() & 0x400 == 0) && meta.is_dir()
}

#[cfg(not(any(unix, windows)))]
fn is_user_owned_real_dir(_path: &Path) -> bool {
    false
}

/// Read-only scan for un-enrolled isolated Antigravity homes created by an external host.
pub fn discover_for_agent(kind: AgentKind) -> Vec<DiscoveredProfile> {
    if kind != AgentKind::Antigravity || !cfg!(any(unix, windows)) || dev_isolated(kind) {
        return Vec::new();
    }
    let store = load_store_lenient();
    discover_isolated_homes_in(&paths::integration_home(), &store)
}

// What discovery knows about the external host's data layout. It is string data and nothing else
// here depends on it: one isolated Antigravity home per configured provider instance under
// `<data>/providers/antigravity/<sha256(instanceId)>`, and the instance names in
// `<data>/settings.json`.
const HOST_DATA_DIR: [&str; 2] = [".t3", "userdata"];
const MAX_HOST_SETTINGS_BYTES: u64 = 256 * 1024;

fn host_data_dir_in(home: &Path) -> PathBuf {
    HOST_DATA_DIR
        .iter()
        .fold(home.to_path_buf(), |dir, part| dir.join(part))
}

/// The host's per-provider Antigravity root: one isolated home per configured provider instance.
fn host_providers_dir_in(home: &Path) -> PathBuf {
    host_data_dir_in(home).join("providers").join("antigravity")
}

fn sha256_hex(input: &str) -> String {
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

fn collapse_home_in(home: &Path, path: &Path) -> String {
    if let Ok(rest) = path.strip_prefix(home) {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rest.display())
        };
    }
    let physical_home = agent_rules::physical_root(home.to_path_buf());
    if physical_home != home {
        if let Ok(rest) = path.strip_prefix(&physical_home) {
            return if rest.as_os_str().is_empty() {
                "~".to_string()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}

fn display_root_for(root: &str) -> String {
    collapse_home_in(&paths::integration_home(), Path::new(root))
}

/// Best-effort read-only reverse lookup of the host's provider instance hashes.
///
/// The host derives `<providers dir>/<sha256(instanceId)>` per configured provider instance (not
/// per session). Hashing the known `providerInstances` keys from its `settings.json` (plus the
/// built-in `"antigravity"` instance) lets us show the instance name instead of an opaque hex
/// prefix.
fn host_instance_names_by_hash(home: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert(sha256_hex("antigravity"), "antigravity".to_string());

    let settings_path = host_data_dir_in(home).join("settings.json");
    let Ok(meta) = std::fs::metadata(&settings_path) else {
        return map;
    };
    if !meta.is_file() || meta.len() > MAX_HOST_SETTINGS_BYTES {
        return map;
    }
    let Ok(bytes) = std::fs::read(&settings_path) else {
        return map;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return map;
    };
    if let Some(instances) = value.get("providerInstances").and_then(|v| v.as_object()) {
        for (instance_id, cfg) in instances {
            let trimmed = instance_id.trim();
            if trimmed.is_empty() {
                continue;
            }
            let driver = cfg.get("driver").and_then(|v| v.as_str()).unwrap_or("");
            if driver.is_empty() || driver == "antigravity" {
                map.insert(sha256_hex(trimmed), trimmed.to_string());
            }
        }
    }
    map
}

fn discover_isolated_homes_in(home: &Path, store: &Store) -> Vec<DiscoveredProfile> {
    if !cfg!(any(unix, windows)) {
        return Vec::new();
    }
    let providers = host_providers_dir_in(home);
    let Ok(entries) = std::fs::read_dir(&providers) else {
        return Vec::new();
    };
    let known_names = host_instance_names_by_hash(home);
    let mut discovered = Vec::new();
    for entry in entries.flatten().take(MAX_DISCOVERY_ENTRIES) {
        let candidate = entry.path();
        if !is_user_owned_real_dir(&candidate) {
            continue;
        }
        if !candidate.join("config").is_dir() && !candidate.join("antigravity-acp").is_dir() {
            continue;
        }
        let physical = agent_rules::physical_root(candidate);
        let root_str = physical.to_string_lossy().to_string();
        let already_known =
            store.profiles.iter().any(|p| {
                p.agent == AgentKind::Antigravity.as_str() && same_root(&p.root, &root_str)
            }) || store.dismissed.iter().any(|d| {
                d.agent == AgentKind::Antigravity.as_str() && same_root(&d.root, &root_str)
            });
        if already_known {
            continue;
        }
        let label = physical
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|dir_name| known_names.get(dir_name))
            .cloned()
            .unwrap_or_else(|| {
                default_label(AgentKind::Antigravity, &physical, ProfileSource::Discovered)
            });
        discovered.push(DiscoveredProfile {
            agent: AgentKind::Antigravity.as_str().to_string(),
            display_root: collapse_home_in(home, &physical),
            label,
            root: root_str,
            source: ProfileSource::Discovered,
        });
    }
    discovered.sort_by(|a, b| a.root.cmp(&b.root));
    discovered
}

/// Enabled extra profile roots for `kind` (empty when inside a Dev test profile).
pub fn enabled_roots(kind: AgentKind) -> Vec<PathBuf> {
    if dev_isolated(kind) {
        return Vec::new();
    }
    load_store_lenient()
        .profiles
        .into_iter()
        .filter(|p| p.enabled && p.agent == kind.as_str())
        .map(|p| PathBuf::from(p.root))
        .filter(|p| p.is_dir())
        .collect()
}

/// Return status of all configured extra profiles for `target` relative to `primary_mode`.
pub fn statuses_for_agent(target: AgentTarget, primary_mode: Mode) -> Vec<ExtraProfileStatus> {
    let kind = kind_for_target(target);
    if dev_isolated(kind) {
        return Vec::new();
    }
    load_store_lenient()
        .profiles
        .into_iter()
        .filter(|p| p.agent == kind.as_str())
        .map(|entry| inspect_profile(&entry, target, primary_mode))
        .collect()
}

fn inspect_profile(
    entry: &ProfileEntry,
    target: AgentTarget,
    primary_mode: Mode,
) -> ExtraProfileStatus {
    let kind = kind_for_target(target);
    let root = Path::new(&entry.root);

    let display_root = display_root_for(&entry.root);

    if !entry.enabled {
        return ExtraProfileStatus {
            id: entry.id.clone(),
            agent: entry.agent.clone(),
            root: entry.root.clone(),
            display_root,
            label: entry.label.clone(),
            source: entry.source,
            enabled: false,
            state: "disabled".to_string(),
            mode: "none".to_string(),
            needs_update: false,
            error: None,
            host_plugin_disabled: false,
            mcp_grant: None,
        };
    }

    if !root.is_dir() {
        return ExtraProfileStatus {
            id: entry.id.clone(),
            agent: entry.agent.clone(),
            root: entry.root.clone(),
            display_root,
            label: entry.label.clone(),
            source: entry.source,
            enabled: true,
            state: "rootMissing".to_string(),
            mode: "none".to_string(),
            needs_update: false,
            error: Some(format!("directory does not exist: {}", root.display())),
            host_plugin_disabled: false,
            mcp_grant: None,
        };
    }

    if target == AgentTarget::Antigravity {
        return inspect_antigravity_profile(entry, root, primary_mode);
    }

    paths::with_agent_root(kind, root, || {
        let disk_mode = agent_mode::current(target);
        let updates = agent_mode::artifact_updates(target);
        let stop = agent_stop::status(kind);
        let ask_question = agent_ask_question::status(kind);
        let permission = agent_permission::status(target);
        let lifecycle = agent_lifecycle::status_for_mode(kind, primary_mode);

        let any_outdated = updates.rule
            || updates.hook
            || updates.mcp
            || (stop.supported && stop.outdated)
            || (ask_question.supported && ask_question.outdated)
            || (permission.supported && permission.needs_update)
            || lifecycle.needs_update;

        let (state, needs_update) = if disk_mode != primary_mode {
            if disk_mode == Mode::None && primary_mode != Mode::None {
                ("notInstalled", true)
            } else {
                ("outdated", true)
            }
        } else if any_outdated {
            ("outdated", true)
        } else {
            ("synced", false)
        };

        ExtraProfileStatus {
            id: entry.id.clone(),
            agent: entry.agent.clone(),
            root: entry.root.clone(),
            display_root: display_root.clone(),
            label: entry.label.clone(),
            source: entry.source,
            enabled: true,
            state: state.to_string(),
            mode: disk_mode.as_str().to_string(),
            needs_update,
            error: None,
            host_plugin_disabled: false,
            mcp_grant: None,
        }
    })
}

fn inspect_antigravity_profile(
    entry: &ProfileEntry,
    root: &Path,
    primary_mode: Mode,
) -> ExtraProfileStatus {
    let display_root = display_root_for(&entry.root);
    let conflict = |mode: Mode, error: String| ExtraProfileStatus {
        id: entry.id.clone(),
        agent: entry.agent.clone(),
        root: entry.root.clone(),
        display_root: display_root.clone(),
        label: entry.label.clone(),
        source: entry.source,
        enabled: true,
        state: "conflict".to_string(),
        mode: mode.as_str().to_string(),
        needs_update: false,
        error: Some(error),
        host_plugin_disabled: false,
        mcp_grant: None,
    };
    let snapshot = match antigravity_plugin::snapshot_for_root(root, &entry.id) {
        Ok(snapshot) => snapshot,
        Err(error) => return conflict(Mode::None, error.to_string()),
    };
    let mcp = match mcp_config::antigravity_config_status_for_root(root) {
        Ok(status) => status,
        Err(error) => {
            let mode = match snapshot.variant {
                Some(Variant::Cli) => Mode::Cli,
                Some(Variant::Mcp) => Mode::Mcp,
                None => Mode::None,
            };
            return conflict(mode, error.to_string());
        }
    };

    let mcp_any = mcp.installed || mcp.legacy_present;
    let disk_mode = match snapshot.variant {
        Some(Variant::Cli) => Mode::Cli,
        Some(Variant::Mcp) => Mode::Mcp,
        None if mcp_any => Mode::Mcp,
        None => Mode::None,
    };
    let host = (primary_mode != Mode::None && (snapshot.present() || mcp.installed))
        .then(|| antigravity_plugin::host_view_for_root(root));

    let desired_lifecycle = agent_lifecycle::tracking_wanted(AgentKind::Antigravity);
    let desired_stop = agent_stop::active_in_mode(AgentKind::Antigravity, primary_mode);
    let mcp_synced = match primary_mode {
        Mode::Mcp => {
            mcp.installed && mcp.current && !mcp.legacy_present && !snapshot.has_legacy_mcp_file
        }
        Mode::Cli | Mode::None => {
            !mcp.installed && !mcp.legacy_present && !snapshot.has_legacy_mcp_file
        }
    };

    let (state, needs_update, error) = match snapshot.state {
        antigravity_plugin::State::Conflict => (
            "conflict",
            false,
            snapshot
                .reason
                .or_else(|| Some("plugin directory conflict".to_string())),
        ),
        antigravity_plugin::State::Missing => {
            if primary_mode == Mode::None {
                if mcp_synced {
                    ("synced", false, None)
                } else {
                    ("outdated", true, None)
                }
            } else if mcp_any {
                ("outdated", true, None)
            } else {
                ("notInstalled", true, None)
            }
        }
        antigravity_plugin::State::OwnedCurrent => {
            if primary_mode == Mode::None {
                ("outdated", true, None)
            } else if disk_mode == primary_mode
                && snapshot.lifecycle == desired_lifecycle
                && snapshot.stop == desired_stop
                && mcp_synced
            {
                ("synced", false, None)
            } else {
                ("outdated", true, None)
            }
        }
        antigravity_plugin::State::OwnedOutdated | antigravity_plugin::State::NeedsRepair => {
            ("outdated", true, None)
        }
    };

    ExtraProfileStatus {
        id: entry.id.clone(),
        agent: entry.agent.clone(),
        root: entry.root.clone(),
        display_root,
        label: entry.label.clone(),
        source: entry.source,
        enabled: true,
        state: state.to_string(),
        mode: disk_mode.as_str().to_string(),
        needs_update,
        error,
        host_plugin_disabled: host.is_some_and(|h| h.plugin_disabled),
        mcp_grant: host
            .filter(|_| primary_mode == Mode::Mcp)
            .map(|h| h.mcp_allowed),
    }
}

/// Reconcile a single extra profile to `mode` (and current shared capability preferences).
/// Caller holds `IntegrationMutationLock`. Refuses to create a missing root directory (P2).
pub(crate) fn reconcile_one_unlocked(
    entry: &ProfileEntry,
    target: AgentTarget,
    mode: Mode,
    env: &BTreeMap<String, String>,
) -> Result<()> {
    let kind = kind_for_target(target);
    let root = Path::new(&entry.root);
    if !root.is_dir() {
        bail!(
            "profile directory does not exist (refusing to recreate): {}",
            root.display()
        );
    }

    if target == AgentTarget::Antigravity {
        return agent_mode::reconcile_antigravity_bundle(
            mode,
            || antigravity_plugin::snapshot_for_root(root, &entry.id),
            |install| mcp_config::prepare_antigravity_config_for_root(root, install),
            |request| match request {
                Some(request) => antigravity_plugin::install_for_root(root, &entry.id, request),
                None => antigravity_plugin::uninstall_for_root(root, &entry.id),
            },
        );
    }

    if target == AgentTarget::Codex && mode != Mode::None {
        codex_protocol::ensure_supported()?;
    }

    paths::with_agent_root(kind, root, || {
        agent_mode::set_single_unlocked_with_env(target, mode, env)
    })
}

/// Reconcile every enabled extra profile for `target` independently (P4: partial-failure isolation).
/// Caller holds `IntegrationMutationLock`.
pub(crate) fn reconcile_enabled_unlocked(
    target: AgentTarget,
    mode: Mode,
    env: &BTreeMap<String, String>,
) -> Result<()> {
    let kind = kind_for_target(target);
    if dev_isolated(kind) {
        return Ok(());
    }
    let store = load_store_lenient();
    let mut failures = Vec::new();
    for entry in store
        .profiles
        .iter()
        .filter(|p| p.enabled && p.agent == kind.as_str())
    {
        if let Err(error) = reconcile_one_unlocked(entry, target, mode, env) {
            failures.push(ProfileFailure {
                id: entry.id.clone(),
                label: entry.label.clone(),
                root: entry.root.clone(),
                error: format!("{error:#}"),
            });
        }
    }
    format_failures(&failures)
}

/// Best-effort reconciliation used only by startup migrations (`agent_stop::migrate_outdated`,
/// `agent_ask_question::migrate_outdated`). Never errors or touches missing/conflicting roots.
pub(crate) fn reconcile_outdated_best_effort_unlocked(target: AgentTarget) {
    let kind = kind_for_target(target);
    if dev_isolated(kind) {
        return;
    }
    let primary_mode = primary_mode_for(target).unwrap_or(Mode::None);
    let store = load_store_lenient();
    for entry in store
        .profiles
        .iter()
        .filter(|p| p.enabled && p.agent == kind.as_str())
    {
        let status = inspect_profile(entry, target, primary_mode);
        if status.needs_update && Path::new(&entry.root).is_dir() {
            let _ = reconcile_one_unlocked(entry, target, primary_mode, &BTreeMap::new());
        }
    }
}

fn format_failures(failures: &[ProfileFailure]) -> Result<()> {
    if failures.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = failures
        .iter()
        .map(|f| format!("[{}] {} ({}): {}", f.id, f.label, f.root, f.error))
        .collect();
    Err(anyhow!(
        "primary succeeded, but {} extra profile(s) failed:\n  {}",
        failures.len(),
        lines.join("\n  ")
    ))
}

fn primary_mode_for(target: AgentTarget) -> Result<Mode> {
    agent_mode::current_strict(target)
}

fn find_entry_index(store: &Store, kind: AgentKind, id_or_path: &str) -> Option<usize> {
    let needle = id_or_path.trim();
    if let Some(idx) = store
        .profiles
        .iter()
        .position(|p| p.agent == kind.as_str() && p.id == needle)
    {
        return Some(idx);
    }
    let candidate = normalize_lookup_path(kind, needle);
    let candidate_str = candidate.to_string_lossy().to_string();
    store
        .profiles
        .iter()
        .position(|p| p.agent == kind.as_str() && same_root(&p.root, &candidate_str))
}

/// Add a new extra profile directory. If `enable` is true and the agent is currently integrated
/// (`Mode::Cli | Mode::Mcp`), reconciles the profile immediately.
pub fn add(
    target: AgentTarget,
    raw_root: &Path,
    label: Option<&str>,
    source: ProfileSource,
    enable: bool,
) -> Result<ExtraProfileStatus> {
    let kind = kind_for_target(target);
    let _lock = mutation_lock::IntegrationMutationLock::acquire()?;
    let root = normalize_root_for_add(kind, raw_root)?;
    let root_str = root.to_string_lossy().to_string();

    let store_path = paths::agent_profiles_file();
    let mut store = load_store_from(&store_path)?;

    // If this root already exists, update its label/enabled state only when explicitly called via
    // enable/add of a previously disabled entry; otherwise reject duplicates clearly.
    if store
        .profiles
        .iter()
        .any(|p| p.agent == kind.as_str() && same_root(&p.root, &root_str))
    {
        bail!(
            "profile directory is already added for {}: {}",
            kind.label(),
            root.display()
        );
    }

    let id = profile_id(kind, &root);
    let label = label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_label(kind, &root, source));

    let entry = ProfileEntry {
        id,
        agent: kind.as_str().to_string(),
        root: root_str.clone(),
        label,
        source,
        enabled: enable,
        created_at: now_secs(),
    };

    let primary_mode = primary_mode_for(target)?;
    if enable && primary_mode != Mode::None {
        reconcile_one_unlocked(&entry, target, primary_mode, &BTreeMap::new())?;
    }

    // Re-enrolling a previously dismissed root clears the dismissal.
    store
        .dismissed
        .retain(|d| !(d.agent == kind.as_str() && same_root(&d.root, &root_str)));
    store.profiles.push(entry.clone());
    save_store_to(&store_path, &store)?;

    Ok(inspect_profile(&entry, target, primary_mode))
}

/// Enable or disable an existing extra profile (or enable a discovered isolated home by path).
/// Disabling uninstalls AskHuman-managed artifacts from that profile; on conflict, refuses unless
/// `detach == true` (which removes only AskHuman's ledger without touching disk files).
pub fn set_enabled(
    target: AgentTarget,
    id_or_path: &str,
    enabled: bool,
    detach: bool,
) -> Result<ExtraProfileStatus> {
    let kind = kind_for_target(target);
    let _lock = mutation_lock::IntegrationMutationLock::acquire()?;
    let store_path = paths::agent_profiles_file();
    let mut store = load_store_from(&store_path)?;
    let primary_mode = primary_mode_for(target)?;

    let Some(idx) = find_entry_index(&store, kind, id_or_path) else {
        // Convenience: `agents profile enable antigravity <discovered_path>` enrolls + enables it.
        if enabled {
            let candidate = normalize_lookup_path(kind, id_or_path);
            let discovered = discover_isolated_homes_in(&paths::integration_home(), &store);
            if let Some(found) = discovered.into_iter().find(|d| {
                d.agent == kind.as_str() && same_root(&d.root, &candidate.to_string_lossy())
            }) {
                drop(_lock);
                return add(
                    target,
                    Path::new(&found.root),
                    Some(&found.label),
                    ProfileSource::Discovered,
                    true,
                );
            }
        }
        bail!(
            "extra profile not found for {}: {}",
            kind.label(),
            id_or_path
        );
    };

    let entry = store.profiles[idx].clone();
    if enabled {
        if !Path::new(&entry.root).is_dir() {
            bail!("profile directory does not exist: {}", entry.root);
        }
        if primary_mode != Mode::None {
            reconcile_one_unlocked(&entry, target, primary_mode, &BTreeMap::new())?;
        }
        store.profiles[idx].enabled = true;
    } else {
        cleanup_profile_unlocked(&entry, target, detach)?;
        store.profiles[idx].enabled = false;
    }

    let updated = store.profiles[idx].clone();
    save_store_to(&store_path, &store)?;
    Ok(inspect_profile(&updated, target, primary_mode))
}

/// Uninstall (or detach when `detach == true`) and delete an extra profile entry.
pub fn remove(target: AgentTarget, id_or_path: &str, detach: bool) -> Result<()> {
    let kind = kind_for_target(target);
    let _lock = mutation_lock::IntegrationMutationLock::acquire()?;
    let store_path = paths::agent_profiles_file();
    let mut store = load_store_from(&store_path)?;
    let idx = find_entry_index(&store, kind, id_or_path).ok_or_else(|| {
        anyhow!(
            "extra profile not found for {}: {}",
            kind.label(),
            id_or_path
        )
    })?;
    let entry = store.profiles[idx].clone();

    cleanup_profile_unlocked(&entry, target, detach)?;
    store.profiles.remove(idx);
    save_store_to(&store_path, &store)?;
    Ok(())
}

fn cleanup_profile_unlocked(entry: &ProfileEntry, target: AgentTarget, detach: bool) -> Result<()> {
    let root = Path::new(&entry.root);
    if !root.is_dir() {
        if target == AgentTarget::Antigravity {
            let _ = antigravity_plugin::detach_ledger_for_root(&entry.id);
        }
        return Ok(());
    }
    if detach {
        if target == AgentTarget::Antigravity {
            antigravity_plugin::detach_ledger_for_root(&entry.id)?;
        }
        return Ok(());
    }
    reconcile_one_unlocked(entry, target, Mode::None, &BTreeMap::new())
}

/// Sync a single enabled extra profile to the agent's current primary mode & preferences.
pub fn sync_one(target: AgentTarget, id_or_path: &str) -> Result<ExtraProfileStatus> {
    let kind = kind_for_target(target);
    let _lock = mutation_lock::IntegrationMutationLock::acquire()?;
    let store = load_store_from(&paths::agent_profiles_file())?;
    let idx = find_entry_index(&store, kind, id_or_path).ok_or_else(|| {
        anyhow!(
            "extra profile not found for {}: {}",
            kind.label(),
            id_or_path
        )
    })?;
    let entry = &store.profiles[idx];
    if !entry.enabled {
        bail!(
            "profile {} is disabled; enable it before syncing",
            entry.label
        );
    }
    let primary_mode = primary_mode_for(target)?;
    reconcile_one_unlocked(entry, target, primary_mode, &BTreeMap::new())?;
    Ok(inspect_profile(entry, target, primary_mode))
}

/// Sync all enabled extra profiles for `target` to the agent's current primary mode & preferences.
pub fn sync_all(target: AgentTarget) -> Result<Vec<ExtraProfileStatus>> {
    let _lock = mutation_lock::IntegrationMutationLock::acquire()?;
    let primary_mode = primary_mode_for(target)?;
    reconcile_enabled_unlocked(target, primary_mode, &BTreeMap::new())?;
    Ok(statuses_for_agent(target, primary_mode))
}

/// Dismiss a discovered directory so it no longer surfaces as an enrollment hint (P5).
pub fn dismiss_discovered(target: AgentTarget, raw_root: &Path) -> Result<()> {
    let kind = kind_for_target(target);
    let _lock = mutation_lock::IntegrationMutationLock::acquire()?;
    let physical = normalize_lookup_path(kind, &raw_root.to_string_lossy());
    let root_str = physical.to_string_lossy().to_string();

    let store_path = paths::agent_profiles_file();
    let mut store = load_store_from(&store_path)?;
    if !store
        .dismissed
        .iter()
        .any(|d| d.agent == kind.as_str() && same_root(&d.root, &root_str))
    {
        store.dismissed.push(DismissedEntry {
            agent: kind.as_str().to_string(),
            root: root_str,
            dismissed_at: now_secs(),
        });
        save_store_to(&store_path, &store)?;
    }
    Ok(())
}

/// Reveal an extra profile's config/plugin folder in the OS file manager.
pub fn reveal(target: AgentTarget, id_or_path: &str) -> Result<()> {
    let kind = kind_for_target(target);
    let store = load_store_lenient();
    let idx = find_entry_index(&store, kind, id_or_path).ok_or_else(|| {
        anyhow!(
            "extra profile not found for {}: {}",
            kind.label(),
            id_or_path
        )
    })?;
    let root = PathBuf::from(&store.profiles[idx].root);
    let reveal_target = if target == AgentTarget::Antigravity {
        let plugin = root.join("config/plugins/askhuman");
        if plugin.exists() {
            plugin
        } else if root.join("config").exists() {
            root.join("config")
        } else {
            root
        }
    } else {
        root
    };
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(&reveal_target)
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .arg(&reveal_target)
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open")
            .arg(&reveal_target)
            .spawn();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_id_is_stable_and_filename_safe() {
        let id = profile_id(
            AgentKind::Antigravity,
            Path::new("/Users/test/host-data/providers/antigravity/ac0a3dfd"),
        );
        assert!(id.starts_with("antigravity-"));
        assert_eq!(id.len(), "antigravity-".len() + 16);
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn normalize_antigravity_config_subdir_to_gemini_root() {
        let dir = tempfile::tempdir().unwrap();
        let provider_root = dir.path().join("providers/antigravity/ac0a3dfd");
        let config_dir = provider_root.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(provider_root.join("antigravity-acp")).unwrap();

        let normalized = normalize_root_for_add(AgentKind::Antigravity, &config_dir).unwrap();
        assert_eq!(
            normalized,
            agent_rules::physical_root(provider_root.clone())
        );

        let direct = normalize_root_for_add(AgentKind::Antigravity, &provider_root).unwrap();
        assert_eq!(direct, normalized);
    }

    // On unsupported platforms, enrolling an Antigravity directory is refused before the path is
    // even looked at.
    #[cfg(not(any(unix, windows)))]
    #[test]
    fn an_antigravity_directory_is_refused_off_supported_platforms() {
        let dir = tempfile::tempdir().unwrap();
        let error = normalize_root_for_add(AgentKind::Antigravity, dir.path()).unwrap_err();
        assert!(
            error.to_string().contains("not supported on this platform"),
            "unexpected refusal: {error}"
        );
    }

    #[test]
    fn rejects_relative_missing_and_primary_roots() {
        assert!(normalize_root_for_add(AgentKind::Codex, Path::new("relative/codex")).is_err());
        assert!(normalize_root_for_add(
            AgentKind::Codex,
            Path::new("/nonexistent/askhuman-test-profile-xyz")
        )
        .is_err());

        let primary = primary_root(AgentKind::Codex);
        if primary.is_dir() {
            assert!(normalize_root_for_add(AgentKind::Codex, &primary).is_err());
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn discovers_isolated_antigravity_homes_and_respects_enrolled_and_dismissed() {
        let home = tempfile::tempdir().unwrap();
        let providers = host_providers_dir_in(home.path());
        let p1 = providers.join("ac0a3dfd12345678");
        let p2 = providers.join("deadbeef87654321");
        let ignored_empty = providers.join("empty_dir");
        std::fs::create_dir_all(p1.join("config")).unwrap();
        std::fs::create_dir_all(p2.join("antigravity-acp")).unwrap();
        std::fs::create_dir_all(&ignored_empty).unwrap();

        let empty_store = Store::default();
        let found = discover_isolated_homes_in(home.path(), &empty_store);
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|d| d.label == "ac0a3dfd"));
        assert!(found.iter().any(|d| d.label == "deadbeef"));

        let store_with_one_enrolled_and_one_dismissed = Store {
            version: 1,
            profiles: vec![ProfileEntry {
                id: "ag-1".into(),
                agent: "antigravity".into(),
                root: agent_rules::physical_root(p1).to_string_lossy().to_string(),
                label: "home".into(),
                source: ProfileSource::Discovered,
                enabled: false,
                created_at: 1,
            }],
            dismissed: vec![DismissedEntry {
                agent: "antigravity".into(),
                root: agent_rules::physical_root(p2).to_string_lossy().to_string(),
                dismissed_at: 1,
            }],
        };
        let after =
            discover_isolated_homes_in(home.path(), &store_with_one_enrolled_and_one_dismissed);
        assert!(after.is_empty());
    }

    #[test]
    fn an_unknown_profile_source_is_read_as_manual_without_dropping_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-profiles.json");
        std::fs::write(
            &path,
            r#"{"version":1,"profiles":[{"id":"antigravity-1","agent":"antigravity","root":"/tmp/home","label":"Saved label","source":"from_a_newer_build","enabled":true,"createdAt":1}],"dismissed":[]}"#,
        )
        .unwrap();

        let store = load_store_from(&path).unwrap();
        assert_eq!(store.profiles.len(), 1);
        assert_eq!(store.profiles[0].source, ProfileSource::Manual);
        assert_eq!(store.profiles[0].label, "Saved label");
        assert!(store.profiles[0].enabled);

        assert_eq!(
            serde_json::from_str::<ProfileSource>("\"discovered\"").unwrap(),
            ProfileSource::Discovered
        );
    }

    #[test]
    fn with_agent_root_redirects_paths_and_restores_on_panic() {
        let dir = tempfile::tempdir().unwrap();
        let custom_claude = dir.path().join("claude-custom");
        std::fs::create_dir_all(&custom_claude).unwrap();
        let expected = agent_rules::physical_root(custom_claude.clone());

        paths::with_agent_root(AgentKind::Claude, &custom_claude, || {
            assert_eq!(paths::claude_dir(), expected);
            assert_eq!(paths::claude_json(), expected.join(".claude.json"));
        });
        assert_ne!(paths::claude_dir(), expected);

        let panicked = std::panic::catch_unwind(|| {
            paths::with_agent_root(AgentKind::Codex, &custom_claude, || {
                assert_eq!(paths::codex_dir(), expected);
                panic!("simulated failure");
            });
        });
        assert!(panicked.is_err());
        assert_ne!(paths::codex_dir(), expected);
    }

    #[test]
    fn reconcile_refuses_to_recreate_missing_extra_profile_root() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("vanished-host-instance");
        let entry = ProfileEntry {
            id: "antigravity-missing".into(),
            agent: "antigravity".into(),
            root: missing.to_string_lossy().to_string(),
            label: "vanished".into(),
            source: ProfileSource::Discovered,
            enabled: true,
            created_at: 1,
        };
        let err = reconcile_one_unlocked(
            &entry,
            AgentTarget::Antigravity,
            Mode::Mcp,
            &BTreeMap::new(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("refusing to recreate"));
        assert!(!missing.exists());

        let status = inspect_profile(&entry, AgentTarget::Antigravity, Mode::Mcp);
        assert_eq!(status.state, "rootMissing");
        assert!(!status.needs_update);
        assert!(status.error.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn normalize_lookup_path_resolves_symlinks_and_antigravity_config_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let real_root = dir.path().join("providers/antigravity/ac0a3dfd");
        std::fs::create_dir_all(real_root.join("config")).unwrap();
        std::fs::create_dir_all(real_root.join("antigravity-acp")).unwrap();

        let alias_parent = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path().join("providers"), &alias_parent).unwrap();
        let via_symlink = alias_parent.join("antigravity/ac0a3dfd");
        let via_symlink_config = via_symlink.join("config");

        let expected = agent_rules::physical_root(real_root);
        assert_eq!(
            normalize_lookup_path(AgentKind::Antigravity, &via_symlink.to_string_lossy()),
            expected
        );
        assert_eq!(
            normalize_lookup_path(
                AgentKind::Antigravity,
                &via_symlink_config.to_string_lossy()
            ),
            expected
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolves_instance_names_from_hash_and_collapses_home_prefix() {
        let home = tempfile::tempdir().unwrap();
        let data = host_data_dir_in(home.path());
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("settings.json"),
            r#"{"providerInstances":{"antigravity":{"driver":"antigravity"},"antigravity-work":{"driver":"antigravity"}}}"#,
        )
        .unwrap();

        let providers = host_providers_dir_in(home.path());
        let default_hash = sha256_hex("antigravity");
        let work_hash = sha256_hex("antigravity-work");
        let unknown_hash = "deadbeef0123456789";
        std::fs::create_dir_all(providers.join(&default_hash).join("config")).unwrap();
        std::fs::create_dir_all(providers.join(&work_hash).join("antigravity-acp")).unwrap();
        std::fs::create_dir_all(providers.join(unknown_hash).join("config")).unwrap();

        let found = discover_isolated_homes_in(home.path(), &Store::default());
        assert_eq!(found.len(), 3);
        let default_item = found
            .iter()
            .find(|d| d.root.ends_with(&default_hash))
            .unwrap();
        assert_eq!(default_item.label, "antigravity");
        // The home prefix is collapsed to `~`; the rest of the path is shown as it is on disk.
        assert!(default_item.display_root.starts_with("~/"));
        assert!(default_item.display_root.ends_with(&default_hash));
        assert!(!default_item
            .display_root
            .contains(&*home.path().to_string_lossy()));

        let work_item = found.iter().find(|d| d.root.ends_with(&work_hash)).unwrap();
        assert_eq!(work_item.label, "antigravity-work");

        let unknown_item = found
            .iter()
            .find(|d| d.root.ends_with(unknown_hash))
            .unwrap();
        assert_eq!(unknown_item.label, "deadbeef");
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_extra_profile_manages_global_mcp_plugin_migration_and_conflicts() {
        use std::os::unix::fs::PermissionsExt;
        const CHILD: &str = "ASKHUMAN_TEST_ANTIGRAVITY_PROFILE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().canonicalize().unwrap();
            let state = home.join("state");
            std::fs::create_dir(&state).unwrap();
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "integrations::agent_profiles::tests::antigravity_extra_profile_manages_global_mcp_plugin_migration_and_conflicts",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("HOME", &home)
                .env(
                    crate::development::routing::TARGET_ENV,
                    crate::development::testkit::isolated_target_json(&state),
                )
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "stdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        let target = AgentTarget::Antigravity;
        agent_mode::set(target, Mode::Mcp).unwrap();

        let extra_root = paths::integration_home().join("extra-gemini");
        std::fs::create_dir_all(extra_root.join("config")).unwrap();
        let extra_mcp = paths::antigravity_mcp_config_json_in_root(&extra_root);
        let extra_plugin = extra_root.join("config/plugins/askhuman");
        std::fs::write(
            &extra_mcp,
            "{\n  // profile comment\n  \"mcpServers\": {\n    \"other\": {\"command\": \"x\"},\n    \"askhuman\": {\"command\": \"/old\", \"args\": [\"mcp\"]}\n  }\n}\n",
        )
        .unwrap();

        // Enrolling in MCP mode writes global `askhuman_mcp`, retires legacy `askhuman`, and
        // installs the plugin without `plugins/askhuman/mcp_config.json`.
        let added = add(
            target,
            &extra_root,
            Some("Extra AG"),
            ProfileSource::Manual,
            true,
        )
        .unwrap();
        assert_eq!(added.state, "synced");
        assert_eq!(added.mode, "mcp");
        assert!(!added.needs_update);
        assert!(!extra_plugin.join("mcp_config.json").exists());
        let text = std::fs::read_to_string(&extra_mcp).unwrap();
        assert!(text.contains("// profile comment"));
        let v: serde_json::Value =
            jsonc_parser::parse_to_serde_value(&text, &Default::default()).unwrap();
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert!(v["mcpServers"].get("askhuman").is_none());
        assert_eq!(v["mcpServers"]["askhuman_mcp"]["timeoutSeconds"], 86400);
        assert_eq!(
            v["mcpServers"]["askhuman_mcp"]["tools"]["ask"]["eager"],
            true
        );
        assert_eq!(
            v["mcpServers"]["askhuman_mcp"]["tools"]["ask"]["background"],
            "off"
        );
        assert_eq!(
            v["mcpServers"]["askhuman_mcp"]["tools"]["show_last"]["eager"],
            true
        );

        // Removing `askhuman_mcp` marks the extra profile outdated until synced.
        std::fs::write(
            &extra_mcp,
            "{\n  // profile comment\n  \"mcpServers\": {\"other\": {\"command\": \"x\"}}\n}\n",
        )
        .unwrap();
        let drifted = statuses_for_agent(target, Mode::Mcp);
        assert_eq!(drifted[0].state, "outdated");
        assert!(drifted[0].needs_update);
        let resynced = sync_one(target, &added.id).unwrap();
        assert_eq!(resynced.state, "synced");
        assert!(!resynced.needs_update);

        // Legacy plugin-embedded `mcp_config.json` in an extra profile is flagged outdated and
        // cleanly retired on sync while keeping global `askhuman_mcp`.
        let legacy_bytes = b"{\"mcpServers\":{\"mcp\":{\"command\":\"/old\"}}}\n";
        std::fs::write(extra_plugin.join("mcp_config.json"), legacy_bytes).unwrap();
        let extra_ledger =
            paths::antigravity_extra_plugin_ledger_in(&paths::config_dir(), &added.id);
        let mut ledger: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&extra_ledger).unwrap()).unwrap();
        ledger["files"]["mcp_config.json"] =
            serde_json::Value::String(format!("{:x}", Sha256::digest(legacy_bytes)));
        std::fs::write(&extra_ledger, serde_json::to_vec_pretty(&ledger).unwrap()).unwrap();
        let legacy_status = statuses_for_agent(target, Mode::Mcp);
        assert_eq!(legacy_status[0].state, "outdated");
        assert!(legacy_status[0].needs_update);
        let migrated = sync_one(target, &added.id).unwrap();
        assert_eq!(migrated.state, "synced");
        assert!(!extra_plugin.join("mcp_config.json").exists());

        // Switching primary mode to CLI removes `askhuman_mcp` from the extra profile too.
        agent_mode::set(target, Mode::Cli).unwrap();
        let after_cli = statuses_for_agent(target, Mode::Cli);
        assert_eq!(after_cli[0].state, "synced");
        assert_eq!(after_cli[0].mode, "cli");
        let v: serde_json::Value = jsonc_parser::parse_to_serde_value(
            &std::fs::read_to_string(&extra_mcp).unwrap(),
            &Default::default(),
        )
        .unwrap();
        assert!(v["mcpServers"].get("askhuman_mcp").is_none());
        assert_eq!(v["mcpServers"]["other"]["command"], "x");

        // Malformed `<root>/config/mcp_config.json` surfaces as conflict.
        let saved_mcp = std::fs::read_to_string(&extra_mcp).unwrap();
        std::fs::write(&extra_mcp, "{ bad json").unwrap();
        let conflict = statuses_for_agent(target, Mode::Cli);
        assert_eq!(conflict[0].state, "conflict");
        assert!(conflict[0].error.is_some());
        std::fs::write(&extra_mcp, saved_mcp).unwrap();

        // Back to MCP, then disabling removes both plugin and `askhuman_mcp` while keeping `other`.
        agent_mode::set(target, Mode::Mcp).unwrap();
        let disabled = set_enabled(target, &added.id, false, false).unwrap();
        assert_eq!(disabled.state, "disabled");
        assert!(!extra_plugin.exists());
        let v: serde_json::Value = jsonc_parser::parse_to_serde_value(
            &std::fs::read_to_string(&extra_mcp).unwrap(),
            &Default::default(),
        )
        .unwrap();
        assert!(v["mcpServers"].get("askhuman_mcp").is_none());
        assert_eq!(v["mcpServers"]["other"]["command"], "x");

        // Re-enable, then detach removes only the ledger without touching disk files.
        set_enabled(target, &added.id, true, false).unwrap();
        assert!(extra_plugin.exists());
        remove(target, &added.id, true).unwrap();
        assert!(extra_plugin.exists());
        let v: serde_json::Value = jsonc_parser::parse_to_serde_value(
            &std::fs::read_to_string(&extra_mcp).unwrap(),
            &Default::default(),
        )
        .unwrap();
        assert!(v["mcpServers"].get("askhuman_mcp").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn corrupted_primary_mcp_config_aborts_lifecycle_and_stop_toggles_without_touching_extra_profiles(
    ) {
        use std::os::unix::fs::PermissionsExt;
        const CHILD: &str = "ASKHUMAN_TEST_ANTIGRAVITY_CORRUPT_PRIMARY_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().canonicalize().unwrap();
            let state = home.join("state");
            std::fs::create_dir(&state).unwrap();
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "integrations::agent_profiles::tests::corrupted_primary_mcp_config_aborts_lifecycle_and_stop_toggles_without_touching_extra_profiles",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("HOME", &home)
                .env(
                    crate::development::routing::TARGET_ENV,
                    crate::development::testkit::isolated_target_json(&state),
                )
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "stdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        let target = AgentTarget::Antigravity;
        let kind = AgentKind::Antigravity;
        agent_mode::set(target, Mode::Mcp).unwrap();

        let extra_root = paths::integration_home().join("healthy-extra-gemini");
        std::fs::create_dir_all(extra_root.join("config")).unwrap();
        let added = add(
            target,
            &extra_root,
            Some("Healthy Extra"),
            ProfileSource::Manual,
            true,
        )
        .unwrap();
        assert_eq!(added.state, "synced");

        let extra_plugin = extra_root.join("config/plugins/askhuman");
        let extra_mcp = paths::antigravity_mcp_config_json_in_root(&extra_root);
        let extra_mcp_before = std::fs::read_to_string(&extra_mcp).unwrap();
        assert!(extra_plugin.is_dir());
        assert!(extra_mcp_before.contains("askhuman_mcp"));

        // Corrupt primary `~/.gemini/config/mcp_config.json`.
        let primary_mcp = paths::antigravity_mcp_config_json();
        std::fs::write(&primary_mcp, "{ bad json").unwrap();

        // Toggling lifecycle or stop in either direction must fail strictly without collapsing
        // primary mode to `Mode::None` or uninstalling healthy extra profiles.
        assert!(agent_lifecycle::set_enabled(kind, false).is_err());
        assert!(agent_lifecycle::set_enabled(kind, true).is_err());
        assert!(agent_stop::set_enabled(kind, true).is_err());
        assert!(agent_stop::set_enabled(kind, false).is_err());
        assert!(agent_stop::reconcile_current_mode_unlocked(kind).is_err());

        // Preferences and healthy extra profile must remain untouched.
        assert_eq!(agent_lifecycle::preference(kind), Some(true));
        assert!(!agent_stop::enabled(kind));
        assert!(extra_plugin.join("rules/AGENTS.md").is_file());
        assert!(extra_plugin.join("hooks.json").is_file());
        assert_eq!(
            std::fs::read_to_string(&extra_mcp).unwrap(),
            extra_mcp_before
        );
        let after = statuses_for_agent(target, Mode::Mcp);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].state, "synced");
        assert_eq!(after[0].mode, "mcp");
    }
}
