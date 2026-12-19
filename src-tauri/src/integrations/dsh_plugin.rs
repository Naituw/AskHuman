//! AskHuman-owned DeepSeek Harness (`dsh`) integration artifacts.
//!
//! DeepSeek Harness has no hook configuration. Everything AskHuman needs at run time is carried by
//! one generated Cordis plugin (`<dsh home>/askhuman/plugin.mjs`) that the host loads through a
//! marked block of the machine-local patch file (`<dsh home>/cordis.patch.yml`, shared by every
//! profile). The same block also carries the two settings the plugin cannot change itself:
//! the bash tool's per-call timeout cap (CLI mode) and the `askhuman` MCP client row (MCP mode).
//! The interaction rules live in a marked block of `<dsh home>/AGENTS.md` (`agent_rules`).
//!
//! The plugin embeds its capability flags as JSON between marker comments, like the Pi extension.
//! The flags describe only what is on disk; the lifecycle / Stop / permission preferences live in
//! the shared per-agent preference files of their own modules.
//!
//! The patch file is edited as text because the repository carries no YAML library and the file is
//! the user's: only the marked block is ever rewritten, anything the block cannot coexist with
//! (flow-style top level, a user row with one of our ids) is reported as a conflict instead of
//! being merged.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

const CONFIG_BEGIN: &str = "/* ASKHUMAN_CONFIG_BEGIN */";
const CONFIG_END: &str = "/* ASKHUMAN_CONFIG_END */";
const TEMPLATE: &str = include_str!("../../resources/integrations/dsh/plugin.mjs");
const TEMPLATE_CONFIG_TOKEN: &str = "__ASKHUMAN_CONFIG_JSON__";
const CONFIG_VERSION: u32 = 1;

/// First line of the managed block inside `cordis.patch.yml`.
pub const PATCH_BEGIN: &str = "# AskHuman:begin DO NOT EDIT (managed by AskHuman)";
/// Last line of the managed block inside `cordis.patch.yml`.
pub const PATCH_END: &str = "# AskHuman:end";

/// Row id of the plugin entry.
pub const PLUGIN_ROW_ID: &str = "askhuman-plugin";
/// Row id of the MCP client entry (MCP mode).
pub const MCP_ROW_ID: &str = "askhuman-mcp";
/// Per-call timeout cap of the bash tool: 24 hours, like every other family's CLI wait.
pub const BASH_MAX_TIMEOUT_MS: u64 = 86_400_000;
/// The shipped default per-call timeout of the bash tool, restated because a patch row replaces
/// the whole `config` of the row it targets.
pub const BASH_DEFAULT_TIMEOUT_MS: u64 = 60_000;
/// MCP tool-call timeout of the `askhuman` server: 24 hours.
pub const MCP_TOOL_TIMEOUT_MS: u64 = 86_400_000;
/// MCP server start-up budget.
pub const MCP_STARTUP_TIMEOUT_MS: u64 = 30_000;
/// The MCP client plugin of DeepSeek Harness.
const MCP_CLIENT_PLUGIN: &str = "@deepseek-ai/dsh-mcp-client";

/// The shipped row that configures the shell tool of this platform.
pub fn sandbox_row_id() -> &'static str {
    if cfg!(windows) {
        "pwsh-sandbox"
    } else {
        "bash-sandbox"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PluginConfig {
    version: u32,
    executable: String,
    program_name: String,
    transcripts_dir: String,
    #[serde(default)]
    cli: bool,
    #[serde(default)]
    mcp: bool,
    #[serde(default)]
    lifecycle: bool,
    #[serde(default)]
    stop: bool,
    #[serde(default)]
    subagent_guard: bool,
    #[serde(default)]
    permission: bool,
    #[serde(default)]
    context_recovery: bool,
    #[serde(default)]
    ask_question: bool,
    /// Directories the plugin opens to every session's sandboxed shell (CLI mode). Derived from
    /// the other flags when the plugin is rendered; never edited by hand.
    #[serde(default)]
    writable_roots: Vec<String>,
}

impl PluginConfig {
    fn empty(executable: String) -> Self {
        Self {
            version: CONFIG_VERSION,
            executable,
            program_name: crate::cli::help::program_name(),
            transcripts_dir: transcripts_dir_string(),
            cli: false,
            mcp: false,
            lifecycle: false,
            stop: false,
            subagent_guard: false,
            permission: false,
            context_recovery: false,
            ask_question: false,
            writable_roots: Vec::new(),
        }
    }

    fn any_enabled(&self) -> bool {
        self.cli
            || self.mcp
            || self.lifecycle
            || self.stop
            || self.subagent_guard
            || self.permission
            || self.context_recovery
            || self.ask_question
    }
}

fn transcripts_dir_string() -> String {
    crate::paths::dsh_transcripts_dir()
        .to_string_lossy()
        .to_string()
}

/// What is on disk for the current DeepSeek Harness home.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginStatus {
    /// The plugin file exists (and carries a readable configuration).
    pub installed: bool,
    /// The plugin text or the patch block differs from what the current build would write.
    pub outdated: bool,
    /// Why the patch file cannot take the managed block, when it cannot.
    pub conflict: Option<String>,
    pub cli: bool,
    pub mcp: bool,
    pub lifecycle: bool,
    pub stop: bool,
    pub subagent_guard: bool,
    pub permission: bool,
    pub context_recovery: bool,
    pub ask_question: bool,
}

pub fn status() -> PluginStatus {
    let path = crate::paths::dsh_plugin_file();
    let patch_text = std::fs::read_to_string(crate::paths::dsh_patch_file()).unwrap_or_default();
    let conflict = patch_conflict(&patch_text, &PatchWants::default());
    let Ok(text) = std::fs::read_to_string(&path) else {
        // A block without its plugin is a leftover that an update must clear.
        return PluginStatus {
            outdated: patch_block_text(&patch_text).is_some_and(|body| !body.trim().is_empty()),
            conflict,
            ..PluginStatus::default()
        };
    };
    let Some(config) = parse_config(&text) else {
        return PluginStatus {
            installed: true,
            outdated: true,
            conflict,
            ..PluginStatus::default()
        };
    };
    let expected = crate::development::routing::program_path()
        .ok()
        .and_then(|executable| {
            let refreshed = refreshed_config(config.clone(), executable.to_string_lossy().into());
            let plugin = render(&refreshed).ok()?;
            let block = desired_block(&refreshed);
            Some((plugin, block))
        });
    let outdated = match &expected {
        Some((plugin, block)) => {
            plugin != &text || patch_block_text(&patch_text).map(str::to_string) != *block
        }
        None => true,
    };
    PluginStatus {
        installed: true,
        outdated,
        conflict,
        cli: config.cli,
        mcp: config.mcp,
        lifecycle: config.lifecycle,
        stop: config.stop,
        subagent_guard: config.subagent_guard,
        permission: config.permission,
        context_recovery: config.context_recovery,
        ask_question: config.ask_question,
    }
}

pub fn set_cli_enabled(enabled: bool) -> Result<()> {
    update(|config| {
        config.cli = enabled;
        if enabled {
            // One mode at a time: the CLI cap row and the MCP client row never coexist.
            config.mcp = false;
        }
    })
}

pub fn set_mcp_enabled(enabled: bool) -> Result<()> {
    update(|config| {
        config.mcp = enabled;
        if enabled {
            config.cli = false;
        }
    })
}

pub fn set_lifecycle_enabled(enabled: bool) -> Result<()> {
    update(|config| config.lifecycle = enabled)
}

pub fn set_stop_enabled(enabled: bool) -> Result<()> {
    update(|config| config.stop = enabled)
}

pub fn set_subagent_guard_enabled(enabled: bool) -> Result<()> {
    update(|config| config.subagent_guard = enabled)
}

pub fn set_permission_enabled(enabled: bool) -> Result<()> {
    update(|config| config.permission = enabled)
}

pub fn set_context_recovery_enabled(enabled: bool) -> Result<()> {
    update(|config| config.context_recovery = enabled)
}

pub fn set_ask_question_enabled(enabled: bool) -> Result<()> {
    update(|config| config.ask_question = enabled)
}

pub fn reveal() {
    reveal_path(&crate::paths::dsh_plugin_file());
}

pub fn open() {
    open_path(&crate::paths::dsh_plugin_file());
}

fn update(change: impl FnOnce(&mut PluginConfig)) -> Result<()> {
    let executable = crate::development::routing::program_path()
        .context("failed to resolve current executable")?
        .to_string_lossy()
        .to_string();
    let plugin_path = crate::paths::dsh_plugin_file();
    let patch_path = crate::paths::dsh_patch_file();
    let existing = std::fs::read_to_string(&plugin_path)
        .ok()
        .and_then(|text| parse_config(&text));
    let mut config = existing.unwrap_or_else(|| PluginConfig::empty(executable.clone()));
    config = refreshed_config(config, executable);
    change(&mut config);

    let patch_text = match std::fs::read_to_string(&patch_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", patch_path.display()));
        }
    };

    if !config.any_enabled() {
        // The block goes first: a patch that names a missing plugin only makes the host warn,
        // but nothing should be left behind that refers to files AskHuman is about to remove.
        let rewritten = remove_block(&patch_text);
        if rewritten != patch_text {
            write_patch(&patch_path, &rewritten)?;
        }
        if plugin_path.is_file() {
            std::fs::remove_file(&plugin_path).with_context(|| {
                format!(
                    "failed to remove DeepSeek Harness plugin: {}",
                    plugin_path.display()
                )
            })?;
        }
        if let Some(dir) = plugin_path.parent() {
            let _ = std::fs::remove_dir(dir);
        }
        return Ok(());
    }

    let block = desired_block(&config).context("the plugin needs a patch block")?;
    let rewritten = upsert_block(&patch_text, &block);
    if rewritten != patch_text {
        // Only a block that has to change can collide with the user's rows; an unchanged one
        // is left alone, so turning an unrelated capability off never fails on the user's file.
        let wants = PatchWants {
            cli: config.cli,
            mcp: config.mcp,
        };
        if let Some(conflict) = patch_conflict(&patch_text, &wants) {
            return Err(anyhow!(
                "{} cannot take the AskHuman block: {conflict}",
                patch_path.display()
            ));
        }
    }

    let plugin_text = render(&config)?;
    if let Some(dir) = plugin_path.parent() {
        std::fs::create_dir_all(dir).with_context(|| {
            format!(
                "failed to create DeepSeek Harness plugin directory: {}",
                dir.display()
            )
        })?;
    }
    // The plugin goes first so the block never points at a file that is not there yet.
    atomic_write(&plugin_path, plugin_text.as_bytes()).with_context(|| {
        format!(
            "failed to write DeepSeek Harness plugin: {}",
            plugin_path.display()
        )
    })?;
    if rewritten != patch_text {
        write_patch(&patch_path, &rewritten)?;
    }
    Ok(())
}

fn render(config: &PluginConfig) -> Result<String> {
    // The grants are a pure function of the mode, so the text of an installed plugin only
    // differs from the current build's when the grant set itself changed.
    let mut config = config.clone();
    config.writable_roots = if config.cli {
        cli_writable_roots()
    } else {
        Vec::new()
    };
    let json = serde_json::to_string(&config)?;
    Ok(TEMPLATE.replace(TEMPLATE_CONFIG_TOKEN, &json))
}

/// What the AskHuman command line has to write to from inside DeepSeek Harness's sandboxed shell.
///
/// Measured by tracing every file mutation of the command line while it ran under the shell
/// tool's real Seatbelt profile: asking (attachments included), `--whats-next`, `--agent-help` and
/// the away commands write nothing, and `--show-last` stores the full text of a long recovered
/// message in its own directory. That directory is the whole grant.
///
/// The todo commands also persist under the state directory, but that directory holds the
/// session tokens and the transcripts as well, which a sandboxed shell must not be able to
/// rewrite. A todo write therefore goes through the harness's own `sandbox_permissions` escalation.
fn cli_writable_roots() -> Vec<String> {
    vec![crate::paths::show_last_dir().to_string_lossy().to_string()]
}

fn refreshed_config(mut config: PluginConfig, executable: String) -> PluginConfig {
    config.version = CONFIG_VERSION;
    config.executable = executable;
    config.program_name = crate::cli::help::program_name();
    config.transcripts_dir = transcripts_dir_string();
    config
}

fn parse_config(text: &str) -> Option<PluginConfig> {
    let start = text.find(CONFIG_BEGIN)? + CONFIG_BEGIN.len();
    let end = text[start..].find(CONFIG_END)? + start;
    serde_json::from_str(text[start..end].trim()).ok()
}

// MARK: - Patch block

/// A YAML double-quoted scalar. JSON string syntax is valid YAML and escapes every control and
/// backslash character a path can carry.
fn yaml_str(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
}

/// The block the current configuration wants inside the patch file, or `None` when nothing is
/// enabled. The text is a pure function of the configuration and the plugin path.
fn desired_block(config: &PluginConfig) -> Option<String> {
    if !config.any_enabled() {
        return None;
    }
    let plugin = crate::paths::dsh_plugin_file();
    block_for(config, &plugin.to_string_lossy())
}

fn block_for(config: &PluginConfig, plugin_path: &str) -> Option<String> {
    if !config.any_enabled() {
        return None;
    }
    let mut lines = vec![PATCH_BEGIN.to_string(), "- insert:".to_string()];
    lines.push(format!("    - id: {PLUGIN_ROW_ID}"));
    lines.push(format!("      name: {}", yaml_str(plugin_path)));
    if config.mcp {
        lines.push(format!("    - id: {MCP_ROW_ID}"));
        lines.push(format!("      name: {}", yaml_str(MCP_CLIENT_PLUGIN)));
        lines.push("      config:".to_string());
        lines.push(format!(
            "        serverName: {}",
            crate::integrations::mcp_config::SERVER_NAME
        ));
        lines.push("        transport: stdio".to_string());
        lines.push(format!("        command: {}", yaml_str(&config.executable)));
        lines.push(format!(
            "        args: [{}]",
            yaml_str(crate::integrations::mcp_config::ARG_MCP)
        ));
        lines.push(format!(
            "        startupTimeoutMs: {MCP_STARTUP_TIMEOUT_MS}"
        ));
        lines.push(format!("        toolCallTimeoutMs: {MCP_TOOL_TIMEOUT_MS}"));
    }
    if config.cli {
        // A patch row replaces the whole `config` of the row it targets, so the shipped default
        // is restated next to the raised cap.
        lines.push(format!("- id: {}", sandbox_row_id()));
        lines.push("  config:".to_string());
        lines.push(format!("    timeoutMs: {BASH_DEFAULT_TIMEOUT_MS}"));
        lines.push(format!("    maxTimeoutMs: {BASH_MAX_TIMEOUT_MS}"));
    }
    lines.push(PATCH_END.to_string());
    Some(lines.join("\n"))
}

/// Which rows the block would add, for conflict detection.
#[derive(Default, Clone, Copy)]
struct PatchWants {
    cli: bool,
    mcp: bool,
}

/// The text of the managed block (markers included), if the file has one.
fn patch_block_text(text: &str) -> Option<&str> {
    let (start, end) = block_span(text)?;
    Some(&text[start..end])
}

fn block_span(text: &str) -> Option<(usize, usize)> {
    let start = text.find(PATCH_BEGIN)?;
    let end_marker = text[start..].find(PATCH_END)? + start;
    Some((start, end_marker + PATCH_END.len()))
}

/// `text` without the managed block.
fn without_block(text: &str) -> String {
    match block_span(text) {
        Some((start, end)) => {
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..start]);
            out.push_str(&text[end..]);
            out
        }
        None => text.to_string(),
    }
}

/// The YAML nodes of a patch file: every line that is neither blank nor a comment.
fn significant_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .collect()
}

/// Why the file (outside the block) cannot take the block, if it cannot.
fn patch_conflict(text: &str, wants: &PatchWants) -> Option<String> {
    let rest = without_block(text);
    let lines = significant_lines(&rest);
    if let Some(first) = lines.first() {
        let first = first.trim_end();
        let empty_flow = lines.len() == 1 && first.trim() == "[]";
        if !empty_flow && !(first.starts_with("- ") || first == "-") {
            return Some(
                "its top level is not a block-style list; add the AskHuman rows by hand or convert the file to block style"
                    .to_string(),
            );
        }
        if !empty_flow
            && lines
                .iter()
                .any(|line| matches!(line.trim_end(), "---" | "..."))
        {
            return Some("it uses YAML document markers".to_string());
        }
    }
    let mut ids = vec![PLUGIN_ROW_ID];
    if wants.mcp {
        ids.push(MCP_ROW_ID);
    }
    if wants.cli {
        ids.push(sandbox_row_id());
    }
    for id in ids {
        if rest.lines().any(|line| line_declares_id(line, id)) {
            return Some(format!(
                "it already declares a row with id `{id}` outside the AskHuman block"
            ));
        }
    }
    None
}

/// Whether a (non-comment) line declares `id: <id>` in block or flow style.
fn line_declares_id(line: &str, id: &str) -> bool {
    let code = line.split('#').next().unwrap_or("");
    let mut rest = code;
    while let Some(index) = rest.find("id:") {
        let before_ok = rest[..index]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '-' | '{' | ','));
        let after = rest[index + 3..].trim_start();
        let after = after.trim_start_matches(['\'', '"']);
        if before_ok && after.starts_with(id) {
            let tail = &after[id.len()..];
            if tail
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || matches!(c, '\'' | '"' | ',' | '}'))
            {
                return true;
            }
        }
        rest = &rest[index + 3..];
    }
    false
}

/// Insert or replace the managed block. A lone `[]` (the minimal valid patch file) is replaced by
/// the block; anything else is kept and the block is appended.
fn upsert_block(text: &str, block: &str) -> String {
    if let Some((start, end)) = block_span(text) {
        let mut out = String::with_capacity(text.len() + block.len());
        out.push_str(&text[..start]);
        out.push_str(block);
        out.push_str(&text[end..]);
        return out;
    }
    let lines = significant_lines(text);
    if lines.len() == 1 && lines[0].trim() == "[]" {
        let mut out = String::new();
        let mut replaced = false;
        for line in text.lines() {
            if !replaced && line.trim() == "[]" {
                out.push_str(block);
                replaced = true;
            } else {
                out.push_str(line);
            }
            out.push('\n');
        }
        return out;
    }
    let base = text.trim_end();
    if base.is_empty() {
        format!("{block}\n")
    } else {
        format!("{base}\n\n{block}\n")
    }
}

/// Remove the managed block. A file left with no YAML node at all would not start the host (an
/// empty or comment-only patch is rejected), so it becomes `[]` — or disappears when it was
/// nothing but whitespace.
fn remove_block(text: &str) -> String {
    let Some((start, end)) = block_span(text) else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start]);
    out.push_str(&text[end..]);
    let collapsed = collapse_blank_lines(&out);
    if collapsed.trim().is_empty() {
        return String::new();
    }
    if significant_lines(&collapsed).is_empty() {
        return format!("{}\n[]\n", collapsed.trim_end());
    }
    collapsed
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut previous_blank = false;
    for line in text.split('\n') {
        let blank = line.trim().is_empty();
        if blank && previous_blank {
            continue;
        }
        out.push(line);
        previous_blank = blank;
    }
    let joined = out.join("\n");
    let trimmed = joined.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

fn write_patch(path: &Path, text: &str) -> Result<()> {
    if text.is_empty() {
        if path.is_file() {
            std::fs::remove_file(path)
                .with_context(|| format!("failed to remove {}", path.display()))?;
        }
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("failed to create directory: {}", dir.display()))?;
    }
    atomic_write(path, text.as_bytes())
        .with_context(|| format!("failed to write {}", path.display()))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn reveal_path(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .args(["-R", &path.to_string_lossy()])
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let target = path.parent().unwrap_or(path);
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.to_string_lossy()))
            .spawn();
    }
}

fn open_path(path: &Path) {
    let _ = crate::commands::open_trusted_path(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> PluginConfig {
        PluginConfig {
            version: CONFIG_VERSION,
            executable: "/Applications/AskHuman".into(),
            program_name: "AskHuman".into(),
            transcripts_dir: "/home/u/.askhuman/state/dsh/transcripts".into(),
            cli: true,
            mcp: false,
            lifecycle: true,
            stop: true,
            subagent_guard: true,
            permission: true,
            context_recovery: true,
            ask_question: true,
            writable_roots: Vec::new(),
        }
    }

    #[test]
    fn rendered_plugin_roundtrips_embedded_config() {
        let config = config();
        let text = render(&config).unwrap();
        // The grants are derived while rendering: CLI mode carries them, MCP mode never does.
        let mut expected = config.clone();
        expected.writable_roots = cli_writable_roots();
        assert_eq!(parse_config(&text), Some(expected));
        assert_eq!(text.matches(CONFIG_BEGIN).count(), 1);
        assert_eq!(text.matches(CONFIG_END).count(), 1);

        let mut mcp = config;
        mcp.cli = false;
        mcp.mcp = true;
        mcp.writable_roots = vec!["/never/rendered".into()];
        let text = render(&mcp).unwrap();
        assert_eq!(
            parse_config(&text).unwrap().writable_roots,
            Vec::<String>::new()
        );
    }

    #[test]
    fn cli_timeout_exempts_standalone_nonblocking_commands_only() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("check.mjs");
        let checks = r#"
import assert from "node:assert/strict";
assert.equal(askHumanCommandKind('echo AskHuman && ls'), undefined);
for (const command of [
  'AskHuman agents title "Flash"',
  'AskHuman todo add "First && second"',
  "AskHuman --show-last 3 --full",
  "AskHuman --async -m note",
  "AskHuman --help",
  "AskHuman daemon status",
  "AskHuman doctor",
  'AskHuman --caller-agent antigravity --instance isolated --home "/tmp/test home" agents title X',
  "AskHuman --instance=dev --worktree=/repo todo add task",
  'env LANG=C "/Applications/AskHuman" --agent-help 2>&1 | head -80',
  "AskHuman __bg wait bg-1 --timeout 120",
  "AskHuman --scripting-help",
  "AskHuman --version",
  "AskHuman config show",
  "AskHuman away status",
  "AskHuman channel list",
  "AskHuman channel ios status",
  "AskHuman dev status",
  "AskHuman dev ask --help",
  "AskHuman dev ask -h",
  "AskHuman dev ask --worktree /repo --help -- 'Proceed?'",
  "AskHuman help",
  "AskHuman HELP todo",
  "AskHuman status",
  "AskHuman STATUS 2>&1 | head -80",
  "AskHuman -m 'A | B' --no-reply",
  "AskHuman todo add 'Show $(AskHuman -q example)'",
  "AskHuman --no-reply --stdin <<'EOF'\nAskHuman -q example\nEOF",
  "AskHuman --no-reply --stdin <<\"END\"\nAskHuman --whats-next\nEND",
]) assert.equal(askHumanCommandKind(command), "nonblocking", command);
for (const command of [
  'AskHuman agents title "Flash"; AskHuman --agent-help',
  'AskHuman agents title X && AskHuman -q "Proceed?"',
  "AskHuman --whats-next; AskHuman --show-last",
  "AskHuman --instance=system --whats-next",
  'AskHuman "Ready?" -o yes',
  "AskHuman -q todo",
  'AskHuman -q "Explain --no-reply"',
  'AskHuman --output json -q "Proceed?" --escalate "Build blocked"',
  "AskHuman --agent-help | AskHuman --stdin",
  "AskHuman -q '--help'",
  "AskHuman --question '-h'",
  "AskHuman -q 'Choose' -o '--async'",
  "AskHuman -q 'Choose' --option '--no-reply'",
  "AskHuman -q 'Choose' -o! '--help'",
  "AskHuman -m '--async'",
  "AskHuman -q 'Review?' -f '--help'",
  "AskHuman help --whats-next",
  "AskHuman help -q foo",
  "AskHuman HELP -q 'Proceed?'",
  "AskHuman status -q 'Continue?'",
  "AskHuman channel ios test-question",
  "AskHuman dev ask --worktree /repo -- 'Proceed?'",
  "AskHuman -q 'Choose' --escalate -o '--async' -o 'normal'",
  "AskHuman -q 'Choose' --escalate 'Review needed' -o '--async' -o 'normal'",
  "AskHuman dev ask --worktree /repo -- '--help'",
  "AskHuman -q 'Proceed?' # --no-reply",
  "AskHuman --agent-help |& AskHuman -q go",
  "AskHuman --agent-help & AskHuman -q go",
  "AskHuman todo list && (AskHuman -q go)",
  "AskHuman todo add \"$(AskHuman -q go)\"",
  "AskHuman --stdin <<'EOF'\nAskHuman --no-reply\nEOF",
  "AskHuman --no-reply --stdin <<'EOF'\nAskHuman --agent-help\nEOF\nAskHuman -q go",
  "AskHuman --no-reply --stdin <<\\EOF\nnote\nEOF\nAskHuman -q go",
  "diff <(sort a) <(sort b) && AskHuman --whats-next",
  "AskHuman --agent-help 2>&1 | head -80 && AskHuman -q go",
  "bash -lc 'cd /tmp && AskHuman -q \"Proceed?\"'",
  "AskHuman -q \"Should I run \\\"mycli\\\" --help first?\"",
  "AskHuman --instance system cursor --whats-next",
  "AskHuman -q \"Which flags?\" --escalate=\"Cannot run --help locally\"",
  "AskHuman --question=\"Run --help first?\"",
]) assert.equal(askHumanCommandKind(command), "command", command);
"#;
        std::fs::write(&script, render(&config()).unwrap() + checks).unwrap();
        let result = std::process::Command::new("node").arg(script).output();
        if matches!(&result, Err(err) if err.kind() == std::io::ErrorKind::NotFound) {
            return;
        }
        let output = result.unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn the_cli_grant_is_the_show_last_directory_and_nothing_wider() {
        let roots = cli_writable_roots();
        assert_eq!(
            roots,
            vec![crate::paths::show_last_dir().to_string_lossy().to_string()]
        );
        // The state directory also holds the session tokens and the transcripts.
        let state = crate::paths::state_dir();
        for root in &roots {
            assert!(Path::new(root).starts_with(&state));
            assert_ne!(Path::new(root), state.as_path());
        }
    }

    #[test]
    fn cli_block_restates_the_shipped_timeout_next_to_the_raised_cap() {
        let block = block_for(&config(), "/h/.dsh/askhuman/plugin.mjs").unwrap();
        assert!(block.starts_with(PATCH_BEGIN) && block.ends_with(PATCH_END));
        assert!(block.contains("      name: \"/h/.dsh/askhuman/plugin.mjs\""));
        assert!(block.contains(&format!("- id: {}", sandbox_row_id())));
        assert!(block.contains("    timeoutMs: 60000"));
        assert!(block.contains("    maxTimeoutMs: 86400000"));
        assert!(!block.contains(MCP_ROW_ID));
    }

    #[test]
    fn mcp_block_declares_the_client_row_with_a_day_long_call_timeout() {
        let mut config = config();
        config.cli = false;
        config.mcp = true;
        let block = block_for(&config, "/p.mjs").unwrap();
        assert!(block.contains(&format!("- id: {MCP_ROW_ID}")));
        assert!(block.contains("name: \"@deepseek-ai/dsh-mcp-client\""));
        assert!(block.contains("serverName: askhuman"));
        assert!(block.contains("command: \"/Applications/AskHuman\""));
        assert!(block.contains("args: [\"mcp\"]"));
        assert!(block.contains("toolCallTimeoutMs: 86400000"));
        assert!(!block.contains("maxTimeoutMs"));
    }

    #[test]
    fn windows_style_paths_are_escaped_into_valid_scalars() {
        let block = block_for(&config(), "C:\\Users\\a b\\.dsh\\askhuman\\plugin.mjs").unwrap();
        assert!(block.contains("name: \"C:\\\\Users\\\\a b\\\\.dsh\\\\askhuman\\\\plugin.mjs\""));
    }

    #[test]
    fn nothing_enabled_has_no_block() {
        let mut config = config();
        config.cli = false;
        config.lifecycle = false;
        config.stop = false;
        config.subagent_guard = false;
        config.permission = false;
        config.context_recovery = false;
        config.ask_question = false;
        assert_eq!(block_for(&config, "/p.mjs"), None);
    }

    #[test]
    fn upsert_appends_after_user_rows_and_is_idempotent() {
        let user = "# mine\n- id: mine\n  disabled: true\n";
        let block = block_for(&config(), "/p.mjs").unwrap();
        let once = upsert_block(user, &block);
        assert!(once.starts_with(user.trim_end()));
        assert!(once.ends_with(&format!("{PATCH_END}\n")));
        assert_eq!(upsert_block(&once, &block), once);
        assert_eq!(once.matches(PATCH_BEGIN).count(), 1);
    }

    #[test]
    fn upsert_replaces_a_stale_block_in_place() {
        let first = block_for(&config(), "/old.mjs").unwrap();
        let text = format!("- id: a\n\n{first}\n- id: z\n");
        let second = block_for(&config(), "/new.mjs").unwrap();
        let updated = upsert_block(&text, &second);
        assert!(updated.contains("/new.mjs") && !updated.contains("/old.mjs"));
        assert!(updated.starts_with("- id: a\n"));
        assert!(updated.ends_with("- id: z\n"));
    }

    #[test]
    fn a_lone_empty_flow_list_is_replaced_by_the_block() {
        let block = block_for(&config(), "/p.mjs").unwrap();
        let updated = upsert_block("# note\n[]\n", &block);
        assert!(updated.starts_with("# note\n"));
        assert!(!updated.contains("[]"));
        assert!(updated.contains(PATCH_BEGIN));
        assert_eq!(patch_conflict("# note\n[]\n", &PatchWants::default()), None);
    }

    #[test]
    fn removing_the_block_restores_the_user_file() {
        let user = "# mine\n- id: mine\n  disabled: true\n";
        let block = block_for(&config(), "/p.mjs").unwrap();
        let installed = upsert_block(user, &block);
        assert_eq!(remove_block(&installed), user);
    }

    #[test]
    fn removing_the_block_never_leaves_a_file_the_host_would_reject() {
        let block = block_for(&config(), "/p.mjs").unwrap();
        // Whitespace only: the file disappears.
        assert_eq!(remove_block(&upsert_block("", &block)), "");
        // Comments only: an empty patch needs an explicit empty list.
        let with_comment = upsert_block("# keep me\n", &block);
        assert_eq!(remove_block(&with_comment), "# keep me\n[]\n");
    }

    #[test]
    fn unsupported_top_levels_and_foreign_rows_are_conflicts() {
        let wants = PatchWants {
            cli: true,
            mcp: true,
        };
        assert!(patch_conflict("[ {id: a} ]\n", &wants).is_some());
        assert!(patch_conflict("key: value\n", &wants).is_some());
        assert!(patch_conflict("---\n- id: a\n", &wants).is_some());
        assert!(patch_conflict("- id: a\n", &wants).is_none());
        assert!(patch_conflict("", &wants).is_none());
        let sandbox = sandbox_row_id();
        assert!(patch_conflict(&format!("- id: {sandbox}\n  config: {{}}\n"), &wants).is_some());
        assert!(patch_conflict(&format!("- id: \"{sandbox}\"\n"), &wants).is_some());
        assert!(patch_conflict(&format!("- {{id: {sandbox}, config: {{}}}}\n"), &wants).is_some());
        assert!(patch_conflict(&format!("- id: {MCP_ROW_ID}\n"), &wants).is_some());
        assert!(
            patch_conflict(&format!("- id: {PLUGIN_ROW_ID}\n"), &PatchWants::default()).is_some()
        );
        // Another row that merely starts with the same letters is not ours.
        assert!(patch_conflict(&format!("- id: {sandbox}-extra\n"), &wants).is_none());
        // A commented-out row is not a conflict.
        assert!(patch_conflict(&format!("# - id: {sandbox}\n- id: a\n"), &wants).is_none());
        // The managed block itself never conflicts with itself.
        let block = block_for(&config(), "/p.mjs").unwrap();
        assert!(patch_conflict(&upsert_block("- id: a\n", &block), &wants).is_none());
    }

    #[test]
    fn the_cli_cap_only_conflicts_when_cli_is_wanted() {
        let sandbox = sandbox_row_id();
        let text = format!("- id: {sandbox}\n  config:\n    timeoutMs: 5\n");
        assert!(patch_conflict(&text, &PatchWants::default()).is_none());
        assert!(patch_conflict(
            &text,
            &PatchWants {
                cli: true,
                mcp: false
            }
        )
        .is_some());
    }

    #[test]
    fn refreshed_config_marks_binary_path_and_template_version_current() {
        let mut stale = config();
        stale.version = 0;
        stale.executable = "/old/AskHuman".into();
        stale.program_name = "OldHuman".into();
        let refreshed = refreshed_config(stale, "/new/AskHuman".into());
        assert_eq!(refreshed.version, CONFIG_VERSION);
        assert_eq!(refreshed.executable, "/new/AskHuman");
        assert_eq!(refreshed.program_name, crate::cli::help::program_name());
        assert!(refreshed.cli && refreshed.lifecycle && refreshed.stop);
    }
}
