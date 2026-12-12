//! Task skill discovery and delivery shared by the Desktop form and the daemon.

mod discover;
mod frontmatter;
mod prompt;

pub(crate) use prompt::compose_terminal_task;
pub use prompt::{compose_task_prompt, derive_clean_title};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::AgentKind;
use crate::codex_desktop::{CodexSkillInput, LaunchTarget};

pub const MAX_SKILLS_PER_TASK: usize = 8;
const MAX_LISTED_SKILLS: usize = 200;
const TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillScope {
    Project,
    User,
    Plugin,
    Builtin,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillDeliveryMode {
    NativeMulti,
    FirstNativeRestGuided,
    GuidedAll,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillOrigin {
    SkillMd,
    CommandMd,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillEntry {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub scope: SkillScope,
    pub origin: SkillOrigin,
    pub path: PathBuf,
    pub invoke_name: String,
}

impl From<&SkillEntry> for CodexSkillInput {
    fn from(entry: &SkillEntry) -> Self {
        Self {
            name: entry.name.clone(),
            path: entry.path.to_string_lossy().into_owned(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSkillItem {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub scope: SkillScope,
}

impl From<&SkillEntry> for TaskSkillItem {
    fn from(entry: &SkillEntry) -> Self {
        Self {
            name: entry.name.clone(),
            display_name: entry.display_name.clone(),
            description: entry.description.clone(),
            scope: entry.scope,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSkillsResult {
    pub skills: Vec<TaskSkillItem>,
    pub delivery_mode: SkillDeliveryMode,
    pub truncated: bool,
}

pub fn delivery_mode(kind: AgentKind, route: LaunchTarget) -> SkillDeliveryMode {
    use SkillDeliveryMode::*;
    match (kind, route) {
        (AgentKind::Codex | AgentKind::Grok, _)
        | (AgentKind::Antigravity, LaunchTarget::Terminal) => NativeMulti,
        (AgentKind::Claude | AgentKind::Pi, _) => FirstNativeRestGuided,
        (AgentKind::Antigravity, LaunchTarget::Desktop)
        | (AgentKind::Cursor, _)
        | (AgentKind::Dsh, _) => GuidedAll,
    }
}

#[derive(Default)]
struct Catalog {
    entries: Vec<SkillEntry>,
    truncated: bool,
}

impl Catalog {
    fn result(&self, kind: AgentKind, route: LaunchTarget) -> TaskSkillsResult {
        TaskSkillsResult {
            skills: self
                .entries
                .iter()
                .take(MAX_LISTED_SKILLS)
                .map(TaskSkillItem::from)
                .collect(),
            delivery_mode: delivery_mode(kind, route),
            truncated: self.truncated || self.entries.len() > MAX_LISTED_SKILLS,
        }
    }
}

#[derive(Eq, Hash, PartialEq)]
struct CacheKey {
    kind: AgentKind,
    route: LaunchTarget,
    effective_home: PathBuf,
    cwd: PathBuf,
}

type CacheSlot = Arc<Mutex<Option<(Instant, bool, Arc<Catalog>)>>>;

#[derive(Default)]
struct Cache(Mutex<HashMap<CacheKey, CacheSlot>>);

impl Cache {
    fn get(
        &self,
        key: CacheKey,
        force_reload: bool,
        load: impl FnOnce() -> Catalog,
    ) -> Arc<Catalog> {
        let requested_at = Instant::now();
        let slot = self.0.lock().unwrap().entry(key).or_default().clone();
        // Only callers for this workspace and route share the in-flight load. A forced request
        // can share a refresh that finishes while it is waiting for the slot.
        let mut slot = slot.lock().unwrap();
        if let Some((loaded_at, loaded_forced, catalog)) = slot.as_ref() {
            if (force_reload && *loaded_forced && *loaded_at >= requested_at)
                || (!force_reload && loaded_at.elapsed() < TTL)
            {
                return catalog.clone();
            }
        }
        let catalog = Arc::new(load());
        *slot = Some((Instant::now(), force_reload, catalog.clone()));
        catalog
    }
}

fn load_catalog(
    kind: AgentKind,
    route: LaunchTarget,
    workspace: &Path,
    force_reload: bool,
) -> Result<Arc<Catalog>, String> {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cwd = workspace
        .canonicalize()
        .map_err(|error| format!("Could not resolve workspace: {error}"))?;
    if !cwd.is_dir() {
        return Err("Workspace is not a directory".into());
    }
    let source = discover::Source::for_route(kind, route);
    let key = CacheKey {
        kind,
        route,
        cwd: cwd.clone(),
        effective_home: source.root.clone(),
    };
    Ok(CACHE
        .get_or_init(Cache::default)
        .get(key, force_reload, || source.load(kind, &cwd, force_reload)))
}

/// Blocking discovery for the requested launch route.
pub fn list_task_skills(
    kind: AgentKind,
    route: LaunchTarget,
    workspace: &Path,
    force_reload: bool,
) -> Result<TaskSkillsResult, String> {
    Ok(load_catalog(kind, route, workspace, force_reload)?.result(kind, route))
}

/// Resolve ordered names against a fresh catalog before starting a task.
pub fn resolve_selected_skills(
    kind: AgentKind,
    route: LaunchTarget,
    workspace: &Path,
    names: &[String],
) -> Result<Vec<SkillEntry>, String> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    if names.len() > MAX_SKILLS_PER_TASK || names.iter().any(|name| !valid_name(name)) {
        return Err("skillUnavailable".into());
    }
    let catalog = load_catalog(kind, route, workspace, true).map_err(|error| {
        eprintln!("AskHuman: could not resolve task skills: {error}");
        "skillUnavailable"
    })?;
    resolve_names(&catalog, names)
}

fn resolve_names(catalog: &Catalog, names: &[String]) -> Result<Vec<SkillEntry>, String> {
    let mut seen = HashSet::new();
    names
        .iter()
        .filter(|name| seen.insert(name.as_str()))
        .map(|name| {
            catalog
                .entries
                .iter()
                .find(|entry| entry.name == *name)
                .cloned()
                .ok_or_else(|| "skillUnavailable".into())
        })
        .collect()
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(char::is_control)
}

fn brief(text: &str) -> Option<String> {
    let line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect();
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests;
