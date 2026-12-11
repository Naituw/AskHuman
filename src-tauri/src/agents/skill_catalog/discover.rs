use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::{brief, frontmatter, valid_name, AgentKind, Catalog, LaunchTarget, SkillEntry};
use super::{SkillOrigin, SkillScope};
use crate::integrations::agent_launch;
use crate::paths;

const MAX_DEPTH: usize = 4;
const MAX_DIRS: usize = 1000;
const MAX_FILE_BYTES: u64 = 64 * 1024;
const AGENT_SKILL_DIRS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];
const CURSOR_DIRS: [&str; 5] = [".cursor", ".agents", ".claude", ".codex", ".grok"];
const GROK_DIRS: [&str; 4] = [".grok", ".agents", ".claude", ".cursor"];

pub(super) struct Source {
    pub root: PathBuf,
    pub home: PathBuf,
    pub executable: Option<PathBuf>,
}

impl Source {
    pub fn for_route(kind: AgentKind, route: LaunchTarget) -> Self {
        let home = paths::integration_home();
        let mut executable = None;
        let root = match kind {
            AgentKind::Codex => {
                let cli = (route == LaunchTarget::Terminal)
                    .then(|| agent_launch::catalog_executable(kind))
                    .flatten();
                if let Some((bin, root)) =
                    crate::codex_desktop::catalog_runtime(route, cli.as_deref())
                {
                    executable = Some(bin);
                    root
                } else {
                    crate::codex_desktop::catalog_home()
                }
            }
            AgentKind::Claude => configured_root(kind, "CLAUDE_CONFIG_DIR", paths::claude_dir),
            AgentKind::Cursor => configured_root(kind, "CURSOR_CONFIG_DIR", paths::cursor_dir),
            AgentKind::Antigravity => configured_root(kind, "GEMINI_HOME", || home.join(".gemini")),
            AgentKind::Pi => configured_root(kind, "PI_CODING_AGENT_DIR", paths::pi_agent_dir),
            AgentKind::Grok => configured_root(kind, "GROK_HOME", paths::grok_dir),
            AgentKind::Dsh => configured_root(kind, "DSH_HOME", paths::dsh_dir),
        };
        let root = if root.is_absolute() {
            root
        } else {
            home.join(root)
        };
        Self {
            home,
            root,
            executable,
        }
    }

    pub fn load(&self, kind: AgentKind, cwd: &Path, force_reload: bool) -> Catalog {
        let live = match kind {
            AgentKind::Codex => self.executable.as_ref().map(|executable| {
                crate::codex_desktop::models::list_skills(
                    executable,
                    &self.root,
                    cwd,
                    force_reload,
                    Duration::from_secs(3),
                )
                .map(|values| values.iter().filter_map(codex_entry).collect())
            }),
            AgentKind::Grok => self
                .executable
                .clone()
                .or_else(|| agent_launch::catalog_executable(kind).map(PathBuf::from))
                .map(|executable| self.inspect_grok(&executable, cwd)),
            _ => None,
        };
        let catalog = match live {
            Some(Ok(entries)) => Catalog {
                entries,
                truncated: false,
            },
            Some(Err(error)) => {
                eprintln!(
                    "AskHuman: {} skill discovery fell back to disk: {error}",
                    kind.as_str()
                );
                self.scan(kind, cwd)
            }
            None => self.scan(kind, cwd),
        };
        finish(catalog, kind)
    }

    fn inspect_grok(&self, executable: &Path, cwd: &Path) -> Result<Vec<SkillEntry>, String> {
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let socket_dir = tempfile::Builder::new()
            .prefix("ah-grok-")
            .tempdir_in(base)
            .map_err(|error| format!("Could not isolate Grok inspect: {error}"))?;
        let socket = socket_dir.path().join("leader.sock");
        let args = [
            "inspect",
            "--json",
            "--leader-socket",
            socket.to_str().ok_or("Invalid socket path")?,
        ];
        let mut command = agent_launch::login_shell_command(
            executable.to_str().ok_or("Invalid Grok executable path")?,
            &args,
        );
        command.current_dir(cwd).env("GROK_HOME", &self.root);
        let report = agent_launch::run_json_listing(command, Duration::from_secs(3))?;
        let values = report["skills"]
            .as_array()
            .ok_or("Grok did not return a skill catalog")?;
        let root = crate::project::git_root(cwd);
        Ok(values
            .iter()
            .filter_map(|value| grok_entry(value, cwd, root.as_deref().unwrap_or(cwd)))
            .collect())
    }

    pub(super) fn scan(&self, kind: AgentKind, cwd: &Path) -> Catalog {
        use Layout::*;
        use SkillScope::*;
        let root = crate::project::git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
        let projects = || {
            cwd.ancestors()
                .take_while(|ancestor| ancestor.starts_with(&root))
        };
        let mut scanner = Scanner {
            kind,
            catalog: Catalog::default(),
        };
        match kind {
            AgentKind::Codex => {
                for dir in projects() {
                    scanner.scan(dir.join(".agents/skills"), Project, RecursiveSkills);
                }
                scanner.scan(self.home.join(".agents/skills"), User, RecursiveSkills);
                scanner.scan(self.root.join("skills"), User, CodexHome);
            }
            AgentKind::Claude => {
                scanner.scan(self.root.join("skills"), User, Skills);
                scanner.scan(self.root.join("commands"), User, RecursiveCommands);
                for dir in projects() {
                    scanner.scan(dir.join(".claude/skills"), Project, Skills);
                    scanner.scan(dir.join(".claude/commands"), Project, RecursiveCommands);
                }
            }
            AgentKind::Cursor => {
                for dir in projects() {
                    for vendor in CURSOR_DIRS {
                        scanner.scan(dir.join(vendor).join("skills"), Project, Skills);
                    }
                    for vendor in [".cursor", ".claude"] {
                        scanner.scan(dir.join(vendor).join("commands"), Project, Commands);
                    }
                }
                for vendor in CURSOR_DIRS {
                    let dir = if vendor == ".cursor" {
                        self.root.clone()
                    } else {
                        self.home.join(vendor)
                    };
                    scanner.scan(dir.join("skills"), User, Skills);
                    if matches!(vendor, ".cursor" | ".claude") {
                        scanner.scan(dir.join("commands"), User, Commands);
                    }
                }
                scanner.scan(self.root.join("skills-cursor"), Builtin, Skills);
            }
            AgentKind::Antigravity => {
                for dir in projects() {
                    for vendor in AGENT_SKILL_DIRS {
                        scanner.scan(dir.join(vendor).join("skills"), Project, Skills);
                    }
                }
                scanner.scan(self.root.join("config/skills"), User, Skills);
                scanner.scan(self.home.join(".agents/skills"), User, Skills);
                scanner.scan(
                    self.root.join("antigravity-cli/builtin/skills"),
                    Builtin,
                    Skills,
                );
            }
            AgentKind::Pi => {
                for dir in projects() {
                    let pi = dir.join(".pi");
                    scanner.scan(pi.join("skills"), Project, Pi);
                    scanner.scan(dir.join(".agents/skills"), Project, Skills);
                    scanner.pi_settings(&pi, &self.home, Project);
                }
                scanner.scan(self.root.join("skills"), User, Pi);
                scanner.scan(self.home.join(".agents/skills"), User, Skills);
                scanner.pi_settings(&self.root, &self.home, User);
            }
            AgentKind::Grok => {
                for dir in projects() {
                    for vendor in GROK_DIRS {
                        scanner.scan(dir.join(vendor).join("skills"), Project, RecursiveSkills);
                        scanner.scan(dir.join(vendor).join("commands"), Project, Commands);
                    }
                }
                for vendor in GROK_DIRS {
                    let dir = if vendor == ".grok" {
                        self.root.clone()
                    } else {
                        self.home.join(vendor)
                    };
                    scanner.scan(dir.join("skills"), User, RecursiveSkills);
                    scanner.scan(dir.join("commands"), User, Commands);
                }
            }
            // DeepSeek Harness reads skill directories from the project's `.dsh` and `.agents`,
            // then from `$DSH_HOME/skills` and the shared `~/.agents/skills`.
            AgentKind::Dsh => {
                for dir in projects() {
                    scanner.scan(dir.join(".dsh/skills"), Project, Skills);
                    scanner.scan(dir.join(".agents/skills"), Project, Skills);
                }
                scanner.scan(self.root.join("skills"), User, Skills);
                scanner.scan(self.home.join(".agents/skills"), User, Skills);
            }
        }
        scanner.catalog
    }
}

fn configured_root(kind: AgentKind, env: &str, default: impl FnOnce() -> PathBuf) -> PathBuf {
    crate::development::session::directory_for(kind)
        .or_else(|| {
            std::env::var_os(env)
                .filter(|root| !root.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(default)
}

fn codex_entry(value: &Value) -> Option<SkillEntry> {
    if value["enabled"] != true {
        return None;
    }
    let scope = match value["scope"].as_str()? {
        "repo" => SkillScope::Project,
        "user" if value["pluginId"].as_str().is_some() => SkillScope::Plugin,
        "user" => SkillScope::User,
        "system" | "admin" => SkillScope::Builtin,
        _ => return None,
    };
    let name = value["name"].as_str()?.to_owned();
    let mut entry = entry(
        name,
        PathBuf::from(value["path"].as_str()?),
        scope,
        SkillOrigin::SkillMd,
    )?;
    entry.display_name = value["interface"]["displayName"]
        .as_str()
        .map(str::trim)
        .filter(|display| !display.is_empty() && *display != entry.name)
        .map(str::to_owned);
    entry.description = value["interface"]["shortDescription"]
        .as_str()
        .or_else(|| value["shortDescription"].as_str())
        .or_else(|| value["description"].as_str())
        .and_then(brief);
    Some(entry)
}

fn grok_entry(value: &Value, cwd: &Path, project_root: &Path) -> Option<SkillEntry> {
    if value["userInvocable"] == false || value["disabled"] == true {
        return None;
    }
    let source = &value["source"];
    let path = cwd.join(source["path"].as_str()?);
    let name = value["name"].as_str()?.to_owned();
    if managed(&name, &path) {
        return None;
    }
    let scope = match source["type"].as_str() {
        Some("project" | "local" | "repo") => SkillScope::Project,
        Some("bundled" | "builtin" | "server") => SkillScope::Builtin,
        Some(kind) if kind.starts_with("plugin") => SkillScope::Plugin,
        Some("user") => SkillScope::User,
        _ if path.starts_with(project_root) => SkillScope::Project,
        _ => SkillScope::User,
    };
    let origin = if path.file_name().is_some_and(|name| name == "SKILL.md") {
        SkillOrigin::SkillMd
    } else {
        SkillOrigin::CommandMd
    };
    let mut entry = entry(name, path, scope, origin)?;
    entry.invoke_name = value["invocableAs"]
        .as_str()
        .map(|name| name.trim_start_matches('/'))
        .filter(|name| valid_name(name))
        .unwrap_or(&entry.name)
        .to_owned();
    entry.description = value["interface"]["shortDescription"]
        .as_str()
        .or_else(|| value["shortDescription"].as_str())
        .or_else(|| value["description"].as_str())
        .and_then(brief);
    Some(entry)
}

pub(super) fn finish(mut catalog: Catalog, kind: AgentKind) -> Catalog {
    if kind == AgentKind::Claude {
        // A skill shadows a legacy command of the same name. Within each origin, user wins.
        catalog.entries.sort_by_key(|entry| {
            (
                entry.origin == SkillOrigin::CommandMd,
                entry.scope != SkillScope::User,
            )
        });
    }
    let mut seen = HashSet::new();
    catalog
        .entries
        .retain(|entry| seen.insert(entry.name.clone()));
    catalog.entries.sort_by_cached_key(|entry| {
        (
            entry.scope,
            entry.name.to_ascii_lowercase(),
            entry.name.clone(),
        )
    });
    catalog
}

fn entry(
    name: String,
    path: PathBuf,
    scope: SkillScope,
    origin: SkillOrigin,
) -> Option<SkillEntry> {
    valid_name(&name).then(|| SkillEntry {
        invoke_name: name.clone(),
        name,
        path,
        scope,
        origin,
        display_name: None,
        description: None,
    })
}

fn managed(name: &str, path: &Path) -> bool {
    name == "interaction-protocol"
        || path
            .components()
            .any(|part| part.as_os_str() == "interaction-protocol")
}

#[derive(Clone, Copy)]
enum Layout {
    Skills,
    RecursiveSkills,
    CodexHome,
    Commands,
    RecursiveCommands,
    Pi,
}

impl Layout {
    fn depth(self) -> usize {
        match self {
            Self::Skills => 1,
            Self::Commands => 0,
            _ => MAX_DEPTH,
        }
    }

    fn origin(self, path: &Path, depth: usize) -> Option<SkillOrigin> {
        match self {
            Self::Commands | Self::RecursiveCommands
                if path.extension().is_some_and(|ext| ext == "md") =>
            {
                Some(SkillOrigin::CommandMd)
            }
            Self::Pi if depth == 0 && path.extension().is_some_and(|ext| ext == "md") => {
                Some(SkillOrigin::SkillMd)
            }
            Self::Skills | Self::RecursiveSkills | Self::CodexHome | Self::Pi
                if depth > 0 && path.file_name().is_some_and(|file| file == "SKILL.md") =>
            {
                Some(SkillOrigin::SkillMd)
            }
            _ => None,
        }
    }
}

struct Scanner {
    kind: AgentKind,
    catalog: Catalog,
}

impl Scanner {
    fn scan(&mut self, path: PathBuf, scope: SkillScope, layout: Layout) {
        self.walk(&path, scope, layout, 0, &mut HashSet::new());
    }

    fn walk(
        &mut self,
        path: &Path,
        scope: SkillScope,
        layout: Layout,
        depth: usize,
        visited: &mut HashSet<PathBuf>,
    ) {
        let Some(canonical) = readable(path, path.canonicalize()) else {
            return;
        };
        if visited.contains(&canonical) {
            return;
        }
        if visited.len() == MAX_DIRS {
            self.catalog.truncated = true;
            return;
        }
        let Some(dir) = readable(path, fs::read_dir(path)) else {
            return;
        };
        visited.insert(canonical);
        let mut children: Vec<_> = dir.filter_map(|child| readable(path, child)).collect();
        children.sort_unstable_by_key(fs::DirEntry::file_name);
        for child in children {
            let name = child.file_name();
            let system = depth == 0 && matches!(layout, Layout::CodexHome) && name == ".system";
            if name.to_string_lossy().starts_with('.') && !system {
                continue;
            }
            let child = child.path();
            if let Some(origin) = layout.origin(&child, depth) {
                self.markdown(&child, scope, origin, depth > 0);
            }
            if depth < layout.depth() && child.is_dir() {
                let scope = if system { SkillScope::Builtin } else { scope };
                self.walk(&child, scope, layout, depth + 1, visited);
            }
        }
    }

    fn markdown(&mut self, path: &Path, scope: SkillScope, origin: SkillOrigin, nested: bool) {
        let Some(text) = read_text(path) else { return };
        let (header, body) = frontmatter::parse(&text);
        if header.user_invocable == Some(false)
            || (self.kind == AgentKind::Antigravity && header.disable_slash_command)
            || (self.kind == AgentKind::Cursor && header.always_apply)
        {
            return;
        }
        let stem = if origin == SkillOrigin::SkillMd
            && nested
            && path.file_name().is_some_and(|name| name == "SKILL.md")
        {
            path.parent().and_then(Path::file_name)
        } else {
            path.file_stem()
        };
        let Some(name) = header
            .name
            .or_else(|| stem.map(|stem| stem.to_string_lossy().into_owned()))
        else {
            return;
        };
        if matches!(self.kind, AgentKind::Cursor | AgentKind::Grok) && managed(&name, path) {
            return;
        }
        let description = header
            .description
            .as_deref()
            .or_else(|| {
                (origin == SkillOrigin::CommandMd)
                    .then(|| body.lines().find(|line| !line.trim().is_empty()))
                    .flatten()
            })
            .and_then(brief);
        if self.kind == AgentKind::Pi && description.is_none() {
            return;
        }
        if let Some(mut entry) = entry(name, path.to_path_buf(), scope, origin) {
            entry.description = description;
            self.catalog.entries.push(entry);
        }
    }

    fn pi_settings(&mut self, dir: &Path, home: &Path, scope: SkillScope) {
        let path = dir.join("settings.json");
        let Some(text) = read_text(&path) else { return };
        let Some(settings) = readable(
            &path,
            serde_json::from_str::<Value>(&text).map_err(io::Error::other),
        ) else {
            return;
        };
        let Some(skills) = settings["skills"].as_array() else {
            return;
        };
        for skill in skills.iter().filter_map(Value::as_str) {
            let path = if let Some(relative) = skill.strip_prefix("~/") {
                home.join(relative)
            } else {
                dir.join(skill)
            };
            if path.is_dir() {
                self.scan(path, scope, Layout::Pi);
            } else if path.extension().is_some_and(|ext| ext == "md") {
                self.markdown(&path, scope, SkillOrigin::SkillMd, true);
            }
        }
    }
}

fn readable<T>(path: &Path, result: io::Result<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            eprintln!(
                "AskHuman: could not read skill catalog source {}: {error}",
                path.display()
            );
            None
        }
    }
}

fn read_text(path: &Path) -> Option<String> {
    if !readable(path, path.metadata())?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    readable(
        path,
        File::open(path).and_then(|file| file.take(MAX_FILE_BYTES).read_to_end(&mut bytes)),
    )?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_live_metadata_maps_only_enabled_skills_and_keeps_paths_private() {
        for (scope, plugin, expected) in [
            ("repo", Value::Null, SkillScope::Project),
            ("user", Value::Null, SkillScope::User),
            (
                "user",
                Value::String("plugin@example".into()),
                SkillScope::Plugin,
            ),
            ("system", Value::Null, SkillScope::Builtin),
            ("admin", Value::Null, SkillScope::Builtin),
        ] {
            let mut value = serde_json::json!({
                "enabled": true,
                "name": "review",
                "interface": {"displayName": "Review changes"},
                "description": "👋".repeat(165),
                "path": "/private/skill/SKILL.md",
                "scope": scope,
                "pluginId": plugin
            });
            let entry = codex_entry(&value).unwrap();
            assert_eq!(entry.scope, expected);
            assert_eq!(entry.path, Path::new("/private/skill/SKILL.md"));
            let dto = super::super::TaskSkillItem::from(&entry);
            assert_eq!(dto.display_name.as_deref(), Some("Review changes"));
            assert_eq!(dto.description.as_deref().unwrap().chars().count(), 160);
            assert!(serde_json::to_value(dto).unwrap().get("path").is_none());
            value["enabled"] = false.into();
            assert!(codex_entry(&value).is_none());
        }
    }
}
