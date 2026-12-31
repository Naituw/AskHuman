//! `AskHuman config <show|get|set|unset|reset|prune|path|help>` uses dotted camelCase keys.
//! 密钥键自动路由进钥匙串，其值只从 stdin/env/file 取、绝不进 argv（见设计 §4 / D5）。

use super::cfgio::{self, SecretSource};
use crate::config::{sanitize_quick_replies, AppConfig, DaemonLifecycleMode};
use crate::config_store::{self, ConfigPatchOp, PathKind, SecretEdit, SecretOp};
use crate::i18n::{err_prefix, Lang};
use serde_json::{json, Value};
use std::process::exit;

pub fn dispatch(args: &[String], lang: Lang) {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = &args[args.len().min(1)..];
    let r = match sub {
        "show" | "list" => show(rest, lang).map(|text| print_line(&text)),
        "prune" => prune(rest, lang).map(|text| print_line(&text)),
        "get" => get(rest, lang).map(|value| print_line(&value)),
        "set" => set(rest, lang),
        "unset" | "reset" => unset(rest, lang),
        "sync" => crate::preferences_sync::cli().map(|result| print_line(&result.to_string())),
        "path" => {
            print_line(&crate::paths::config_file().display().to_string());
            Ok(())
        }
        "help" | "-h" | "--help" => {
            print_line(&help(lang));
            Ok(())
        }
        other => Err(cfgio::t(
            lang,
            &format!("unknown subcommand: {other}\n\n{}", help(lang)),
            &format!("未知子命令: {other}\n\n{}", help(lang)),
        )),
    };
    if let Err(e) = r {
        eprintln!("{}{}", err_prefix(lang), e);
        exit(1);
    }
}

fn show(args: &[String], lang: Lang) -> Result<String, String> {
    let overrides = args.iter().any(|a| a == "--overrides");
    let value = if overrides {
        let raw = config_store::read_raw_strict_primary().map_err(|e| e.to_string())?;
        cfgio::redact_raw_overrides(&raw)
    } else {
        cfgio::redacted_value()
    };
    if args.iter().any(|a| a == "--json") {
        return serde_json::to_string_pretty(&value).map_err(|e| e.to_string());
    }
    let mut lines = Vec::new();
    flatten(&value, "", &mut lines);
    if overrides && lines.is_empty() {
        lines.push(cfgio::t(
            lang,
            "(no explicit overrides)",
            "（无显式覆盖配置）",
        ));
    }
    lines.push(String::new());
    lines.push(if overrides {
        cfgio::t(
            lang,
            "(Keychain secrets are stored outside config.json.)",
            "（钥匙串中的密钥保存在 config.json 之外。）",
        )
    } else {
        cfgio::t(
            lang,
            "(●●● marks a configured secret. Use config set <key> --from-env|--from-file|--from-stdin to update it.)",
            "（●●● 表示已设置密钥。使用 config set <键> --from-env|--from-file|--from-stdin 更新。）",
        )
    });
    Ok(lines.join("\n"))
}

fn prune(args: &[String], lang: Lang) -> Result<String, String> {
    let mut apply = false;
    let mut dry_run = false;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--apply" => apply = true,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            _ => {
                return Err(cfgio::t(
                    lang,
                    &format!("unknown option: {arg}"),
                    &format!("未知选项: {arg}"),
                ))
            }
        }
    }
    if apply && dry_run {
        return Err(cfgio::t(
            lang,
            "choose either --dry-run or --apply",
            "--dry-run 和 --apply 不能同时使用",
        ));
    }
    let report = crate::preferences_sync::prune_config(apply)?;
    if json {
        return serde_json::to_string_pretty(&report).map_err(|e| e.to_string());
    }
    let action = if report.applied {
        cfgio::t(lang, "Pruned", "已移除")
    } else {
        cfgio::t(lang, "Would prune", "将移除")
    };
    let count = report.pruned.len();
    let unit = if count == 1 { "override" } else { "overrides" };
    let mut lines = vec![cfgio::t(
        lang,
        &format!("{action} {count} {unit}"),
        &format!("{action} {count} 项覆盖配置"),
    )];
    for entry in &report.pruned {
        lines.push(format!("  {} = {}", entry.path, entry.value));
    }
    for entry in &report.skipped {
        lines.push(format!(
            "{} {} ({}, {})",
            cfgio::t(lang, "Skipped", "已跳过"),
            entry.path,
            entry.sync_key,
            entry.reason
        ));
    }
    lines.push(cfgio::t(
        lang,
        &format!("Remaining overrides: {}", report.remaining_overrides),
        &format!("剩余覆盖配置：{} 项", report.remaining_overrides),
    ));
    if !report.applied && !report.pruned.is_empty() {
        lines.push(cfgio::t(
            lang,
            "Run 'AskHuman config prune --apply' to remove these overrides.",
            "运行 'AskHuman config prune --apply' 移除这些覆盖配置。",
        ));
    }
    Ok(lines.join("\n"))
}

fn get(args: &[String], lang: Lang) -> Result<String, String> {
    let key = args
        .first()
        .ok_or_else(|| cfgio::t(lang, "usage: config get <key>", "用法: config get <键>"))?;
    let path = config_store::classify_path(key)?.canonical_path(key);
    let value = if config_store::contains_secret_path(&path) {
        cfgio::redacted_value()
    } else {
        AppConfig::load_without_secrets().to_complete_value()
    };
    config_store::get_path(&value, &path)
        .map(value_to_plain)
        .ok_or_else(|| {
            cfgio::t(
                lang,
                &format!("unknown config key: {key}"),
                &format!("未知配置键: {key}"),
            )
        })
}

fn set_op(key: &str, input: &str) -> Result<ConfigPatchOp, String> {
    let kind = config_store::classify_path(key)?;
    let path = kind.canonical_path(key);
    let value = match kind {
        PathKind::Section => return Err(format!("expected a config leaf, got section {path}")),
        PathKind::FixedLeaf if path == "general.quickReplies" => {
            if input.trim() == "null" {
                return Ok(ConfigPatchOp::Remove { path });
            }
            let replies = serde_json::from_str::<Vec<String>>(input)
                .map_err(|e| format!("invalid {path}: {e}"))?;
            json!(sanitize_quick_replies(&replies))
        }
        PathKind::FixedLeaf => {
            let defaults = AppConfig::default().to_complete_value();
            let default = config_store::get_path(&defaults, &path).expect("classified fixed leaf");
            cfgio::coerce_to_type(default, input)?
        }
        PathKind::DynamicAgentStyleEntry(_) => {
            serde_json::from_str(input).map_err(|e| format!("invalid {path}: {e}"))?
        }
        PathKind::DynamicAgentStyleField { field: "style", .. } if input == "null" => Value::Null,
        PathKind::DynamicLaunchCommand(_)
        | PathKind::DynamicCollabTarget(_)
        | PathKind::DynamicCollabPair(_)
        | PathKind::DynamicAgentStyleField { .. } => Value::String(input.to_owned()),
    };
    Ok(ConfigPatchOp::Set { path, value })
}

fn set(args: &[String], lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let usage = || {
        cfgio::t(
            lang,
            "usage: config set <key> <value>",
            "用法: config set <键> <值>",
        )
    };
    let key = args.first().ok_or_else(usage)?;
    if let Some(account) = cfgio::secret_account(key) {
        let src = secret_source_from_flags(&args[1..], lang)?;
        let edit = cfgio::explicit_secret_edit(account, cfgio::read_secret(&src, lang)?);
        config_store::edit_raw(&[], &[edit], false, |_, _| Ok(()))?;
    } else {
        let input = args.get(1).ok_or_else(usage)?;
        edit_config(set_op(key, input)?, lang, ensure_running)?;
    }
    print_line(&cfgio::t(
        lang,
        &format!("{key} updated"),
        &format!("{key} 已更新"),
    ));
    Ok(())
}

fn unset_secret_edit(key: &str) -> Option<SecretEdit> {
    cfgio::secret_account(key).map(|account| SecretEdit {
        account,
        op: SecretOp::Clear { strict: true },
    })
}

fn unset(args: &[String], lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let key = args
        .first()
        .ok_or_else(|| cfgio::t(lang, "usage: config unset <key>", "用法: config unset <键>"))?;
    if let Some(edit) = unset_secret_edit(key) {
        config_store::edit_raw(&[], &[edit], false, |_, _| Ok(()))?;
        print_line(&cfgio::t(
            lang,
            &format!("{key} cleared"),
            &format!("{key} 已清除"),
        ));
    } else {
        let path = config_store::classify_path(key)?.canonical_path(key);
        edit_config(ConfigPatchOp::Remove { path }, lang, ensure_running)?;
        print_line(&cfgio::t(
            lang,
            &format!("{key} reset to default"),
            &format!("{key} 已重置为默认值"),
        ));
    }
    Ok(())
}

fn ensure_running() -> Result<(), String> {
    cfgio::block_on(crate::client::ensure_running()).map_err(|e| e.to_string())
}

fn edit_config(
    op: ConfigPatchOp,
    lang: Lang,
    ensure: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let enabling_tasks = matches!(
        &op, ConfigPatchOp::Set { path, value: Value::Bool(true) } if path == "agentTasks.enabled"
    );
    let allow_section_remove = matches!(&op, ConfigPatchOp::Remove { .. });
    let key = op.path();
    let touches_broker_ports = matches!(
        key,
        "channels" | "channels.ios" | "channels.ios.port" | "channels.ios.wsPort"
    );
    let ops = std::slice::from_ref(&op);
    let validate = |after: &AppConfig| -> Result<(), String> {
        cfgio::validate_task_lifecycle(after)?;
        if touches_broker_ports {
            super::ios_cmd::validate_broker_ports(&after.channels.ios, lang)?;
        }
        Ok(())
    };
    // Reject invalid edits before starting the daemon or migrating sync state. Recheck under lock.
    let (before, after) = config_store::preflight_ops_with(
        |before| config_store::settings_ops(before, ops),
        allow_section_remove,
        |_, after| validate(after),
    )?;
    if enabling_tasks
        || crate::cursor_desktop::configured(&before.cursor_desktop)
        || crate::cursor_desktop::configured(&after.cursor_desktop)
    {
        ensure()?;
    }
    crate::preferences_sync::ensure_override_base_migrated()?;
    let path = crate::paths::config_file();
    let lock = crate::file_lock::FileLock::exclusive(&path.with_extension("lock"))
        .map_err(|e| e.to_string())?;
    let outcome = config_store::edit_raw_locked_with(
        &path,
        true,
        false,
        |before| config_store::settings_ops(before, ops),
        &[],
        allow_section_remove,
        |before, after| {
            validate(after)?;
            if enabling_tasks
                || (after.agent_tasks.enabled
                    && before.general.daemon_lifecycle != DaemonLifecycleMode::KeepAlive)
            {
                crate::integrations::login_item::sync_daemon(true).map_err(|e| e.to_string())?;
            }
            sync_new_window_launcher(
                before.general.new_window_design,
                after.general.new_window_design,
            )?;
            if before.channels.popup.remember_size && !after.channels.popup.remember_size {
                crate::app::popup_size::flush_pending_geometry();
            }
            Ok(())
        },
    )?;
    let (before, after) = (&outcome.before, &outcome.after);
    // Keep geometry changes ordered under config.lock -> uistate.lock, just like Settings.
    let (old, new) = (&before.channels.popup, &after.channels.popup);
    if !old.remember_size && new.remember_size {
        crate::app::popup_size::discard_pending_geometry();
    }
    // A directly edited axis wins over remembered geometry even when its config value is unchanged.
    let width = (key == "channels.popup.width" || (old.width - new.width).abs() > f64::EPSILON)
        .then_some(new.width);
    let height = (key == "channels.popup.height" || (old.height - new.height).abs() > f64::EPSILON)
        .then_some(new.height);
    if width.is_some() || height.is_some() {
        crate::app::popup_size::override_remembered_main_size(width, height);
    }
    drop(lock);

    if before.general.new_window_design != after.general.new_window_design {
        notify_window_design_changed();
    }
    if before
        .cursor_desktop
        .suppress_background_completion_follow_up
        != after
            .cursor_desktop
            .suppress_background_completion_follow_up
    {
        crate::cursor_desktop::sync_protection_artifacts();
    }
    refresh_instructions(before, after);
    note_background_choice(key);
    Ok(())
}

fn refresh_instructions(before: &AppConfig, after: &AppConfig) {
    if crate::dev_instance::is_dev_instance_context() {
        return;
    }
    let mut results = Vec::new();
    if before.session_title != after.session_title {
        results = crate::commands::refresh_session_title_instructions(
            &before.session_title,
            &after.session_title,
        );
    }
    if before.general.collaboration_style != after.general.collaboration_style
        || before.general.collaboration_style_custom_text
            != after.general.collaboration_style_custom_text
        || before.general.agent_collaboration_styles != after.general.agent_collaboration_styles
    {
        let targets: Vec<_> = crate::agents::AgentKind::ALL
            .into_iter()
            .filter(|&agent| {
                crate::prompts::collaboration_section(before, Some(agent))
                    != crate::prompts::collaboration_section(after, Some(agent))
            })
            .collect();
        results.extend(crate::commands::apply_collaboration_targets(&targets));
    }
    for result in results {
        if let Some(error) = result.error {
            eprintln!(
                "note: could not refresh the {} instructions: {error}",
                result.agent
            );
        }
    }
}

const MENU_BAR_ICON_KEY: &str = "general.menuBarIcon";

/// Setting (or resetting) the menu-bar mode by hand is the user's own choice about the background
/// behaviour, so `menuBarIcon = always` may keep its login item from now on (onboarding D13).
fn note_background_choice(key: &str) {
    if key == MENU_BAR_ICON_KEY {
        crate::onboarding::state::mark_background_decided();
    }
}

/// Settings save installs or removes the inbox launcher when the persistent flag changes.
/// Isolated instances skip the real Start Menu / Applications files inside `sync`.
fn sync_new_window_launcher(previous: bool, next: bool) -> Result<(), String> {
    if previous != next {
        crate::integrations::inbox_launcher::sync(next).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Nudge a running daemon and GUI Host after a CLI window-design edit without spawning either.
fn notify_window_design_changed() {
    cfgio::block_on(async {
        let _ = tokio::join!(
            crate::client::notify_config_changed_if_running(),
            crate::gui_host::reload_config_if_running(),
        );
    });
}

/// 从 `--from-env <VAR>` / `--from-file <path>` / `--from-stdin` 决定密钥来源；
/// 都没有时：终端 → 隐藏输入；非终端 → 报错（避免脚本阻塞）。
fn secret_source_from_flags(flags: &[String], lang: Lang) -> Result<SecretSource, String> {
    let mut i = 0;
    while i < flags.len() {
        match flags[i].as_str() {
            "--from-env" => {
                let var = flags.get(i + 1).ok_or_else(|| {
                    cfgio::t(
                        lang,
                        "--from-env needs a variable name",
                        "--from-env 需要变量名",
                    )
                })?;
                return Ok(SecretSource::Env(var.clone()));
            }
            "--from-file" => {
                let p = flags.get(i + 1).ok_or_else(|| {
                    cfgio::t(lang, "--from-file needs a path", "--from-file 需要路径")
                })?;
                return Ok(SecretSource::File(p.clone()));
            }
            "--from-stdin" => return Ok(SecretSource::Stdin),
            _ => i += 1,
        }
    }
    if cfgio::stdin_is_tty() {
        Ok(SecretSource::Prompt(cfgio::t(lang, "value", "值")))
    } else {
        Err(cfgio::t(
            lang,
            "secret value required: pass --from-env <VAR> / --from-file <path> / --from-stdin (never as a plain argument)",
            "需要密钥值：用 --from-env <变量> / --from-file <路径> / --from-stdin（不要作为明文参数传入）",
        ))
    }
}

/// Arrays are one override, including an explicitly empty quick-reply list.
fn flatten(v: &Value, prefix: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(val, &key, out);
            }
        }
        other => out.push(format!("{prefix} = {}", value_to_plain(other))),
    }
}

fn value_to_plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn help(lang: Lang) -> String {
    cfgio::t(
        lang,
        concat!(
            "AskHuman config — generic key/value over ~/.askhuman/config.json (fallback; prefer 'channel' for IM setup)\n",
            "\n",
            "  config show [--overrides] [--json]  Print effective config or only explicit overrides (alias: list; secrets shown as ●●●)\n",
            "  config prune [--dry-run|--apply] [--json]  Preview removal of redundant overrides or apply it with --apply\n",
            "  config get <key>                Print one value (dotted camelCase key)\n",
            "  config set <key> <value>        Set a non-secret key (e.g. general.language zh)\n",
            "  config set <key> --from-env <VAR>|--from-file <path>|--from-stdin   Set a secret key (→ keychain)\n",
            "  config unset <key>              Reset a key to its default (secret → cleared)\n",
            "  config reset <key>              Alias for config unset\n",
            "  config path                     Print the config file path\n",
            "  config sync                     Read a preference sync request as JSON on stdin\n",
            "\n",
            "  Keys: general.* / channels.<name>.* / channels.autoActivation / agentCollaboration.* / sessionTitle.*\n",
            "        agentTasks.* / permissions.* / experimental.* / todoSync.* / codexDesktop.* / cursorDesktop.* / antigravityDesktop.* / dshHost.*\n",
            "  Inbox: general.newWindowDesign / experimental.inboxMiniStyle / experimental.inboxRaiseOnAsk / experimental.inboxSystemNotifications\n",
            "  Secret keys: channels.dingding.clientSecret, channels.feishu.appSecret,\n",
            "               channels.telegram.botToken, channels.slack.botToken, channels.slack.appToken,\n",
            "               channels.ios.password",
        ),
        concat!(
            "AskHuman config —— 对 ~/.askhuman/config.json 的通用键值（兜底；渠道配置优先用 'channel'）\n",
            "\n",
            "  config show [--overrides] [--json]  打印生效配置或仅显示显式覆盖配置（别名：list；密钥显示为 ●●●）\n",
            "  config prune [--dry-run|--apply] [--json]  默认预览，用 --apply 移除多余的覆盖配置\n",
            "  config get <键>                 打印某个值（点号小驼峰键）\n",
            "  config set <键> <值>            设置非密钥键（如 general.language zh）\n",
            "  config set <键> --from-env <变量>|--from-file <路径>|--from-stdin   设置密钥键（→ 钥匙串）\n",
            "  config unset <键>               重置为默认（密钥 → 清除）\n",
            "  config reset <键>               同 config unset\n",
            "  config path                     打印配置文件路径\n",
            "  config sync                     从标准输入读取偏好同步 JSON 请求\n",
            "\n",
            "  键：general.* / channels.<渠道>.* / channels.autoActivation / agentCollaboration.* / sessionTitle.*\n",
            "      agentTasks.* / permissions.* / experimental.* / todoSync.* / codexDesktop.* / cursorDesktop.* / antigravityDesktop.* / dshHost.*\n",
            "  主窗口：general.newWindowDesign / experimental.inboxMiniStyle / experimental.inboxRaiseOnAsk / experimental.inboxSystemNotifications\n",
            "  密钥键：channels.dingding.clientSecret、channels.feishu.appSecret、\n",
            "          channels.telegram.botToken、channels.slack.botToken、channels.slack.appToken、\n",
            "          channels.ios.password",
        ),
    )
}

/// stdout 输出一行（BrokenPipe 静默；见 `cli::print_line`）。
fn print_line(s: &str) {
    super::print_line(s);
}

#[cfg(test)]
mod help_tests {
    use super::*;

    #[test]
    fn covers_all_config_namespaces() {
        let config = serde_json::json!(AppConfig::default());
        for lang in [Lang::En, Lang::Zh] {
            let text = help(lang);
            for k in config.as_object().unwrap().keys() {
                let namespace = if k == "channels" {
                    "channels.<".to_owned()
                } else {
                    format!("{k}.*")
                };
                assert!(text.contains(&namespace), "missing {namespace} in {text}");
            }
        }
    }

    #[test]
    fn documents_show_and_list_alias() {
        for (lang, alias, cont) in [
            (Lang::En, "alias: list", "        agentTasks.*"),
            (Lang::Zh, "别名：list", "      agentTasks.*"),
        ] {
            let text = help(lang);
            assert!(text.contains("config show [--overrides] [--json]"));
            assert!(text.contains("config prune [--dry-run|--apply] [--json]"));
            assert!(text.contains(alias));
            assert!(text.lines().any(|line| line.starts_with(cont)), "{text}");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::onboarding::testutil;
    use crate::uistate;

    const TITLE_SWITCH: &str = "sessionTitle.enabled";
    const HISTORY_LIMIT_KEY: &str = "general.historyLimit";
    const AUTO_ACTIVATION_KEY: &str = "channels.autoActivation";
    const COLLAB_SWITCH: &str = "agentCollaboration.enabled";

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn transport_keys_can_be_read_set_and_reset_when_omitted_on_disk() {
        if !testutil::in_child() {
            testutil::run_in_child(
                module_path!(),
                "transport_keys_can_be_read_set_and_reset_when_omitted_on_disk",
            );
            return;
        }
        let fields = [
            ("channels.ios.mode", "broker", "direct"),
            ("channels.ios.directHost", "", "host.example"),
            ("channels.ios.directPort", "0", "48792"),
            ("channels.popup.windowMode", "merged", "independent"),
            ("channels.ios.macIcon", "", "mac-mini"),
            ("channels.ios.insecureLocal", "false", "true"),
        ];
        let read = |key: &str| get(&args(&[key]), Lang::En).unwrap();
        for (key, default, chosen) in fields {
            assert_eq!(read(key), default);
            set(&args(&[key, chosen]), Lang::En).unwrap();
        }
        for (key, invalid) in [
            ("channels.ios.mode", "unknown"),
            ("channels.ios.directPort", "-1"),
            ("channels.ios.directPort", "65536"),
            ("channels.ios.directPort", "port"),
            ("channels.ios.directPorts", "1"),
        ] {
            assert!(set(&args(&[key, invalid]), Lang::En).is_err());
        }
        for (key, default, chosen) in fields {
            assert_eq!(read(key), chosen);
            dispatch(&args(&["reset", key]), Lang::En);
            assert_eq!(read(key), default);
            unset(&args(&[key]), Lang::En).unwrap();
        }
        let disk: Value =
            serde_json::from_slice(&std::fs::read(crate::paths::config_file()).unwrap()).unwrap();
        for (key, ..) in fields {
            assert!(cfgio::get_path(&disk, key).is_none());
        }
    }

    #[test]
    fn config_set_rejects_disabling_both_ios_broker_ports() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "config_set_rejects_disabling_both_ios_broker_ports",
            );
        }
        let port = "channels.ios.port";
        let ws_port = "channels.ios.wsPort";
        for (first, second, default) in [(port, ws_port, "8084"), (ws_port, port, "8883")] {
            set(&args(&[first, "0"]), Lang::En).unwrap();
            let before = config_store::read_raw_strict_primary().unwrap();
            assert_eq!(config_store::get_path(&before, first), Some(&json!(0)));
            assert_eq!(
                set(&args(&[second, "0"]), Lang::En).unwrap_err(),
                "at least one of --port or --ws-port must be non-zero"
            );
            assert_eq!(config_store::read_raw_strict_primary().unwrap(), before);
            assert_eq!(get(&args(&[second]), Lang::En).unwrap(), default);
            unset(&args(&[first]), Lang::En).unwrap();
        }
    }

    #[test]
    fn raw_show_rejects_duplicate_keys_and_positional_sections() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "raw_show_rejects_duplicate_keys_and_positional_sections",
            );
        }
        let path = crate::paths::config_file();
        for text in [
            r#"{"general":{},"general":{}}"#,
            r#"{"general":{"theme":"dark","theme":"light"}}"#,
            r#"{"channels":{"telegram":[true,"secret","123","https://api.telegram.org"]}}"#,
            r#"{"general":[]}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            for flags in [args(&["--overrides"]), args(&["--overrides", "--json"])] {
                let error = show(&flags, Lang::En).unwrap_err();
                assert!(!error.contains("secret"), "{error}");
            }
        }
    }

    #[test]
    fn raw_show_and_secret_edits_preserve_only_explicit_values() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "raw_show_and_secret_edits_preserve_only_explicit_values",
            );
        }
        let flags = args(&["--overrides"]);
        let json_flags = args(&["--json", "--overrides"]);
        assert_eq!(show(&json_flags, Lang::En).unwrap(), "{}");
        assert!(show(&flags, Lang::En)
            .unwrap()
            .contains("(no explicit overrides)"));
        assert!(show(&flags, Lang::Zh)
            .unwrap()
            .contains("（无显式覆盖配置）"));
        let path = crate::paths::config_file();
        let file = path.with_extension("input");
        let secret = "channels.ios.password";
        // Even a keychain-only clear must publish a change for the file watcher.
        std::fs::write(&file, "  \n").unwrap();
        set(
            &args(&[secret, "--from-file", file.to_str().unwrap()]),
            Lang::En,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        let seed = json!({"general":{"quickReplies":[]},"future":true});
        config_store::write_raw_to(&path, &seed).unwrap();
        std::fs::write(&file, "sample-value\n").unwrap();
        set(
            &args(&[secret, "--from-file", file.to_str().unwrap()]),
            Lang::En,
        )
        .unwrap();
        let shown: Value = serde_json::from_str(&show(&json_flags, Lang::En).unwrap()).unwrap();
        assert_eq!(
            shown,
            json!({"general":{"quickReplies":[]},"future":true,"channels":{"ios":{"password":"●●●"}}})
        );
        let text = show(&flags, Lang::En).unwrap();
        assert!(text.lines().any(|line| line == "general.quickReplies = []"));
        assert!(text.contains("Keychain") && !text.contains("sample-value"));
        assert_eq!(get(&args(&[secret]), Lang::En).unwrap(), "●●●");
        let effective = show(&args(&["--json"]), Lang::En).unwrap();
        assert!(!effective.contains("sample-value"));
        assert_eq!(
            serde_json::from_str::<Value>(&effective).unwrap()["channels"]["popup"]["windowMode"],
            "merged"
        );
        assert!(crate::secrets::writes_disabled());
        for account in cfgio::SECRET_KEYS {
            assert_eq!(
                unset_secret_edit(account),
                Some(SecretEdit {
                    account,
                    op: SecretOp::Clear { strict: true },
                })
            );
        }
        unset(&args(&[secret]), Lang::En).unwrap();
        assert_eq!(config_store::read_raw_strict_primary().unwrap(), seed);
    }

    #[test]
    fn scalar_array_and_dynamic_edits_round_trip_without_expanding_the_file() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "scalar_array_and_dynamic_edits_round_trip_without_expanding_the_file",
            );
        }
        let seed = json!({"general":{"future":"keep"},"channels":{"ios":{"future":true}}});
        config_store::write_raw_to(&crate::paths::config_file(), &seed).unwrap();
        let disk = || config_store::read_raw_strict_primary().unwrap();
        let read = |key: &str| get(&args(&[key]), Lang::En).unwrap();
        let write = |key: &str, value: &str| set(&args(&[key, value]), Lang::En);
        let remove = |key: &str| unset(&args(&[key]), Lang::En).unwrap();
        assert_eq!(read("general.theme"), "system");
        write("general.theme", "system").unwrap();
        assert_eq!(disk()["general"]["theme"], "system");
        for (key, value) in [
            ("agentTasks.launchCommands.Pi", "pi --help"),
            ("agentCollaboration.targets.CLAUDE", "ask"),
            ("agentCollaboration.pairs.Claude->CODEX", "deny"),
        ] {
            write(key, value).unwrap();
            assert_eq!(read(key), value);
        }
        let style = "general.agentCollaborationStyles.PI";
        write(style, r#"{"style":"autonomous","customText":"example"}"#).unwrap();
        assert_eq!(
            read("general.agentCollaborationStyles.pi.style"),
            "autonomous"
        );
        write("general.agentCollaborationStyles.pi.style", "null").unwrap();
        write("general.agentCollaborationStyles.Pi.customText", "draft").unwrap();
        assert_eq!(
            read("general.agentCollaborationStyles.pi.customText"),
            "draft"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&read(style)).unwrap(),
            json!({"style":null,"customText":"draft"})
        );
        assert_eq!(
            disk()["agentTasks"],
            json!({"launchCommands":{"pi":"pi --help"}})
        );
        assert_eq!(
            disk()["agentCollaboration"],
            json!({"targets":{"claude":"ask"},"pairs":{"claude->codex":"deny"}})
        );

        let replies = "general.quickReplies";
        write(replies, r#"["  yes "," ","no"]"#).unwrap();
        assert_eq!(read(replies), r#"["yes","no"]"#);
        write(replies, "[]").unwrap();
        assert_eq!(disk()["general"]["quickReplies"], json!([]));
        write(replies, "null").unwrap();
        assert!(config_store::get_path(&disk(), replies).is_none());
        let before = disk();
        for (key, value) in [
            ("general", "{}"),
            ("general.unknown", "1"),
            (replies, "[4]"),
            ("agentCollaboration.targets.pi", "unknown"),
            ("agentCollaboration.pairs.pi->codex", "unknown"),
            ("general.agentCollaborationStyles.pi.style", "unknown"),
            (style, "[]"),
        ] {
            assert!(write(key, value).is_err(), "{key}");
        }
        assert_eq!(disk(), before);
        remove("general.theme");
        remove("agentTasks.launchCommands.PI");
        remove("agentCollaboration.targets");
        remove("agentCollaboration.pairs.CLAUDE->codex");
        remove(style);
        assert_eq!(disk(), seed);
    }

    #[test]
    fn config_edits_repair_legacy_task_lifecycle() {
        use crate::config_store::ConfigPatchOp::Remove;

        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "config_edits_repair_legacy_task_lifecycle",
            );
        }
        testutil::throwaway_home();
        let path = crate::paths::config_file();
        let raw = || crate::config_store::read_raw_strict_at(&path).unwrap();
        let lifecycle = "general.daemonLifecycle";
        let error = "agentTasks.enabled requires general.daemonLifecycle = keepalive";
        let remove = |key: &str| Remove { path: key.into() };
        let save = |op| {
            edit_config(op, Lang::En, || panic!("unexpected daemon start")).unwrap();
        };
        for mode in [None, Some("activity"), Some("keepalive")] {
            let mut seed = json!({"agentTasks":{"enabled":true}});
            if let Some(mode) = mode {
                seed["general"] = json!({"daemonLifecycle":mode});
            }
            let reset = || crate::config_store::write_raw_to(&path, &seed).unwrap();
            reset();
            for result in [
                set(&args(&[lifecycle, "activity"]), Lang::En),
                unset(&args(&[lifecycle]), Lang::En),
                unset(&args(&["general"]), Lang::En),
            ] {
                assert_eq!(result.unwrap_err(), error);
            }
            assert_eq!(raw(), seed);
            if mode == Some("keepalive") {
                continue;
            }
            save(set_op("general.language", "zh").unwrap());
            assert_eq!(
                raw()["general"],
                json!({"language":"zh","daemonLifecycle":"keepalive"})
            );
            let mut themed = seed.clone();
            themed["general"]["theme"] = json!("dark");
            crate::config_store::write_raw_to(&path, &themed).unwrap();
            save(remove("general.theme"));
            assert_eq!(raw()["general"], json!({"daemonLifecycle":"keepalive"}));
            reset();
            save(set_op("agentTasks.enabled", "off").unwrap());
            assert_eq!(raw()["agentTasks"]["enabled"], false);
            assert_eq!(raw()["general"], seed["general"]);
            reset();
            save(remove("agentTasks.enabled"));
            assert_eq!(raw()["general"], seed["general"]);
        }
    }

    #[test]
    fn enabling_tasks_starts_outside_the_lock_and_pins_keepalive() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "enabling_tasks_starts_outside_the_lock_and_pins_keepalive",
            );
        }
        let mut started = false;
        let path = crate::paths::config_file();
        let enable = || set_op("agentTasks.enabled", "on").unwrap();
        config_store::write_raw_to(&path, &json!({"general":{"theme":"unknown"}})).unwrap();
        assert!(edit_config(enable(), Lang::En, || {
            panic!("invalid configuration must not start a daemon")
        })
        .is_err());
        config_store::write_raw_to(&path, &json!({})).unwrap();
        edit_config(enable(), Lang::En, || {
            started = true;
            let _lock = crate::file_lock::FileLock::try_exclusive(&path.with_extension("lock"))
                .unwrap()
                .expect("daemon can lock config");
            Ok(())
        })
        .unwrap();
        assert!(started);
        let expected =
            json!({"agentTasks":{"enabled":true},"general":{"daemonLifecycle":"keepalive"}});
        let lifecycle = "general.daemonLifecycle";
        for error in [
            unset(&args(&[lifecycle]), Lang::En),
            unset(&args(&["general"]), Lang::En),
            set(&args(&[lifecycle, "activity"]), Lang::En),
        ] {
            assert_eq!(
                error.unwrap_err(),
                "agentTasks.enabled requires general.daemonLifecycle = keepalive"
            );
        }
        assert_eq!(config_store::read_raw_strict_at(&path).unwrap(), expected);
        unset(&args(&["agentTasks"]), Lang::En).unwrap();
        unset(&args(&[lifecycle]), Lang::En).unwrap();
        assert_eq!(config_store::read_raw_strict_at(&path).unwrap(), json!({}));
    }

    #[test]
    fn invalid_edits_leave_legacy_sync_state_untouched() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "invalid_edits_leave_legacy_sync_state_untouched",
            );
        }
        let path = crate::paths::config_file();
        let raw = json!({"agentTasks":{"enabled":true},"general":{"daemonLifecycle":"keepalive"}});
        config_store::write_raw_to(&path, &raw).unwrap();
        let state = crate::paths::state_dir();
        std::fs::create_dir_all(&state).unwrap();
        let sync = state.join(crate::preferences_sync::FILE);
        let legacy = serde_json::to_vec(&json!({
            "folder":state,"profile":"test","id":"device","alias":"test","optional":[],
            "paused":true,"pins":[],"pending":[],"deferred":{},"base":{},"original":{},
            "undo":{},"published":{},"seen":{},"checked":0,"written":0,"applied":0,"issues":{}
        }))
        .unwrap();
        std::fs::write(&sync, &legacy).unwrap();
        assert!(set(&args(&["general.theme", "unknown"]), Lang::En).is_err());
        assert!(set(&args(&["general.daemonLifecycle", "activity"]), Lang::En).is_err());
        assert!(unset(&args(&["general.daemonLifecycle"]), Lang::En).is_err());
        assert_eq!(std::fs::read(&sync).unwrap(), legacy);
        assert_eq!(config_store::read_raw_strict_at(&path).unwrap(), raw);

        // A valid edit proves the same binding is eligible for migration.
        set(&args(&["general.language", "en"]), Lang::En).unwrap();
        assert_ne!(std::fs::read(&sync).unwrap(), legacy);
    }

    #[test]
    fn popup_edits_update_only_the_edited_dimensions_and_support_section_reset() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "popup_edits_update_only_the_edited_dimensions_and_support_section_reset",
            );
        }
        use crate::app::popup_size::load_geometry_state;
        set(&args(&["channels.popup.width", "888"]), Lang::En).unwrap();
        assert_eq!(load_geometry_state().width, Some(888.0));
        assert_eq!(load_geometry_state().height, None);
        set(&args(&["channels.popup.rememberSize", "false"]), Lang::En).unwrap();
        set(&args(&["channels.popup.height", "999"]), Lang::En).unwrap();
        assert_eq!(load_geometry_state().height, Some(999.0));
        unset(&args(&["channels.popup"]), Lang::En).unwrap();
        let defaults = AppConfig::default().channels.popup;
        let state = load_geometry_state();
        assert_eq!(state.width, Some(defaults.width));
        assert_eq!(state.height, Some(defaults.height));

        crate::app::popup_size::override_remembered_main_size(Some(900.0), Some(800.0));
        set(
            &args(&["channels.popup.width", &defaults.width.to_string()]),
            Lang::En,
        )
        .unwrap();
        let state = load_geometry_state();
        assert_eq!(state.width, Some(defaults.width));
        assert_eq!(state.height, Some(800.0));
        set(
            &args(&["channels.popup.height", &defaults.height.to_string()]),
            Lang::En,
        )
        .unwrap();
        assert_eq!(load_geometry_state().height, Some(defaults.height));
    }

    #[test]
    fn prune_previews_by_default_and_malformed_config_is_never_replaced() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "prune_previews_by_default_and_malformed_config_is_never_replaced",
            );
        }
        let path = crate::paths::config_file();
        let seed = json!({"general":{"historyLimit":2000,"quickReplies":[]}});
        config_store::write_raw_to(&path, &seed).unwrap();
        assert!(prune(&args(&["--apply", "--dry-run"]), Lang::En).is_err());
        assert!(prune(&args(&["--apply", "--other"]), Lang::En).is_err());
        let preview = prune(&[], Lang::En).unwrap();
        assert!(preview.contains("general.historyLimit = 2000"));
        assert!(preview.contains("AskHuman config prune --apply"));
        assert_eq!(prune(&args(&["--dry-run"]), Lang::En).unwrap(), preview);
        assert_eq!(config_store::read_raw_strict_at(&path).unwrap(), seed);
        let report: Value =
            serde_json::from_str(&prune(&args(&["--json", "--apply"]), Lang::En).unwrap()).unwrap();
        assert_eq!(report["applied"], true);
        assert_eq!(report["remainingOverrides"], 1);
        assert_eq!(
            config_store::read_raw_strict_at(&path).unwrap(),
            json!({"general":{"quickReplies":[]}})
        );
        std::fs::write(&path, "{").unwrap();
        assert!(show(&args(&["--overrides"]), Lang::En).is_err());
        assert!(set(&args(&["general.language", "zh"]), Lang::En).is_err());
        assert!(unset(&args(&["general"]), Lang::En).is_err());
        assert!(prune(&args(&["--apply"]), Lang::En).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{");
    }

    #[test]
    fn menu_bar_icon_choice_is_remembered_but_other_keys_are_not() {
        if !testutil::in_child() {
            testutil::run_in_child(
                module_path!(),
                "menu_bar_icon_choice_is_remembered_but_other_keys_are_not",
            );
            return;
        }
        // An unrelated key leaves the background undecided.
        set(&args(&["general.language", "en"]), Lang::En).unwrap();
        assert!(!uistate::load().onboarding.background_decided);

        // Setting the menu-bar mode is a choice, whatever the value.
        set(&args(&["general.menuBarIcon", "active"]), Lang::En).unwrap();
        assert!(uistate::load().onboarding.background_decided);

        // So is resetting it to the default.
        uistate::update(|state| state.onboarding.background_decided = false);
        unset(&args(&["general.menuBarIcon"]), Lang::En).unwrap();
        assert!(uistate::load().onboarding.background_decided);

        // A rejected value is not a choice.
        uistate::update(|state| state.onboarding.background_decided = false);
        assert!(set(&args(&["general.menuBarIcon", "sideways"]), Lang::En).is_err());
        assert!(!uistate::load().onboarding.background_decided);
    }

    #[test]
    fn sparse_defaults_materialize_only_targeted_leaf_and_unset_restores_omission() {
        if !testutil::in_child() {
            testutil::run_in_child(
                module_path!(),
                "sparse_defaults_materialize_only_targeted_leaf_and_unset_restores_omission",
            );
            return;
        }
        let read_disk = || -> Value {
            serde_json::from_slice(&std::fs::read(crate::paths::config_file()).unwrap()).unwrap()
        };
        assert_eq!(get(&args(&[TITLE_SWITCH]), Lang::En).unwrap(), "true");
        assert_eq!(get(&args(&[HISTORY_LIMIT_KEY]), Lang::En).unwrap(), "2000");
        assert_eq!(
            get(&args(&[AUTO_ACTIVATION_KEY]), Lang::En).unwrap(),
            "true"
        );
        assert_eq!(get(&args(&[COLLAB_SWITCH]), Lang::En).unwrap(), "true");

        // Setting one sparse leaf must not pin any of the other three sparse fields on disk.
        set(&args(&[HISTORY_LIMIT_KEY, "500"]), Lang::En).unwrap();
        let disk = read_disk();
        assert_eq!(
            cfgio::get_path(&disk, HISTORY_LIMIT_KEY),
            Some(&Value::from(500))
        );
        assert!(cfgio::get_path(&disk, TITLE_SWITCH).is_none());
        assert!(cfgio::get_path(&disk, AUTO_ACTIVATION_KEY).is_none());
        assert!(cfgio::get_path(&disk, COLLAB_SWITCH).is_none());

        // Setting a value equal to the release default writes an explicit override on disk.
        set(&args(&[AUTO_ACTIVATION_KEY, "true"]), Lang::En).unwrap();
        set(&args(&[COLLAB_SWITCH, "false"]), Lang::En).unwrap();
        let disk = read_disk();
        assert_eq!(
            cfgio::get_path(&disk, AUTO_ACTIVATION_KEY),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            cfgio::get_path(&disk, COLLAB_SWITCH),
            Some(&Value::Bool(false))
        );
        assert!(cfgio::get_path(&disk, TITLE_SWITCH).is_none());

        // Unsetting each sparse field removes it from disk again.
        for key in [HISTORY_LIMIT_KEY, AUTO_ACTIVATION_KEY, COLLAB_SWITCH] {
            unset(&args(&[key]), Lang::En).unwrap();
            assert!(cfgio::get_path(&read_disk(), key).is_none(), "{key}");
        }
    }
}

#[cfg(test)]
mod inbox_launcher_tests {
    use super::*;
    use crate::integrations::inbox_launcher::test_sync;

    /// Setting or resetting `general.newWindowDesign` must sync the launcher the same way Settings
    /// save does, and an isolated instance must not touch the real Start Menu files.
    #[test]
    fn config_set_new_window_design_syncs_the_launcher_and_skips_isolated_files() {
        const CHILD: &str = "ASKHUMAN_TEST_CONFIG_SET_LAUNCHER_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().canonicalize().unwrap();
            let state = home.join("state");
            std::fs::create_dir(&state).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "cli::config_cmd::inbox_launcher_tests::config_set_new_window_design_syncs_the_launcher_and_skips_isolated_files",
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
        assert!(crate::development::routing::keychain_withheld());
        std::fs::create_dir_all(crate::paths::config_dir()).unwrap();
        config_store::write_raw_to(&crate::paths::config_file(), &json!({})).unwrap();
        let before = real_launcher_exists();
        test_sync::take();

        let key = "general.newWindowDesign";
        let enabled = || AppConfig::load_without_secrets().general.new_window_design;
        assert!(enabled());
        set(&[key.into(), "true".into()], Lang::En).unwrap();
        assert!(test_sync::take().is_empty());

        set(&[key.into(), "false".into()], Lang::En).unwrap();
        assert!(!enabled());
        assert_eq!(test_sync::take(), vec![false]);
        assert_eq!(real_launcher_exists(), before);
        set(&[key.into(), "false".into()], Lang::En).unwrap();
        assert!(test_sync::take().is_empty());

        set(&[key.into(), "true".into()], Lang::En).unwrap();
        assert!(enabled());
        assert_eq!(test_sync::take(), vec![true]);
        assert_eq!(real_launcher_exists(), before);

        set(&[key.into(), "false".into()], Lang::En).unwrap();
        unset(&[key.into()], Lang::En).unwrap();
        assert!(enabled());
        assert_eq!(test_sync::take(), vec![false, true]);
        unset(&[key.into()], Lang::En).unwrap();
        assert!(test_sync::take().is_empty());
        assert_eq!(real_launcher_exists(), before);
    }

    fn real_launcher_exists() -> bool {
        #[cfg(target_os = "windows")]
        {
            dirs::data_dir()
                .map(|dir| {
                    dir.join("Microsoft/Windows/Start Menu/Programs/AskHuman Inbox.lnk")
                        .exists()
                })
                .unwrap_or(false)
        }
        #[cfg(target_os = "macos")]
        {
            crate::paths::account::home()
                .map(|home| home.join("Applications/AskHuman Inbox.app").exists())
                .unwrap_or(false)
        }
        #[cfg(target_os = "linux")]
        {
            dirs::data_dir()
                .map(|dir| dir.join("applications/askhuman-inbox.desktop").exists())
                .unwrap_or(false)
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }
}
