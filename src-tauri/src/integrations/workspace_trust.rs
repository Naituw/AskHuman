//! Agent-specific workspace trust and linked checkout inheritance.
#[cfg(test)]
use crate::file_lock::FileLock;
use crate::{
    agents::AgentKind,
    confirm::ActionRole,
    i18n::Lang,
    models::{
        ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmFieldKind, ConfirmPresentation,
        ConfirmSpec,
    },
    paths,
};
use anyhow::{ensure, Context, Result};
use jsonc_parser::{
    cst::{CstInputValue, CstRootNode},
    ParseOptions,
};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Table, TableLike};

#[derive(Debug, Clone)]
pub struct TrustRoots {
    pub agy_settings_json: PathBuf,
    pub claude_json: PathBuf,
    pub codex_config_toml: PathBuf,
    pub grok_trusted_folders_toml: PathBuf,
    pub pi_trust_json: PathBuf,
    pub pi_settings_json: PathBuf,
    home_dirs: Vec<PathBuf>,
    #[cfg(test)]
    pub lock_dir: PathBuf,
}

fn live_home_dirs() -> Vec<PathBuf> {
    let mut homes = Vec::new();
    let mut push = |dir: PathBuf| {
        if dir.is_absolute() && !homes.iter().any(|existing| existing == &dir) {
            homes.push(dir);
        }
    };
    push(paths::integration_home());
    if let Ok(dir) = paths::account::home() {
        push(dir);
    }
    if let Some(dir) = dirs::home_dir() {
        push(dir);
    }
    homes
}

impl TrustRoots {
    pub fn live() -> Self {
        Self {
            agy_settings_json: paths::antigravity_cli_settings_json(),
            claude_json: paths::claude_json(),
            codex_config_toml: paths::codex_config_toml(),
            grok_trusted_folders_toml: paths::grok_trusted_folders_toml(),
            pi_trust_json: paths::pi_trust_json(),
            pi_settings_json: paths::pi_settings_json(),
            home_dirs: live_home_dirs(),
            #[cfg(test)]
            lock_dir: paths::state_dir().join("locks"),
        }
    }

    pub fn live_for(kind: AgentKind, cfg: &crate::config::AppConfig) -> Self {
        let mut roots = Self::live();
        if crate::development::session::directory_for(kind).is_some() {
            return roots;
        }
        let Some(raw) = cfg.agent_tasks.launch_command(kind) else {
            return roots;
        };
        roots.apply_launch_home(
            kind,
            raw,
            crate::integrations::launch_command::CommandPlatform::current(),
        );
        roots
    }

    fn apply_launch_home(
        &mut self,
        kind: AgentKind,
        raw: &str,
        platform: crate::integrations::launch_command::CommandPlatform,
    ) {
        use crate::integrations::launch_command::{parse_launch_command, CommandPlatform};
        let Ok(Some(parsed)) = parse_launch_command(raw, platform, &paths::home()) else {
            return;
        };
        let home = |key: &str| {
            parsed
                .env
                .iter()
                .find(|(name, _)| {
                    *name == key
                        || (platform == CommandPlatform::Windows && name.eq_ignore_ascii_case(key))
                })
                .map(|(_, value)| Path::new(value))
                .filter(|p| p.is_absolute())
        };
        match kind {
            AgentKind::Antigravity => {
                if let Some(dir) = home("GEMINI_HOME") {
                    self.agy_settings_json = dir.join("antigravity-cli/settings.json");
                }
            }
            AgentKind::Codex => {
                if let Some(dir) = home("CODEX_HOME") {
                    self.codex_config_toml = dir.join("config.toml");
                }
            }
            AgentKind::Claude => {
                if let Some(dir) = home("CLAUDE_CONFIG_DIR") {
                    self.claude_json = dir.join(".claude.json");
                }
            }
            AgentKind::Grok => {
                if let Some(dir) = home("GROK_HOME") {
                    self.grok_trusted_folders_toml = dir.join("trusted_folders.toml");
                }
            }
            AgentKind::Pi => {
                if let Some(dir) = home("PI_CODING_AGENT_DIR") {
                    self.pi_trust_json = dir.join("trust.json");
                    self.pi_settings_json = dir.join("settings.json");
                }
            }
            _ => {}
        }
    }

    fn resolved_home_dirs(&self) -> Option<Vec<PathBuf>> {
        let mut resolved: Vec<PathBuf> = Vec::new();
        let mut has_live_home = false;
        let mut push_unique = |path: PathBuf| {
            if !resolved
                .iter()
                .any(|existing| path_is_same(existing, &path))
            {
                resolved.push(path);
            }
        };
        for home in &self.home_dirs {
            if !home.is_absolute() {
                continue;
            }
            let has_parent_dir = home
                .components()
                .any(|c| c == std::path::Component::ParentDir);
            match fs::canonicalize(home) {
                Ok(canonical_home) => {
                    has_live_home = true;
                    push_unique(canonical_home);
                    // Preserve the lexical home path (with its parent canonicalized) so a
                    // symlinked `$HOME` (e.g. `/Users/me -> /Volumes/Data/me`) still protects
                    // `/Users` as an ancestor even when `/var -> /private/var` is also a symlink.
                    if !has_parent_dir {
                        if let (Some(parent), Some(name)) = (home.parent(), home.file_name()) {
                            if let Ok(canonical_parent) = fs::canonicalize(parent) {
                                push_unique(canonical_parent.join(name));
                            }
                        }
                        push_unique(home.clone());
                    }
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    if !has_parent_dir {
                        push_unique(home.clone());
                    }
                }
                Err(_) => return None,
            }
        }
        has_live_home.then_some(resolved)
    }

    #[cfg(test)]
    pub fn under(root: &Path) -> Self {
        Self {
            agy_settings_json: root.join(".gemini/antigravity-cli/settings.json"),
            claude_json: root.join(".claude.json"),
            codex_config_toml: root.join(".codex/config.toml"),
            grok_trusted_folders_toml: root.join(".grok/trusted_folders.toml"),
            pi_trust_json: root.join(".pi/agent/trust.json"),
            pi_settings_json: root.join(".pi/agent/settings.json"),
            home_dirs: live_home_dirs(),
            lock_dir: root.join("locks"),
        }
    }

    #[cfg(test)]
    pub fn with_home(mut self, home: PathBuf) -> Self {
        self.home_dirs = vec![home];
        self
    }

    #[cfg(test)]
    pub fn with_homes(mut self, homes: Vec<PathBuf>) -> Self {
        self.home_dirs = homes;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedWorktree {
    pub worktree_root: PathBuf,
    pub main_checkout: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustAssessment {
    NotApplicable,
    AlreadyTrusted,
    InheritableWorktree {
        main_checkout: PathBuf,
        worktree_root: PathBuf,
    },
    YoloCleanDirectory,
    Untrusted,
    Distrusted,
}

impl TrustAssessment {
    pub fn needs_approval(&self) -> bool {
        matches!(self, Self::Untrusted | Self::Distrusted)
    }

    pub fn should_auto_grant(&self) -> bool {
        matches!(
            self,
            Self::InheritableWorktree { .. } | Self::YoloCleanDirectory
        )
    }

    pub fn warn_about_override(&self, lang: Lang, summary: &mut String) {
        if *self == Self::Distrusted {
            summary.insert_str(0, match lang {
                Lang::Zh => "此目录已被明确标为不信任。授予信任将更改该决定。\n",
                Lang::En => "This folder was explicitly distrusted. Granting trust will override that decision.\n",
            });
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrustGrantOutcome {
    pub wrote_config: bool,
    pub pass_pi_approve_flag: bool,
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

#[cfg(windows)]
fn paths_match(a: &str, b: &str) -> bool {
    windows_is_same_path(a, b)
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

#[cfg(not(windows))]
fn paths_match(a: &str, b: &str) -> bool {
    fn trim(path: &str) -> &str {
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() && path.starts_with('/') {
            "/"
        } else {
            trimmed
        }
    }
    let (a, b) = (trim(a), trim(b));
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

enum GitPointer {
    Path(PathBuf),
    Missing,
    Indeterminate,
}

fn read_git_pointer(path: &Path, prefix: &str) -> GitPointer {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return GitPointer::Missing,
        Err(_) => return GitPointer::Indeterminate,
    };
    if !meta.is_file() || meta.len() > 4096 {
        return GitPointer::Indeterminate;
    }
    let Ok(contents) = fs::read_to_string(path) else {
        return GitPointer::Indeterminate;
    };
    let mut lines = contents.lines();
    let Some(raw) = lines
        .next()
        .and_then(|line| line.strip_prefix(prefix))
        .map(str::trim)
    else {
        return GitPointer::Indeterminate;
    };
    if lines.next().is_some() || raw.is_empty() {
        return GitPointer::Indeterminate;
    }
    match path.parent() {
        Some(parent) => GitPointer::Path(parent.join(raw)),
        None => GitPointer::Indeterminate,
    }
}

fn declares_bare(config: &str) -> bool {
    let mut core = false;
    for line in config.lines() {
        let line = line.split(['#', ';']).next().unwrap_or_default().trim();
        if line.starts_with('[') {
            core = line.eq_ignore_ascii_case("[core]");
        } else if core {
            let (key, value) = line.split_once('=').unwrap_or((line, "true"));
            let val = value.trim().trim_matches('"');
            if key.trim().eq_ignore_ascii_case("bare")
                && (matches!(val.to_ascii_lowercase().as_str(), "true" | "yes" | "on")
                    || val.parse::<i64>().is_ok_and(|n| n != 0))
            {
                return true;
            }
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WorktreeLookup {
    NotWorktree,
    Linked(LinkedWorktree),
    Indeterminate,
}

fn inspect_linked_worktree(cwd: &Path) -> WorktreeLookup {
    let Ok(cwd) = fs::canonicalize(cwd) else {
        return WorktreeLookup::Indeterminate;
    };
    // A nested repository, even a malformed one, ends the search.
    let mut ancestors = cwd.ancestors();
    let (root, marker_meta) = loop {
        let Some(dir) = ancestors.next() else {
            return WorktreeLookup::NotWorktree;
        };
        if dir.join("HEAD").is_file() && dir.join("objects").is_dir() {
            match fs::read_to_string(dir.join("config")) {
                Ok(c) if declares_bare(&c) => return WorktreeLookup::NotWorktree,
                Err(e) if e.kind() != ErrorKind::NotFound => return WorktreeLookup::Indeterminate,
                _ => {}
            }
        }
        match fs::symlink_metadata(dir.join(".git")) {
            Ok(meta) => break (dir, meta),
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return WorktreeLookup::Indeterminate,
        }
    };
    if marker_meta.is_dir() {
        return WorktreeLookup::NotWorktree;
    }
    if !marker_meta.is_file() {
        return WorktreeLookup::Indeterminate;
    }
    let marker = root.join(".git");
    let raw_git = match read_git_pointer(&marker, "gitdir:") {
        GitPointer::Path(path) => path,
        GitPointer::Missing | GitPointer::Indeterminate => return WorktreeLookup::Indeterminate,
    };
    let Ok(git) = raw_git.canonicalize() else {
        return WorktreeLookup::Indeterminate;
    };
    // Ordinary git submodules have a `.git` file pointing to a real repository directory
    // (`.git/modules/<name>` with `HEAD` and `objects/`) and have neither `commondir` nor a
    // worktree `gitdir` backpointer. A missing `commondir` in a worktree admin directory is a
    // damaged registration and must fail closed as `Indeterminate`.
    let raw_common = match read_git_pointer(&git.join("commondir"), "") {
        GitPointer::Path(path) => path,
        GitPointer::Missing => {
            let has_gitdir = match fs::symlink_metadata(git.join("gitdir")) {
                Ok(_) => true,
                Err(e) if e.kind() == ErrorKind::NotFound => false,
                Err(_) => return WorktreeLookup::Indeterminate,
            };
            let under_worktrees = git
                .parent()
                .is_some_and(|p| p.file_name() == Some(OsStr::new("worktrees")));
            if !has_gitdir
                && !under_worktrees
                && git.join("HEAD").is_file()
                && git.join("objects").is_dir()
            {
                return WorktreeLookup::NotWorktree;
            }
            return WorktreeLookup::Indeterminate;
        }
        GitPointer::Indeterminate => return WorktreeLookup::Indeterminate,
    };
    let back = match read_git_pointer(&git.join("gitdir"), "") {
        GitPointer::Path(path) => path,
        GitPointer::Missing | GitPointer::Indeterminate => return WorktreeLookup::Indeterminate,
    };
    // A symlink at an old checkout's marker is not a reciprocal registration.
    let Ok(back_meta) = fs::symlink_metadata(&back) else {
        return WorktreeLookup::Indeterminate;
    };
    if !back_meta.is_file() || back.canonicalize().ok().as_deref() != Some(marker.as_path()) {
        return WorktreeLookup::Indeterminate;
    }
    let Ok(common) = raw_common.canonicalize() else {
        return WorktreeLookup::Indeterminate;
    };
    if !common.is_dir()
        || common.file_name() != Some(OsStr::new(".git"))
        || !common.join("HEAD").is_file()
    {
        return WorktreeLookup::Indeterminate;
    }
    let worktrees_dir = common.join("worktrees");
    if git.parent() != Some(worktrees_dir.as_path()) {
        return WorktreeLookup::Indeterminate;
    }
    match fs::read_to_string(common.join("config")) {
        Ok(config) if declares_bare(&config) => return WorktreeLookup::NotWorktree,
        Err(e) if e.kind() != ErrorKind::NotFound => return WorktreeLookup::Indeterminate,
        _ => {}
    }
    let Some(main_checkout) = common.parent().and_then(|p| p.canonicalize().ok()) else {
        return WorktreeLookup::Indeterminate;
    };
    let (Some(main_str), Some(root_str)) = (main_checkout.to_str(), root.to_str()) else {
        return WorktreeLookup::Indeterminate;
    };
    if !main_checkout.is_dir() || paths_match(main_str, root_str) {
        return WorktreeLookup::Indeterminate;
    }
    WorktreeLookup::Linked(LinkedWorktree {
        worktree_root: root.to_owned(),
        main_checkout,
    })
}

#[cfg(test)]
pub fn resolve_linked_worktree(cwd: &Path) -> Option<LinkedWorktree> {
    match inspect_linked_worktree(cwd) {
        WorktreeLookup::Linked(wt) => Some(wt),
        WorktreeLookup::NotWorktree | WorktreeLookup::Indeterminate => None,
    }
}

pub fn supports_terminal_trust(kind: AgentKind) -> bool {
    matches!(
        kind,
        AgentKind::Antigravity
            | AgentKind::Claude
            | AgentKind::Codex
            | AgentKind::Grok
            | AgentKind::Pi
    )
}

/// Project-level entries that any of the five terminal-trust CLIs (`agy`, `claude`, `codex`,
/// `grok`, `pi`) may auto-load as executable hooks, MCP servers, extensions, plugins, or project
/// settings once the workspace is trusted:
/// - `.codex`: Codex CLI project config (`config.toml`, `hooks.json`, MCP servers).
/// - `.claude`: Claude Code project config (`settings.json`, `settings.local.json`, hooks),
///   also auto-loaded by Grok CLI compatibility layers.
/// - `.mcp.json`: Claude Code and Grok CLI project MCP server definitions.
/// - `.gemini`: Gemini CLI / Antigravity workspace config, hooks, and extensions.
/// - `.grok`: Grok CLI project config (`config.toml`, `hooks/`, MCP servers, plugins).
/// - `.pi`: Pi project extensions (executable TypeScript/JS), `settings.json`, and `mcp.json`.
/// - `.agents`, `.agent`, `_agents`, `_agent`: Antigravity workspace customization roots
///   (`hooks.json`, `plugins/<name>/hooks.json`, `plugins/<name>/mcp_config.json`, `plugins.json`,
///   `skills.json`); `.agents` is also scanned by Codex, Grok, and Pi.
/// - `.cursor`: Auto-loaded by Grok CLI compatibility layers (`.cursor/hooks.json`,
///   `.cursor/mcp.json`).
const AGENT_PROJECT_CONFIG_ENTRIES: [&str; 11] = [
    ".codex",
    ".claude",
    ".mcp.json",
    ".gemini",
    ".grok",
    ".pi",
    ".agents",
    ".agent",
    "_agents",
    "_agent",
    ".cursor",
];

#[cfg(any(windows, test))]
fn normalize_windows_path(value: &str) -> String {
    let mut normalized = crate::path_identity::windows_path(value).to_ascii_lowercase();
    while normalized.ends_with('/') {
        let is_drive_root = matches!(normalized.as_bytes(), [b'a'..=b'z', b':', b'/']);
        if is_drive_root || normalized == "/" {
            break;
        }
        normalized.pop();
    }
    normalized
}

#[cfg(any(windows, test))]
fn windows_is_same_path(a: &str, b: &str) -> bool {
    let a = normalize_windows_path(a);
    let b = normalize_windows_path(b);
    !a.is_empty() && a == b
}

#[cfg(any(windows, test))]
fn windows_is_same_or_ancestor(ancestor: &str, descendant: &str) -> bool {
    let anc = normalize_windows_path(ancestor);
    let desc = normalize_windows_path(descendant);
    if anc.is_empty() || desc.is_empty() {
        return false;
    }
    if desc == anc {
        return true;
    }
    if anc.ends_with('/') {
        desc.starts_with(&anc)
    } else {
        desc.strip_prefix(&anc)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

#[cfg(windows)]
fn path_is_same(a: &Path, b: &Path) -> bool {
    match (a.to_str(), b.to_str()) {
        (Some(a), Some(b)) => windows_is_same_path(a, b),
        _ => a == b,
    }
}

#[cfg(not(windows))]
fn path_is_same(a: &Path, b: &Path) -> bool {
    a == b
}

#[cfg(windows)]
fn path_is_same_or_ancestor(ancestor: &Path, descendant: &Path) -> bool {
    match (ancestor.to_str(), descendant.to_str()) {
        (Some(a), Some(b)) => windows_is_same_or_ancestor(a, b),
        _ => descendant.starts_with(ancestor),
    }
}

#[cfg(not(windows))]
fn path_is_same_or_ancestor(ancestor: &Path, descendant: &Path) -> bool {
    descendant.starts_with(ancestor)
}

fn dir_has_no_agent_project_configs(dir: &Path) -> bool {
    if !fs::metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return false;
    }
    for entry in AGENT_PROJECT_CONFIG_ENTRIES {
        match fs::symlink_metadata(dir.join(entry)) {
            Ok(_) => return false,
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    true
}

fn git_root_marker(dir: &Path) -> std::result::Result<bool, ()> {
    let dot_git = dir.join(".git");
    match fs::symlink_metadata(&dot_git) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(()),
        Ok(meta) if meta.is_dir() => match fs::symlink_metadata(dot_git.join("HEAD")) {
            Ok(head) if head.is_file() => Ok(true),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
            _ => Err(()),
        },
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(()),
    }
}

fn is_clean_yolo_directory(
    kind: AgentKind,
    raw_cwd: &Path,
    roots: &TrustRoots,
    store: &TrustStore,
    extra_dir_to_verify: Option<&Path>,
) -> bool {
    if !store.is_clean_snapshot() {
        return false;
    }
    let Ok(canonical_cwd) = fs::canonicalize(raw_cwd) else {
        return false;
    };
    let Ok(meta) = fs::metadata(&canonical_cwd) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    // Never auto-trust a world-writable directory such as `/tmp` or `/var/tmp` directly.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o002 != 0 {
            return false;
        }
    }
    // Never auto-trust a filesystem root (Unix `/`, Windows `C:\`, UNC share root).
    if canonical_cwd.parent().is_none() {
        return false;
    }
    // Fail closed if the user's home directory cannot be resolved.
    let Some(homes) = roots.resolved_home_dirs() else {
        return false;
    };
    // Never auto-trust `$HOME` itself or any ancestor of `$HOME` (e.g. `/Users`, `C:\Users`, `/`).
    if homes
        .iter()
        .any(|home| path_is_same_or_ancestor(&canonical_cwd, home))
    {
        return false;
    }
    if let Some(extra_dir) = extra_dir_to_verify {
        if !dir_has_no_agent_project_configs(extra_dir) {
            return false;
        }
    }
    let mut saw_git_root_below_home = false;
    for dir in canonical_cwd.ancestors() {
        if dir != canonical_cwd {
            // Stop exclusively at `$HOME`: global user dotfiles (`~/.codex`, `~/.claude`, ...)
            // live there and are not project-scoped configs. Exception: for Codex, if `$HOME`
            // itself is the enclosing Git repository root (e.g. a dotfiles repo at `$HOME/.git`)
            // and is explicitly distrusted, honor that refusal without scanning `$HOME` dotfiles.
            if homes.iter().any(|home| path_is_same(dir, home)) {
                if kind == AgentKind::Codex && !saw_git_root_below_home {
                    let Ok(home_is_git_root) = git_root_marker(dir) else {
                        return false;
                    };
                    if home_is_git_root
                        && matches!(
                            store.lookup(dir),
                            ExplicitTrust::Distrusted | ExplicitTrust::Indeterminate
                        )
                    {
                        return false;
                    }
                }
                break;
            }
            match store.lookup(dir) {
                ExplicitTrust::Distrusted | ExplicitTrust::Indeterminate => return false,
                // Skip project-config scanning on an ancestor already explicitly trusted for this
                // agent, while still continuing upward to check for any untrusted/distrusted outer
                // ancestors below `$HOME`.
                ExplicitTrust::Trusted => {
                    if !saw_git_root_below_home {
                        match git_root_marker(dir) {
                            Ok(true) => saw_git_root_below_home = true,
                            Ok(false) => {}
                            Err(()) => return false,
                        }
                    }
                    continue;
                }
                ExplicitTrust::Unknown => {}
            }
        }
        if !saw_git_root_below_home {
            match git_root_marker(dir) {
                Ok(true) => saw_git_root_below_home = true,
                Ok(false) => {}
                Err(()) => return false,
            }
        }
        if !dir_has_no_agent_project_configs(dir) {
            return false;
        }
    }
    true
}

pub fn assess_with_roots(
    kind: AgentKind,
    cwd: &Path,
    inherit_worktree_trust: bool,
    yolo: bool,
    roots: &TrustRoots,
) -> TrustAssessment {
    if !supports_terminal_trust(kind) {
        return TrustAssessment::NotApplicable;
    }
    let canonical_cwd = canonical(cwd);
    let store = TrustStore::load(kind, roots);
    match store.lookup(&canonical_cwd) {
        ExplicitTrust::Trusted => return TrustAssessment::AlreadyTrusted,
        ExplicitTrust::Distrusted => return TrustAssessment::Distrusted,
        ExplicitTrust::Indeterminate => return TrustAssessment::Untrusted,
        ExplicitTrust::Unknown => {}
    }
    let mut main_checkout_to_verify: Option<PathBuf> = None;
    let mut worktree_blocks_yolo = false;
    match (inherit_worktree_trust || yolo).then(|| inspect_linked_worktree(&canonical_cwd)) {
        Some(WorktreeLookup::Indeterminate) => {
            worktree_blocks_yolo = true;
        }
        Some(WorktreeLookup::Linked(wt)) => {
            let main_trust = store.lookup(&wt.main_checkout);
            let root_trust = store.lookup(&wt.worktree_root);
            let mut inherited_source = main_trust;
            let mut any_distrusted =
                main_trust == ExplicitTrust::Distrusted || root_trust == ExplicitTrust::Distrusted;
            if let Ok(rel) = canonical_cwd.strip_prefix(&wt.worktree_root) {
                if !rel.as_os_str().is_empty() {
                    for ancestor in canonical_cwd.ancestors().skip(1) {
                        if ancestor == wt.worktree_root {
                            break;
                        }
                        if store.lookup(ancestor) == ExplicitTrust::Distrusted {
                            any_distrusted = true;
                            break;
                        }
                    }
                    let counterpart = wt.main_checkout.join(rel);
                    // Honor a stored refusal even when the counterpart no longer exists on disk.
                    if store.lookup(&counterpart) == ExplicitTrust::Distrusted {
                        any_distrusted = true;
                    }
                    // A symlink into an unrelated trusted project cannot vouch for this child.
                    if !any_distrusted && counterpart.canonicalize().is_ok_and(|p| p == counterpart)
                    {
                        match store.lookup(&counterpart) {
                            ExplicitTrust::Unknown => {}
                            decision => inherited_source = decision,
                        }
                    }
                }
            }
            if any_distrusted {
                return TrustAssessment::Untrusted;
            }
            if inherit_worktree_trust && inherited_source == ExplicitTrust::Trusted {
                return TrustAssessment::InheritableWorktree {
                    main_checkout: wt.main_checkout,
                    worktree_root: wt.worktree_root,
                };
            }
            // Claude can load `.claude/settings.local.json` from a linked worktree's main
            // checkout; inspect an untrusted main checkout before allowing YOLO auto-trust.
            if main_trust != ExplicitTrust::Trusted {
                main_checkout_to_verify = Some(wt.main_checkout);
            }
        }
        Some(WorktreeLookup::NotWorktree) | None => {}
    }
    if yolo
        && !worktree_blocks_yolo
        && is_clean_yolo_directory(kind, cwd, roots, &store, main_checkout_to_verify.as_deref())
    {
        return TrustAssessment::YoloCleanDirectory;
    }
    TrustAssessment::Untrusted
}

fn read_json_optional(path: &Path) -> std::result::Result<Option<Value>, ()> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    jsonc_parser::parse_to_serde_value(&text, &ParseOptions::default())
        .map(Some)
        .map_err(|_| ())
}

fn read_toml_optional(path: &Path) -> std::result::Result<Option<DocumentMut>, ()> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    text.parse::<DocumentMut>().map(Some).map_err(|_| ())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplicitTrust {
    Trusted,
    Distrusted,
    Unknown,
    Indeterminate,
}

// Prefer the exact canonical key for writes. When only one alias matches, update it in place;
// if multiple aliases match with no exact key, return `None` so the writer inserts the exact
// canonical key and resolves any conflict deterministically.
fn project_key_for_write<K: AsRef<str>>(keys: impl Iterator<Item = K>, target: &str) -> Option<K> {
    let mut alias = None;
    let mut multiple_aliases = false;
    for key in keys {
        if key.as_ref() == target {
            return Some(key);
        }
        if paths_match(key.as_ref(), target) {
            if alias.is_some() {
                multiple_aliases = true;
            } else {
                alias = Some(key);
            }
        }
    }
    (!multiple_aliases).then_some(alias).flatten()
}

enum TrustStore {
    NotApplicable,
    Indeterminate,
    Antigravity {
        paths: Vec<String>,
        has_malformed_entries: bool,
    },
    Map {
        entries: Vec<(String, Option<bool>)>,
        inherit_ancestors: bool,
        default_always: bool,
        has_malformed_entries: bool,
    },
}

impl TrustStore {
    fn is_clean_snapshot(&self) -> bool {
        match self {
            Self::NotApplicable => true,
            Self::Indeterminate => false,
            Self::Antigravity {
                has_malformed_entries,
                ..
            }
            | Self::Map {
                has_malformed_entries,
                ..
            } => !has_malformed_entries,
        }
    }

    fn load(kind: AgentKind, roots: &TrustRoots) -> Self {
        match kind {
            AgentKind::Antigravity => match read_json_optional(&roots.agy_settings_json) {
                Err(()) => Self::Indeterminate,
                Ok(None) => Self::Antigravity {
                    paths: Vec::new(),
                    has_malformed_entries: false,
                },
                Ok(Some(value)) => {
                    let Some(obj) = value.as_object() else {
                        return Self::Indeterminate;
                    };
                    let Some(workspaces) = obj.get("trustedWorkspaces") else {
                        return Self::Antigravity {
                            paths: Vec::new(),
                            has_malformed_entries: false,
                        };
                    };
                    let Some(array) = workspaces.as_array() else {
                        return Self::Indeterminate;
                    };
                    let mut paths = Vec::with_capacity(array.len());
                    let mut has_malformed_entries = false;
                    for item in array {
                        if let Some(path) = item.as_str() {
                            paths.push(path.to_owned());
                        } else {
                            has_malformed_entries = true;
                        }
                    }
                    Self::Antigravity {
                        paths,
                        has_malformed_entries,
                    }
                }
            },
            AgentKind::Claude => match read_json_optional(&roots.claude_json) {
                Err(()) => Self::Indeterminate,
                Ok(None) => Self::Map {
                    entries: Vec::new(),
                    inherit_ancestors: false,
                    default_always: false,
                    has_malformed_entries: false,
                },
                Ok(Some(value)) => {
                    let Some(obj) = value.as_object() else {
                        return Self::Indeterminate;
                    };
                    let mut entries = Vec::new();
                    let mut has_malformed_entries = false;
                    if let Some(projects) = obj.get("projects") {
                        let Some(projects) = projects.as_object() else {
                            return Self::Indeterminate;
                        };
                        for (k, entry) in projects {
                            let Some(project) = entry.as_object() else {
                                has_malformed_entries = true;
                                entries.push((k.clone(), None));
                                continue;
                            };
                            if let Some(accepted) = project.get("hasTrustDialogAccepted") {
                                if let Some(flag) = accepted.as_bool() {
                                    entries.push((k.clone(), Some(flag)));
                                } else if !accepted.is_null() {
                                    has_malformed_entries = true;
                                    entries.push((k.clone(), None));
                                }
                            }
                        }
                    }
                    Self::Map {
                        entries,
                        inherit_ancestors: false,
                        default_always: false,
                        has_malformed_entries,
                    }
                }
            },
            AgentKind::Codex => Self::load_toml(
                &roots.codex_config_toml,
                "projects",
                "trust_level",
                |item| match item.as_str() {
                    Some("trusted") => Some(true),
                    Some("untrusted") => Some(false),
                    _ => None,
                },
            ),
            AgentKind::Grok => Self::load_toml(
                &roots.grok_trusted_folders_toml,
                "folders",
                "trusted",
                Item::as_bool,
            ),
            AgentKind::Pi => {
                let mut entries = Vec::new();
                let mut has_malformed_entries = false;
                match read_json_optional(&roots.pi_trust_json) {
                    Err(()) => return Self::Indeterminate,
                    Ok(None) => {}
                    Ok(Some(value)) => {
                        let Some(obj) = value.as_object() else {
                            return Self::Indeterminate;
                        };
                        for (k, val) in obj {
                            if let Some(flag) = val.as_bool() {
                                entries.push((k.clone(), Some(flag)));
                            } else if !val.is_null() {
                                has_malformed_entries = true;
                                entries.push((k.clone(), None));
                            }
                        }
                    }
                }
                // Preserve valid `trust.json` decisions even if the separate `settings.json` fails
                // to parse or has an invalid `defaultProjectTrust`, so explicit refusals never lose
                // their override disclosure while YOLO auto-trust still fails closed.
                let default_always = match read_json_optional(&roots.pi_settings_json) {
                    Err(()) => {
                        has_malformed_entries = true;
                        false
                    }
                    Ok(None) => false,
                    Ok(Some(value)) => match value.as_object() {
                        Some(obj) => match obj.get("defaultProjectTrust") {
                            None | Some(Value::Null) => false,
                            Some(Value::String(mode))
                                if matches!(mode.as_str(), "always" | "ask" | "never") =>
                            {
                                mode == "always"
                            }
                            Some(_) => {
                                has_malformed_entries = true;
                                false
                            }
                        },
                        None => {
                            has_malformed_entries = true;
                            false
                        }
                    },
                };
                Self::Map {
                    entries,
                    inherit_ancestors: true,
                    default_always,
                    has_malformed_entries,
                }
            }
            AgentKind::Cursor | AgentKind::Dsh => Self::NotApplicable,
        }
    }

    fn load_toml(
        path: &Path,
        section: &str,
        field: &str,
        decision: fn(&Item) -> Option<bool>,
    ) -> Self {
        let doc = match read_toml_optional(path) {
            Err(()) => return Self::Indeterminate,
            Ok(None) => {
                return Self::Map {
                    entries: Vec::new(),
                    inherit_ancestors: false,
                    default_always: false,
                    has_malformed_entries: false,
                };
            }
            Ok(Some(doc)) => doc,
        };
        let mut entries = Vec::new();
        let mut has_malformed_entries = false;
        if let Some(section_item) = doc.get(section) {
            let Some(table) = section_item.as_table_like() else {
                return Self::Indeterminate;
            };
            for (k, item) in table.iter() {
                let Some(entry) = item.as_table_like() else {
                    has_malformed_entries = true;
                    entries.push((k.to_owned(), None));
                    continue;
                };
                if let Some(field_item) = entry.get(field) {
                    match decision(field_item) {
                        Some(flag) => entries.push((k.to_owned(), Some(flag))),
                        None => {
                            has_malformed_entries = true;
                            entries.push((k.to_owned(), None));
                        }
                    }
                }
            }
        }
        Self::Map {
            entries,
            inherit_ancestors: false,
            default_always: false,
            has_malformed_entries,
        }
    }

    fn lookup(&self, target: &Path) -> ExplicitTrust {
        let Some(path) = target.to_str() else {
            return ExplicitTrust::Unknown;
        };
        match self {
            Self::NotApplicable => ExplicitTrust::Unknown,
            Self::Indeterminate => ExplicitTrust::Indeterminate,
            Self::Antigravity { paths, .. } => {
                if paths.iter().any(|entry| paths_match(entry, path)) {
                    ExplicitTrust::Trusted
                } else {
                    ExplicitTrust::Unknown
                }
            }
            Self::Map {
                entries,
                inherit_ancestors,
                default_always,
                ..
            } => {
                if *inherit_ancestors {
                    for dir in target.ancestors() {
                        let Some(dir_str) = dir.to_str() else {
                            return ExplicitTrust::Unknown;
                        };
                        match lookup_map_entries(entries, dir_str) {
                            ExplicitTrust::Unknown => continue,
                            decision => return decision,
                        }
                    }
                    if *default_always {
                        ExplicitTrust::Trusted
                    } else {
                        ExplicitTrust::Unknown
                    }
                } else {
                    lookup_map_entries(entries, path)
                }
            }
        }
    }
}

/// Prefer an exact match for `target`; when falling back to symlink/separator aliases,
/// explicit refusal (`Distrusted`) and malformed entries (`Indeterminate`) take precedence
/// over a conflicting `Trusted` alias, without preempting an exact match later in the list.
fn lookup_map_entries(entries: &[(String, Option<bool>)], target: &str) -> ExplicitTrust {
    let mut alias_decision = ExplicitTrust::Unknown;
    for (key, value) in entries {
        if key == target {
            return match value {
                Some(true) => ExplicitTrust::Trusted,
                Some(false) => ExplicitTrust::Distrusted,
                None => ExplicitTrust::Indeterminate,
            };
        }
        if paths_match(key, target) {
            let candidate = match value {
                Some(true) => ExplicitTrust::Trusted,
                Some(false) => ExplicitTrust::Distrusted,
                None => ExplicitTrust::Indeterminate,
            };
            alias_decision = match (alias_decision, candidate) {
                (ExplicitTrust::Distrusted, _) | (_, ExplicitTrust::Distrusted) => {
                    ExplicitTrust::Distrusted
                }
                (ExplicitTrust::Indeterminate, _) | (_, ExplicitTrust::Indeterminate) => {
                    ExplicitTrust::Indeterminate
                }
                (ExplicitTrust::Trusted, _) | (_, ExplicitTrust::Trusted) => ExplicitTrust::Trusted,
                (ExplicitTrust::Unknown, ExplicitTrust::Unknown) => ExplicitTrust::Unknown,
            };
        }
    }
    alias_decision
}

#[cfg(test)]
pub fn is_trusted_with_roots(kind: AgentKind, target: &Path, roots: &TrustRoots) -> bool {
    TrustStore::load(kind, roots).lookup(target) == ExplicitTrust::Trusted
}

// A custom launch home or a file symlink can lie outside the default
// integration directories checked by IntegrationMutationLock.
fn require_private_destination(path: &Path, root: &Path) -> Result<()> {
    let ancestor = path
        .ancestors()
        .find(|p| p.exists())
        .context("missing config ancestor")?;
    ensure!(
        !path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
            && ancestor.canonicalize()?.starts_with(root.canonicalize()?),
        "Trust settings escape the private account or profile"
    );
    Ok(())
}

fn config_target(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(resolved) => Ok(resolved),
        Err(e) if e.kind() == ErrorKind::NotFound && !path.is_symlink() => Ok(path.to_owned()),
        Err(e) => Err(e.into()),
    }
}

fn read_config(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Reading {}", path.display())),
    }
}

fn atomic_write_preserving_mode(
    config: &Path,
    path: &Path,
    source: Option<&str>,
    content: &[u8],
) -> Result<()> {
    fs::create_dir_all(path.parent().context("missing config parent")?)?;
    let mut name = path.file_name().context("missing config name")?.to_owned();
    name.push(format!(".askhuman-trust.{}.tmp", uuid::Uuid::new_v4()));
    let tmp = path.with_file_name(name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let result = (|| -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let permissions = match fs::metadata(path) {
                Ok(meta) => meta.permissions(),
                Err(e) if e.kind() == ErrorKind::NotFound => fs::Permissions::from_mode(0o600),
                Err(e) => return Err(e.into()),
            };
            file.set_permissions(permissions)?;
        }
        file.write_all(content)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        // Native Agents do not take our integration lock.
        ensure!(
            config_target(config)? == path && read_config(path)?.as_deref() == source,
            "Trust settings changed while editing"
        );
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn grant_live(
    kind: AgentKind,
    cwd: &Path,
    cfg: &crate::config::AppConfig,
    expected: &TrustAssessment,
) -> Result<TrustGrantOutcome> {
    if !supports_terminal_trust(kind) {
        return Ok(TrustGrantOutcome::default());
    }
    let _mutation_lock = crate::integrations::mutation_lock::IntegrationMutationLock::acquire()?;
    // The approval can stay open while the user switches profiles or disables inheritance.
    let current = crate::config::AppConfig::try_load_without_secrets()?;
    check_grant_settings(kind, cfg, &current, expected)?;
    grant_unlocked(kind, cwd, &TrustRoots::live_for(kind, cfg), expected)
}

fn check_grant_settings(
    kind: AgentKind,
    approved: &crate::config::AppConfig,
    current: &crate::config::AppConfig,
    expected: &TrustAssessment,
) -> Result<()> {
    ensure!(
        approved.agent_tasks.launch_command(kind) == current.agent_tasks.launch_command(kind),
        "Agent launch command changed since approval"
    );
    ensure!(
        !matches!(expected, TrustAssessment::InheritableWorktree { .. })
            || current.agent_collaboration.inherit_worktree_trust,
        "Worktree trust inheritance was disabled"
    );
    Ok(())
}

#[cfg(test)]
pub fn grant_with_roots(
    kind: AgentKind,
    cwd: &Path,
    roots: &TrustRoots,
) -> Result<TrustGrantOutcome> {
    let cwd = cwd.canonicalize()?;
    let expected = assess_with_roots(kind, &cwd, true, false, roots);
    grant_checked_with_roots(kind, &cwd, roots, &expected)
}

#[cfg(test)]
pub fn grant_checked_with_roots(
    kind: AgentKind,
    cwd: &Path,
    roots: &TrustRoots,
    expected: &TrustAssessment,
) -> Result<TrustGrantOutcome> {
    if !supports_terminal_trust(kind) {
        return Ok(TrustGrantOutcome::default());
    }
    fs::create_dir_all(&roots.lock_dir)?;
    let _lock = FileLock::exclusive(
        &roots
            .lock_dir
            .join(format!("workspace-trust-{}.lock", kind.as_str())),
    )?;
    grant_unlocked(kind, cwd, roots, expected)
}

fn grant_unlocked(
    kind: AgentKind,
    cwd: &Path,
    roots: &TrustRoots,
    expected: &TrustAssessment,
) -> Result<TrustGrantOutcome> {
    let path = match kind {
        AgentKind::Antigravity => &roots.agy_settings_json,
        AgentKind::Claude => &roots.claude_json,
        AgentKind::Codex => &roots.codex_config_toml,
        AgentKind::Grok => &roots.grok_trusted_folders_toml,
        AgentKind::Pi => &roots.pi_trust_json,
        AgentKind::Dsh | AgentKind::Cursor => return Ok(TrustGrantOutcome::default()),
    };
    ensure!(
        cwd.is_dir() && cwd.canonicalize()? == cwd,
        "Workspace changed since approval: {}",
        cwd.display()
    );
    let destination = config_target(path)?;
    if let Some(profile) = crate::development::session::active().map_err(anyhow::Error::msg)? {
        require_private_destination(&destination, &profile.directory)?;
    } else if let Some(fixture) =
        crate::development::routing::fixture().map_err(anyhow::Error::msg)?
    {
        require_private_destination(&destination, &fixture.account_home)?;
    }
    let original = read_config(&destination)?;
    // Re-read both sides of inheritance and clean-directory checks under the writer lock.
    // A manual grant can override a refusal only when that refusal was disclosed on the card.
    let inherit = matches!(expected, TrustAssessment::InheritableWorktree { .. });
    let yolo = matches!(expected, TrustAssessment::YoloCleanDirectory);
    let current = assess_with_roots(kind, cwd, inherit, yolo, roots);
    if current == TrustAssessment::AlreadyTrusted {
        return Ok(TrustGrantOutcome {
            wrote_config: false,
            pass_pi_approve_flag: kind == AgentKind::Pi,
        });
    }
    ensure!(
        &current == expected,
        "Workspace trust changed since approval"
    );
    let target = cwd.to_str().context("workspace path is not UTF-8")?;
    let toml = matches!(kind, AgentKind::Codex | AgentKind::Grok);
    let source = original.as_deref().unwrap_or(if toml { "" } else { "{}" });
    let edit = if toml {
        edit_toml(kind, source, target)
    } else {
        edit_json(kind, source, target)
    }
    .with_context(|| format!("Editing {}", path.display()))?;
    if let Some(text) = &edit {
        atomic_write_preserving_mode(path, &destination, original.as_deref(), text.as_bytes())
            .with_context(|| format!("Writing {}", path.display()))?;
    }
    Ok(TrustGrantOutcome {
        wrote_config: edit.is_some(),
        pass_pi_approve_flag: kind == AgentKind::Pi,
    })
}

fn edit_json(kind: AgentKind, source: &str, target: &str) -> Result<Option<String>> {
    let root = CstRootNode::parse(source, &ParseOptions::default())?;
    let obj = root.object_value().context("expected a JSON object")?;
    if kind == AgentKind::Antigravity {
        let array = obj
            .array_value_or_create("trustedWorkspaces")
            .context("trustedWorkspaces must be an array")?;
        for node in array.elements() {
            let value = node
                .as_string_lit()
                .and_then(|s| s.decoded_value().ok())
                .context("expected a workspace path")?;
            if paths_match(&value, target) {
                return Ok(None);
            }
        }
        array.append(CstInputValue::String(target.into()));
    } else {
        let (entry, field): (_, String) = if kind == AgentKind::Claude {
            let projects = obj
                .object_value_or_create("projects")
                .context("projects must be an object")?;
            let key = project_key_for_write(
                projects
                    .properties()
                    .iter()
                    .filter_map(|p| p.name()?.decoded_value().ok()),
                target,
            );
            let project = projects
                .object_value_or_create(key.as_deref().unwrap_or(target))
                .context("project must be an object")?;
            (project, "hasTrustDialogAccepted".into())
        } else {
            let key = project_key_for_write(
                obj.properties()
                    .iter()
                    .filter_map(|p| p.name()?.decoded_value().ok()),
                target,
            );
            (obj, key.unwrap_or_else(|| target.to_owned()))
        };
        if let Some(prop) = entry.get(&field) {
            let value = prop.value().context("missing trust value")?;
            if let Some(flag) = value.as_boolean_lit() {
                if flag.value() {
                    return Ok(None);
                }
            } else {
                ensure!(
                    kind == AgentKind::Pi && value.as_null_keyword().is_some(),
                    "expected a boolean trust value"
                );
            }
            prop.set_value(CstInputValue::Bool(true));
        } else {
            entry.append(&field, CstInputValue::Bool(true));
        }
    }
    let mut text = root.to_string();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(Some(text))
}

fn set_toml(entry: &mut dyn TableLike, field: &str, mut value: toml_edit::Value) -> Result<()> {
    if let Some(item) = entry.get_mut(field) {
        let old = item.as_value_mut().context("expected a TOML value")?;
        ensure!(old.type_name() == value.type_name(), "invalid {field} type");
        *value.decor_mut() = old.decor().clone();
        *old = value;
    } else {
        entry.insert(field, Item::Value(value));
    }
    Ok(())
}

fn edit_toml(kind: AgentKind, source: &str, target: &str) -> Result<Option<String>> {
    let mut doc = source.parse::<DocumentMut>()?;
    let section = if kind == AgentKind::Codex {
        "projects"
    } else {
        "folders"
    };
    let parent = doc.entry(section).or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    let inline = parent.is_inline_table();
    let entries = parent
        .as_table_like_mut()
        .context("expected a trust table")?;
    let key = project_key_for_write(entries.iter().map(|(k, _)| k), target).map(str::to_owned);
    let entry = entries
        .entry(key.as_deref().unwrap_or(target))
        .or_insert_with(|| {
            if inline {
                toml_edit::value(toml_edit::InlineTable::new())
            } else {
                Item::Table(Table::new())
            }
        })
        .as_table_like_mut()
        .context("workspace entry must be a table")?;
    if kind == AgentKind::Codex {
        if entry.get("trust_level").and_then(Item::as_str) == Some("trusted") {
            return Ok(None);
        }
        set_toml(entry, "trust_level", "trusted".into())?;
    } else {
        if entry.get("trusted").and_then(Item::as_bool) == Some(true) {
            return Ok(None);
        }
        set_toml(entry, "trusted", true.into())?;
        set_toml(entry, "decided_at", chrono::Utc::now().timestamp().into())?;
    }
    Ok(Some(doc.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandaloneTrustAction {
    TrustAndLaunch,
    LaunchInTerminal,
    Cancel,
}

impl StandaloneTrustAction {
    pub fn from_action_id(id: &str) -> Option<Self> {
        match id {
            "trust_and_launch" => Some(Self::TrustAndLaunch),
            "launch_in_terminal" => Some(Self::LaunchInTerminal),
            "cancel" => Some(Self::Cancel),
            _ => None,
        }
    }
}

pub const WORKSPACE_TRUST_PERMISSION_MODE: &str = "workspace-trust";

pub fn build_standalone_trust_confirm_spec(
    lang: Lang,
    kind: AgentKind,
    cwd: &str,
    requester_summary: Option<&str>,
    assessment: &TrustAssessment,
) -> ConfirmSpec {
    let zh = lang == Lang::Zh;
    let agent = kind.label();
    let title = if zh {
        format!("允许 {agent} 信任此工作目录？")
    } else {
        format!("Trust this folder for {agent}?")
    };
    let mut summary = match (zh, kind == AgentKind::Pi) {
        (true, true) => format!("{agent} 尚未信任 {cwd}。同意后将信任此目录并使用 --approve 启动，跳过首次信任确认。"),
        (true, false) => format!("{agent} 尚未信任 {cwd}。同意后将把此目录写入 {agent} 的信任配置，启动时跳过首次信任确认。"),
        (false, true) => format!("{agent} does not yet trust {cwd}. Approval trusts this folder and starts {agent} with --approve to skip the initial trust prompt."),
        (false, false) => format!("{agent} does not yet trust {cwd}. Approval adds this folder to {agent}’s trust settings so startup skips the initial trust prompt."),
    };
    assessment.warn_about_override(lang, &mut summary);
    if let Some(requester) = requester_summary {
        summary.push('\n');
        summary.push_str(requester);
    }
    let project = Path::new(cwd)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(cwd);
    let field = |id: &str, label: &str, value: &str, kind| ConfirmField {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        kind,
    };
    let choice = |id: &str, label: &str, role| ConfirmChoice {
        id: id.into(),
        label: label.into(),
        description: String::new(),
        role,
        variant: None,
    };
    use ConfirmFieldKind::{Path as WorkspacePath, Text};
    ConfirmSpec {
        title,
        context: vec![
            field("agent", "Agent", agent, Text),
            field(
                "project",
                if zh { "项目" } else { "Project" },
                project,
                Text,
            ),
            field(
                "workspace",
                if zh { "工作目录" } else { "Workspace" },
                cwd,
                WorkspacePath,
            ),
            field(
                "tool",
                if zh { "操作" } else { "Action" },
                if zh {
                    "工作区信任"
                } else {
                    "Workspace trust"
                },
                Text,
            ),
            field(
                "permission_mode",
                if zh { "模式" } else { "Mode" },
                WORKSPACE_TRUST_PERMISSION_MODE,
                Text,
            ),
            field(
                "created_at",
                if zh { "时间" } else { "Time" },
                &chrono::Local::now().format("%H:%M:%S").to_string(),
                Text,
            ),
        ],
        detail: ConfirmDetail {
            summary,
            body_md: String::new(),
        },
        choices: vec![
            choice(
                "trust_and_launch",
                if zh {
                    "信任此目录并启动"
                } else {
                    "Trust folder & launch"
                },
                ActionRole::Primary,
            ),
            choice(
                "launch_in_terminal",
                if zh {
                    "仅启动，稍后在终端自行信任"
                } else {
                    "Launch & handle in terminal"
                },
                ActionRole::Default,
            ),
            choice(
                "cancel",
                if zh { "取消启动" } else { "Cancel launch" },
                ActionRole::Destructive,
            ),
        ],
        presentation: ConfirmPresentation::SingleSelectSubmit {
            input: None,
            submit_label: if zh { "确认" } else { "Submit" }.into(),
            default_action_id: None,
        },
        dismiss_action_id: "cancel".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentKind::{Antigravity, Claude, Codex, Grok, Pi};
    use TrustAssessment::{
        AlreadyTrusted, Distrusted, InheritableWorktree, NotApplicable, Untrusted,
        YoloCleanDirectory,
    };

    const SUPPORTED: [AgentKind; 5] = [Antigravity, Claude, Codex, Grok, Pi];

    fn roots(dir: &Path) -> TrustRoots {
        TrustRoots {
            agy_settings_json: dir.join("agy.json"),
            claude_json: dir.join("claude.json"),
            codex_config_toml: dir.join("codex.toml"),
            grok_trusted_folders_toml: dir.join("grok.toml"),
            pi_trust_json: dir.join("trust.json"),
            pi_settings_json: dir.join("pi.json"),
            home_dirs: live_home_dirs(),
            lock_dir: dir.join("locks"),
        }
    }

    #[test]
    fn private_trust_destinations_include_the_actual_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("profile");
        fs::create_dir(&root).unwrap();
        require_private_destination(&root.join(".codex/config.toml"), &root).unwrap();
        assert!(
            require_private_destination(&dir.path().join("outside/config.toml"), &root).is_err()
        );
        #[cfg(unix)]
        {
            let other = dir.path().join("other.toml");
            fs::write(&other, "").unwrap();
            let path = root.join("config.toml");
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert!(require_private_destination(&config_target(&path).unwrap(), &root).is_err());
        }
    }

    #[test]
    fn custom_trust_homes_follow_the_launchers_environment_even_before_binary_resolution() {
        use crate::integrations::launch_command::CommandPlatform;
        let dir = tempfile::tempdir().unwrap();
        let mut roots = roots(dir.path());
        let profile = dir.path().join("profile name");
        let assignment = |key: &str| format!("{key}=\"{}\" sample-agent", profile.display());
        roots.apply_launch_home(
            Antigravity,
            &assignment("GEMINI_HOME"),
            CommandPlatform::current(),
        );
        assert_eq!(
            roots.agy_settings_json,
            profile.join("antigravity-cli/settings.json")
        );
        let default = roots.codex_config_toml.clone();
        roots.apply_launch_home(Codex, &assignment("codex_home"), CommandPlatform::Unix);
        assert_eq!(roots.codex_config_toml, default);
        roots.apply_launch_home(Codex, &assignment("codex_home"), CommandPlatform::Windows);
        assert_eq!(roots.codex_config_toml, profile.join("config.toml"));
    }

    fn linked(dir: &Path, relative: bool) -> LinkedWorktree {
        let dir = dir.canonicalize().unwrap();
        let main_checkout = dir.join("main");
        let worktree_root = dir.join("linked");
        let common = main_checkout.join(".git");
        let git = common.join("worktrees/branch");
        fs::create_dir_all(&git).unwrap();
        fs::create_dir_all(worktree_root.join("src")).unwrap();
        fs::create_dir_all(main_checkout.join("src")).unwrap();
        fs::write(common.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(common.join("config"), "[core]\n bare = false\n").unwrap();
        let marker = worktree_root.join(".git");
        let pointer = |absolute: &Path, rel: &str| {
            if relative {
                rel.to_owned()
            } else {
                absolute.display().to_string()
            }
        };
        fs::write(
            &marker,
            format!(
                "gitdir: {}\n",
                pointer(&git, "../main/.git/worktrees/branch")
            ),
        )
        .unwrap();
        fs::write(
            git.join("gitdir"),
            pointer(&marker, "../../../../linked/.git"),
        )
        .unwrap();
        fs::write(git.join("commondir"), pointer(&common, "../..")).unwrap();
        LinkedWorktree {
            main_checkout,
            worktree_root,
        }
    }

    #[test]
    fn only_the_nearest_verified_linked_checkout_counts() {
        for relative in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let wt = linked(dir.path(), relative);
            let root = &wt.worktree_root;
            assert_eq!(resolve_linked_worktree(root), Some(wt.clone()));
            assert_eq!(resolve_linked_worktree(&root.join("src")), Some(wt.clone()));
            assert_eq!(resolve_linked_worktree(&wt.main_checkout), None);
            let modules = root.join(".modules/sub");
            fs::create_dir_all(&modules).unwrap();
            fs::write(root.join("src/.git"), "gitdir: ../.modules/sub").unwrap();
            assert_eq!(resolve_linked_worktree(&root.join("src")), None);
            let git = wt.main_checkout.join(".git/worktrees/branch");
            fs::remove_file(git.join("gitdir")).unwrap();
            assert_eq!(resolve_linked_worktree(root), None);
            fs::write(git.join("gitdir"), root.join("src/.git").to_str().unwrap()).unwrap();
            assert_eq!(resolve_linked_worktree(root), None);
        }
    }

    #[test]
    fn external_admin_directory_cannot_borrow_a_trusted_common_dir() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let wt = linked(dir.path(), false);
        grant_with_roots(Codex, &wt.main_checkout, &roots).unwrap();
        let forged = dir.path().join("external");
        fs::rename(wt.main_checkout.join(".git/worktrees/branch"), &forged).unwrap();
        fs::write(
            wt.worktree_root.join(".git"),
            format!("gitdir: {}", forged.display()),
        )
        .unwrap();
        assert_eq!(resolve_linked_worktree(&wt.worktree_root), None);
        assert_eq!(
            assess_with_roots(Codex, &wt.worktree_root, true, false, &roots),
            Untrusted
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_redirect_a_registration_or_import_an_unrelated_project() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let wt = linked(dir.path(), false);
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        grant_with_roots(Codex, &other, &roots).unwrap();
        fs::remove_dir(wt.main_checkout.join("src")).unwrap();
        symlink(&other, wt.main_checkout.join("src")).unwrap();
        assert_eq!(
            assess_with_roots(Codex, &wt.worktree_root.join("src"), true, false, &roots),
            Untrusted
        );
        let marker = wt.worktree_root.join(".git");
        fs::rename(&marker, other.join(".git")).unwrap();
        symlink(other.join(".git"), marker).unwrap();
        assert_eq!(resolve_linked_worktree(&other), None);
    }

    #[test]
    fn a_more_specific_denial_blocks_subdirectory_inheritance() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let wt = linked(dir.path(), false);
        for path in [&wt.worktree_root, &wt.main_checkout.join("src")] {
            let key = serde_json::to_string(path).unwrap();
            fs::write(
                &roots.codex_config_toml,
                format!("[projects.{key}]\ntrust_level = 'untrusted'\n"),
            )
            .unwrap();
            grant_with_roots(Codex, &wt.main_checkout, &roots).unwrap();
            assert_eq!(
                assess_with_roots(Codex, &wt.worktree_root.join("src"), true, false, &roots),
                Untrusted
            );
        }
    }

    #[test]
    fn nested_bare_repository_stops_inheritance() {
        let dir = tempfile::tempdir().unwrap();
        let wt = linked(dir.path(), true);
        let bare = wt.worktree_root.join("nested.git");
        fs::create_dir_all(bare.join("objects")).unwrap();
        fs::write(bare.join("HEAD"), "ref: refs/heads/main").unwrap();
        for value in ["2", "-1", r#""2""#] {
            fs::write(bare.join("config"), format!("[core]\nbare = {value}")).unwrap();
            assert_eq!(resolve_linked_worktree(&bare.join("objects")), None);
        }
        assert!(!declares_bare("[core]\nbare = 0"));
    }

    #[test]
    fn a_pending_approval_cannot_outlive_a_profile_switch_or_disabled_inheritance() {
        let cfg = crate::config::AppConfig::default();
        let mut current = cfg.clone();
        let inherited = TrustAssessment::InheritableWorktree {
            worktree_root: "linked".into(),
            main_checkout: "main".into(),
        };
        check_grant_settings(Codex, &cfg, &current, &inherited).unwrap();
        current.agent_collaboration.inherit_worktree_trust = false;
        assert!(check_grant_settings(Codex, &cfg, &current, &inherited).is_err());
        check_grant_settings(Codex, &cfg, &current, &Untrusted).unwrap();
        current
            .agent_tasks
            .launch_commands
            .insert(Pi, "PI_CODING_AGENT_DIR=/other pi".into());
        assert!(check_grant_settings(Pi, &cfg, &current, &Untrusted).is_err());
        check_grant_settings(Codex, &cfg, &current, &Untrusted).unwrap();
    }

    #[test]
    fn a_stale_grant_cannot_overwrite_a_new_refusal_or_revoked_inheritance() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let wt = linked(dir.path(), true);
        let cwd = &wt.worktree_root;
        grant_with_roots(Codex, &wt.main_checkout, &roots).unwrap();
        let inherited = assess_with_roots(Codex, cwd, true, false, &roots);
        let grant =
            |expected: &TrustAssessment| grant_checked_with_roots(Codex, cwd, &roots, expected);
        fs::write(&roots.codex_config_toml, "").unwrap();
        assert!(grant(&inherited).is_err());
        let key = serde_json::to_string(cwd).unwrap();
        let refusal = format!("[projects.{key}]\ntrust_level = 'untrusted'\n");
        fs::write(&roots.codex_config_toml, &refusal).unwrap();
        for previous in [inherited, Untrusted] {
            assert!(grant(&previous).is_err());
            assert_eq!(
                fs::read_to_string(&roots.codex_config_toml).unwrap(),
                refusal
            );
        }
        assert!(grant(&TrustAssessment::Distrusted).unwrap().wrote_config);
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_workspace_cannot_redirect_a_grant() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let wt = linked(dir.path(), true);
        let cwd = &wt.worktree_root;
        let old = dir.path().join("renamed");
        fs::rename(cwd, &old).unwrap();
        std::os::unix::fs::symlink(&old, cwd).unwrap();
        assert!(grant_checked_with_roots(Pi, cwd, &roots, &Untrusted).is_err());
        assert!(!roots.pi_trust_json.exists());
    }

    #[test]
    fn explicit_distrust_blocks_inheritance_from_a_trusted_main_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let wt = linked(dir.path(), false);
        let key = serde_json::to_string(&wt.worktree_root).unwrap();
        for (kind, path, config) in [
            (
                Codex,
                &roots.codex_config_toml,
                format!("[projects.{key}]\ntrust_level = 'untrusted'\n"),
            ),
            (
                Grok,
                &roots.grok_trusted_folders_toml,
                format!("[folders.{key}]\ntrusted = false\n"),
            ),
            (
                Claude,
                &roots.claude_json,
                format!(r#"{{"projects":{{{key}:{{"hasTrustDialogAccepted":false}}}}}}"#),
            ),
            (Pi, &roots.pi_trust_json, format!("{{{key}:false}}")),
        ] {
            fs::write(path, config).unwrap();
            grant_with_roots(kind, &wt.main_checkout, &roots).unwrap();
            assert!(is_trusted_with_roots(kind, &wt.main_checkout, &roots));
            assert_eq!(
                assess_with_roots(kind, &wt.worktree_root, true, false, &roots),
                TrustAssessment::Distrusted,
                "{kind:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_trusted_alias_cannot_hide_the_main_checkouts_explicit_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let wt = linked(dir.path(), false);
        let alias = dir.path().canonicalize().unwrap().join("alias");
        std::os::unix::fs::symlink(&wt.main_checkout, &alias).unwrap();
        let a = serde_json::to_string(&alias).unwrap();
        let key = serde_json::to_string(&wt.main_checkout).unwrap();
        for (kind, path, source) in [
            (Codex, &roots.codex_config_toml, format!("[projects.{a}]\ntrust_level = 'trusted'\n[projects.{key}]\ntrust_level = 'untrusted'\n")),
            (Grok, &roots.grok_trusted_folders_toml, format!("[folders.{a}]\ntrusted = true\n[folders.{key}]\ntrusted = false\n")),
            (Claude, &roots.claude_json, format!(r#"{{"projects":{{{a}:{{"hasTrustDialogAccepted":true}},{key}:{{"hasTrustDialogAccepted":false}}}}}}"#)),
            (Pi, &roots.pi_trust_json, format!("{{{a}:true,{key}:false}}")),
        ] {
            fs::write(path, source).unwrap();
            assert_eq!(assess_with_roots(kind, &wt.main_checkout, true, false, &roots), TrustAssessment::Distrusted);
            assert_eq!(assess_with_roots(kind, &wt.worktree_root, true, false, &roots), Untrusted);
            assert!(grant_with_roots(kind, &wt.main_checkout, &roots).unwrap().wrote_config);
            assert!(is_trusted_with_roots(kind, &wt.main_checkout, &roots));
        }
    }

    #[cfg(unix)]
    #[test]
    fn backslashes_are_literal_directory_characters() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let literal = dir.path().join(r"team\repo");
        let nested = dir.path().join("team/repo");
        fs::create_dir(&literal).unwrap();
        fs::create_dir_all(&nested).unwrap();
        grant_with_roots(Codex, &nested, &roots).unwrap();
        assert!(!is_trusted_with_roots(Codex, &literal, &roots));
        assert!(
            grant_with_roots(Codex, &literal, &roots)
                .unwrap()
                .wrote_config
        );
        assert!(paths_match("/", "///"));
        assert!(!paths_match("/", ""));
    }

    #[test]
    fn a_concurrent_config_edit_is_preserved_and_the_temp_file_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("settings.json");
        let updated = r#"{"model":"new"}"#;
        fs::write(&path, updated).unwrap();
        for previous in [None, Some("{}")] {
            assert!(atomic_write_preserving_mode(&path, &path, previous, b"{}").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), updated);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_or_retargeted_config_link_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let path = &roots.codex_config_toml;
        std::os::unix::fs::symlink("missing", path).unwrap();
        assert!(grant_with_roots(Codex, dir.path(), &roots).is_err());
        assert!(path.is_symlink());
        let first = dir.path().join("first");
        fs::write(&first, "").unwrap();
        fs::write(dir.path().join("missing"), "").unwrap();
        assert!(atomic_write_preserving_mode(
            path,
            &first.canonicalize().unwrap(),
            Some(""),
            b"changed"
        )
        .is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "");
        assert_eq!(fs::read_to_string(first).unwrap(), "");
    }

    #[cfg(unix)]
    #[test]
    fn granting_updates_the_symlink_target_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let target = dir.path().join("target.toml");
        fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink("target.toml", &roots.codex_config_toml).unwrap();
        grant_with_roots(Codex, dir.path(), &roots).unwrap();
        assert!(roots.codex_config_toml.is_symlink());
        assert!(fs::read_to_string(target).unwrap().contains("trust_level"));
        assert!(is_trusted_with_roots(Codex, dir.path(), &roots));
    }

    #[test]
    fn bare_repos_and_incomplete_metadata_have_no_main_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let wt = linked(dir.path(), false);
        let common = wt.main_checkout.join(".git");
        let root = &wt.worktree_root;
        fs::write(common.join("config"), "[Core]\n BaRe = TRUE # bare\n").unwrap();
        assert_eq!(resolve_linked_worktree(root), None);
        let bare = dir.path().join("bare.git");
        fs::create_dir(&bare).unwrap();
        fs::write(bare.join("HEAD"), "ref: refs/heads/main").unwrap();
        let pointer = common.join("worktrees/branch/commondir");
        fs::write(&pointer, bare.to_str().unwrap()).unwrap();
        assert_eq!(resolve_linked_worktree(root), None);
        fs::write(common.join("config"), "[core]\nbare=false").unwrap();
        fs::write(&pointer, format!("../..\n{}", "x".repeat(4096))).unwrap();
        assert_eq!(resolve_linked_worktree(root), None);
        fs::write(&pointer, "../..").unwrap();
        fs::remove_file(common.join("HEAD")).unwrap();
        assert_eq!(resolve_linked_worktree(root), None);
    }

    #[test]
    fn inheritance_is_opt_in_per_assessment_and_isolated_by_agent() {
        for kind in SUPPORTED {
            let dir = tempfile::tempdir().unwrap();
            let roots = roots(dir.path());
            let wt = linked(dir.path(), true);
            let root = &wt.worktree_root;
            let assess =
                |agent, cwd: &Path, inherit| assess_with_roots(agent, cwd, inherit, false, &roots);
            assert_eq!(assess(kind, root, true), Untrusted);
            let expected = InheritableWorktree {
                main_checkout: wt.main_checkout.clone(),
                worktree_root: root.clone(),
            };
            grant_with_roots(kind, &wt.main_checkout.join("src"), &roots).unwrap();
            assert_eq!(assess(kind, &root.join("src"), true), expected);
            assert_eq!(assess(kind, root, true), Untrusted);
            grant_with_roots(kind, &wt.main_checkout, &roots).unwrap();
            assert_eq!(assess(kind, root, true), expected);
            assert_eq!(assess(kind, root, false), Untrusted);
            grant_with_roots(kind, root, &roots).unwrap();
            assert_eq!(assess(kind, root, true), AlreadyTrusted);
            for other in SUPPORTED {
                if other != kind {
                    assert_eq!(assess(other, root, true), Untrusted);
                }
            }
        }
    }

    #[test]
    fn unsupported_agents_do_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        for kind in [AgentKind::Dsh, AgentKind::Cursor] {
            assert_eq!(
                assess_with_roots(kind, dir.path(), true, false, &roots),
                NotApplicable
            );
            assert_eq!(
                grant_with_roots(kind, dir.path(), &roots).unwrap(),
                TrustGrantOutcome::default()
            );
        }
        assert!(!roots.lock_dir.exists());
    }

    #[test]
    fn grants_preserve_unrelated_content_and_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let cwd = dir.path().canonicalize().unwrap();
        let key = serde_json::to_string(&cwd).unwrap();
        let cases = [
            (Antigravity, &roots.agy_settings_json, r#"{
  // keep
  "model" : "sample", "permissions": {}, "queuedMessages": [],
  "trustedWorkspaces": ["/other"]
}"#.to_owned(), r#""model" : "sample", "permissions": {}, "queuedMessages": []"#),
            (Claude, &roots.claude_json, format!(r#"{{
  // keep
  "theme": "dark", "projects": {{
    "/other": {{}},
    {key}: {{"history" : [1], "hasTrustDialogAccepted": false}}
  }}
}}"#), r#""history" : [1]"#),
            (Codex, &roots.codex_config_toml, format!("[projects.'/other']\nmodel  = 'sample'\n[projects.{key}]\ntrust_level = 'untrusted' # keep\n"), "model  = 'sample'"),
            (Grok, &roots.grok_trusted_folders_toml, format!("[folders.'/other']\ntrusted  = false\n[folders.{key}]\ntrusted = false # keep\ndecided_at = 0\n"), "trusted  = false"),
            (Pi, &roots.pi_trust_json, format!(r#"{{
  "/other" : false,
  "/keep": null,
  {key}: null
}}"#), r#""/other" : false"#),
        ];
        for (kind, path, source, preserved) in cases {
            fs::write(path, &source).unwrap();
            assert!(assess_with_roots(kind, &cwd, true, false, &roots).needs_approval());
            let grant = || grant_with_roots(kind, &cwd, &roots).unwrap();
            assert_eq!(
                grant(),
                TrustGrantOutcome {
                    wrote_config: true,
                    pass_pi_approve_flag: kind == Pi
                }
            );
            let edited = fs::read_to_string(path).unwrap();
            assert!(
                edited.contains(preserved) && edited.contains("keep") && edited.contains("/other"),
                "{edited}"
            );
            assert!(edited.ends_with('\n'));
            assert_eq!(
                assess_with_roots(kind, &cwd, false, false, &roots),
                AlreadyTrusted
            );
            if kind == Grok {
                let doc = edited.parse::<DocumentMut>().unwrap();
                assert!(
                    doc["folders"][cwd.to_str().unwrap()]["decided_at"]
                        .as_integer()
                        .unwrap()
                        > 0
                );
            }
            assert_eq!(
                grant(),
                TrustGrantOutcome {
                    wrote_config: false,
                    pass_pi_approve_flag: kind == Pi
                }
            );
            assert_eq!(fs::read_to_string(path).unwrap(), edited);
        }
    }

    #[test]
    fn inline_toml_tables_keep_existing_entries() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let cwd = dir.path().canonicalize().unwrap();
        for (kind, path, section) in [
            (Codex, &roots.codex_config_toml, "projects"),
            (Grok, &roots.grok_trusted_folders_toml, "folders"),
        ] {
            let source = format!("{section} = {{ other = {{ key = 1 }} }} # keep\n");
            fs::write(path, source).unwrap();
            assert!(grant_with_roots(kind, &cwd, &roots).unwrap().wrote_config);
            assert!(is_trusted_with_roots(kind, &cwd, &roots));
            let text = fs::read_to_string(path).unwrap();
            assert!(text.contains("# keep"));
            let doc = text.parse::<DocumentMut>().unwrap();
            assert_eq!(doc[section]["other"]["key"].as_integer(), Some(1));
        }
    }

    #[test]
    fn invalid_files_are_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let cwd = dir.path().canonicalize().unwrap();
        let key = serde_json::to_string(&cwd).unwrap();
        for (kind, path, wrong, nested) in [
            (
                Antigravity,
                &roots.agy_settings_json,
                "[]",
                r#"{"trustedWorkspaces":{}}"#.to_owned(),
            ),
            (
                Claude,
                &roots.claude_json,
                r#"{"projects":[]}"#,
                format!(r#"{{"projects":{{{key}:false}}}}"#),
            ),
            (
                Codex,
                &roots.codex_config_toml,
                "projects = 1",
                format!("[projects]\n{key} = 1"),
            ),
            (
                Grok,
                &roots.grok_trusted_folders_toml,
                "folders = 1",
                format!("[folders]\n{key} = 1"),
            ),
            (Pi, &roots.pi_trust_json, "[]", format!(r#"{{{key}:42}}"#)),
        ] {
            for source in ["[broken", wrong, &nested] {
                fs::write(path, source).unwrap();
                assert!(!is_trusted_with_roots(kind, &cwd, &roots));
                assert!(grant_with_roots(kind, &cwd, &roots).is_err(), "{source}");
                assert_eq!(fs::read_to_string(path).unwrap(), source);
            }
        }
    }

    #[test]
    fn pi_uses_nearest_boolean_before_default_trust() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let base = dir.path().canonicalize().unwrap();
        let child = base.join("child");
        let leaf = child.join("leaf");
        fs::create_dir_all(&leaf).unwrap();
        let entries = serde_json::json!({
            (base.to_str().unwrap()):true,
            (child.to_str().unwrap()):false,
            (leaf.to_str().unwrap()):null
        });
        fs::write(&roots.pi_trust_json, entries.to_string()).unwrap();
        assert!(is_trusted_with_roots(Pi, &base.join("other"), &roots));
        assert!(!is_trusted_with_roots(Pi, &leaf, &roots));
        fs::write(
            &roots.pi_settings_json,
            r#"{"defaultProjectTrust":"always"}"#,
        )
        .unwrap();
        assert!(!is_trusted_with_roots(Pi, &leaf, &roots));
        assert!(is_trusted_with_roots(Pi, base.parent().unwrap(), &roots));
        assert!(grant_with_roots(Pi, &leaf, &roots).unwrap().wrote_config);
        assert!(is_trusted_with_roots(Pi, &leaf, &roots));
    }

    #[cfg(unix)]
    #[test]
    fn grants_preserve_directory_and_file_modes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o750)).unwrap();
        grant_with_roots(Pi, dir.path(), &roots).unwrap();
        assert_eq!(mode(&roots.pi_trust_json), 0o600);
        fs::set_permissions(&roots.pi_trust_json, fs::Permissions::from_mode(0o640)).unwrap();
        grant_with_roots(Pi, &roots.lock_dir, &roots).unwrap();
        assert_eq!(mode(&roots.pi_trust_json), 0o640);
        assert_eq!(mode(dir.path()), 0o750);
    }

    #[test]
    fn standalone_choices_validate_in_both_languages() {
        use StandaloneTrustAction::*;
        for kind in SUPPORTED {
            for lang in [Lang::Zh, Lang::En] {
                let spec = build_standalone_trust_confirm_spec(
                    lang,
                    kind,
                    "/SampleApp",
                    Some("Requester"),
                    &TrustAssessment::Distrusted,
                );
                spec.validate().unwrap();
                for id in [
                    "agent",
                    "project",
                    "workspace",
                    "tool",
                    "permission_mode",
                    "created_at",
                ] {
                    let field = spec.context.iter().find(|field| field.id == id).unwrap();
                    if id == "permission_mode" {
                        assert_eq!(field.value, WORKSPACE_TRUST_PERMISSION_MODE);
                    }
                }
                assert!(spec.detail.summary.contains("Requester"));
                assert!(spec.detail.summary.contains(if lang == Lang::Zh {
                    "明确"
                } else {
                    "explicitly distrusted"
                }));
                assert_eq!(spec.detail.summary.contains("--approve"), kind == Pi);
                assert_eq!(spec.dismiss_action_id, "cancel");
                assert_eq!(
                    spec.choices
                        .iter()
                        .map(|c| StandaloneTrustAction::from_action_id(&c.id).unwrap())
                        .collect::<Vec<_>>(),
                    [TrustAndLaunch, LaunchInTerminal, Cancel]
                );
                let text = serde_json::to_string(&spec).unwrap();
                assert!(!text.chars().any(|c| matches!(c, '\u{2600}'..='\u{27ff}' | '\u{1f000}'..='\u{1faff}' | '\u{fe0f}')));
            }
        }
        assert_eq!(StandaloneTrustAction::from_action_id("unknown"), None);
    }

    #[test]
    fn yolo_auto_trusts_clean_container_directory_and_non_yolo_still_prompts() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let container = home.join("work/container");
        fs::create_dir_all(container.join("sub-a")).unwrap();
        fs::write(container.join("BRIEF.md"), "# Track brief\n").unwrap();
        // Global user dotfiles in $HOME must never cause false rejection.
        for global in [
            ".codex", ".claude", ".gemini", ".grok", ".pi", ".agents", ".cursor",
        ] {
            fs::create_dir_all(home.join(global)).unwrap();
        }
        fs::write(home.join(".mcp.json"), "{}").unwrap();
        let roots = roots(dir.path()).with_home(home.clone());
        let canonical_container = container.canonicalize().unwrap();

        for kind in SUPPORTED {
            assert_eq!(
                assess_with_roots(kind, &canonical_container, true, false, &roots),
                Untrusted,
                "non-YOLO clean dir must prompt for {kind:?}"
            );
            assert_eq!(
                assess_with_roots(kind, &canonical_container, true, true, &roots),
                YoloCleanDirectory,
                "YOLO clean dir under $HOME must auto-trust for {kind:?}"
            );
            let outcome =
                grant_checked_with_roots(kind, &canonical_container, &roots, &YoloCleanDirectory)
                    .unwrap();
            assert_eq!(
                outcome,
                TrustGrantOutcome {
                    wrote_config: true,
                    pass_pi_approve_flag: kind == Pi,
                },
                "{kind:?}"
            );
            assert!(is_trusted_with_roots(kind, &canonical_container, &roots));
            assert_eq!(
                assess_with_roots(kind, &canonical_container, true, true, &roots),
                AlreadyTrusted
            );
        }
    }

    #[test]
    fn yolo_rejects_any_agent_project_config_in_cwd_or_untrusted_ancestor() {
        // Explicit independent fixture list (not iterated from the production constant) so
        // removing any required entry from AGENT_PROJECT_CONFIG_ENTRIES fails this test.
        const REQUIRED_CONFIGS: [&str; 11] = [
            ".codex",
            ".claude",
            ".mcp.json",
            ".gemini",
            ".grok",
            ".pi",
            ".agents",
            ".agent",
            "_agents",
            "_agent",
            ".cursor",
        ];
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let roots = roots(dir.path()).with_home(home.clone());

        for (index, entry) in REQUIRED_CONFIGS.iter().enumerate() {
            let direct = home.join(format!("direct-{index}"));
            fs::create_dir_all(&direct).unwrap();
            if entry.ends_with(".json") {
                fs::write(direct.join(entry), "{}").unwrap();
            } else {
                fs::create_dir_all(direct.join(entry)).unwrap();
            }
            for kind in SUPPORTED {
                assert_eq!(
                    assess_with_roots(kind, &direct, true, true, &roots),
                    Untrusted,
                    "direct {entry} must block YOLO auto-trust for {kind:?}"
                );
            }

            let nested = home.join(format!("ancestor-{index}/deep/clean-sub"));
            fs::create_dir_all(&nested).unwrap();
            let parent = home.join(format!("ancestor-{index}"));
            if entry.ends_with(".json") {
                fs::write(parent.join(entry), "{}").unwrap();
            } else {
                fs::create_dir_all(parent.join(entry)).unwrap();
            }
            for kind in SUPPORTED {
                assert_eq!(
                    assess_with_roots(kind, &nested, true, true, &roots),
                    Untrusted,
                    "ancestor {entry} must block YOLO auto-trust for {kind:?}"
                );
            }
        }

        #[cfg(unix)]
        {
            let broken = home.join("dangling");
            fs::create_dir_all(&broken).unwrap();
            std::os::unix::fs::symlink("/nonexistent/target", broken.join(".mcp.json")).unwrap();
            assert_eq!(
                assess_with_roots(Claude, &broken, true, true, &roots),
                Untrusted,
                "dangling symlink for project config must fail closed"
            );
        }
    }

    #[test]
    fn yolo_skips_config_scan_on_trusted_ancestor_for_same_agent_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let repo = home.join("trusted-repo");
        let clean_sub = repo.join("packages/clean");
        let dirty_sub = repo.join("packages/dirty");
        fs::create_dir_all(repo.join(".claude")).unwrap();
        fs::create_dir_all(&clean_sub).unwrap();
        fs::create_dir_all(dirty_sub.join(".claude")).unwrap();
        let roots = roots(dir.path()).with_home(home);

        grant_with_roots(Claude, &repo, &roots).unwrap();
        assert_eq!(
            assess_with_roots(Claude, &clean_sub, true, true, &roots),
            YoloCleanDirectory
        );
        // A different agent that has NOT trusted `repo` must still be blocked by `repo/.claude`.
        assert_eq!(
            assess_with_roots(Codex, &clean_sub, true, true, &roots),
            Untrusted
        );
        // A new config directly inside `cwd` is still untrusted even beneath a trusted parent.
        assert_eq!(
            assess_with_roots(Claude, &dirty_sub, true, true, &roots),
            Untrusted
        );
    }

    #[test]
    fn yolo_never_auto_trusts_home_ancestors_roots_or_missing_home() {
        let dir = tempfile::tempdir().unwrap();
        let parent_of_home = dir.path().join("users");
        let home = parent_of_home.join("alice");
        let clean = home.join("work/clean");
        fs::create_dir_all(&clean).unwrap();
        let roots = roots(dir.path()).with_home(home.clone());

        for kind in SUPPORTED {
            assert_eq!(
                assess_with_roots(kind, &home, true, true, &roots),
                Untrusted,
                "$HOME itself must never auto-trust for {kind:?}"
            );
            assert_eq!(
                assess_with_roots(kind, &parent_of_home, true, true, &roots),
                Untrusted,
                "ancestor of $HOME must never auto-trust for {kind:?}"
            );
        }

        let fs_root = home
            .canonicalize()
            .unwrap()
            .ancestors()
            .last()
            .unwrap()
            .to_path_buf();
        for kind in SUPPORTED {
            assert_eq!(
                assess_with_roots(kind, &fs_root, true, true, &roots),
                Untrusted,
                "filesystem root must never auto-trust for {kind:?}"
            );
        }

        // Fail closed when $HOME cannot be resolved.
        let no_home = roots.clone().with_homes(Vec::new());
        assert_eq!(
            assess_with_roots(Codex, &clean, true, true, &no_home),
            Untrusted
        );
        let missing_home = roots.clone().with_home(dir.path().join("does-not-exist"));
        assert_eq!(
            assess_with_roots(Codex, &clean, true, true, &missing_home),
            Untrusted
        );

        #[cfg(unix)]
        {
            let link = dir.path().join("link-to-home");
            std::os::unix::fs::symlink(&home, &link).unwrap();
            assert_eq!(
                assess_with_roots(Claude, &link, true, true, &roots),
                Untrusted,
                "symlink pointing to $HOME must never auto-trust"
            );
        }
    }

    #[test]
    fn yolo_never_overrides_distrusted_cwd_ancestor_or_worktree_main() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let blocked = home.join("blocked");
        let child = blocked.join("clean-child");
        fs::create_dir_all(&child).unwrap();
        let roots = roots(dir.path()).with_home(home.clone());
        let key = serde_json::to_string(&blocked.canonicalize().unwrap()).unwrap();

        for (kind, path, config) in [
            (
                Codex,
                &roots.codex_config_toml,
                format!("[projects.{key}]\ntrust_level = 'untrusted'\n"),
            ),
            (
                Grok,
                &roots.grok_trusted_folders_toml,
                format!("[folders.{key}]\ntrusted = false\n"),
            ),
            (
                Claude,
                &roots.claude_json,
                format!(r#"{{"projects":{{{key}:{{"hasTrustDialogAccepted":false}}}}}}"#),
            ),
            (Pi, &roots.pi_trust_json, format!("{{{key}:false}}")),
        ] {
            fs::write(path, config).unwrap();
            assert_eq!(
                assess_with_roots(kind, &blocked, true, true, &roots),
                Distrusted,
                "explicitly distrusted cwd must remain Distrusted for {kind:?}"
            );
            let child_assessment = assess_with_roots(kind, &child, true, true, &roots);
            assert!(
                child_assessment.needs_approval(),
                "clean child under explicitly distrusted ancestor must need approval for {kind:?}, got {child_assessment:?}"
            );
        }

        // Distrusted main checkout of a linked worktree must also block YOLO auto-trust.
        let wt_parent = home.join("wt-case");
        fs::create_dir_all(&wt_parent).unwrap();
        let wt = linked(&wt_parent, false);
        let main_key = serde_json::to_string(&wt.main_checkout).unwrap();
        fs::write(
            &roots.codex_config_toml,
            format!("[projects.{main_key}]\ntrust_level = 'untrusted'\n"),
        )
        .unwrap();
        assert_eq!(
            assess_with_roots(Codex, &wt.worktree_root, true, true, &roots),
            Untrusted
        );
        assert_eq!(
            assess_with_roots(Codex, &wt.worktree_root, false, true, &roots),
            Untrusted
        );
    }

    #[test]
    fn linked_worktree_inheritance_takes_precedence_in_both_yolo_and_non_yolo() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let wt = linked(&home, true);
        let roots = roots(dir.path()).with_home(home);
        for kind in SUPPORTED {
            grant_with_roots(kind, &wt.main_checkout, &roots).unwrap();
            let expected = InheritableWorktree {
                main_checkout: wt.main_checkout.clone(),
                worktree_root: wt.worktree_root.clone(),
            };
            assert_eq!(
                assess_with_roots(kind, &wt.worktree_root, true, false, &roots),
                expected
            );
            assert_eq!(
                assess_with_roots(kind, &wt.worktree_root, true, true, &roots),
                expected
            );
        }
    }

    #[test]
    fn yolo_grant_rechecks_cleanliness_and_distrust_under_writer_lock() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let clean = home.join("work/clean");
        fs::create_dir_all(&clean).unwrap();
        let roots = roots(dir.path()).with_home(home);
        let canonical_clean = clean.canonicalize().unwrap();
        assert_eq!(
            assess_with_roots(Claude, &canonical_clean, true, true, &roots),
            YoloCleanDirectory
        );

        // TOCTOU: `.claude` appears before the locked grant executes.
        fs::create_dir(canonical_clean.join(".claude")).unwrap();
        assert!(
            grant_checked_with_roots(Claude, &canonical_clean, &roots, &YoloCleanDirectory)
                .is_err()
        );
        assert!(!roots.claude_json.exists());

        // Remove `.claude`, then mark explicitly distrusted before the locked grant executes.
        fs::remove_dir(canonical_clean.join(".claude")).unwrap();
        let key = serde_json::to_string(&canonical_clean).unwrap();
        let refusal = format!(r#"{{"projects":{{{key}:{{"hasTrustDialogAccepted":false}}}}}}"#);
        fs::write(&roots.claude_json, &refusal).unwrap();
        assert!(
            grant_checked_with_roots(Claude, &canonical_clean, &roots, &YoloCleanDirectory)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&roots.claude_json).unwrap(), refusal);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_directory_fails_closed_for_yolo_auto_trust() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let locked = home.join("locked");
        fs::create_dir_all(&locked).unwrap();
        let roots = roots(dir.path()).with_home(home);
        let canonical_locked = locked.canonicalize().unwrap();
        fs::set_permissions(&canonical_locked, fs::Permissions::from_mode(0o000)).unwrap();
        let assessment = assess_with_roots(Codex, &canonical_locked, true, true, &roots);
        fs::set_permissions(&canonical_locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(assessment, Untrusted);
    }

    #[test]
    fn windows_home_and_root_boundary_rules_are_case_and_separator_insensitive() {
        let home = r"\\?\C:\Users\me";
        // $HOME itself and its ancestors match regardless of verbatim prefix, slash, or casing.
        assert!(windows_is_same_path(home, r"c:\users\me\"));
        assert!(windows_is_same_or_ancestor(r"C:\Users\me", home));
        assert!(windows_is_same_or_ancestor(r"c:/users", home));
        assert!(windows_is_same_or_ancestor(r"C:\", home));
        assert!(windows_is_same_or_ancestor(r"\\?\c:\", home));
        // Sibling directories with a shared string prefix and other drives do not match.
        assert!(!windows_is_same_or_ancestor(r"C:\Users\mellow", home));
        assert!(!windows_is_same_or_ancestor(home, r"C:\Users\mellow"));
        assert!(!windows_is_same_or_ancestor(r"D:\", home));
        // Descendants under $HOME match $HOME as an ancestor, not vice versa.
        assert!(windows_is_same_or_ancestor(home, r"c:\users\me\work\clean"));
        assert!(!windows_is_same_or_ancestor(
            r"c:\users\me\work\clean",
            home
        ));
        // UNC share boundary matching.
        assert!(windows_is_same_path(
            r"\\?\UNC\Server\Share\",
            r"\\server\share"
        ));
        assert!(windows_is_same_or_ancestor(
            r"\\?\UNC\Server\Share",
            r"\\server\share\work"
        ));
        assert!(!windows_is_same_or_ancestor(
            r"\\?\UNC\Server\Share",
            r"\\server\share2\work"
        ));
    }

    #[test]
    fn distrusted_outer_ancestor_and_untrusted_outer_config_cannot_be_hidden_by_trusted_mid() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let outer = home.join("outer");
        let mid = outer.join("trusted-mid");
        let clean = mid.join("clean");
        fs::create_dir_all(&clean).unwrap();
        let roots = roots(dir.path()).with_home(home.clone());
        grant_with_roots(Claude, &mid, &roots).unwrap();
        assert_eq!(
            assess_with_roots(Claude, &clean, true, true, &roots),
            YoloCleanDirectory
        );

        // An untrusted `.claude` above `trusted-mid` still blocks YOLO auto-trust.
        fs::create_dir(outer.join(".claude")).unwrap();
        assert_eq!(
            assess_with_roots(Claude, &clean, true, true, &roots),
            Untrusted
        );
        fs::remove_dir(outer.join(".claude")).unwrap();

        // An explicit refusal above `trusted-mid` cannot be bypassed by the intermediate trust.
        let outer_key = serde_json::to_string(&outer.canonicalize().unwrap()).unwrap();
        let mid_key = serde_json::to_string(&mid.canonicalize().unwrap()).unwrap();
        fs::write(
            &roots.claude_json,
            format!(
                r#"{{"projects":{{{outer_key}:{{"hasTrustDialogAccepted":false}},{mid_key}:{{"hasTrustDialogAccepted":true}}}}}}"#
            ),
        )
        .unwrap();
        assert_eq!(
            assess_with_roots(Claude, &clean, true, true, &roots),
            Untrusted
        );
    }

    #[test]
    fn worktree_refusals_and_untrusted_main_configs_block_inheritance_and_yolo() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let wt = linked(&home, false);
        let roots = roots(dir.path()).with_home(home.clone());
        let main_key = serde_json::to_string(&wt.main_checkout).unwrap();
        let sub_key = serde_json::to_string(&wt.main_checkout.join("src")).unwrap();

        // A trusted counterpart (`main/src`) must never override a distrusted `main_checkout`.
        fs::write(
            &roots.codex_config_toml,
            format!(
                "[projects.{main_key}]\ntrust_level = 'untrusted'\n[projects.{sub_key}]\ntrust_level = 'trusted'\n"
            ),
        )
        .unwrap();
        assert_eq!(
            assess_with_roots(Codex, &wt.worktree_root.join("src"), true, false, &roots),
            Untrusted
        );
        assert_eq!(
            assess_with_roots(Codex, &wt.worktree_root.join("src"), false, true, &roots),
            Untrusted
        );
        assert_eq!(
            assess_with_roots(Codex, &wt.worktree_root.join("src"), true, true, &roots),
            Untrusted
        );

        // A stored refusal on a missing counterpart still blocks both inheritance and YOLO.
        let missing_sub = wt.worktree_root.join("new-sub");
        fs::create_dir(&missing_sub).unwrap();
        let missing_counterpart_key =
            serde_json::to_string(&wt.main_checkout.join("new-sub")).unwrap();
        fs::write(
            &roots.codex_config_toml,
            format!(
                "[projects.{main_key}]\ntrust_level = 'trusted'\n[projects.{missing_counterpart_key}]\ntrust_level = 'untrusted'\n"
            ),
        )
        .unwrap();
        assert_eq!(
            assess_with_roots(Codex, &missing_sub, true, true, &roots),
            Untrusted
        );

        // An untrusted `main_checkout` with `.claude` blocks YOLO auto-trust on a linked worktree.
        fs::remove_file(&roots.codex_config_toml).unwrap();
        fs::create_dir(wt.main_checkout.join(".claude")).unwrap();
        assert_eq!(
            assess_with_roots(Claude, &wt.worktree_root, true, true, &roots),
            Untrusted
        );
    }

    #[test]
    fn corrupt_trust_files_and_broken_worktree_metadata_fail_closed_for_yolo() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let clean = home.join("work/clean");
        fs::create_dir_all(&clean).unwrap();
        let roots = roots(dir.path()).with_home(home.clone());

        // Corrupt trust files must fail closed (`Untrusted`), never `YoloCleanDirectory`.
        for (kind, path) in [
            (Antigravity, &roots.agy_settings_json),
            (Claude, &roots.claude_json),
            (Codex, &roots.codex_config_toml),
            (Grok, &roots.grok_trusted_folders_toml),
            (Pi, &roots.pi_trust_json),
            (Pi, &roots.pi_settings_json),
        ] {
            fs::write(path, "[broken").unwrap();
            assert_eq!(
                assess_with_roots(kind, &clean, true, true, &roots),
                Untrusted,
                "corrupt trust store must fail closed for {kind:?}"
            );
            fs::remove_file(path).unwrap();
        }

        // A forged or broken `.git` file prevents verifying worktree refusal and fails closed.
        let broken_wt = home.join("work/broken-wt");
        fs::create_dir_all(&broken_wt).unwrap();
        fs::write(broken_wt.join(".git"), "gitdir: /nonexistent/worktree\n").unwrap();
        assert_eq!(
            assess_with_roots(Codex, &broken_wt, true, true, &roots),
            Untrusted
        );

        // A damaged linked worktree missing `commondir` (with surviving `gitdir`) must fail closed.
        let damaged_parent = home.join("work/damaged-wt");
        fs::create_dir_all(&damaged_parent).unwrap();
        let damaged = linked(&damaged_parent, false);
        fs::remove_file(
            damaged
                .main_checkout
                .join(".git/worktrees/branch/commondir"),
        )
        .unwrap();
        assert_eq!(
            assess_with_roots(Codex, &damaged.worktree_root, true, true, &roots),
            Untrusted
        );

        // A valid git submodule (`.git` file pointing to a real repo dir with `HEAD` + `objects/`
        // and no `commondir`/`gitdir`) is not a linked worktree and still auto-trusts when clean.
        let repo = home.join("work/submodule-host");
        let mod_git = repo.join(".git/modules/sub");
        let sub = repo.join("sub");
        fs::create_dir_all(mod_git.join("objects")).unwrap();
        fs::write(mod_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
        assert_eq!(
            assess_with_roots(Codex, &sub, true, true, &roots),
            YoloCleanDirectory
        );

        // An unrelated malformed entry in a trust store must NOT suppress `Distrusted` disclosure
        // on a valid target entry, while still failing closed on clean YOLO candidates.
        let target = home.join("work/valid-distrusted");
        fs::create_dir_all(&target).unwrap();
        let target_key = serde_json::to_string(&target.canonicalize().unwrap()).unwrap();
        fs::write(
            &roots.codex_config_toml,
            format!(
                "[projects.{target_key}]\ntrust_level = 'untrusted'\n[projects.'/other/malformed']\ntrust_level = 123\n"
            ),
        )
        .unwrap();
        assert_eq!(
            assess_with_roots(Codex, &target, true, false, &roots),
            Distrusted
        );
        assert_eq!(
            assess_with_roots(Codex, &clean, true, true, &roots),
            Untrusted
        );

        // Pi must preserve an explicit refusal from `trust.json` even when `settings.json` is
        // corrupt or has an unrecognized `defaultProjectTrust`, while still failing closed on clean
        // YOLO candidates.
        fs::write(&roots.pi_trust_json, format!("{{{target_key}:false}}")).unwrap();
        for bad_settings in ["[broken", "[]", r#"{"defaultProjectTrust":"bogus"}"#] {
            fs::write(&roots.pi_settings_json, bad_settings).unwrap();
            assert_eq!(
                assess_with_roots(Pi, &target, true, false, &roots),
                Distrusted,
                "Pi refusal must survive bad settings: {bad_settings}"
            );
            assert_eq!(
                assess_with_roots(Pi, &clean, true, true, &roots),
                Untrusted,
                "Pi YOLO must fail closed with bad settings: {bad_settings}"
            );
        }
    }

    #[test]
    fn codex_honors_distrusted_home_when_home_is_active_git_project_root() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let clean = home.join("work/clean");
        let empty_dot_git = home.join("work/empty-dot-git");
        let nested_repo = home.join("work/nested-repo");
        fs::create_dir_all(&clean).unwrap();
        fs::create_dir_all(empty_dot_git.join(".git")).unwrap();
        fs::create_dir_all(nested_repo.join(".git")).unwrap();
        fs::write(nested_repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let roots = roots(dir.path()).with_home(home.clone());
        let home_key = serde_json::to_string(&home.canonicalize().unwrap()).unwrap();
        fs::write(
            &roots.codex_config_toml,
            format!("[projects.{home_key}]\ntrust_level = 'untrusted'\n"),
        )
        .unwrap();

        // Without `$HOME/.git/HEAD`, `$HOME` is not Codex's enclosing repo root.
        assert_eq!(
            assess_with_roots(Codex, &clean, true, true, &roots),
            YoloCleanDirectory
        );
        // Once `$HOME/.git/HEAD` exists (dotfiles repo), `$HOME` is Codex's enclosing repo root for
        // `clean` and for `empty_dot_git` (an empty `.git/` without `HEAD` is skipped by Codex).
        fs::create_dir(home.join(".git")).unwrap();
        fs::write(home.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(
            assess_with_roots(Codex, &clean, true, true, &roots),
            Untrusted
        );
        assert_eq!(
            assess_with_roots(Codex, &empty_dot_git, true, true, &roots),
            Untrusted
        );
        // A valid nested repository (`.git/HEAD`) has its own root, so clean nested repos work.
        assert_eq!(
            assess_with_roots(Codex, &nested_repo, true, true, &roots),
            YoloCleanDirectory
        );
    }

    #[cfg(unix)]
    #[test]
    fn conflicting_aliases_symlinked_home_and_world_writable_cwd_fail_closed() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let volume_home = dir.path().join("volumes/data/me");
        let users_dir = dir.path().join("users");
        let symlinked_home = users_dir.join("me");
        let clean = volume_home.join("work/clean");
        fs::create_dir_all(&clean).unwrap();
        fs::create_dir_all(&users_dir).unwrap();
        symlink(&volume_home, &symlinked_home).unwrap();
        let roots = roots(dir.path()).with_home(symlinked_home.clone());

        // Clean child under a symlinked `$HOME` auto-trusts, while both lexical and canonical
        // home ancestors stay protected.
        assert_eq!(
            assess_with_roots(Codex, &clean, true, true, &roots),
            YoloCleanDirectory
        );
        assert_eq!(
            assess_with_roots(Codex, &users_dir, true, true, &roots),
            Untrusted
        );
        assert_eq!(
            assess_with_roots(Codex, &dir.path().join("volumes/data"), true, true, &roots),
            Untrusted
        );

        // Conflicting aliases without an exact canonical key must let `Distrusted` win in both
        // entry orders, and a manual override grant must write the exact key so reassessment trusts.
        let alias_a = dir.path().canonicalize().unwrap().join("alias-a");
        let alias_b = dir.path().canonicalize().unwrap().join("alias-b");
        symlink(&clean, &alias_a).unwrap();
        symlink(&clean, &alias_b).unwrap();
        let a = serde_json::to_string(&alias_a).unwrap();
        let b = serde_json::to_string(&alias_b).unwrap();
        let exact = serde_json::to_string(&clean.canonicalize().unwrap()).unwrap();
        for config in [
            format!("[projects.{a}]\ntrust_level = 'trusted'\n[projects.{b}]\ntrust_level = 'untrusted'\n"),
            format!("[projects.{b}]\ntrust_level = 'untrusted'\n[projects.{a}]\ntrust_level = 'trusted'\n"),
        ] {
            fs::write(&roots.codex_config_toml, config).unwrap();
            assert_eq!(
                assess_with_roots(Codex, &clean, true, true, &roots),
                Distrusted
            );
            assert!(
                grant_checked_with_roots(Codex, &clean.canonicalize().unwrap(), &roots, &Distrusted)
                    .unwrap()
                    .wrote_config
            );
            assert_eq!(
                assess_with_roots(Codex, &clean, true, true, &roots),
                AlreadyTrusted
            );
        }
        // An exact canonical `trusted` key beats an earlier `untrusted` alias in either order.
        for config in [
            format!("[projects.{b}]\ntrust_level = 'untrusted'\n[projects.{exact}]\ntrust_level = 'trusted'\n"),
            format!("[projects.{exact}]\ntrust_level = 'trusted'\n[projects.{b}]\ntrust_level = 'untrusted'\n"),
        ] {
            fs::write(&roots.codex_config_toml, config).unwrap();
            assert_eq!(
                assess_with_roots(Codex, &clean, true, true, &roots),
                AlreadyTrusted
            );
        }
        fs::remove_file(&roots.codex_config_toml).unwrap();

        // A world-writable `cwd` (such as `/tmp`) must never auto-trust directly.
        let shared = volume_home.join("shared-tmp");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
        let assessment = assess_with_roots(Codex, &shared, true, true, &roots);
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(assessment, Untrusted);
    }
}
