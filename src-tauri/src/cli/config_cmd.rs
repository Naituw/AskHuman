//! `AskHuman config <show|get|set|unset|reset|path|help>` uses dotted camelCase keys.
//! 密钥键自动路由进钥匙串，其值只从 stdin/env/file 取、绝不进 argv（见设计 §4 / D5）。

use super::cfgio::{self, SecretSource};
use crate::config::AppConfig;
use crate::i18n::{err_prefix, Lang};
use crate::secrets;
use serde_json::Value;
use std::process::exit;

pub fn dispatch(args: &[String], lang: Lang) {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = &args[args.len().min(1)..];
    let r = match sub {
        "show" | "list" => show(rest, lang),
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

fn show(args: &[String], lang: Lang) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let v = cfgio::redacted_value();
    if json {
        print_line(&serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        let mut lines = Vec::new();
        flatten(&v, "", &mut lines);
        for (k, val) in lines {
            print_line(&format!("{k} = {val}"));
        }
        print_line("");
        print_line(&cfgio::t(
            lang,
            "(secrets shown as ●●● when set; set them via: channel secret / config set <key> --from-env|--from-file|--from-stdin)",
            "（密钥已设时显示 ●●●；设置方式：channel secret 或 config set <键> --from-env|--from-file|--from-stdin）",
        ));
    }
    Ok(())
}

/// The disk format omits default transport values. Keep their types available to
/// the CLI's scalar coercion and use the same view for current and default values.
fn editable_config(cfg: &AppConfig) -> Value {
    let mut value = serde_json::json!(cfg);
    let ios = &cfg.channels.ios;
    let fields = &mut value["channels"]["ios"];
    fields["mode"] = serde_json::json!(ios.mode);
    fields["directHost"] = serde_json::json!(ios.direct_host);
    fields["directPort"] = ios.direct_port.into();
    value
}

fn get(args: &[String], lang: Lang) -> Result<String, String> {
    let key = args
        .first()
        .ok_or_else(|| cfgio::t(lang, "usage: config get <key>", "用法: config get <键>"))?;
    let v = match key.as_str() {
        "channels.ios.mode" | "channels.ios.directHost" | "channels.ios.directPort" => {
            editable_config(&AppConfig::load_without_secrets())
        }
        _ => cfgio::redacted_value(),
    };
    match cfgio::get_path(&v, key) {
        Some(val) => Ok(value_to_plain(val)),
        None => Err(cfgio::t(
            lang,
            &format!("unknown config key: {key}"),
            &format!("未知配置键: {key}"),
        )),
    }
}

const TITLE_SWITCH: &str = "sessionTitle.enabled";
const HISTORY_LIMIT_KEY: &str = "general.historyLimit";
const AUTO_ACTIVATION_KEY: &str = "channels.autoActivation";
const COLLAB_SWITCH: &str = "agentCollaboration.enabled";

fn config_lock() -> Result<crate::file_lock::FileLock, String> {
    crate::file_lock::FileLock::exclusive(&crate::paths::config_file().with_extension("lock"))
        .map_err(|e| e.to_string())
}

fn set(args: &[String], lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let key = args
        .first()
        .ok_or_else(|| {
            cfgio::t(
                lang,
                "usage: config set <key> <value>",
                "用法: config set <键> <值>",
            )
        })?
        .clone();

    if cfgio::is_secret_key(&key) {
        // 密钥：忽略任何位置参数值，仅从 env/file/stdin/隐藏输入取。
        let src = secret_source_from_flags(&args[1..], lang)?;
        let val = cfgio::read_secret(&src, lang)?;
        let _lock = config_lock()?;
        let mut cfg = AppConfig::load_without_secrets();
        assign_secret_field(&mut cfg, &key, val);
        cfg.save().map_err(|e| e.to_string())?;
        print_line(&cfgio::t(
            lang,
            &format!("{key} updated (stored in keychain)"),
            &format!("{key} 已更新（已存入钥匙串）"),
        ));
        return Ok(());
    }

    // 非密钥：需位置值。
    let value_str = args.get(1).ok_or_else(|| {
        cfgio::t(
            lang,
            "usage: config set <key> <value>",
            "用法: config set <键> <值>",
        )
    })?;
    let lock = config_lock()?;
    let mut cfg = AppConfig::load_without_secrets();
    let cursor_was_configured = crate::cursor_desktop::configured(&cfg.cursor_desktop);
    let prev_cursor_bg = cfg.cursor_desktop.suppress_background_completion_follow_up;
    let prev_session_title = cfg.session_title.clone();
    let prev_new_window_design = cfg.general.new_window_design;
    // Materialize only the single targeted sparse scalar so unrelated omitted fields stay sparse.
    match key.as_str() {
        TITLE_SWITCH => cfg.session_title.enabled = Some(cfg.session_title.enabled()),
        HISTORY_LIMIT_KEY => cfg.general.history_limit = Some(cfg.general.history_limit()),
        AUTO_ACTIVATION_KEY => cfg.channels.auto_activation = Some(cfg.channels.auto_activation()),
        COLLAB_SWITCH => cfg.agent_collaboration.enabled = Some(cfg.agent_collaboration.enabled()),
        _ => {}
    }
    let mut v = editable_config(&cfg);
    let existing = cfgio::get_path(&v, &key)
        .ok_or_else(|| {
            cfgio::t(
                lang,
                &format!("unknown config key: {key}"),
                &format!("未知配置键: {key}"),
            )
        })?
        .clone();
    let coerced = cfgio::coerce_to_type(&existing, value_str)?;
    cfgio::set_path(&mut v, &key, coerced)?;
    cfg = serde_json::from_value(v).map_err(|e| {
        cfgio::t(
            lang,
            &format!("invalid value for {key}: {e}"),
            &format!("{key} 的值非法: {e}"),
        )
    })?;
    if cursor_was_configured || crate::cursor_desktop::configured(&cfg.cursor_desktop) {
        cfgio::block_on(crate::client::ensure_running()).map_err(|error| error.to_string())?;
    }
    sync_new_window_launcher(prev_new_window_design, cfg.general.new_window_design)?;
    cfg.save().map_err(|e| e.to_string())?;
    drop(lock);
    if cfg.general.new_window_design != prev_new_window_design {
        notify_window_design_changed();
    }
    if cfg.cursor_desktop.suppress_background_completion_follow_up != prev_cursor_bg {
        crate::cursor_desktop::sync_protection_artifacts();
    }
    refresh_session_title_instructions(&prev_session_title, &cfg.session_title);
    note_background_choice(&key);
    print_line(&cfgio::t(
        lang,
        &format!("{key} updated"),
        &format!("{key} 已更新"),
    ));
    Ok(())
}

/// A changed `sessionTitle` switch changes the rule in the Agents' instructions: bring the
/// integrated Agents' copies in step, and say so on stderr for any that could not be refreshed.
fn refresh_session_title_instructions(
    before: &crate::config::SessionTitleConfig,
    after: &crate::config::SessionTitleConfig,
) {
    if crate::dev_instance::is_dev_instance_context() {
        return;
    }
    for result in crate::commands::refresh_session_title_instructions(before, after) {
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

fn unset(args: &[String], lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let key = args
        .first()
        .ok_or_else(|| cfgio::t(lang, "usage: config unset <key>", "用法: config unset <键>"))?;
    let lock = config_lock()?;
    if cfgio::is_secret_key(key) {
        let _ = secrets::delete(key);
        let mut cfg = AppConfig::load_without_secrets();
        assign_secret_field(&mut cfg, key, String::new());
        cfg.save().map_err(|e| e.to_string())?;
        print_line(&cfgio::t(
            lang,
            &format!("{key} cleared"),
            &format!("{key} 已清除"),
        ));
        return Ok(());
    }
    // 非密钥：重置为默认值。
    let mut cfg = AppConfig::load_without_secrets();
    let cursor_was_configured = crate::cursor_desktop::configured(&cfg.cursor_desktop);
    let prev_cursor_bg = cfg.cursor_desktop.suppress_background_completion_follow_up;
    let prev_session_title = cfg.session_title.clone();
    let prev_new_window_design = cfg.general.new_window_design;
    match key.as_str() {
        TITLE_SWITCH => cfg.session_title.enabled = None,
        HISTORY_LIMIT_KEY => cfg.general.history_limit = None,
        AUTO_ACTIVATION_KEY => cfg.channels.auto_activation = None,
        COLLAB_SWITCH => cfg.agent_collaboration.enabled = None,
        _ => {
            let defaults = editable_config(&AppConfig::default());
            let def = cfgio::get_path(&defaults, key)
                .ok_or_else(|| {
                    cfgio::t(
                        lang,
                        &format!("unknown config key: {key}"),
                        &format!("未知配置键: {key}"),
                    )
                })?
                .clone();
            let mut v = editable_config(&cfg);
            cfgio::set_path(&mut v, key, def)?;
            cfg = serde_json::from_value(v).map_err(|e| e.to_string())?;
        }
    }
    if cursor_was_configured || crate::cursor_desktop::configured(&cfg.cursor_desktop) {
        cfgio::block_on(crate::client::ensure_running()).map_err(|error| error.to_string())?;
    }
    sync_new_window_launcher(prev_new_window_design, cfg.general.new_window_design)?;
    cfg.save().map_err(|e| e.to_string())?;
    drop(lock);
    if cfg.general.new_window_design != prev_new_window_design {
        notify_window_design_changed();
    }
    if cfg.cursor_desktop.suppress_background_completion_follow_up != prev_cursor_bg {
        crate::cursor_desktop::sync_protection_artifacts();
    }
    refresh_session_title_instructions(&prev_session_title, &cfg.session_title);
    note_background_choice(key);
    print_line(&cfgio::t(
        lang,
        &format!("{key} reset to default"),
        &format!("{key} 已重置为默认值"),
    ));
    Ok(())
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

fn assign_secret_field(cfg: &mut AppConfig, key: &str, val: String) {
    match key {
        k if k == secrets::ACCOUNT_DINGTALK_SECRET => cfg.channels.dingding.client_secret = val,
        k if k == secrets::ACCOUNT_FEISHU_SECRET => cfg.channels.feishu.app_secret = val,
        k if k == secrets::ACCOUNT_TELEGRAM_TOKEN => cfg.channels.telegram.bot_token = val,
        k if k == secrets::ACCOUNT_SLACK_BOT_TOKEN => cfg.channels.slack.bot_token = val,
        k if k == secrets::ACCOUNT_SLACK_APP_TOKEN => cfg.channels.slack.app_token = val,
        k if k == secrets::ACCOUNT_IOS_BROKER_PASSWORD => cfg.channels.ios.password = val,
        _ => {}
    }
}

/// 把嵌套 `Value` 扁平成 `a.b.c = v` 行（仅标量；对象递归）。
fn flatten(v: &Value, prefix: &str, out: &mut Vec<(String, String)>) {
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
        other => out.push((prefix.to_string(), value_to_plain(other))),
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
            "  config show [--json]            Print effective config (alias: list; secrets shown as ●●●)\n",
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
            "  config show [--json]            打印生效配置（别名：list；密钥显示为 ●●●）\n",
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
            assert!(text.contains("config show [--json]"));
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
        AppConfig::default()
            .save_to(&crate::paths::config_file())
            .unwrap();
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
