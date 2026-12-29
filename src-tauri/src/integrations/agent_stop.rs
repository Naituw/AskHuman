//! Per-agent Stop confirmation capability. The product preference is preserved independently,
//! but confirmation is active only while the agent integration mode is CLI or MCP. Lifecycle is
//! an optional capability inside that same integration, and both capabilities share exactly one
//! AskHuman-owned Stop handler on disk.

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agents::AgentKind;

use super::hook_edit;

pub const MARKER: &str = "__stop-hook";
pub const FAILURE_MARKER: &str = "__failure-hook";
pub const TIMEOUT_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StopStatus {
    pub supported: bool,
    pub enabled: bool,
    pub installed: bool,
    pub outdated: bool,
    pub other_handlers_detected: bool,
}

struct HandlerState {
    configured: bool,
    outdated: bool,
    other_handlers_detected: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Preferences {
    #[serde(default)]
    claude: Option<bool>,
    #[serde(default)]
    codex: Option<bool>,
    #[serde(default)]
    cursor: Option<bool>,
    #[serde(default)]
    pi: Option<bool>,
    #[serde(default)]
    grok: Option<bool>,
    #[serde(default)]
    antigravity: Option<bool>,
    #[serde(default)]
    dsh: Option<bool>,
}

pub fn supported(_kind: AgentKind) -> bool {
    true
}

pub fn enabled(kind: AgentKind) -> bool {
    if !supported(kind) {
        return false;
    }
    let preferences = load_preferences();
    match kind {
        AgentKind::Claude => preferences.claude.unwrap_or(false),
        AgentKind::Codex => preferences.codex.unwrap_or(false),
        AgentKind::Cursor => preferences.cursor.unwrap_or(false),
        AgentKind::Grok => preferences.grok.unwrap_or(false),
        AgentKind::Antigravity => preferences.antigravity.unwrap_or(false),
        AgentKind::Pi => preferences.pi.unwrap_or(true),
        AgentKind::Dsh => preferences.dsh.unwrap_or(false),
    }
}

pub fn set_enabled(kind: AgentKind, value: bool) -> Result<()> {
    if !supported(kind) {
        return Err(anyhow!("Stop confirmation is unsupported for this agent"));
    }
    let _lock = super::mutation_lock::IntegrationMutationLock::acquire()?;
    let target = target_for_kind(kind);
    let primary_mode = super::agent_mode::current_strict(target)?;
    let original = load_preferences();
    let mut preferences = original.clone();
    match kind {
        AgentKind::Claude => preferences.claude = Some(value),
        AgentKind::Codex => preferences.codex = Some(value),
        AgentKind::Cursor => preferences.cursor = Some(value),
        AgentKind::Grok => preferences.grok = Some(value),
        AgentKind::Antigravity => preferences.antigravity = Some(value),
        AgentKind::Pi => preferences.pi = Some(value),
        AgentKind::Dsh => preferences.dsh = Some(value),
    }
    save_preferences(&preferences)?;
    if let Err(error) = reconcile_unlocked(kind, primary_mode) {
        let _ = save_preferences(&original);
        return Err(error);
    }
    // P4: Primary succeeded; keep preference and sync enabled extra profiles independently.
    super::agent_profiles::reconcile_enabled_unlocked(
        target,
        primary_mode,
        &std::collections::BTreeMap::new(),
    )?;
    Ok(())
}

fn confirmation_active(preference_enabled: bool, mode: super::agent_mode::Mode) -> bool {
    preference_enabled && mode != super::agent_mode::Mode::None
}

/// Whether Stop confirmation should be installed for the requested integration mode.
pub(crate) fn active_in_mode(kind: AgentKind, mode: super::agent_mode::Mode) -> bool {
    confirmation_active(enabled(kind), mode)
}

/// Whether Stop confirmation should be installed for the mode currently represented on disk.
pub(crate) fn active_in_current_mode(kind: AgentKind) -> bool {
    active_in_mode(kind, super::agent_mode::current(target_for_kind(kind)))
}

pub fn status(kind: AgentKind) -> StopStatus {
    if !supported(kind) {
        return StopStatus {
            supported: false,
            enabled: false,
            installed: false,
            outdated: false,
            other_handlers_detected: false,
        };
    }
    if kind == AgentKind::Pi {
        let preference_enabled = enabled(kind);
        let active = confirmation_active(
            preference_enabled,
            super::agent_mode::current(target_for_kind(kind)),
        );
        let extension = super::pi_extension::status();
        return StopStatus {
            supported: true,
            enabled: preference_enabled,
            installed: extension.stop,
            outdated: extension.stop != active || (active && extension.outdated),
            other_handlers_detected: false,
        };
    }
    if kind == AgentKind::Dsh {
        let preference_enabled = enabled(kind);
        let active = confirmation_active(
            preference_enabled,
            super::agent_mode::current(target_for_kind(kind)),
        );
        let plugin = super::dsh_plugin::status();
        return StopStatus {
            supported: true,
            enabled: preference_enabled,
            installed: plugin.stop,
            outdated: plugin.stop != active || (active && plugin.outdated),
            other_handlers_detected: false,
        };
    }
    if kind == AgentKind::Antigravity {
        return antigravity_status(
            enabled(kind),
            super::agent_mode::current(target_for_kind(kind)),
            super::antigravity_plugin::snapshot().ok(),
        );
    }
    let track = super::agent_lifecycle::tracking_installed(kind);
    let preference_enabled = enabled(kind);
    let confirm = confirmation_active(
        preference_enabled,
        super::agent_mode::current(target_for_kind(kind)),
    );
    let expected = hook_command(kind, track, confirm).unwrap_or_default();
    let expected_windows = (kind == AgentKind::Codex)
        .then(|| {
            crate::development::routing::program_path().map(|executable| {
                windows_hook_command_for(&executable.to_string_lossy(), kind, track, confirm)
            })
        })
        .transpose()
        .unwrap_or_default();
    let path = hook_path(kind);
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| "{}".into());
    let sources_ok = failure_sources_match(kind, &text, track, confirm);
    let handler_state = inspect_handler_state(
        kind,
        &text,
        &expected,
        expected_windows.as_deref(),
        track || confirm,
    );
    StopStatus {
        supported: true,
        enabled: preference_enabled,
        installed: if kind == AgentKind::Grok {
            confirm && (track || text.contains(FAILURE_MARKER))
        } else {
            handler_state.configured
        },
        outdated: (kind != AgentKind::Grok && handler_state.outdated)
            || !sources_ok
            || confirm
                && kind == AgentKind::Codex
                && !super::agent_lifecycle::owned_codex_handlers_trusted(),
        other_handlers_detected: handler_state.other_handlers_detected,
    }
}

fn inspect_handler_state(
    kind: AgentKind,
    text: &str,
    expected: &str,
    expected_windows: Option<&str>,
    desired_exists: bool,
) -> HandlerState {
    let handlers = stop_handlers(kind, text);
    let mut marker_count = 0usize;
    let mut exact_count = 0usize;
    let mut configured = false;
    let mut other_handlers_detected = false;
    for handler in handlers {
        let command = handler.get("command").and_then(Value::as_str).unwrap_or("");
        if command.contains(MARKER) {
            marker_count += 1;
            configured |= command.split_whitespace().any(|part| part == "confirm");
            let timeout_ok = handler.get("timeout").and_then(Value::as_u64) == Some(TIMEOUT_SECS);
            let loop_ok =
                kind != AgentKind::Cursor || handler.get("loop_limit").is_some_and(Value::is_null);
            if hook_edit::command_handler_matches(&handler, expected, expected_windows)
                && timeout_ok
                && loop_ok
            {
                exact_count += 1;
            }
        } else {
            other_handlers_detected = true;
        }
    }
    HandlerState {
        configured,
        outdated: if desired_exists {
            marker_count != 1 || exact_count != 1
        } else {
            marker_count != 0
        },
        other_handlers_detected,
    }
}

/// The Stop handler of Antigravity is part of the AskHuman plugin. Where the plugin cannot be read
/// at all (`None`, an unsupported platform) the switch is not offered.
fn antigravity_status(
    preference_enabled: bool,
    mode: super::agent_mode::Mode,
    plugin: Option<super::antigravity_plugin::Snapshot>,
) -> StopStatus {
    use super::antigravity_plugin::State;
    let Some(plugin) = plugin else {
        return StopStatus {
            supported: false,
            enabled: false,
            installed: false,
            outdated: false,
            other_handlers_detected: false,
        };
    };
    let active = confirmation_active(preference_enabled, mode);
    StopStatus {
        supported: true,
        enabled: preference_enabled,
        installed: plugin.present() && plugin.stop,
        outdated: plugin.present()
            && (plugin.stop != active || (active && plugin.state != State::OwnedCurrent)),
        other_handlers_detected: false,
    }
}

/// Reconcile after an integration mode change. Caller holds the integration mutation lock.
pub(crate) fn reconcile_unlocked(kind: AgentKind, mode: super::agent_mode::Mode) -> Result<()> {
    if !supported(kind) {
        return Ok(());
    }
    if kind == AgentKind::Pi {
        return super::pi_extension::set_stop_enabled(active_in_mode(kind, mode));
    }
    if kind == AgentKind::Dsh {
        return super::dsh_plugin::set_stop_enabled(active_in_mode(kind, mode));
    }
    if kind == AgentKind::Antigravity {
        return super::antigravity_plugin::set_stop(active_in_mode(kind, mode));
    }
    let track = super::agent_lifecycle::tracking_installed(kind);
    let confirm = active_in_mode(kind, mode);
    if track || confirm {
        install_handler(kind, track, confirm)
    } else {
        remove_handler(kind)
    }
}

/// Reconcile after either preference or lifecycle tracking changes. Caller holds the integration
/// mutation lock, and the current mode is resolved from the other on-disk integration artifacts.
pub(crate) fn reconcile_current_mode_unlocked(kind: AgentKind) -> Result<()> {
    let mode = super::agent_mode::current_strict(target_for_kind(kind))?;
    reconcile_unlocked(kind, mode)
}

pub fn migrate_outdated() -> Vec<AgentKind> {
    let mut migrated = Vec::new();
    for kind in [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Cursor,
        AgentKind::Pi,
        AgentKind::Grok,
        AgentKind::Dsh,
    ] {
        let state = status(kind);
        if state.outdated {
            if let Ok(_lock) = super::mutation_lock::IntegrationMutationLock::acquire() {
                if reconcile_current_mode_unlocked(kind).is_ok() {
                    migrated.push(kind);
                }
                super::agent_profiles::reconcile_outdated_best_effort_unlocked(target_for_kind(
                    kind,
                ));
            }
        }
    }
    migrated
}

fn target_for_kind(kind: AgentKind) -> super::agent_rules::AgentTarget {
    match kind {
        AgentKind::Claude => super::agent_rules::AgentTarget::ClaudeCode,
        AgentKind::Codex => super::agent_rules::AgentTarget::Codex,
        AgentKind::Cursor => super::agent_rules::AgentTarget::Cursor,
        AgentKind::Grok => super::agent_rules::AgentTarget::Grok,
        AgentKind::Pi => super::agent_rules::AgentTarget::Pi,
        AgentKind::Antigravity => super::agent_rules::AgentTarget::Antigravity,
        AgentKind::Dsh => super::agent_rules::AgentTarget::Dsh,
    }
}

pub(crate) fn hook_command(kind: AgentKind, track: bool, confirm: bool) -> Result<String> {
    let executable = crate::development::routing::program_path()
        .context("failed to resolve current executable")?;
    Ok(hook_command_for(
        &executable.to_string_lossy(),
        kind,
        track,
        confirm,
    ))
}

pub(crate) fn hook_command_for(exe: &str, kind: AgentKind, track: bool, confirm: bool) -> String {
    let mut command = format!("\"{exe}\" {MARKER} {}", kind.as_str());
    if track {
        command.push_str(" track");
    }
    if confirm {
        command.push_str(" confirm");
    }
    command
}

pub(crate) fn windows_hook_command_for(
    exe: &str,
    kind: AgentKind,
    track: bool,
    confirm: bool,
) -> String {
    let mut args = vec![MARKER, kind.as_str()];
    if track {
        args.push("track");
    }
    if confirm {
        args.push("confirm");
    }
    hook_edit::powershell_command(exe, &args)
}

fn install_handler(kind: AgentKind, track: bool, confirm: bool) -> Result<()> {
    let path = hook_path(kind);
    let original_bytes = std::fs::read(&path).ok();
    let original = original_bytes
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or("{}");
    let executable = crate::development::routing::program_path()
        .context("failed to resolve current executable")?;
    let updated = apply_handler_state(
        kind,
        original,
        &executable.to_string_lossy(),
        track,
        confirm,
    )?;
    hook_edit::atomic_write(&path, updated.as_bytes())?;
    if kind == AgentKind::Codex {
        if let Err(error) = super::agent_permission::reconcile_codex_trust(
            original,
            &updated,
            &[super::agent_lifecycle::MARKER, MARKER, FAILURE_MARKER],
        ) {
            restore(&path, original_bytes.as_deref());
            return Err(error);
        }
    }
    Ok(())
}

fn remove_handler(kind: AgentKind) -> Result<()> {
    let path = hook_path(kind);
    let Ok(original) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let updated = apply_handler_state(kind, &original, "", false, false)?;
    hook_edit::atomic_write(&path, updated.as_bytes())?;
    if kind == AgentKind::Codex {
        if let Err(error) = super::agent_permission::reconcile_codex_trust(
            &original,
            &updated,
            &[super::agent_lifecycle::MARKER],
        ) {
            restore(&path, Some(original.as_bytes()));
            return Err(error);
        }
    }
    Ok(())
}

/// Pure JSONC reconciliation for the shared Stop handler. Lifecycle and confirmation are separate
/// product flags, but every supported agent must have at most one AskHuman-owned Stop command.
fn apply_handler_state(
    kind: AgentKind,
    original: &str,
    executable: &str,
    track: bool,
    confirm: bool,
) -> Result<String> {
    if kind == AgentKind::Grok {
        return apply_failure_sources(kind, original, executable, track, confirm);
    }
    let without_lifecycle = match kind {
        AgentKind::Cursor => {
            hook_edit::remove_flat_marker(original, "stop", super::agent_lifecycle::MARKER)?
        }
        _ => hook_edit::remove_nested_marker(original, "Stop", super::agent_lifecycle::MARKER)?,
    };
    let without_stop = match kind {
        AgentKind::Cursor => hook_edit::remove_flat_marker(&without_lifecycle, "stop", MARKER)?,
        _ => hook_edit::remove_nested_marker(&without_lifecycle, "Stop", MARKER)?,
    };
    if !track && !confirm {
        return apply_failure_sources(kind, &without_stop, executable, track, confirm);
    }
    let command = hook_command_for(executable, kind, track, confirm);
    let command_windows = (kind == AgentKind::Codex)
        .then(|| windows_hook_command_for(executable, kind, track, confirm));
    let updated = match kind {
        AgentKind::Cursor => hook_edit::upsert_flat_handler(
            &without_stop,
            "stop",
            MARKER,
            &command,
            TIMEOUT_SECS,
            true,
        ),
        AgentKind::Codex => hook_edit::upsert_nested_group_with_windows(
            &without_stop,
            "Stop",
            MARKER,
            &command,
            command_windows.as_deref(),
            TIMEOUT_SECS,
            None,
        ),
        _ => hook_edit::upsert_nested_group(
            &without_stop,
            "Stop",
            MARKER,
            &command,
            TIMEOUT_SECS,
            None,
        ),
    }?;
    apply_failure_sources(kind, &updated, executable, track, confirm)
}

/// Minimal observations keep a failed result tied to its next real turn without enabling the
/// user's full lifecycle preference or installing tool-activity hooks.
fn apply_failure_sources(
    kind: AgentKind,
    original: &str,
    executable: &str,
    track: bool,
    confirm: bool,
) -> Result<String> {
    let mut updated = original.to_string();
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "StopFailure",
        "Stop",
        "Interrupt",
        "SessionEnd",
        "StopCancelled",
        "Notification",
        "sessionStart",
        "beforeSubmitPrompt",
        "sessionEnd",
    ] {
        updated = if kind == AgentKind::Cursor {
            hook_edit::remove_flat_marker(&updated, event, FAILURE_MARKER)?
        } else {
            hook_edit::remove_nested_marker(&updated, event, FAILURE_MARKER)?
        };
    }
    if !confirm
        || matches!(
            kind,
            AgentKind::Cursor | AgentKind::Pi | AgentKind::Antigravity | AgentKind::Dsh
        )
    {
        return Ok(updated);
    }
    for &(event, lifecycle_event) in super::agent_lifecycle::events(kind) {
        if matches!(event, "PreToolUse" | "PostToolUse")
            || event == "Stop" && kind != AgentKind::Grok
        {
            continue;
        }
        let already_observed = track
            && jsonc_parser::parse_to_serde_value::<Value>(
                &updated,
                &jsonc_parser::ParseOptions::default(),
            )
            .ok()
            .and_then(|root| root["hooks"][event].as_array().cloned())
            .is_some_and(|groups| {
                groups
                    .iter()
                    .any(|group| group.to_string().contains(super::agent_lifecycle::MARKER))
            });
        if already_observed {
            continue;
        }
        let command = format!(
            "\"{executable}\" {FAILURE_MARKER} {} {lifecycle_event}",
            kind.as_str()
        );
        let windows = (kind == AgentKind::Codex).then(|| {
            hook_edit::powershell_command(
                executable,
                &[FAILURE_MARKER, kind.as_str(), lifecycle_event],
            )
        });
        updated = hook_edit::upsert_nested_group_with_windows(
            &updated,
            event,
            FAILURE_MARKER,
            &command,
            windows.as_deref(),
            super::agent_lifecycle::event_timeout(kind, event).unwrap_or(10),
            (event == "Notification").then_some("idle_prompt"),
        )?;
    }
    Ok(updated)
}

fn failure_sources_match(kind: AgentKind, original: &str, track: bool, confirm: bool) -> bool {
    let executable = crate::development::routing::program_path().ok();
    let expected = apply_failure_sources(
        kind,
        original,
        &executable
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        track,
        confirm,
    );
    let parse = |text: &str| {
        jsonc_parser::parse_to_serde_value::<Value>(text, &jsonc_parser::ParseOptions::default())
            .ok()
    };
    expected
        .ok()
        .is_some_and(|expected| parse(&expected) == parse(original))
}

fn hook_path(kind: AgentKind) -> std::path::PathBuf {
    match kind {
        AgentKind::Claude => crate::paths::claude_settings_json(),
        AgentKind::Codex => crate::paths::codex_hooks_json(),
        AgentKind::Cursor => crate::paths::cursor_hooks_json(),
        AgentKind::Grok => crate::paths::grok_hooks_json(),
        AgentKind::Antigravity => crate::paths::config_dir().join("unsupported-stop-hooks.json"),
        AgentKind::Pi => crate::paths::pi_extension_file(),
        AgentKind::Dsh => crate::paths::dsh_plugin_file(),
    }
}

fn stop_handlers(kind: AgentKind, text: &str) -> Vec<Value> {
    let value =
        jsonc_parser::parse_to_serde_value::<Value>(text, &jsonc_parser::ParseOptions::default())
            .ok();
    let event = if kind == AgentKind::Cursor {
        "stop"
    } else {
        "Stop"
    };
    let groups = value
        .as_ref()
        .and_then(|root| root.get("hooks"))
        .and_then(|hooks| hooks.get(event))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if kind == AgentKind::Cursor {
        groups
    } else {
        groups
            .into_iter()
            .flat_map(|group| {
                group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }
}

fn load_preferences() -> Preferences {
    std::fs::read(crate::paths::stop_preferences_file())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_preferences(preferences: &Preferences) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(preferences)?;
    hook_edit::atomic_write(&crate::paths::stop_preferences_file(), &bytes)
}

fn restore(path: &Path, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => {
            let _ = hook_edit::atomic_write(path, bytes);
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_without_lifecycle_installs_only_necessary_observations() {
        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Grok] {
            let updated = apply_failure_sources(kind, "{}", "/test/AskHuman", false, true).unwrap();
            let value: Value = serde_json::from_str(&updated).unwrap();
            assert!(value["hooks"]["SessionStart"].is_array());
            assert!(value["hooks"]["UserPromptSubmit"].is_array());
            assert!(value["hooks"].get("PreToolUse").is_none());
            assert!(value["hooks"].get("PostToolUse").is_none());
            if kind != AgentKind::Codex {
                assert!(value["hooks"]["StopFailure"].is_array());
            }
            let removed =
                apply_failure_sources(kind, &updated, "/test/AskHuman", false, false).unwrap();
            assert!(!removed.contains(FAILURE_MARKER));
        }
    }

    #[test]
    fn full_lifecycle_removes_duplicate_failure_sources_and_keeps_other_hooks() {
        let original = r#"{"hooks":{"StopFailure":[{"hooks":[{"type":"command","command":"user-notifier"}]}]}}"#;
        let minimal =
            apply_failure_sources(AgentKind::Claude, original, "/test/AskHuman", false, true)
                .unwrap();
        assert!(minimal.contains(FAILURE_MARKER));
        let mut full_hooks: Value = serde_json::from_str(&minimal).unwrap();
        for &(event, lifecycle_event) in super::super::agent_lifecycle::events(AgentKind::Claude) {
            if let Some(groups) = full_hooks["hooks"][event].as_array_mut() {
                groups.push(serde_json::json!({"hooks":[{"command":format!("/test/AskHuman __agent-hook claude {lifecycle_event}")}]}));
            }
        }
        let full = apply_failure_sources(
            AgentKind::Claude,
            &full_hooks.to_string(),
            "/test/AskHuman",
            true,
            true,
        )
        .unwrap();
        assert!(!full.contains(FAILURE_MARKER));
        assert!(full.contains("user-notifier"));
        let grok =
            apply_handler_state(AgentKind::Grok, original, "/test/AskHuman", false, true).unwrap();
        assert!(!grok.contains(MARKER));
        assert!(grok.contains(FAILURE_MARKER));
    }

    fn plugin(
        state: super::super::antigravity_plugin::State,
        stop: bool,
    ) -> super::super::antigravity_plugin::Snapshot {
        super::super::antigravity_plugin::Snapshot {
            state,
            variant: None,
            lifecycle: false,
            stop,
            has_legacy_mcp_file: false,
            reason: None,
            location: std::path::PathBuf::from("/plugins/askhuman"),
        }
    }

    #[test]
    fn the_antigravity_switch_follows_the_plugin_and_never_installs_one_by_itself() {
        use super::super::agent_mode::Mode;
        use super::super::antigravity_plugin::State;
        // No plugin: the preference is remembered, nothing is installed, nothing needs repair.
        for mode in [Mode::None, Mode::Cli, Mode::Mcp] {
            let status = antigravity_status(true, mode, Some(plugin(State::Missing, false)));
            assert!(status.supported && status.enabled);
            assert!(!status.installed && !status.outdated);
        }
        // Switched on in an integrated mode with a plugin that does not confirm yet: repair.
        let behind = antigravity_status(true, Mode::Mcp, Some(plugin(State::OwnedCurrent, false)));
        assert!(!behind.installed && behind.outdated);
        // The plugin confirms and matches the switch.
        let done = antigravity_status(true, Mode::Cli, Some(plugin(State::OwnedCurrent, true)));
        assert!(done.installed && !done.outdated);
        // Switched off while the plugin still confirms: repair removes it.
        let stale = antigravity_status(false, Mode::Mcp, Some(plugin(State::OwnedCurrent, true)));
        assert!(stale.installed && stale.outdated && !stale.enabled);
        // The preference only counts while the integration is on.
        let off = antigravity_status(true, Mode::None, Some(plugin(State::OwnedCurrent, false)));
        assert!(off.enabled && !off.installed && !off.outdated);
        // An outdated copy of the plugin is repaired even when the switch already matches.
        let old = antigravity_status(true, Mode::Cli, Some(plugin(State::OwnedOutdated, true)));
        assert!(old.installed && old.outdated);
        // Someone else's plugin is never ours to touch, so it is not "outdated".
        let foreign = antigravity_status(true, Mode::Cli, Some(plugin(State::Conflict, false)));
        assert!(!foreign.installed && !foreign.outdated);
        // Where the plugin cannot be read at all the switch is not offered.
        assert!(!antigravity_status(true, Mode::Cli, None).supported);
    }

    #[test]
    fn supported_matrix_and_default_off() {
        assert!(supported(AgentKind::Antigravity));
        assert!(supported(AgentKind::Claude));
        assert!(supported(AgentKind::Codex));
        assert!(supported(AgentKind::Cursor));
        assert!(supported(AgentKind::Pi));
        assert!(supported(AgentKind::Grok));
    }

    #[test]
    fn shared_handler_flags_can_be_reconciled_independently() {
        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor] {
            for mode in [
                super::super::agent_mode::Mode::None,
                super::super::agent_mode::Mode::Cli,
                super::super::agent_mode::Mode::Mcp,
            ] {
                for track in [false, true] {
                    let confirm = confirmation_active(true, mode);
                    let output =
                        apply_handler_state(kind, "{}", "/opt/AskHuman", track, confirm).unwrap();
                    let ours: Vec<Value> = stop_handlers(kind, &output)
                        .into_iter()
                        .filter(|handler| {
                            handler
                                .get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|command| command.contains(MARKER))
                        })
                        .collect();
                    assert_eq!(ours.len(), usize::from(track || confirm));
                    if let Some(handler) = ours.first() {
                        let command = handler.get("command").and_then(Value::as_str).unwrap();
                        assert_eq!(command.contains(" track"), track);
                        assert_eq!(command.contains(" confirm"), confirm);
                    }
                }
            }
        }
        assert!(!confirmation_active(
            false,
            super::super::agent_mode::Mode::Cli
        ));
    }

    #[test]
    fn disabled_confirmation_preserves_tracking_during_ordered_reconciliation() {
        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor] {
            for track in [false, true] {
                let legacy = apply_handler_state(kind, "{}", "/opt/AskHuman", track, true).unwrap();
                let expected = hook_command_for("/opt/AskHuman", kind, track, false);
                let expected_windows = (kind == AgentKind::Codex)
                    .then(|| windows_hook_command_for("/opt/AskHuman", kind, track, false));
                let stale = inspect_handler_state(
                    kind,
                    &legacy,
                    &expected,
                    expected_windows.as_deref(),
                    track,
                );
                assert!(stale.configured);
                assert!(stale.outdated);

                let cleaned =
                    apply_handler_state(kind, &legacy, "/opt/AskHuman", track, false).unwrap();
                let current = inspect_handler_state(
                    kind,
                    &cleaned,
                    &expected,
                    expected_windows.as_deref(),
                    track,
                );
                assert!(!current.configured);
                assert!(!current.outdated);
                assert_eq!(
                    stop_handlers(kind, &cleaned)
                        .iter()
                        .filter(|handler| {
                            handler
                                .get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|command| command.contains(MARKER))
                        })
                        .count(),
                    usize::from(track)
                );
            }
        }
    }

    #[test]
    fn command_flags_cover_four_states() {
        let exe = "/opt/AskHuman";
        assert_eq!(
            hook_command_for(exe, AgentKind::Claude, false, false),
            "\"/opt/AskHuman\" __stop-hook claude"
        );
        assert!(hook_command_for(exe, AgentKind::Claude, true, false).ends_with("claude track"));
        assert!(hook_command_for(exe, AgentKind::Codex, false, true).ends_with("codex confirm"));
        assert!(
            hook_command_for(exe, AgentKind::Cursor, true, true).ends_with("cursor track confirm")
        );
    }

    #[test]
    fn parses_nested_and_flat_stop_handlers() {
        let nested = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"x __stop-hook claude confirm","timeout":86400}]}]}}"#;
        assert_eq!(stop_handlers(AgentKind::Claude, nested).len(), 1);
        let flat = r#"{"hooks":{"stop":[{"command":"x __stop-hook cursor confirm","timeout":86400,"loop_limit":null}]}}"#;
        assert_eq!(stop_handlers(AgentKind::Cursor, flat).len(), 1);
    }

    #[test]
    fn shared_handler_covers_full_flag_matrix_and_preserves_user_hooks() {
        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor] {
            let event = if kind == AgentKind::Cursor {
                "stop"
            } else {
                "Stop"
            };
            let input = if kind == AgentKind::Cursor {
                format!(
                    r#"{{ // keep
                      "version": 1,
                      "hooks": {{"{event}":[{{"command":"user-stop"}}]}}
                    }}"#
                )
            } else {
                format!(
                    r#"{{ // keep
                      "hooks": {{"{event}":[{{"hooks":[{{"type":"command","command":"user-stop"}}]}}]}}
                    }}"#
                )
            };
            for (track, confirm) in [(false, false), (true, false), (false, true), (true, true)] {
                let output =
                    apply_handler_state(kind, &input, "/opt/AskHuman", track, confirm).unwrap();
                assert!(output.contains("// keep"));
                let handlers = stop_handlers(kind, &output);
                assert!(handlers.iter().any(|handler| {
                    handler.get("command").and_then(Value::as_str) == Some("user-stop")
                }));
                let ours: Vec<&Value> = handlers
                    .iter()
                    .filter(|handler| {
                        handler
                            .get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|command| command.contains(MARKER))
                    })
                    .collect();
                if track || confirm {
                    assert_eq!(ours.len(), 1);
                    let handler = ours[0];
                    let expected = hook_command_for("/opt/AskHuman", kind, track, confirm);
                    assert_eq!(
                        handler.get("command").and_then(Value::as_str),
                        Some(expected.as_str())
                    );
                    if kind == AgentKind::Codex {
                        let expected_windows =
                            windows_hook_command_for("/opt/AskHuman", kind, track, confirm);
                        assert_eq!(
                            handler.get("commandWindows").and_then(Value::as_str),
                            Some(expected_windows.as_str())
                        );
                        assert_ne!(expected_windows, expected);
                    }
                    assert_eq!(
                        handler.get("timeout").and_then(Value::as_u64),
                        Some(TIMEOUT_SECS)
                    );
                    if kind == AgentKind::Cursor {
                        assert!(handler.get("loop_limit").is_some_and(Value::is_null));
                    }
                } else {
                    assert!(ours.is_empty());
                }
            }
        }
    }

    #[test]
    fn arbitrary_flag_switch_order_is_idempotent_and_keeps_one_owned_handler() {
        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor] {
            let mut text = "{}".to_string();
            for (track, confirm) in [
                (true, false),
                (true, true),
                (false, true),
                (true, true),
                (false, false),
                (false, true),
            ] {
                text = apply_handler_state(kind, &text, "/new/AskHuman", track, confirm).unwrap();
                let count = stop_handlers(kind, &text)
                    .iter()
                    .filter(|handler| {
                        handler
                            .get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|command| command.contains(MARKER))
                    })
                    .count();
                assert_eq!(count, usize::from(track || confirm));
                let fixed =
                    apply_handler_state(kind, &text, "/new/AskHuman", track, confirm).unwrap();
                assert_eq!(fixed, text);
            }
        }
    }
}
