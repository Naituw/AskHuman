//! Workspace index for IM-created Agent tasks.
//!
//! The initial index is recovered from recent local session metadata. This is a read-only scan:
//! it never starts an Agent and never writes into any Agent-owned directory.

use super::AgentKind;
use crate::paths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_INDEXED: usize = 50;
const MAX_SCAN_FILES_PER_AGENT: usize = 300;
const MAX_JSONL_LINES: usize = 24;
/// Half-life for workspace frecency decay (7 days).
const FRECENCY_HALF_LIFE_SECS: f64 = 7.0 * 24.0 * 3600.0;
/// Unpinned linked git worktrees are down-weighted so temporary branches do not crowd out
/// primary repositories in the top frequent cards while active worktrees stay easy to reach.
const LINKED_WORKTREE_WEIGHT: f64 = 0.2;
/// Coalesce live hook touches within 30 minutes so repeated turns inside one session count once.
const HOOK_COALESCE_SECS: u64 = 30 * 60;
/// Cap stored timestamps per workspace in each activity bucket.
const MAX_ACTIVITY_EVENTS: usize = 128;
/// Drop activity timestamps older than 90 days when compacting.
const MAX_ACTIVITY_AGE_SECS: u64 = 90 * 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub path: String,
    pub label: String,
    pub last_used_at: u64,
    #[serde(default)]
    pub agents: Vec<AgentKind>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct WorkspaceFile {
    workspaces: Vec<Workspace>,
    /// Session timestamps from the latest read-only cold scan, keyed by normalized path identity.
    /// Replaced wholesale on each `refresh()` so repeated refreshes stay idempotent.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    scan_activity: HashMap<String, Vec<u64>>,
    /// Live session touches recorded by `add()`, coalesced by `HOOK_COALESCE_SECS`.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    hook_activity: HashMap<String, Vec<u64>>,
}

pub fn list() -> Vec<Workspace> {
    load().workspaces
}

/// Merge a bounded cold scan into the persistent index and return launchable entries.
pub fn refresh() -> Vec<Workspace> {
    let Ok(_lock) = WorkspaceLock::acquire() else {
        return list()
            .into_iter()
            .filter(|workspace| !workspace.hidden)
            .collect();
    };
    let existing_state = load();
    let mut by_path: HashMap<String, Workspace> = HashMap::new();
    for workspace in existing_state.workspaces {
        let key = crate::path_identity::key(&workspace.path);
        if let Some(existing) = by_path.get_mut(&key) {
            merge_workspace(existing, workspace);
        } else {
            by_path.insert(key, workspace);
        }
    }
    let mut hook_activity: HashMap<String, Vec<u64>> = HashMap::new();
    for (raw_key, events) in existing_state.hook_activity {
        let key = crate::path_identity::key(&raw_key);
        hook_activity.entry(key).or_default().extend(events);
    }
    let mut scan_activity: HashMap<String, Vec<u64>> = HashMap::new();
    let mut canonical_cache: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    for (path, kind, timestamp) in scan_recent() {
        let canonical = canonical_cache
            .entry(path)
            .or_insert_with_key(|raw| fs::canonicalize(raw).ok().filter(|p| p.is_dir()))
            .clone();
        let Some(canonical) = canonical else {
            continue;
        };
        let path = canonical.to_string_lossy().to_string();
        let key = crate::path_identity::key(&path);
        let entry = by_path.entry(key.clone()).or_insert_with(|| Workspace {
            label: workspace_label(&canonical),
            path,
            last_used_at: timestamp,
            agents: Vec::new(),
            pinned: false,
            hidden: false,
        });
        entry.last_used_at = entry.last_used_at.max(timestamp);
        if !entry.agents.contains(&kind) {
            entry.agents.push(kind);
        }
        if timestamp > 0 {
            scan_activity.entry(key).or_default().push(timestamp);
        }
    }
    let now = epoch_secs(SystemTime::now());
    let mut workspaces: Vec<_> = by_path
        .into_values()
        .filter(|w| Path::new(&w.path).is_dir())
        .collect();
    for events in scan_activity.values_mut() {
        compact_timestamps(events, now);
    }
    for events in hook_activity.values_mut() {
        compact_timestamps(events, now);
    }
    sort_workspaces_with_activity(&mut workspaces, &scan_activity, &hook_activity, now);
    workspaces.truncate(MAX_INDEXED);
    let mut state = WorkspaceFile {
        workspaces: workspaces.clone(),
        scan_activity,
        hook_activity,
    };
    prune_activity(&mut state, now);
    let _ = save(&state);
    workspaces.into_iter().filter(|w| !w.hidden).collect()
}

pub fn add(path: &Path, pinned: bool) -> Result<Workspace, String> {
    let _lock = WorkspaceLock::acquire().map_err(|e| e.to_string())?;
    let canonical = fs::canonicalize(path).map_err(|e| e.to_string())?;
    if !canonical.is_dir() {
        return Err("workspace is not a directory".to_string());
    }
    let path_text = canonical.to_string_lossy().to_string();
    let mut state = load();
    let now = epoch_secs(SystemTime::now());
    let key = crate::path_identity::key(&path_text);
    let value = if let Some(existing) = state
        .workspaces
        .iter_mut()
        .find(|w| crate::path_identity::equivalent(&w.path, &path_text))
    {
        existing.hidden = false;
        existing.pinned |= pinned;
        existing.last_used_at = existing.last_used_at.max(now);
        existing.clone()
    } else {
        let value = Workspace {
            path: path_text,
            label: workspace_label(&canonical),
            last_used_at: now,
            agents: Vec::new(),
            pinned,
            hidden: false,
        };
        state.workspaces.push(value.clone());
        value
    };
    record_hook_touch(state.hook_activity.entry(key).or_default(), now);
    sort_workspaces_with_activity(
        &mut state.workspaces,
        &state.scan_activity,
        &state.hook_activity,
        now,
    );
    if state.workspaces.len() > MAX_INDEXED {
        // Ensure a workspace that `add()` succeeded in adding/updating is never immediately
        // truncated away when MAX_INDEXED existing workspaces already have higher frecency.
        if let Some(pos) = state
            .workspaces
            .iter()
            .position(|w| crate::path_identity::equivalent(&w.path, &value.path))
        {
            if pos >= MAX_INDEXED {
                let kept = state.workspaces.remove(pos);
                state.workspaces.truncate(MAX_INDEXED - 1);
                state.workspaces.push(kept);
            } else {
                state.workspaces.truncate(MAX_INDEXED);
            }
        } else {
            state.workspaces.truncate(MAX_INDEXED);
        }
    }
    prune_activity(&mut state, now);
    save(&state).map_err(|e| e.to_string())?;
    Ok(value)
}

pub fn set_pinned(path: &str, pinned: bool) -> Result<(), String> {
    let _lock = WorkspaceLock::acquire().map_err(|e| e.to_string())?;
    mutate(path, |w| w.pinned = pinned)
}

pub fn set_hidden(path: &str, hidden: bool) -> Result<(), String> {
    let _lock = WorkspaceLock::acquire().map_err(|e| e.to_string())?;
    mutate(path, |w| w.hidden = hidden)
}

pub fn forget(path: &str) -> Result<(), String> {
    let _lock = WorkspaceLock::acquire().map_err(|e| e.to_string())?;
    let mut state = load();
    state
        .workspaces
        .retain(|w| !crate::path_identity::equivalent(&w.path, path));
    prune_activity(&mut state, epoch_secs(SystemTime::now()));
    save(&state).map_err(|e| e.to_string())
}

/// Holds the cross-process workspace lock until dropped.
struct WorkspaceLock {
    _guard: crate::file_lock::FileLock,
}

impl WorkspaceLock {
    fn acquire() -> std::io::Result<Self> {
        crate::file_lock::FileLock::exclusive(&paths::agent_workspaces_lock())
            .map(|guard| Self { _guard: guard })
    }
}

fn mutate(path: &str, f: impl FnOnce(&mut Workspace)) -> Result<(), String> {
    let mut state = load();
    let Some(item) = state
        .workspaces
        .iter_mut()
        .find(|w| crate::path_identity::equivalent(&w.path, path))
    else {
        return Err("workspace not found".to_string());
    };
    f(item);
    let now = epoch_secs(SystemTime::now());
    sort_workspaces_with_activity(
        &mut state.workspaces,
        &state.scan_activity,
        &state.hook_activity,
        now,
    );
    prune_activity(&mut state, now);
    save(&state).map_err(|e| e.to_string())
}

fn load() -> WorkspaceFile {
    fs::read_to_string(paths::agent_workspaces_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(state: &WorkspaceFile) -> std::io::Result<()> {
    let path = paths::agent_workspaces_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4()));
    fs::write(&tmp, serde_json::to_vec_pretty(state).unwrap_or_default())?;
    fs::rename(tmp, path)
}

#[cfg(test)]
fn sort_workspaces(items: &mut [Workspace]) {
    sort_workspaces_with_activity(
        items,
        &HashMap::new(),
        &HashMap::new(),
        epoch_secs(SystemTime::now()),
    );
}

fn sort_workspaces_with_activity(
    items: &mut [Workspace],
    scan_activity: &HashMap<String, Vec<u64>>,
    hook_activity: &HashMap<String, Vec<u64>>,
    now: u64,
) {
    let scores: HashMap<String, u64> = items
        .iter()
        .map(|workspace| {
            let key = crate::path_identity::key(&workspace.path);
            let scan = scan_activity.get(&key).map(Vec::as_slice).unwrap_or(&[]);
            let hooks = hook_activity.get(&key).map(Vec::as_slice).unwrap_or(&[]);
            let merged = combined_activity(scan, hooks);
            let linked_wt = is_linked_git_worktree(Path::new(&workspace.path));
            let score = frecency_micro(
                &merged,
                workspace.last_used_at,
                now,
                linked_wt,
                workspace.pinned,
            );
            (key, score)
        })
        .collect();
    items.sort_by(|a, b| {
        let key_a = crate::path_identity::key(&a.path);
        let key_b = crate::path_identity::key(&b.path);
        let score_a = scores.get(&key_a).copied().unwrap_or(0);
        let score_b = scores.get(&key_b).copied().unwrap_or(0);
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| score_b.cmp(&score_a))
            .then_with(|| b.last_used_at.cmp(&a.last_used_at))
            .then_with(|| key_a.cmp(&key_b))
    });
}

fn compact_timestamps(events: &mut Vec<u64>, now: u64) {
    events.retain(|&ts| ts > 0 && now.saturating_sub(ts) <= MAX_ACTIVITY_AGE_SECS);
    events.sort_unstable_by(|a, b| b.cmp(a));
    events.truncate(MAX_ACTIVITY_EVENTS);
}

fn record_hook_touch(events: &mut Vec<u64>, now: u64) {
    compact_timestamps(events, now);
    if let Some(latest) = events.first_mut() {
        if now.abs_diff(*latest) <= HOOK_COALESCE_SECS {
            *latest = (*latest).max(now);
            return;
        }
    }
    events.insert(0, now);
    events.truncate(MAX_ACTIVITY_EVENTS);
}

fn combined_activity(scan: &[u64], hooks: &[u64]) -> Vec<u64> {
    let mut scan_sorted: Vec<u64> = scan.iter().copied().filter(|&ts| ts > 0).collect();
    let mut hook_sorted: Vec<u64> = hooks.iter().copied().filter(|&ts| ts > 0).collect();
    scan_sorted.sort_unstable();
    hook_sorted.sort_unstable();
    let mut out = Vec::with_capacity(scan_sorted.len() + hook_sorted.len());
    let (mut i, mut j) = (0usize, 0usize);
    while i < scan_sorted.len() && j < hook_sorted.len() {
        let s = scan_sorted[i];
        let h = hook_sorted[j];
        if s.abs_diff(h) <= HOOK_COALESCE_SECS {
            // One-to-one match within the coalescing window so a single scan timestamp cannot
            // suppress two distinct hook blocks on opposite sides of it.
            out.push(s.max(h));
            i += 1;
            j += 1;
        } else if s < h {
            out.push(s);
            i += 1;
        } else {
            out.push(h);
            j += 1;
        }
    }
    out.extend_from_slice(&scan_sorted[i..]);
    out.extend_from_slice(&hook_sorted[j..]);
    out
}

fn frecency_micro(
    timestamps: &[u64],
    last_used_at: u64,
    now: u64,
    linked_worktree: bool,
    pinned: bool,
) -> u64 {
    let decay = |ts: u64| -> f64 {
        let age = now.saturating_sub(ts) as f64;
        0.5_f64.powf(age / FRECENCY_HALF_LIFE_SECS)
    };
    let raw: f64 = if !timestamps.is_empty() {
        timestamps
            .iter()
            .filter(|&&ts| ts > 0)
            .map(|&ts| decay(ts))
            .sum()
    } else if last_used_at > 0 {
        decay(last_used_at)
    } else {
        0.0
    };
    let weighted = if linked_worktree && !pinned {
        raw * LINKED_WORKTREE_WEIGHT
    } else {
        raw
    };
    if !weighted.is_finite() || weighted <= 0.0 {
        0
    } else {
        (weighted * 1_000_000.0).round().min(u64::MAX as f64) as u64
    }
}

/// Returns true when `path` is a linked git worktree: `.git` is a regular file whose `gitdir:`
/// resolves to a directory carrying Git's worktree admin files (`commondir` and a `gitdir`
/// backpointer resolving back to `<path>/.git`). Handles relative/symlinked gitdirs and bare
/// repositories without a `.git` suffix while excluding main repos and submodules (including
/// submodules nested inside linked worktrees).
fn is_linked_git_worktree(path: &Path) -> bool {
    let dot_git = path.join(".git");
    let Ok(meta) = fs::symlink_metadata(&dot_git) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 4096 {
        return false;
    }
    let Ok(content) = fs::read_to_string(&dot_git) else {
        return false;
    };
    let Some(raw_gitdir) = content
        .lines()
        .next()
        .and_then(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let gitdir_path = {
        let p = Path::new(raw_gitdir);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            path.join(p)
        }
    };
    let commondir_file = gitdir_path.join("commondir");
    let backpointer_file = gitdir_path.join("gitdir");
    if !commondir_file.is_file() || !backpointer_file.is_file() {
        return false;
    }
    let Ok(backpointer_meta) = fs::symlink_metadata(&backpointer_file) else {
        return false;
    };
    if !backpointer_meta.is_file() || backpointer_meta.len() > 4096 {
        return false;
    }
    let Ok(backpointer_raw) = fs::read_to_string(&backpointer_file) else {
        return false;
    };
    let Some(backpointer_str) = backpointer_raw
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let resolved_backpointer = {
        let p = Path::new(backpointer_str);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            gitdir_path.join(p)
        }
    };
    let canonical_dot_git = fs::canonicalize(&dot_git).unwrap_or(dot_git);
    let canonical_backpointer =
        fs::canonicalize(&resolved_backpointer).unwrap_or(resolved_backpointer);
    crate::path_identity::equivalent(
        &canonical_dot_git.to_string_lossy(),
        &canonical_backpointer.to_string_lossy(),
    )
}

fn prune_activity(state: &mut WorkspaceFile, now: u64) {
    let live: HashSet<String> = state
        .workspaces
        .iter()
        .map(|w| crate::path_identity::key(&w.path))
        .collect();
    state.scan_activity.retain(|k, events| {
        if !live.contains(k) {
            return false;
        }
        compact_timestamps(events, now);
        !events.is_empty()
    });
    state.hook_activity.retain(|k, events| {
        if !live.contains(k) {
            return false;
        }
        compact_timestamps(events, now);
        !events.is_empty()
    });
}

fn merge_workspace(existing: &mut Workspace, incoming: Workspace) {
    if incoming.last_used_at > existing.last_used_at {
        existing.path = incoming.path.clone();
        existing.label = incoming.label.clone();
    }
    existing.last_used_at = existing.last_used_at.max(incoming.last_used_at);
    existing.pinned |= incoming.pinned;
    existing.hidden &= incoming.hidden;
    for agent in incoming.agents {
        if !existing.agents.contains(&agent) {
            existing.agents.push(agent);
        }
    }
}

fn workspace_label(path: &Path) -> String {
    if let Some(label) = path
        .file_name()
        .and_then(|v| v.to_str())
        .filter(|v| !v.is_empty())
    {
        label.to_string()
    } else {
        path.to_string_lossy().to_string()
    }
}

fn scan_recent() -> Vec<(PathBuf, AgentKind, u64)> {
    let mut out = Vec::new();
    scan_jsonl(
        &paths::claude_dir().join("projects"),
        AgentKind::Claude,
        &mut out,
        |value| value.get("cwd").and_then(Value::as_str).map(PathBuf::from),
    );
    scan_jsonl(
        &paths::codex_dir().join("sessions"),
        AgentKind::Codex,
        &mut out,
        |value| {
            (value.get("type").and_then(Value::as_str) == Some("session_meta"))
                .then(|| value.pointer("/payload/cwd").and_then(Value::as_str))
                .flatten()
                .map(PathBuf::from)
        },
    );
    scan_grok(&mut out);
    scan_jsonl(
        &paths::pi_sessions_dir(),
        AgentKind::Pi,
        &mut out,
        |value| {
            (value.get("type").and_then(Value::as_str) == Some("session")
                && value.get("version").and_then(Value::as_u64) == Some(3))
            .then(|| value.get("cwd").and_then(Value::as_str))
            .flatten()
            .map(PathBuf::from)
        },
    );
    scan_cursor(&mut out);
    out.extend(
        super::antigravity_workspaces::recent_workspace_events()
            .into_iter()
            .map(|(path, used)| (path, AgentKind::Antigravity, used)),
    );
    scan_dsh(&paths::dsh_dir(), &mut out);
    out
}

/// The projects DeepSeek Harness keeps in its own table (`storages/workspace.json`), with when
/// each was last touched. Read-only, like every other scan here.
fn scan_dsh(home: &Path, out: &mut Vec<(PathBuf, AgentKind, u64)>) {
    use std::io::Read;
    let Ok(file) = fs::File::open(home.join("storages").join("workspace.json")) else {
        return;
    };
    let Ok(value) = serde_json::from_reader::<_, Value>(file.take(4 * 1024 * 1024)) else {
        return;
    };
    let Some(workspaces) = value
        .pointer("/tables/workspaces")
        .and_then(Value::as_object)
    else {
        return;
    };
    for workspace in workspaces.values() {
        let Some(path) = workspace.get("path").and_then(Value::as_str) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        // `updatedAt` is in milliseconds.
        let used = ["updatedAt", "createdAt"]
            .into_iter()
            .find_map(|key| workspace.get(key).and_then(Value::as_u64))
            .map_or(0, |millis| millis / 1000);
        out.push((PathBuf::from(path), AgentKind::Dsh, used));
    }
}

fn scan_jsonl(
    root: &Path,
    kind: AgentKind,
    out: &mut Vec<(PathBuf, AgentKind, u64)>,
    extract: impl Fn(&Value) -> Option<PathBuf>,
) {
    for (path, modified) in recent_files(root, Some("jsonl"), MAX_SCAN_FILES_PER_AGENT) {
        let Ok(file) = fs::File::open(path) else {
            continue;
        };
        for line in BufReader::new(file)
            .lines()
            .map_while(Result::ok)
            .take(MAX_JSONL_LINES)
        {
            let Some(cwd) = serde_json::from_str::<Value>(&line)
                .ok()
                .and_then(|value| extract(&value))
            else {
                continue;
            };
            out.push((cwd, kind, modified));
            break;
        }
    }
}

fn scan_grok(out: &mut Vec<(PathBuf, AgentKind, u64)>) {
    let root = paths::home().join(".grok").join("sessions");
    for (path, modified) in recent_files(&root, Some("json"), MAX_SCAN_FILES_PER_AGENT) {
        if path.file_name().and_then(|v| v.to_str()) != Some("summary.json") {
            continue;
        }
        if let Some(cwd) = fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| {
                value
                    .pointer("/info/cwd")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
            })
        {
            out.push((cwd, AgentKind::Grok, modified));
        }
    }
}

fn read_molten_sidebar_workspaces(molten_dir: &Path) -> Vec<(PathBuf, u64)> {
    use std::io::Read;
    let Ok(file) = fs::File::open(molten_dir.join("sidebar-state.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_reader::<_, Value>(file.take(4 * 1024 * 1024)) else {
        return Vec::new();
    };
    let Some(items) = value.get("workspaces").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut by_path = HashMap::<PathBuf, u64>::new();
    for item in items {
        let Some(raw_path) = item
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let path = PathBuf::from(raw_path);
        if !path.is_absolute() || !path.is_dir() {
            continue;
        }
        let updated = item
            .get("lastUsedAtMs")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            / 1000;
        by_path
            .entry(path)
            .and_modify(|current| *current = (*current).max(updated))
            .or_insert(updated);
    }
    let mut paths: Vec<_> = by_path.into_iter().collect();
    paths.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    paths
}

fn scan_cursor(out: &mut Vec<(PathBuf, AgentKind, u64)>) {
    // Deduplicate across vscdb, molten sidebar state, and project directories by canonical path
    // identity so symlink/case aliases do not emit duplicate Cursor activity entries.
    let mut by_key = HashMap::<String, (PathBuf, u64)>::new();
    let canonical_key = |path: &Path| -> Option<String> {
        let canonical = fs::canonicalize(path).ok()?;
        canonical
            .is_dir()
            .then(|| crate::path_identity::key(&canonical.to_string_lossy()))
    };
    for (path, modified) in super::cursor_vscdb::recent_workspaces() {
        let Some(key) = canonical_key(&path) else {
            continue;
        };
        by_key
            .entry(key)
            .and_modify(|(_, current)| *current = (*current).max(modified))
            .or_insert((path, modified));
    }
    if let Some(molten_dir) = paths::cursor_molten_dir() {
        for (path, modified) in read_molten_sidebar_workspaces(&molten_dir) {
            let Some(key) = canonical_key(&path) else {
                continue;
            };
            by_key
                .entry(key)
                .and_modify(|(_, current)| *current = (*current).max(modified))
                .or_insert((path, modified));
        }
    }
    for (path, modified) in by_key.values() {
        out.push((path.clone(), AgentKind::Cursor, *modified));
    }

    let mut project_roots = vec![paths::cursor_dir().join("projects")];
    project_roots.extend(paths::cursor_agent_host_projects_dirs());
    for root in project_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten().take(MAX_SCAN_FILES_PER_AGENT) {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() {
                continue;
            }
            let encoded = entry.file_name().to_string_lossy().to_string();
            let matches = recover_cursor_project_key(&encoded);
            if matches.len() != 1 {
                continue;
            }
            let path = matches[0].clone();
            let Some(key) = canonical_key(&path) else {
                continue;
            };
            if by_key.contains_key(&key) {
                continue;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .map(epoch_secs)
                .unwrap_or(0);
            by_key.insert(key, (path.clone(), modified));
            out.push((path, AgentKind::Cursor, modified));
        }
    }
}

#[cfg(not(windows))]
pub(super) fn recover_cursor_project_key(encoded: &str) -> Vec<PathBuf> {
    recover_cursor_path(encoded, Path::new("/"), 0, 2)
}

#[cfg(windows)]
pub(super) fn recover_cursor_project_key(encoded: &str) -> Vec<PathBuf> {
    let Some((root, remainder)) = windows_cursor_key_root(encoded) else {
        return Vec::new();
    };
    recover_cursor_path(remainder, Path::new(&root), 0, 2)
}

/// Parse the unambiguous Windows key prefixes Cursor emits for drive paths. An explicit `UNC`
/// prefix is also accepted for forward compatibility; current UNC workspaces are recovered from
/// Cursor's exact database index before this lossy-key fallback is considered.
// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn windows_cursor_key_root(encoded: &str) -> Option<(String, &str)> {
    let mut parts = encoded.splitn(2, '-');
    let first = parts.next()?;
    let remainder = parts.next().unwrap_or("");
    if first.len() == 1 && first.as_bytes()[0].is_ascii_alphabetic() {
        return Some((format!("{}:\\", first), remainder));
    }
    if first.eq_ignore_ascii_case("unc") {
        let mut unc = remainder.splitn(3, '-');
        let server = unc.next().filter(|part| !part.is_empty())?;
        let share = unc.next().filter(|part| !part.is_empty())?;
        let remainder = unc.next().unwrap_or("");
        return Some((format!("\\\\{server}\\{share}"), remainder));
    }
    None
}

/// Resolve Cursor's hyphen-joined project key against the real filesystem. Exploration stops as
/// soon as more than one candidate exists; ambiguous keys are intentionally ignored.
///
/// Probes candidate prefixes with a direct stat instead of enumerating directories: the only
/// entry names that can match `encoded` are its hyphen-boundary prefixes, so the match set is
/// identical to a `read_dir` scan. Crucially, `readdir` on macOS TCC-protected folders
/// (~/Desktop, ~/Documents, ~/Downloads, iCloud Drive) triggers a consent prompt per folder,
/// while stat of a known path does not — keys like `Users-me-Downloads-proj` used to make the
/// settings window (and the daemon) pop several permission dialogs.
fn recover_cursor_path(encoded: &str, base: &Path, depth: usize, limit: usize) -> Vec<PathBuf> {
    if encoded.is_empty() {
        return base
            .is_dir()
            .then(|| base.to_path_buf())
            .into_iter()
            .collect();
    }
    if depth > 64 || limit == 0 {
        return Vec::new();
    }
    // Every hyphen is a potential path separator; the whole key is the final candidate.
    let candidates = encoded
        .char_indices()
        .filter(|&(_, c)| c == '-')
        .map(|(i, _)| (&encoded[..i], &encoded[i + 1..]))
        .chain(std::iter::once((encoded, "")));
    let mut out = Vec::new();
    for (name, remainder) in candidates {
        if name.is_empty() {
            continue;
        }
        let path = base.join(name);
        if !path.is_dir() {
            continue;
        }
        let remaining_limit = limit.saturating_sub(out.len());
        out.extend(recover_cursor_path(
            remainder,
            &path,
            depth + 1,
            remaining_limit,
        ));
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn recent_files(root: &Path, extension: Option<&str>, max: usize) -> Vec<(PathBuf, u64)> {
    let mut stack = vec![root.to_path_buf()];
    let mut files = Vec::new();
    let mut visited = 0usize;
    let visit_limit = max.saturating_mul(50).max(max);
    while let Some(dir) = stack.pop() {
        if visited >= visit_limit {
            break;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > visit_limit {
                break;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if stack.len() < 2048 {
                    stack.push(path);
                }
            } else if kind.is_file()
                && extension
                    .is_none_or(|ext| path.extension().and_then(|v| v.to_str()) == Some(ext))
            {
                let modified = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map(epoch_secs)
                    .unwrap_or(0);
                files.push((path, modified));
            }
        }
    }
    files.sort_by_key(|(_, modified)| std::cmp::Reverse(*modified));
    files.truncate(max);
    files
}

fn epoch_secs(value: SystemTime) -> u64 {
    value
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepseek_harness_projects_come_from_its_own_workspace_table() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join("storages")).unwrap();
        fs::write(
            home.path().join("storages").join("workspace.json"),
            serde_json::json!({
                "tables": {"workspaces": {
                    "a": {"path": "/work/a", "title": "a", "createdAt": 1_700_000_000_000u64,
                          "updatedAt": 1_700_000_500_000u64},
                    "b": {"path": "/work/b", "createdAt": 1_700_000_100_000u64},
                    "no-path": {"title": "x", "updatedAt": 5},
                    "empty": {"path": "", "updatedAt": 5},
                    "wrong": "not an object"
                }}
            })
            .to_string(),
        )
        .unwrap();
        let mut out = Vec::new();
        scan_dsh(home.path(), &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            out,
            [
                (PathBuf::from("/work/a"), AgentKind::Dsh, 1_700_000_500),
                (PathBuf::from("/work/b"), AgentKind::Dsh, 1_700_000_100),
            ]
        );
    }

    #[test]
    fn a_missing_or_unreadable_deepseek_harness_table_adds_nothing() {
        let home = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        scan_dsh(home.path(), &mut out);
        fs::create_dir_all(home.path().join("storages")).unwrap();
        fs::write(home.path().join("storages").join("workspace.json"), "{").unwrap();
        scan_dsh(home.path(), &mut out);
        fs::write(
            home.path().join("storages").join("workspace.json"),
            r#"{"tables": {"workspaces": []}}"#,
        )
        .unwrap();
        scan_dsh(home.path(), &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn sort_prefers_pinned_then_recent() {
        let mut values = vec![
            Workspace {
                path: "/b".into(),
                label: "b".into(),
                last_used_at: 9,
                agents: vec![],
                pinned: false,
                hidden: false,
            },
            Workspace {
                path: "/a".into(),
                label: "a".into(),
                last_used_at: 1,
                agents: vec![],
                pinned: true,
                hidden: false,
            },
        ];
        sort_workspaces(&mut values);
        assert_eq!(values[0].path, "/a");
    }

    #[test]
    fn duplicate_workspace_metadata_is_merged_without_loss() {
        let mut existing = Workspace {
            path: r"C:\Work\Repo".into(),
            label: "old".into(),
            last_used_at: 1,
            agents: vec![AgentKind::Claude],
            pinned: true,
            hidden: true,
        };
        merge_workspace(
            &mut existing,
            Workspace {
                path: "c:/work/repo".into(),
                label: "new".into(),
                last_used_at: 2,
                agents: vec![AgentKind::Codex],
                pinned: false,
                hidden: false,
            },
        );

        assert_eq!(existing.path, "c:/work/repo");
        assert_eq!(existing.label, "new");
        assert_eq!(existing.last_used_at, 2);
        assert!(existing.pinned);
        assert!(!existing.hidden);
        assert_eq!(existing.agents, vec![AgentKind::Claude, AgentKind::Codex]);
    }

    #[test]
    fn cursor_recovery_requires_unique_existing_path() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("one").join("two-three")).unwrap();
        let root = dir.path().ancestors().last().unwrap();
        let encoded = format!(
            "{}-one-two-three",
            dir.path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace(['/', '\\'], "-")
        );
        let matches = recover_cursor_path(&encoded, root, 0, 2);
        assert_eq!(matches, vec![dir.path().join("one").join("two-three")]);
    }

    #[test]
    fn cursor_recovery_reports_ambiguous_keys() {
        let dir = tempfile::tempdir().unwrap();
        // Both interpretations of "one-two" exist: the nested one/two and the hyphenated one-two.
        fs::create_dir_all(dir.path().join("one").join("two")).unwrap();
        fs::create_dir_all(dir.path().join("one-two")).unwrap();
        let root = dir.path().ancestors().last().unwrap();
        let encoded = format!(
            "{}-one-two",
            dir.path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace(['/', '\\'], "-")
        );
        let matches = recover_cursor_path(&encoded, root, 0, 2);
        assert_eq!(matches.len(), 2, "ambiguity must surface both candidates");
    }

    #[test]
    fn windows_cursor_key_roots_preserve_drive_and_unc_identity() {
        assert_eq!(
            windows_cursor_key_root("C-Users-Alice-Repo"),
            Some(("C:\\".to_string(), "Users-Alice-Repo"))
        );
        assert_eq!(
            windows_cursor_key_root("e-project-中文-Space Here"),
            Some(("e:\\".to_string(), "project-中文-Space Here"))
        );
        assert_eq!(
            windows_cursor_key_root("UNC-server-share-Team-Repo"),
            Some(("\\\\server\\share".to_string(), "Team-Repo"))
        );
        assert_eq!(windows_cursor_key_root("Users-Alice-Repo"), None);
    }

    #[test]
    fn molten_sidebar_state_merges_valid_workspaces_and_deduplicates_timestamps() {
        let root = tempfile::tempdir().unwrap();
        let repo_a = root.path().join("repo-a");
        let repo_b = root.path().join("repo-b");
        fs::create_dir_all(&repo_a).unwrap();
        fs::create_dir_all(&repo_b).unwrap();

        let molten_dir = root.path().join("molten");
        fs::create_dir_all(&molten_dir).unwrap();
        fs::write(
            molten_dir.join("sidebar-state.json"),
            serde_json::json!({
                "workspaces": [
                    { "path": repo_a, "lastUsedAtMs": 1_796_000_000_000u64 },
                    { "path": repo_a, "lastUsedAtMs": 1_796_000_500_000u64 },
                    { "path": repo_b, "lastUsedAtMs": 1_796_000_100_000u64 },
                    { "path": "relative/path", "lastUsedAtMs": 1_796_000_999_000u64 },
                    { "path": "/nonexistent/askhuman-missing-ws", "lastUsedAtMs": 1_796_000_999_000u64 },
                    { "path": "", "lastUsedAtMs": 1_796_000_999_000u64 }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let parsed = read_molten_sidebar_workspaces(&molten_dir);
        assert_eq!(
            parsed,
            vec![
                (repo_a.clone(), 1_796_000_500),
                (repo_b.clone(), 1_796_000_100),
            ]
        );

        paths::with_agent_root(AgentKind::Cursor, root.path(), || {
            let mut out = Vec::new();
            scan_cursor(&mut out);
            assert!(out.iter().any(|(path, kind, ts)| {
                path == &repo_a && *kind == AgentKind::Cursor && *ts >= 1_796_000_500
            }));
            assert!(out.iter().any(|(path, kind, ts)| {
                path == &repo_b && *kind == AgentKind::Cursor && *ts >= 1_796_000_100
            }));
        });
    }

    #[test]
    fn frecency_ranks_frequent_projects_above_one_off_recent_touch() {
        let now = 1_800_000_000u64;
        let day = 86_400u64;
        let frequent = "/work/frequent";
        let one_off = "/work/one-off";
        let stale_heavy = "/work/stale-heavy";
        let mut values = vec![
            Workspace {
                path: one_off.into(),
                label: "one-off".into(),
                last_used_at: now - 300,
                agents: vec![AgentKind::Codex],
                pinned: false,
                hidden: false,
            },
            Workspace {
                path: frequent.into(),
                label: "frequent".into(),
                last_used_at: now - 2 * day,
                agents: vec![AgentKind::Codex],
                pinned: false,
                hidden: false,
            },
            Workspace {
                path: stale_heavy.into(),
                label: "stale-heavy".into(),
                last_used_at: now - 60 * day,
                agents: vec![AgentKind::Codex],
                pinned: false,
                hidden: false,
            },
        ];
        let mut scan_activity = HashMap::new();
        scan_activity.insert(crate::path_identity::key(one_off), vec![now - 300]);
        scan_activity.insert(
            crate::path_identity::key(frequent),
            (0..8).map(|i| now - 2 * day - i * 3600).collect(),
        );
        scan_activity.insert(
            crate::path_identity::key(stale_heavy),
            (0..10).map(|i| now - 60 * day - i * 3600).collect(),
        );
        sort_workspaces_with_activity(&mut values, &scan_activity, &HashMap::new(), now);
        let paths: Vec<&str> = values.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(paths, vec![frequent, one_off, stale_heavy]);
    }

    #[test]
    fn unpinned_linked_git_worktrees_are_downweighted_without_affecting_submodules_or_pins() {
        let root = tempfile::tempdir().unwrap();
        let primary = root.path().join("primary");
        let worktree = root.path().join("primary-feat");
        let pinned_wt = root.path().join("primary-pinned-wt");
        let bare_repo = root.path().join("mirror");
        let bare_wt = root.path().join("mirror-topic");
        let submodule_in_wt = worktree.join("vendor").join("submod");
        for dir in [
            &primary,
            &worktree,
            &pinned_wt,
            &bare_repo,
            &bare_wt,
            &submodule_in_wt,
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        // Standard main repo + linked worktrees with Git worktree admin metadata (`commondir` + `gitdir`).
        let wt_admin = primary.join(".git").join("worktrees").join("primary-feat");
        let pinned_wt_admin = primary
            .join(".git")
            .join("worktrees")
            .join("primary-pinned-wt");
        let bare_wt_admin = bare_repo.join("worktrees").join("mirror-topic");
        let submod_admin = wt_admin.join("modules").join("submod");
        for admin in [&wt_admin, &pinned_wt_admin, &bare_wt_admin, &submod_admin] {
            fs::create_dir_all(admin).unwrap();
        }
        // Standard linked worktree (relative gitdir).
        fs::write(
            worktree.join(".git"),
            "gitdir: ../primary/.git/worktrees/primary-feat\n",
        )
        .unwrap();
        fs::write(wt_admin.join("commondir"), "../..\n").unwrap();
        fs::write(
            wt_admin.join("gitdir"),
            format!("{}\n", worktree.join(".git").display()),
        )
        .unwrap();
        // Pinned linked worktree.
        fs::write(
            pinned_wt.join(".git"),
            format!("gitdir: {}\n", pinned_wt_admin.display()),
        )
        .unwrap();
        fs::write(pinned_wt_admin.join("commondir"), "../..\n").unwrap();
        fs::write(
            pinned_wt_admin.join("gitdir"),
            format!("{}\n", pinned_wt.join(".git").display()),
        )
        .unwrap();
        // Bare repo without `.git` suffix (`mirror/worktrees/mirror-topic`).
        fs::write(
            bare_wt.join(".git"),
            format!("gitdir: {}\n", bare_wt_admin.display()),
        )
        .unwrap();
        fs::write(bare_wt_admin.join("commondir"), "../..\n").unwrap();
        fs::write(
            bare_wt_admin.join("gitdir"),
            format!("{}\n", bare_wt.join(".git").display()),
        )
        .unwrap();
        // Submodule nested inside a linked worktree (`.../.git/worktrees/primary-feat/modules/submod`).
        fs::write(
            submodule_in_wt.join(".git"),
            format!("gitdir: {}\n", submod_admin.display()),
        )
        .unwrap();

        assert!(!is_linked_git_worktree(&primary));
        assert!(is_linked_git_worktree(&worktree));
        assert!(is_linked_git_worktree(&pinned_wt));
        assert!(is_linked_git_worktree(&bare_wt));
        assert!(!is_linked_git_worktree(&submodule_in_wt));

        let now = 1_800_000_000u64;
        let p_primary = primary.to_string_lossy().to_string();
        let p_wt = worktree.to_string_lossy().to_string();
        let p_pinned_wt = pinned_wt.to_string_lossy().to_string();
        let mut values = vec![
            Workspace {
                path: p_wt.clone(),
                label: "primary-feat".into(),
                last_used_at: now - 60,
                agents: vec![],
                pinned: false,
                hidden: false,
            },
            Workspace {
                path: p_primary.clone(),
                label: "primary".into(),
                last_used_at: now - 3600,
                agents: vec![],
                pinned: false,
                hidden: false,
            },
            Workspace {
                path: p_pinned_wt.clone(),
                label: "primary-pinned-wt".into(),
                last_used_at: now - 86_400 * 30,
                agents: vec![],
                pinned: true,
                hidden: false,
            },
        ];
        let mut scan_activity = HashMap::new();
        // Worktree has 3 sessions today (weighted 3 * 0.2 = 0.6), primary has 1 session today (1.0).
        scan_activity.insert(
            crate::path_identity::key(&p_wt),
            vec![now - 60, now - 120, now - 180],
        );
        scan_activity.insert(crate::path_identity::key(&p_primary), vec![now - 3600]);
        scan_activity.insert(
            crate::path_identity::key(&p_pinned_wt),
            vec![now - 86_400 * 30],
        );

        sort_workspaces_with_activity(&mut values, &scan_activity, &HashMap::new(), now);
        let paths: Vec<&str> = values.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(paths, vec![p_pinned_wt, p_primary, p_wt]);
    }

    #[test]
    fn hook_touches_coalesce_within_window_and_match_scan_activity_one_to_one() {
        let now = 1_800_000_000u64;
        let mut hooks = Vec::new();
        record_hook_touch(&mut hooks, now - 3600);
        record_hook_touch(&mut hooks, now - 3000); // within 30m -> coalesces with previous
        record_hook_touch(&mut hooks, now - 600); // > 30m later (40m) -> new session block
        record_hook_touch(&mut hooks, now); // within 30m -> coalesces with latest
        assert_eq!(hooks, vec![now, now - 3000]);

        // A single scan timestamp halfway between two distinct hook blocks (25m from each) must
        // only coalesce with one block via one-to-one matching, keeping both sessions.
        let scan = vec![now - 1500];
        let combined = combined_activity(&scan, &hooks);
        assert_eq!(combined, vec![now - 1500, now]);
    }
}
