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
    #[cfg(test)]
    pub lock_dir: PathBuf,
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

    #[cfg(test)]
    pub fn under(root: &Path) -> Self {
        Self {
            agy_settings_json: root.join(".gemini/antigravity-cli/settings.json"),
            claude_json: root.join(".claude.json"),
            codex_config_toml: root.join(".codex/config.toml"),
            grok_trusted_folders_toml: root.join(".grok/trusted_folders.toml"),
            pi_trust_json: root.join(".pi/agent/trust.json"),
            pi_settings_json: root.join(".pi/agent/settings.json"),
            lock_dir: root.join("locks"),
        }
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
    Untrusted,
    Distrusted,
}

impl TrustAssessment {
    pub fn needs_approval(&self) -> bool {
        matches!(self, Self::Untrusted | Self::Distrusted)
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
    crate::path_identity::equivalent(a, b)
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

fn git_pointer(path: &Path, prefix: &str) -> Option<PathBuf> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let contents = fs::read_to_string(path).ok()?;
    let mut lines = contents.lines();
    let raw = lines.next()?.strip_prefix(prefix)?.trim();
    if lines.next().is_some() {
        return None;
    }
    if raw.is_empty() {
        return None;
    }
    Some(path.parent()?.join(raw))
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

pub fn resolve_linked_worktree(cwd: &Path) -> Option<LinkedWorktree> {
    let cwd = canonical(cwd);
    // A nested repository, even a malformed one, ends the search.
    let mut ancestors = cwd.ancestors();
    let root = loop {
        let dir = ancestors.next()?;
        if dir.join("HEAD").is_file()
            && dir.join("objects").is_dir()
            && fs::read_to_string(dir.join("config")).is_ok_and(|c| declares_bare(&c))
        {
            return None;
        }
        match fs::symlink_metadata(dir.join(".git")) {
            Ok(_) => break dir,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        }
    };
    let marker = root.join(".git");
    let git = git_pointer(&marker, "gitdir:")?.canonicalize().ok()?;
    let back = git_pointer(&git.join("gitdir"), "")?;
    // A symlink at an old checkout's marker is not a reciprocal registration.
    if !fs::symlink_metadata(&back).ok()?.is_file() || back.canonicalize().ok()? != marker {
        return None;
    }
    let common = git_pointer(&git.join("commondir"), "")?
        .canonicalize()
        .ok()?;
    if !common.is_dir()
        || common.file_name() != Some(OsStr::new(".git"))
        || !common.join("HEAD").is_file()
    {
        return None;
    }
    let worktrees_dir = common.join("worktrees");
    if git.parent() != Some(worktrees_dir.as_path()) {
        return None;
    }
    match fs::read_to_string(common.join("config")) {
        Ok(config) if declares_bare(&config) => return None,
        Err(e) if e.kind() != ErrorKind::NotFound => return None,
        _ => {}
    }
    let main_checkout = common.parent()?.canonicalize().ok()?;
    if !main_checkout.is_dir() || paths_match(main_checkout.to_str()?, root.to_str()?) {
        return None;
    }
    Some(LinkedWorktree {
        worktree_root: root.to_owned(),
        main_checkout,
    })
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

pub fn assess_for(kind: AgentKind, cwd: &Path, cfg: &crate::config::AppConfig) -> TrustAssessment {
    assess_with_roots(
        kind,
        cwd,
        cfg.agent_collaboration.inherit_worktree_trust,
        &TrustRoots::live_for(kind, cfg),
    )
}

pub fn assess_with_roots(
    kind: AgentKind,
    cwd: &Path,
    inherit_worktree_trust: bool,
    roots: &TrustRoots,
) -> TrustAssessment {
    if !supports_terminal_trust(kind) {
        return TrustAssessment::NotApplicable;
    }
    let cwd = canonical(cwd);
    match explicit_trust_with_roots(kind, &cwd, roots) {
        ExplicitTrust::Trusted => return TrustAssessment::AlreadyTrusted,
        ExplicitTrust::Distrusted => return TrustAssessment::Distrusted,
        ExplicitTrust::Unknown => {}
    }
    if inherit_worktree_trust {
        if let Some(wt) = resolve_linked_worktree(&cwd) {
            let trust = |path: &Path| explicit_trust_with_roots(kind, path, roots);
            let mut source = trust(&wt.main_checkout);
            if let Ok(rel) = cwd.strip_prefix(&wt.worktree_root) {
                if !rel.as_os_str().is_empty() {
                    if trust(&wt.worktree_root) == ExplicitTrust::Distrusted {
                        return TrustAssessment::Untrusted;
                    }
                    // A symlink into an unrelated trusted project cannot vouch for this child.
                    let counterpart = wt.main_checkout.join(rel);
                    if counterpart.canonicalize().is_ok_and(|p| p == counterpart) {
                        match trust(&counterpart) {
                            ExplicitTrust::Unknown => {}
                            decision => source = decision,
                        }
                    }
                }
            }
            if source == ExplicitTrust::Trusted {
                return TrustAssessment::InheritableWorktree {
                    main_checkout: wt.main_checkout,
                    worktree_root: wt.worktree_root,
                };
            }
        }
    }
    TrustAssessment::Untrusted
}

fn read_json(path: &Path) -> Option<Value> {
    jsonc_parser::parse_to_serde_value(&fs::read_to_string(path).ok()?, &ParseOptions::default())
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplicitTrust {
    Trusted,
    Distrusted,
    Unknown,
}

// A stale alias must not hide the decision for the actual launch path.
// Use the same key when displaying the decision and applying a manual grant.
fn project_key<K: AsRef<str>>(keys: impl Iterator<Item = K>, target: &str) -> Option<K> {
    let mut alias = None;
    for key in keys {
        if key.as_ref() == target {
            return Some(key);
        }
        if alias.is_none() && paths_match(key.as_ref(), target) {
            alias = Some(key);
        }
    }
    alias
}

fn toml_trust(
    path: &Path,
    section: &str,
    target: &str,
    field: &str,
    decision: fn(&Item) -> Option<bool>,
) -> Option<bool> {
    let doc = fs::read_to_string(path).ok()?.parse::<DocumentMut>().ok()?;
    let entries = doc.get(section)?.as_table_like()?;
    let keys = entries
        .iter()
        .filter_map(|(k, v)| decision(v.as_table_like()?.get(field)?).map(|_| k));
    let key = project_key(keys, target)?;
    decision(entries.get(key)?.as_table_like()?.get(field)?)
}

#[cfg(test)]
pub fn is_trusted_with_roots(kind: AgentKind, target: &Path, roots: &TrustRoots) -> bool {
    explicit_trust_with_roots(kind, target, roots) == ExplicitTrust::Trusted
}

fn explicit_trust_with_roots(kind: AgentKind, target: &Path, roots: &TrustRoots) -> ExplicitTrust {
    let Some(path) = target.to_str() else {
        return ExplicitTrust::Unknown;
    };
    let decision = match kind {
        AgentKind::Antigravity => read_json(&roots.agy_settings_json).and_then(|v| {
            v["trustedWorkspaces"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .any(|s| paths_match(s, path))
                .then_some(true)
        }),
        AgentKind::Claude => read_json(&roots.claude_json).and_then(|v| {
            let entries = v["projects"].as_object()?;
            let keys = entries
                .iter()
                .filter_map(|(k, v)| v["hasTrustDialogAccepted"].as_bool().map(|_| k));
            let key = project_key(keys, path)?;
            entries[key]["hasTrustDialogAccepted"].as_bool()
        }),
        AgentKind::Codex => toml_trust(
            &roots.codex_config_toml,
            "projects",
            path,
            "trust_level",
            |i| i.as_str().map(|level| level == "trusted"),
        ),
        AgentKind::Grok => toml_trust(
            &roots.grok_trusted_folders_toml,
            "folders",
            path,
            "trusted",
            Item::as_bool,
        ),
        AgentKind::Pi => read_json(&roots.pi_trust_json)
            .and_then(|v| {
                let entries = v.as_object()?;
                target.ancestors().find_map(|dir| {
                    let dir_str = dir.to_str()?;
                    let keys = entries.iter().filter_map(|(k, v)| v.as_bool().map(|_| k));
                    let key = project_key(keys, dir_str)?;
                    entries[key].as_bool()
                })
            })
            .or_else(|| {
                read_json(&roots.pi_settings_json)
                    .is_some_and(|v| v["defaultProjectTrust"] == "always")
                    .then_some(true)
            }),
        AgentKind::Cursor | AgentKind::Dsh => None,
    };
    match decision {
        Some(true) => ExplicitTrust::Trusted,
        Some(false) => ExplicitTrust::Distrusted,
        None => ExplicitTrust::Unknown,
    }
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
    let expected = assess_with_roots(kind, &cwd, true, roots);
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
    // Re-read both sides of inheritance under the writer lock. A manual grant can
    // override a refusal only when that refusal was disclosed on the card.
    let inherit = matches!(expected, TrustAssessment::InheritableWorktree { .. });
    let current = assess_with_roots(kind, cwd, inherit, roots);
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
            let key = project_key(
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
            let key = project_key(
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
    let key = project_key(entries.iter().map(|(k, _)| k), target).map(str::to_owned);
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
    use TrustAssessment::{AlreadyTrusted, InheritableWorktree, NotApplicable, Untrusted};

    const SUPPORTED: [AgentKind; 5] = [Antigravity, Claude, Codex, Grok, Pi];

    fn roots(dir: &Path) -> TrustRoots {
        TrustRoots {
            agy_settings_json: dir.join("agy.json"),
            claude_json: dir.join("claude.json"),
            codex_config_toml: dir.join("codex.toml"),
            grok_trusted_folders_toml: dir.join("grok.toml"),
            pi_trust_json: dir.join("trust.json"),
            pi_settings_json: dir.join("pi.json"),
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
            assess_with_roots(Codex, &wt.worktree_root, true, &roots),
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
            assess_with_roots(Codex, &wt.worktree_root.join("src"), true, &roots),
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
                assess_with_roots(Codex, &wt.worktree_root.join("src"), true, &roots),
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
        let inherited = assess_with_roots(Codex, cwd, true, &roots);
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
                assess_with_roots(kind, &wt.worktree_root, true, &roots),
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
            assert_eq!(assess_with_roots(kind, &wt.main_checkout, true, &roots), TrustAssessment::Distrusted);
            assert_eq!(assess_with_roots(kind, &wt.worktree_root, true, &roots), Untrusted);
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
                |agent, cwd: &Path, inherit| assess_with_roots(agent, cwd, inherit, &roots);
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
                assess_with_roots(kind, dir.path(), true, &roots),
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
            assert!(assess_with_roots(kind, &cwd, true, &roots).needs_approval());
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
            assert_eq!(assess_with_roots(kind, &cwd, false, &roots), AlreadyTrusted);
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
}
