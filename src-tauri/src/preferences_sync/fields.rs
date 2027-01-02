//! The export boundary. Never serialize AppConfig into a device file.
use super::*;
use crate::{agents::AgentKind, config_store::ConfigPatchOp};

pub const STANDARD: &[&str] = &[
    "general.theme",
    "general.language",
    "general.alwaysOnTop",
    "general.appearAnimation",
    "general.windowEffect",
    "general.popupSound",
    "channels.popup.rememberSize",
    "experimental.verticalQuestions",
    "general.popupSubmitKey",
    "general.speechLanguage",
    "general.speechShortcut",
    "sessionTitle.enabled",
    "sessionTitle.perAgent.cursor",
    "sessionTitle.perAgent.claude",
    "sessionTitle.perAgent.codex",
    "sessionTitle.perAgent.grok",
    "sessionTitle.perAgent.pi",
    "sessionTitle.perAgent.antigravity",
    "sessionTitle.perAgent.dsh",
    "sessionTitle.syncTerminal",
    "sessionTitle.syncNative",
    "sessionTitle.recordHistory",
    "general.away.capsule",
    "general.away.welcomeBack",
    "general.away.pushAfterSecs",
    "channels.ios.alertAfterSecs",
    "channels.dingding.inlineSmallText",
    "channels.dingding.convertTextToDocx",
    "codexDesktop.launchPreference",
    "cursorDesktop.launchPreference",
    "antigravityDesktop.launchPreference",
    "dshHost.launchPreference",
    "agentTasks.terminal",
    "agentTasks.rexSessionMode",
    "cursorDesktop.suppressBackgroundCompletionFollowUp",
    "agentTasks.cursorMax.policy",
];
pub const OPTIONAL: &[&str] = &[
    "general.quickReplies",
    STYLE,
    STYLE_TEXT,
    "general.agentCollaborationStyles",
    "experimental.agentNotes",
    "experimental.noteAlert",
    "general.menuBarIcon",
    "general.popupPrewarm",
    "general.daemonLifecycle",
    "general.historyLimit",
    "general.todoHistoryLimit",
    "channels.autoActivation",
    "channels.autoEndWatch",
    "cursorDesktop.endEscalationsWhileAway",
];
pub const STYLES: &str = "general.agentCollaborationStyles";
pub const STYLE: &str = "general.collaborationStyle";
const STYLE_TEXT: &str = "general.collaborationStyleCustomText";
pub const TITLE: &str = "sessionTitle.enabled";
pub const HISTORY_LIMIT: &str = "general.historyLimit";
pub const AUTO_ACTIVATION: &str = "channels.autoActivation";
pub const REPLIES: &str = "general.quickReplies";

#[test]
fn launch_commands_stay_local_even_with_all_optional_fields_enabled() {
    let mut cfg = AppConfig::default();
    assert!(json!(cfg)["agentTasks"].get("launchCommands").is_none());
    cfg.agent_tasks
        .launch_commands
        .insert(AgentKind::Pi, "  A=local my-pi  ".into());
    cfg.agent_tasks
        .launch_commands
        .insert(AgentKind::Codex, "  ".into());
    let config = json!(cfg);
    assert_eq!(
        config["agentTasks"]["launchCommands"]["pi"],
        "  A=local my-pi  "
    );
    let cfg: AppConfig = serde_json::from_value(config.clone()).unwrap();
    assert_eq!(
        cfg.agent_tasks.launch_command(AgentKind::Pi),
        Some("A=local my-pi")
    );
    assert_eq!(cfg.agent_tasks.launch_command(AgentKind::Codex), None);
    let optional = OPTIONAL.iter().map(|k| k.to_string()).collect();
    for key in keys(&optional) {
        assert!(!key.contains("launchCommands"));
        assert!(!get(&config, &key).to_string().contains("my-pi"));
    }
}

pub fn keys(optional: &BTreeSet<String>) -> Vec<String> {
    let mut keys: Vec<_> = STANDARD.iter().map(|s| s.to_string()).collect();
    for &key in OPTIONAL {
        if !optional.contains(key) || key == STYLE_TEXT {
            continue;
        }
        if key == STYLES {
            keys.extend(AgentKind::ALL.map(|agent| format!("{STYLES}.{}", agent.as_str())));
        } else {
            keys.push(key.into());
        }
    }
    keys
}

pub fn get(config: &Value, key: &str) -> Value {
    if key == STYLE {
        return json!({"style":config["general"]["collaborationStyle"],"customText":config["general"]["collaborationStyleCustomText"]});
    }
    key.split('.').fold(config, |v, part| &v[part]).clone()
}

pub fn sync_key(path: &str) -> &str {
    if path == STYLE_TEXT {
        STYLE
    } else {
        path
    }
}

pub fn style_agent(key: &str) -> Option<&str> {
    key.strip_prefix(STYLES)?.strip_prefix('.')
}

/// Presence comes from disk, while the typed config canonicalizes aliases and partial styles.
pub fn raw_override(raw: &Value, cfg: &AppConfig, key: &str) -> Value {
    let present = |path| config_store::get_path(raw, path).is_some_and(|v| !v.is_null());
    if !(present(key) || key == STYLE && present(STYLE_TEXT)) {
        return Value::Null;
    }
    match key {
        STYLE => json!({
            "style": cfg.general.collaboration_style,
            "customText": cfg.general.collaboration_style_custom_text,
        }),
        REPLIES => json!(cfg.general.quick_replies),
        _ => match style_agent(key) {
            Some(agent) => json!(cfg
                .general
                .agent_collaboration_styles
                .get(agent)
                .filter(|entry| entry.style.is_some() || entry.custom_text.is_some())),
            None => get(&cfg.to_complete_value(), key),
        },
    }
}

pub fn effective_default(defaults_complete: &Value, key: &str) -> Value {
    if key == REPLIES || style_agent(key).is_some() {
        Value::Null
    } else {
        get(defaults_complete, key)
    }
}

pub fn effective_value(override_val: &Value, eff_default: &Value) -> Value {
    if override_val.is_null() {
        eff_default.clone()
    } else {
        override_val.clone()
    }
}

pub fn apply_to_raw(raw: &mut Value, key: &str, value: &Value) {
    let mut patch = |path: &str, value: &Value| {
        let op = if value.is_null() {
            ConfigPatchOp::Remove { path: path.into() }
        } else {
            ConfigPatchOp::Set {
                path: path.into(),
                value: value.clone(),
            }
        };
        config_store::apply_patch_op(raw, &op);
    };
    if key == STYLE {
        patch(STYLE, &value["style"]);
        let text = &value["customText"];
        if text.as_str().is_some_and(|s| !s.is_empty()) {
            patch(STYLE_TEXT, text);
        } else {
            patch(STYLE_TEXT, &Value::Null);
        }
    } else if style_agent(key).is_some() {
        // Leave fields owned by newer clients intact, including on reset.
        for field in ["style", "customText"] {
            patch(&format!("{key}.{field}"), &value[field]);
        }
    } else {
        patch(key, value);
    }
}

/// Older clients published `{"style":null,"customText":null}` when selecting Inherit for an agent.
pub fn is_legacy_inherited_style(key: &str, v: &Value) -> bool {
    style_agent(key).is_some()
        && v.as_object().is_some_and(|map| {
            map.iter()
                .all(|(k, val)| matches!(k.as_str(), "style" | "customText") && val.is_null())
        })
}

pub fn canonical_override_value(key: &str, v: &Value) -> Value {
    if is_legacy_inherited_style(key, v) {
        Value::Null
    } else {
        v.clone()
    }
}

// Decode through the same enum/number types as Settings. Round-trip to reject unknown
// object members, aliases that change meaning, and invalid combinations before writing.
pub fn supported(key: &str, v: &Value) -> bool {
    if v.is_null() || is_legacy_inherited_style(key, v) {
        return true;
    }
    let mut sample = json!({});
    apply_to_raw(&mut sample, key, v);
    let Ok(typed) = serde_json::from_value::<AppConfig>(sample) else {
        return false;
    };
    if get(&typed.to_complete_value(), key) != *v {
        return false;
    }
    match key {
        "general.language" => matches!(v.as_str(), Some("zh" | "en" | "auto")),
        "general.speechLanguage" => matches!(
            v.as_str(),
            Some("zh-CN" | "zh-TW" | "en-US" | "ko-KR" | "ja-JP" | "auto")
        ),
        "general.speechShortcut" => v.as_str().is_some_and(valid_shortcut),
        "general.popupSound" => v
            .as_str()
            .is_some_and(|s| s.len() <= 100 && !s.contains(['/', '\\', '\n'])),
        "general.away.pushAfterSecs" => {
            typed.general.away.push_after_secs <= crate::config::AWAY_PUSH_AFTER_SECS_MAX
        }
        "channels.ios.alertAfterSecs" => {
            typed.channels.ios.alert_after_secs <= crate::config::IOS_ALERT_AFTER_SECS_MAX
        }
        REPLIES => typed
            .general
            .quick_replies
            .is_some_and(|list| crate::config::sanitize_quick_replies(&list) == list),
        _ => true,
    }
}

// The same physical keys and reserved combinations as the popup shortcut recorder.
fn valid_shortcut(spec: &str) -> bool {
    if spec.is_empty() {
        return true;
    }
    let mut tokens = spec.split('+').collect::<Vec<_>>();
    let key = tokens.pop().unwrap();
    let primary = tokens.contains(&"cmd") || tokens.contains(&"ctrl");
    let modified = tokens.contains(&"alt") || tokens.contains(&"shift");
    primary
        && tokens
            .iter()
            .all(|m| matches!(*m, "cmd" | "ctrl" | "alt" | "shift"))
        && (key == "space"
            || (key.len() == 1
                && (key.as_bytes()[0].is_ascii_lowercase() || "0,./\\;'=-\u{60}".contains(key))))
        && key != "w"
        && (modified || !matches!(key, "a" | "c" | "v" | "x" | "z" | "f" | "t" | "k"))
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Impact {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<&'static str>,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<&'static str>,
}

pub fn impact(key: &str, old: &Value, new: &Value, cfg: &AppConfig) -> Result<Impact> {
    let mut risk = Impact::default();
    if old == new {
        return Ok(risk);
    }
    match key {
        "cursorDesktop.suppressBackgroundCompletionFollowUp" if new == false => {
            risk.confirm = Some("background")
        }
        "agentTasks.cursorMax.policy" if new == "inherit" => risk.confirm = Some("max"),
        "general.menuBarIcon"
            if new == "always" && !crate::integrations::login_item::instance_has_login_item() =>
        {
            risk.confirm = Some("login")
        }
        "general.daemonLifecycle"
            if new == "keepalive" && !crate::integrations::login_item::daemon_is_installed() =>
        {
            risk.confirm = Some("login")
        }
        "general.daemonLifecycle" if new == "activity" && cfg.agent_tasks.enabled => {
            risk.blocked = Some("tasks")
        }
        "general.historyLimit" | "general.todoHistoryLimit" => {
            let default_limit = if key == "general.historyLimit" {
                crate::config::DEFAULT_HISTORY_LIMIT as u64
            } else {
                100
            };
            let old_limit = old.as_u64().unwrap_or(default_limit) as usize;
            let limit = new.as_u64().unwrap_or(default_limit) as usize;
            if limit > 0 && limit != old_limit {
                risk.count = if key == "general.historyLimit" {
                    crate::history::count().saturating_sub(limit)
                } else {
                    crate::todos::read_checked_at(&crate::paths::state_dir().join("todos.json"))
                        .map_err(|e| anyhow::anyhow!("{e}"))?
                        .history
                        .values()
                        .map(|v| v.len().saturating_sub(limit))
                        .sum()
                };
                if risk.count > 0 {
                    risk.confirm = Some("history")
                }
            }
        }
        "agentTasks.rexSessionMode" if !crate::integrations::rex::is_available() => {
            risk.blocked = Some("rex")
        }
        "agentTasks.terminal" => {
            let terminal = serde_json::from_value(new.clone())?;
            if !crate::integrations::agent_launch::terminal_available_for(terminal) {
                risk.blocked = Some(if new == "rex" { "rex" } else { "application" });
            }
        }
        "general.popupSound"
            if new != ""
                && (crate::sound::support() == "none"
                    || (crate::sound::support() == "named"
                        && !crate::sound::names().iter().any(|name| new == name))) =>
        {
            risk.blocked = Some("application")
        }
        "general.speechShortcut" if new != "" && !cfg!(target_os = "macos") => {
            risk.blocked = Some("shortcut")
        }
        _ if key.ends_with(".launchPreference") => {
            let (desktop, terminal) = match key {
                "cursorDesktop.launchPreference" => {
                    let s = crate::cursor_desktop::launch_status(false);
                    (s.desktop_available, s.terminal_available)
                }
                "codexDesktop.launchPreference" => {
                    let s = crate::codex_desktop::launch_status(false);
                    (s.desktop_available, s.terminal_available)
                }
                "dshHost.launchPreference" => {
                    let s = crate::dsh_host::launch_status(false);
                    (s.desktop_available, s.terminal_available)
                }
                _ => {
                    let s = crate::antigravity_desktop::launch_status(false);
                    (s.desktop_available, s.terminal_available)
                }
            };
            if !(if new == "desktop" { desktop } else { terminal }) {
                risk.blocked = Some("application")
            }
        }
        _ => {}
    }
    Ok(risk)
}
