//! `AskHuman channel <list|set|enable|disable|test|detect|help>` —— IM 渠道配置主入口。
//! 强引导（终端无 flag → 交互向导）+ 可脚本（带 flag → 非交互；密钥仅 env/file/stdin，不进 argv）。

use super::cfgio::{self, SecretSource};
use super::ios_cmd;
use crate::config::AppConfig;
use crate::config_store::{self, ConfigPatchOp, SecretEdit, SecretOp};
use crate::i18n::{err_prefix, Lang};
use serde_json::Value;
use std::collections::HashMap;
use std::process::exit;

pub(crate) const CHANNELS: [&str; 4] = ["telegram", "dingding", "feishu", "slack"];

pub fn dispatch(args: &[String], lang: Lang) {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = &args[args.len().min(1)..];
    let r = match sub {
        "list" | "ls" => list(rest, lang),
        "set" => set(rest, lang),
        "enable" => toggle(rest, true, lang),
        "disable" => toggle(rest, false, lang),
        "test" => test(rest, lang),
        "detect" => detect(rest, lang),
        "ios" | "mobile" => ios_cmd::dispatch(rest, lang),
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

// ——— list ———

fn list(args: &[String], lang: Lang) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let cfg = AppConfig::load_without_secrets();
    let status = cfgio::daemon_status();
    let conns = status
        .as_ref()
        .map(|s| s.im_connections.clone())
        .unwrap_or_default();
    let daemon_up = status.is_some();

    // The iOS channel is listed after the IM channels: the gateway answers for itself, and only
    // when the daemon is already up (`list` must not start it).
    let ios = {
        let state = if daemon_up {
            ios_cmd::fetch_state().ok().flatten()
        } else {
            None
        };
        (
            cfg.channels.ios.enabled,
            is_configured(&cfg, "ios"),
            daemon_up.then(|| state.map(|s| s.connected).unwrap_or(false)),
        )
    };

    if json {
        let mut arr: Vec<serde_json::Value> = CHANNELS
            .iter()
            .map(|&name| {
                // daemon 未运行时连接状态未知 → null（区别于「确定未连接」）。
                let connected = if daemon_up {
                    serde_json::Value::Bool(conns.contains(&conn_name(name).to_string()))
                } else {
                    serde_json::Value::Null
                };
                serde_json::json!({
                    "name": name,
                    "enabled": is_enabled(&cfg, name),
                    "configured": is_configured(&cfg, name),
                    "connected": connected,
                })
            })
            .collect();
        let (enabled, configured, connected) = ios;
        arr.push(serde_json::json!({
            "name": "ios",
            "enabled": enabled,
            "configured": configured,
            "connected": connected,
        }));
        print_line(&serde_json::to_string_pretty(&serde_json::json!(arr)).unwrap_or_default());
        return Ok(());
    }

    let yes = cfgio::t(lang, "yes", "是");
    let no = cfgio::t(lang, "no", "否");
    let yn = |b: bool| if b { yes.clone() } else { no.clone() };
    print_line(&cfgio::t(
        lang,
        "channel    enabled  configured  connected",
        "渠道        已启用   配置齐全    已连接",
    ));
    for &name in &CHANNELS {
        let connected = if daemon_up {
            yn(conns.contains(&conn_name(name).to_string()))
        } else {
            cfgio::t(lang, "n/a", "—")
        };
        print_line(&format!(
            "{:<10} {:<8} {:<11} {}",
            name,
            yn(is_enabled(&cfg, name)),
            yn(is_configured(&cfg, name)),
            connected
        ));
    }
    let (enabled, configured, connected) = ios;
    print_line(&format!(
        "{:<10} {:<8} {:<11} {}",
        "ios",
        yn(enabled),
        yn(configured),
        connected
            .map(yn)
            .unwrap_or_else(|| cfgio::t(lang, "n/a", "—"))
    ));
    if !daemon_up {
        print_line("");
        print_line(&cfgio::t(
            lang,
            "(daemon not running — connection state unknown)",
            "（daemon 未运行 —— 连接状态未知）",
        ));
    }
    Ok(())
}

// ——— set ———

fn set(args: &[String], lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let name = args.first().ok_or_else(|| {
        cfgio::t(
            lang,
            "usage: channel set <name> [flags]",
            "用法: channel set <渠道> [选项]",
        )
    })?;
    let canonical = canon(name, lang)?;
    let rest = &args[1..];
    let pf = parse_flags(rest, lang)?;

    if !pf.has_any() {
        if cfgio::stdin_is_tty() {
            return wizard(canonical, lang);
        }
        return Err(cfgio::t(
            lang,
            "no flags given and not a terminal: pass flags (see 'channel help') or run in a terminal for the wizard",
            "未提供选项且非终端：请传入选项（见 'channel help'）或在终端中运行以使用向导",
        ));
    }
    apply_flags(canonical, pf, lang)
}

/// 解析后的非交互选项：开关 + 非密钥值 + 密钥来源。
#[derive(Default)]
struct ParsedFlags {
    enabled: Option<bool>,
    values: HashMap<String, String>,
    secrets: HashMap<String, SecretSource>,
}

impl ParsedFlags {
    fn has_any(&self) -> bool {
        self.enabled.is_some() || !self.values.is_empty() || !self.secrets.is_empty()
    }
}

fn parse_flags(args: &[String], lang: Lang) -> Result<ParsedFlags, String> {
    let mut pf = ParsedFlags::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--enable" {
            pf.enabled = Some(true);
            i += 1;
        } else if a == "--disable" {
            pf.enabled = Some(false);
            i += 1;
        } else if let Some(name) = a.strip_prefix("--") {
            if let Some(field) = name.strip_suffix("-stdin") {
                pf.secrets.insert(field.to_string(), SecretSource::Stdin);
                i += 1;
            } else if let Some(field) = name.strip_suffix("-env") {
                let v = args.get(i + 1).ok_or_else(|| needs_value(lang, a))?;
                pf.secrets
                    .insert(field.to_string(), SecretSource::Env(v.clone()));
                i += 2;
            } else if let Some(field) = name.strip_suffix("-file") {
                let v = args.get(i + 1).ok_or_else(|| needs_value(lang, a))?;
                pf.secrets
                    .insert(field.to_string(), SecretSource::File(v.clone()));
                i += 2;
            } else {
                let v = args.get(i + 1).ok_or_else(|| needs_value(lang, a))?;
                // 值 "-" 表示从 stdin 读该（密钥）字段。
                if v == "-" {
                    pf.secrets.insert(name.to_string(), SecretSource::Stdin);
                } else {
                    let name = if matches!(name, "device-name" | "computer-name") {
                        "mac-name"
                    } else {
                        name
                    };
                    pf.values.insert(name.to_string(), v.clone());
                }
                i += 2;
            }
        } else {
            return Err(cfgio::t(
                lang,
                &format!("unexpected argument: {a}"),
                &format!("非预期参数: {a}"),
            ));
        }
    }
    Ok(pf)
}

fn needs_value(lang: Lang, flag: &str) -> String {
    cfgio::t(
        lang,
        &format!("{flag} needs a value"),
        &format!("{flag} 需要参数值"),
    )
}

fn parse_port(value: &str, lang: Lang) -> Result<u16, String> {
    value.trim().parse::<u16>().map_err(|_| {
        cfgio::t(
            lang,
            &format!("not a valid port: {value}"),
            &format!("端口无效: {value}"),
        )
    })
}

fn set_field(name: &str, field: &str, value: impl Into<Value>) -> ConfigPatchOp {
    ConfigPatchOp::Set {
        path: format!("channels.{name}.{field}"),
        value: value.into(),
    }
}

fn apply_flags(name: &str, mut pf: ParsedFlags, lang: Lang) -> Result<(), String> {
    use crate::secrets::*;
    let stdin_count = pf
        .secrets
        .values()
        .filter(|src| matches!(src, SecretSource::Stdin))
        .count();
    if stdin_count > 1 {
        return Err(cfgio::t(
            lang,
            "only one flag may read from stdin",
            "最多只能有一个参数从标准输入读取",
        ));
    }
    let mut ops = Vec::new();
    let mut secrets = Vec::new();
    // Explicit flags override the connection string, including its password.
    if name == "ios" {
        if let Some(src) = pf.secrets.remove("connection") {
            let (connection, password) =
                ios_cmd::connection_edits(&cfgio::read_secret(&src, lang)?)?;
            ops.extend(connection);
            if !pf.secrets.contains_key("password") {
                secrets.push(password);
            }
        }
    }
    if let Some(enabled) = pf.enabled {
        ops.push(set_field(name, "enabled", enabled));
    }
    type Flag = (&'static str, &'static str);
    let (fields, credentials): (&[Flag], &[Flag]) = match name {
        "telegram" => (
            &[("chat-id", "chatId"), ("api-base-url", "apiBaseUrl")],
            &[("bot-token", ACCOUNT_TELEGRAM_TOKEN)],
        ),
        "dingding" => (
            &[
                ("client-id", "clientId"),
                ("user-id", "userId"),
                ("card-template-id", "cardTemplateId"),
                ("inline-small-text", "inlineSmallText"),
                ("convert-text-to-docx", "convertTextToDocx"),
            ],
            &[("client-secret", ACCOUNT_DINGTALK_SECRET)],
        ),
        "feishu" => (
            &[
                ("app-id", "appId"),
                ("open-id", "openId"),
                ("base-url", "baseUrl"),
            ],
            &[("app-secret", ACCOUNT_FEISHU_SECRET)],
        ),
        "slack" => (
            &[("user-id", "userId")],
            &[
                ("bot-token", ACCOUNT_SLACK_BOT_TOKEN),
                ("app-token", ACCOUNT_SLACK_APP_TOKEN),
            ],
        ),
        "ios" => (
            &[
                ("host", "host"),
                ("port", "port"),
                ("ws-port", "wsPort"),
                ("username", "username"),
                ("relay-url", "relayUrl"),
                ("mac-name", "macName"),
            ],
            &[("password", ACCOUNT_IOS_BROKER_PASSWORD)],
        ),
        _ => unreachable!(),
    };
    for &(flag, field) in fields {
        if let Some(input) = pf.values.remove(flag) {
            let value = match field {
                "port" | "wsPort" => Value::from(parse_port(&input, lang)?),
                "inlineSmallText" | "convertTextToDocx" => Value::Bool(cfgio::parse_bool(&input)?),
                _ => Value::String(input),
            };
            ops.push(set_field(name, field, value));
        }
    }
    for &(flag, account) in credentials {
        if let Some(src) = pf.secrets.remove(flag) {
            secrets.push(cfgio::explicit_secret_edit(
                account,
                cfgio::read_secret(&src, lang)?,
            ));
        }
    }
    // 残留未识别选项 → 报错（避免静默忽略拼写错误的字段）。
    let mut leftover: Vec<String> = pf.values.keys().cloned().collect();
    leftover.extend(pf.secrets.keys().cloned());
    if !leftover.is_empty() {
        leftover.sort();
        return Err(cfgio::t(
            lang,
            &format!("unknown option(s) for {name}: {}", leftover.join(", ")),
            &format!("{name} 不支持的选项: {}", leftover.join(", ")),
        ));
    }
    save_channel(name, &ops, &secrets, lang)?;
    print_line(&cfgio::t(
        lang,
        &format!("{name} updated"),
        &format!("{name} 已更新"),
    ));
    Ok(())
}

fn save_channel(
    name: &str,
    ops: &[ConfigPatchOp],
    secrets: &[SecretEdit],
    lang: Lang,
) -> Result<(), String> {
    if name == "ios" {
        config_store::preflight_ops(ops, false, |_, after| {
            ios_cmd::validate_broker_ports(&after.channels.ios, lang)
        })?;
    }
    config_store::edit_raw(ops, secrets, false, |_, after| {
        if name == "ios" {
            ios_cmd::validate_broker_ports(&after.channels.ios, lang)?;
        }
        Ok(())
    })?;
    Ok(())
}

// ——— enable / disable ———

fn toggle(args: &[String], on: bool, lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let name = args.first().ok_or_else(|| {
        cfgio::t(
            lang,
            "usage: channel enable|disable <name>",
            "用法: channel enable|disable <渠道>",
        )
    })?;
    let canonical = canon(name, lang)?;
    config_store::edit_raw(
        &[set_field(canonical, "enabled", on)],
        &[],
        false,
        |_, _| Ok(()),
    )?;
    let word = if on {
        cfgio::t(lang, "enabled", "已启用")
    } else {
        cfgio::t(lang, "disabled", "已禁用")
    };
    print_line(&format!("{canonical} {word}"));
    Ok(())
}

// ——— test ———

pub(crate) fn test(args: &[String], lang: Lang) -> Result<(), String> {
    let name = args.first().ok_or_else(|| {
        cfgio::t(
            lang,
            "usage: channel test <name>",
            "用法: channel test <渠道>",
        )
    })?;
    let canonical = canon(name, lang)?;
    let cfg = AppConfig::load_without_secrets();
    let res: Result<String, String> = cfgio::block_on(async {
        match canonical {
            "telegram" => {
                crate::commands::telegram_test(crate::commands::TelegramTestArgs {
                    bot_token: String::new(),
                    chat_id: cfg.channels.telegram.chat_id.clone(),
                    api_base_url: cfg.channels.telegram.api_base_url.clone(),
                })
                .await
            }
            "dingding" => {
                crate::commands::dingtalk_test(crate::commands::DingTalkTestArgs {
                    client_id: cfg.channels.dingding.client_id.clone(),
                    client_secret: String::new(),
                    user_id: cfg.channels.dingding.user_id.clone(),
                })
                .await
            }
            "feishu" => {
                crate::commands::feishu_test(crate::commands::FeishuTestArgs {
                    app_id: cfg.channels.feishu.app_id.clone(),
                    app_secret: String::new(),
                    open_id: cfg.channels.feishu.open_id.clone(),
                    base_url: cfg.channels.feishu.base_url.clone(),
                })
                .await
            }
            "slack" => {
                crate::commands::slack_test(crate::commands::SlackTestArgs {
                    bot_token: String::new(),
                    app_token: String::new(),
                    user_id: cfg.channels.slack.user_id.clone(),
                })
                .await
            }
            "ios" => {
                crate::commands::ios_test(crate::commands::IosTestArgs {
                    mode: cfg.channels.ios.mode,
                    direct_host: cfg.channels.ios.direct_host.clone(),
                    direct_port: cfg.channels.ios.direct_port,
                    host: cfg.channels.ios.host.clone(),
                    port: cfg.channels.ios.port,
                    ws_port: cfg.channels.ios.ws_port,
                    username: cfg.channels.ios.username.clone(),
                    password: String::new(),
                    insecure_local: cfg.channels.ios.insecure_local,
                    relay_url: cfg.channels.ios.relay_url.clone(),
                })
                .await
                // Warnings (the broker lets the account out of its namespace) print under the message.
                .map(|result| result.to_plain_text(lang))
                .map_err(|error| error.to_plain_text(lang))
            }
            _ => unreachable!(),
        }
    });
    match res {
        Ok(msg) => {
            print_line(&msg);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

// ——— detect ———

pub(crate) fn detect(args: &[String], lang: Lang) -> Result<(), String> {
    let name = args.first().ok_or_else(|| {
        cfgio::t(
            lang,
            "usage: channel detect <name>",
            "用法: channel detect <渠道>",
        )
    })?;
    let canonical = canon(name, lang)?;
    let save = args.iter().any(|a| a == "--save");
    if canonical == "ios" {
        return Err(cfgio::t(
            lang,
            "ios has no detect: pair devices with 'channel ios pair'",
            "ios 无需识别：用 'channel ios pair' 配对设备",
        ));
    }
    if canonical == "telegram" {
        return Err(cfgio::t(
            lang,
            "telegram has no detect: message your bot, then set chatId via 'channel set telegram --chat-id <id>'",
            "telegram 无需识别：向你的机器人发条消息后，用 'channel set telegram --chat-id <id>' 设置 chatId",
        ));
    }

    let cfg = AppConfig::load_without_secrets();
    // 第一步：校验凭据并取识别码。
    let code = cfgio::block_on(async {
        match canonical {
            "dingding" => {
                crate::commands::dingtalk_detect_prepare(crate::commands::DingTalkDetectArgs {
                    client_id: cfg.channels.dingding.client_id.clone(),
                    client_secret: String::new(),
                })
                .await
            }
            "feishu" => {
                crate::commands::feishu_detect_prepare(crate::commands::FeishuDetectArgs {
                    app_id: cfg.channels.feishu.app_id.clone(),
                    app_secret: String::new(),
                    base_url: cfg.channels.feishu.base_url.clone(),
                })
                .await
            }
            "slack" => {
                crate::commands::slack_detect_prepare(crate::commands::SlackDetectArgs {
                    bot_token: String::new(),
                    app_token: String::new(),
                })
                .await
            }
            _ => unreachable!(),
        }
    })?;

    eprintln!(
        "{}",
        cfgio::t(
            lang,
            &format!("Send this code to your bot within 120s: {code}"),
            &format!("请在 120 秒内把以下识别码发给你的机器人: {code}"),
        )
    );

    // 第二步：等待用户回发识别码，取得 id。
    let id = cfgio::block_on(async {
        match canonical {
            "dingding" => {
                crate::commands::dingtalk_detect_wait(crate::commands::DingTalkWaitArgs {
                    client_id: cfg.channels.dingding.client_id.clone(),
                    client_secret: String::new(),
                    code: code.clone(),
                })
                .await
            }
            "feishu" => {
                crate::commands::feishu_detect_wait(crate::commands::FeishuWaitArgs {
                    app_id: cfg.channels.feishu.app_id.clone(),
                    app_secret: String::new(),
                    base_url: cfg.channels.feishu.base_url.clone(),
                    code: code.clone(),
                })
                .await
            }
            "slack" => {
                crate::commands::slack_detect_wait(crate::commands::SlackWaitArgs {
                    bot_token: String::new(),
                    app_token: String::new(),
                    code: code.clone(),
                })
                .await
            }
            _ => unreachable!(),
        }
    })?;

    let field_label = match canonical {
        "feishu" => "openId",
        _ => "userId",
    };
    print_line(&id);

    let do_save = save
        || (cfgio::stdin_is_tty()
            && yes_no(
                &cfgio::t(
                    lang,
                    &format!("Save {field_label} = {id} to config?"),
                    &format!("把 {field_label} = {id} 保存到配置?"),
                ),
                true,
            )?);
    if do_save {
        config_store::edit_raw(
            &[set_field(canonical, field_label, id)],
            &[],
            false,
            |_, _| Ok(()),
        )?;
        eprintln!("{}", cfgio::t(lang, "saved", "已保存"));
    }
    Ok(())
}

// ——— 交互向导 ———

fn wizard(name: &str, lang: Lang) -> Result<(), String> {
    wizard_inner(name, lang, false)
}

/// The same wizard as run from the setup flow: the user came here to turn the channel on, so
/// "Enable this channel?" defaults to yes even for a channel that is currently off.
pub(crate) fn wizard_for_setup(name: &str, lang: Lang) -> Result<(), String> {
    wizard_inner(name, lang, true)
}

/// Compare typed answers with the values shown before prompting, including Enter-to-keep.
fn wizard_change(name: &str, field: &str, initial: &Value, answer: Value) -> Option<ConfigPatchOp> {
    (initial[field] != answer).then(|| set_field(name, field, answer))
}

fn wizard_inner(name: &str, lang: Lang, enable_by_default: bool) -> Result<(), String> {
    let cfg = AppConfig::load_without_secrets();
    eprintln!(
        "{}",
        cfgio::t(
            lang,
            &format!("Configuring channel: {name} (press Enter to keep current value)"),
            &format!("配置渠道: {name}（回车保留当前值）"),
        )
    );

    let enabled = yes_no(
        &cfgio::t(lang, "Enable this channel?", "启用该渠道?"),
        is_enabled(&cfg, name) || enable_by_default,
    )?;
    let values = cfg.to_complete_value();
    let initial = &values["channels"][name];
    let mut ops = Vec::new();
    ops.extend(wizard_change(name, "enabled", initial, enabled.into()));
    let mut secrets = Vec::new();
    let fields: &[&str] = match name {
        "telegram" => &["chatId", "apiBaseUrl", "botToken"],
        "dingding" => &[
            "clientId",
            "userId",
            "cardTemplateId",
            "permissionConfirmCardTemplateId",
            "clientSecret",
        ],
        "feishu" => &["appId", "openId", "baseUrl", "appSecret"],
        "slack" => &["userId", "botToken", "appToken"],
        "ios" => &[
            "host", "port", "wsPort", "username", "password", "relayUrl", "macName",
        ],
        _ => unreachable!(),
    };
    for &field in fields {
        let path = format!("channels.{name}.{field}");
        if let Some(account) = cfgio::secret_account(&path) {
            secrets.push(prompt_secret(account, field, lang)?);
            continue;
        }
        if field == "relayUrl" && !crate::config::effective_relay_url("").is_empty() {
            eprintln!(
                "{}",
                cfgio::t(
                    lang,
                    "relayUrl: leave it empty to use the public push relay.",
                    "relayUrl：留空即使用公共推送中继。",
                )
            );
        }
        let current = &initial[field];
        let value = match field {
            "port" | "wsPort" => {
                let input = cfgio::prompt_line(field, &current.to_string())?;
                Value::from(parse_port(&input, lang)?)
            }
            _ => {
                let label = if field == "macName" {
                    cfgio::t(lang, "Device name", "设备名称")
                } else {
                    field.to_owned()
                };
                Value::String(cfgio::prompt_line(
                    &label,
                    current.as_str().expect("string channel field"),
                )?)
            }
        };
        ops.extend(wizard_change(name, field, initial, value));
    }
    if !ops.is_empty() || secrets.iter().any(|edit| edit.op != SecretOp::Unchanged) {
        save_channel(name, &ops, &secrets, lang)?;
    }
    print_line(&cfgio::t(
        lang,
        &format!("{name} saved"),
        &format!("{name} 已保存"),
    ));
    if let Some(tip) = saved_tip(name, lang) {
        eprintln!("{tip}");
    }
    Ok(())
}

/// The hint printed under a saved wizard. `channel detect` fills in the user id of the IM
/// channels, so it means nothing for the iOS App: no tip is printed for it, and the setup flow
/// that follows the wizard says what comes next.
fn saved_tip(name: &str, lang: Lang) -> Option<String> {
    (name != "ios").then(|| {
        cfgio::t(
            lang,
            "Tip: run 'channel detect' to auto-fill the user id, and 'channel test' to verify.",
            "提示：可运行 'channel detect' 自动识别用户 id，'channel test' 验证连通。",
        )
    })
}

/// 隐藏输入一个密钥；留空保留原值（向导用）。
fn prompt_secret(account: &'static str, label: &str, lang: Lang) -> Result<SecretEdit, String> {
    let suffix = if cfgio::secret_is_set(account) {
        cfgio::t(lang, " (set; Enter to keep)", "（已设；回车保留）")
    } else {
        cfgio::t(lang, " (unset)", "（未设）")
    };
    let value = cfgio::prompt_hidden(&format!("{label}{suffix}"))?;
    Ok(SecretEdit {
        account,
        op: if value.is_empty() {
            SecretOp::Unchanged
        } else {
            SecretOp::Set(value)
        },
    })
}

fn yes_no(label: &str, default_yes: bool) -> Result<bool, String> {
    let hint = if default_yes { "Y/n" } else { "y/N" };
    let ans = cfgio::prompt_line(&format!("{label} [{hint}]"), "")?;
    let ans = ans.trim().to_ascii_lowercase();
    if ans.is_empty() {
        return Ok(default_yes);
    }
    Ok(matches!(ans.as_str(), "y" | "yes" | "1" | "true"))
}

// ——— 辅助 ———

fn canon(name: &str, lang: Lang) -> Result<&'static str, String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "telegram" | "tg" => Ok("telegram"),
        "dingding" | "dingtalk" | "ding" => Ok("dingding"),
        "feishu" | "lark" => Ok("feishu"),
        "slack" => Ok("slack"),
        "ios" | "mobile" => Ok("ios"),
        other => Err(cfgio::t(
            lang,
            &format!(
                "unknown channel: {other} (expected telegram|dingding|feishu|slack|ios|mobile)"
            ),
            &format!("未知渠道: {other}（应为 telegram|dingding|feishu|slack|ios|mobile）"),
        )),
    }
}

/// 配置名 → daemon `StatusInfo.im_connections` 里的连接名（钉钉连接名为 "dingtalk"）。
pub(crate) fn conn_name(name: &str) -> &'static str {
    match name {
        "dingding" => "dingtalk",
        "feishu" => "feishu",
        "telegram" => "telegram",
        "slack" => "slack",
        // The gateway reports through `channel ios status`, not the IM connection list.
        _ => "",
    }
}

pub(crate) fn is_enabled(cfg: &AppConfig, name: &str) -> bool {
    match name {
        "telegram" => cfg.channels.telegram.enabled,
        "dingding" => cfg.channels.dingding.enabled,
        "feishu" => cfg.channels.feishu.enabled,
        "slack" => cfg.channels.slack.enabled,
        "ios" => cfg.channels.ios.enabled,
        _ => false,
    }
}

/// 配置是否齐全：必填非密钥字段非空 + 必填密钥已设。
pub(crate) fn is_configured(cfg: &AppConfig, name: &str) -> bool {
    use crate::secrets::*;
    match name {
        "telegram" => {
            !cfg.channels.telegram.chat_id.trim().is_empty()
                && cfgio::secret_is_set(ACCOUNT_TELEGRAM_TOKEN)
        }
        "dingding" => {
            !cfg.channels.dingding.client_id.trim().is_empty()
                && !cfg.channels.dingding.user_id.trim().is_empty()
                && cfgio::secret_is_set(ACCOUNT_DINGTALK_SECRET)
        }
        "feishu" => {
            !cfg.channels.feishu.app_id.trim().is_empty()
                && !cfg.channels.feishu.open_id.trim().is_empty()
                && cfgio::secret_is_set(ACCOUNT_FEISHU_SECRET)
        }
        "slack" => {
            !cfg.channels.slack.user_id.trim().is_empty()
                && cfgio::secret_is_set(ACCOUNT_SLACK_BOT_TOKEN)
                && cfgio::secret_is_set(ACCOUNT_SLACK_APP_TOKEN)
        }
        "ios" => {
            cfg.channels.ios.mode.is_direct()
                || !cfg.channels.ios.host.trim().is_empty()
                    && !cfg.channels.ios.username.trim().is_empty()
                    && cfgio::secret_is_set(ACCOUNT_IOS_BROKER_PASSWORD)
        }
        _ => false,
    }
}

fn help(lang: Lang) -> String {
    format!("{}\n\n{}", base_help(lang), ios_cmd::help(lang))
}

fn base_help(lang: Lang) -> String {
    cfgio::t(
        lang,
        "AskHuman channel — configure IM channels (telegram | dingding | feishu | slack)\n\
\n\
  channel list [--json]              Show enabled / configured / connected per channel\n\
  channel set <name>                 Interactive wizard (in a terminal, no flags)\n\
  channel set <name> [flags]         Non-interactive (scriptable); secrets via env/file/stdin only\n\
  channel enable|disable <name>      Toggle a channel on/off\n\
  channel test <name>                Send a test message using the stored config\n\
  channel detect <name> [--save]     Auto-detect userId/openId (dingding|feishu|slack)\n\
\n\
  Common flags:   --enable | --disable\n\
  telegram:       --chat-id <id>  --api-base-url <url>  --bot-token-{env <VAR>|file <path>|stdin}\n\
  dingding:       --client-id <id>  --user-id <id>  --card-template-id <id>\n\
                  --inline-small-text <bool>  --convert-text-to-docx <bool>\n\
                  --client-secret-{env <VAR>|file <path>|stdin}\n\
  feishu:         --app-id <id>  --open-id <id>  --base-url <url>  --app-secret-{env|file|stdin}\n\
  slack:          --user-id <id>  --bot-token-{env|file|stdin}  --app-token-{env|file|stdin}\n\
\n\
  Example: AskHuman channel set telegram --enable --chat-id 123 --bot-token-env TG_TOKEN",
        "AskHuman channel —— 配置 IM 渠道（telegram | dingding | feishu | slack）\n\
\n\
  channel list [--json]              显示各渠道 已启用 / 配置齐全 / 已连接\n\
  channel set <渠道>                 交互向导（在终端、且不带选项时）\n\
  channel set <渠道> [选项]          非交互（可脚本）；密钥仅经 env/file/stdin 传入\n\
  channel enable|disable <渠道>      启用 / 禁用某渠道\n\
  channel test <渠道>                用已存配置发送一条测试消息\n\
  channel detect <渠道> [--save]     自动识别 userId/openId（dingding|feishu|slack）\n\
\n\
  通用选项:   --enable | --disable\n\
  telegram:   --chat-id <id>  --api-base-url <url>  --bot-token-{env <变量>|file <路径>|stdin}\n\
  dingding:   --client-id <id>  --user-id <id>  --card-template-id <id>\n\
              --inline-small-text <bool>  --convert-text-to-docx <bool>\n\
              --client-secret-{env <变量>|file <路径>|stdin}\n\
  feishu:     --app-id <id>  --open-id <id>  --base-url <url>  --app-secret-{env|file|stdin}\n\
  slack:      --user-id <id>  --bot-token-{env|file|stdin}  --app-token-{env|file|stdin}\n\
\n\
  示例: AskHuman channel set telegram --enable --chat-id 123 --bot-token-env TG_TOKEN",
    )
}

fn print_line(s: &str) {
    super::print_line(s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeping_wizard_defaults_preserves_concurrent_edits_and_omitted_fields() {
        use serde_json::json;
        let shown = AppConfig::default().to_complete_value();
        let telegram = &shown["channels"]["telegram"];
        let mut latest =
            json!({"channels":{"telegram":{"apiBaseUrl":"https://other.example.invalid"}}});
        for (field, answer) in [
            ("enabled", json!(false)),
            ("apiBaseUrl", telegram["apiBaseUrl"].clone()),
            ("chatId", json!("changed")),
        ] {
            if let Some(op) = wizard_change("telegram", field, telegram, answer) {
                config_store::apply_patch_op(&mut latest, &op);
            }
        }
        assert_eq!(
            latest,
            json!({"channels":{"telegram":{
                "apiBaseUrl":"https://other.example.invalid", "chatId":"changed"
            }}})
        );
        assert_eq!(
            wizard_change("telegram", "enabled", telegram, json!(true)),
            Some(set_field("telegram", "enabled", true))
        );
        let ios = &shown["channels"]["ios"];
        assert!(wizard_change("ios", "port", ios, ios["port"].clone()).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn multiple_stdin_sources_are_rejected_without_changing_credentials() {
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "multiple_stdin_sources_are_rejected_without_changing_credentials",
            );
        }
        let path = crate::paths::config_file();
        let seed = json!({"channels":{
            "slack":{"botToken":"bot","appToken":"app"},
            "ios":{"password":"old"}
        }});
        config_store::write_raw_to(&path, &seed).unwrap();
        for flags in [
            "slack --bot-token-stdin --app-token-stdin",
            "slack --bot-token - --app-token -",
            "ios --connection-stdin --password-stdin",
            "ios --connection - --password-stdin",
        ] {
            let args: Vec<_> = flags.split_whitespace().map(String::from).collect();
            assert_eq!(
                set(&args, Lang::En).unwrap_err(),
                "only one flag may read from stdin"
            );
            assert_eq!(config_store::read_raw_strict_at(&path).unwrap(), seed);
        }
    }

    #[cfg(unix)]
    #[test]
    fn channel_edits_only_write_supplied_fields_and_validate_the_final_ports() {
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "channel_edits_only_write_supplied_fields_and_validate_the_final_ports",
            );
        }
        let path = crate::paths::config_file();
        let seed =
            json!({"future":1,"channels":{"ios":{"password":"old","wsPort":0,"future":"keep"}}});
        let read = || config_store::read_raw_strict_at(&path).unwrap();
        let input = path.with_extension("input");
        let file = input.to_str().unwrap();
        std::fs::write(&input, "  \n").unwrap();
        set(
            &["ios", "--password-file", file].map(String::from),
            Lang::En,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");

        config_store::write_raw_to(&path, &seed).unwrap();
        std::fs::write(&input, "sample").unwrap();
        assert!(set(
            &["ios", "--port", "0", "--password-file", file].map(String::from),
            Lang::En
        )
        .is_err());
        assert_eq!(read(), seed);
        set(
            &[
                "ding",
                "--user-id",
                "example",
                "--inline-small-text",
                "no",
                "--client-secret-file",
                file,
            ]
            .map(String::from),
            Lang::En,
        )
        .unwrap();
        toggle(&["tg".into()], false, Lang::En).unwrap();
        let mut expected = seed;
        expected["channels"]["telegram"] = json!({"enabled":false});
        expected["channels"]["dingding"] =
            json!({"userId":"example","inlineSmallText":false,"clientSecret":"sample"});
        assert_eq!(read(), expected);

        let connection = crate::ios::connstr::Connection {
            host: "broker.example.com".into(),
            port: 8883,
            ws_port: 8084,
            username: "abc123".into(),
            password: String::new(),
            relay_url: String::new(),
        };
        std::fs::write(&input, connection.encode()).unwrap();
        set(
            &[
                "mobile",
                "--connection-file",
                file,
                "--port",
                "8884",
                "--device-name",
                "Home",
            ]
            .map(String::from),
            Lang::En,
        )
        .unwrap();
        expected["channels"]["ios"] = json!({
            "mode":"broker","host":"broker.example.com","port":8884,"wsPort":8084,
            "username":"abc123","relayUrl":"","macName":"Home","future":"keep"
        });
        assert_eq!(read(), expected);
        std::fs::write(&input, "  \n").unwrap();
        set(
            &["ding", "--client-secret-file", file].map(String::from),
            Lang::En,
        )
        .unwrap();
        expected["channels"]["dingding"]
            .as_object_mut()
            .unwrap()
            .remove("clientSecret");
        assert_eq!(read(), expected);
    }

    #[test]
    fn the_help_lists_the_ios_channel_for_everyone() {
        // `help` is a pure function of the language: no `experimental.enabled` switch is read.
        for lang in [Lang::Zh, Lang::En] {
            let text = help(lang);
            assert!(text.contains("channel ios --agent-guide"), "{lang:?}");
            assert!(text.contains("channel mobile"), "{lang:?}");
            assert!(text.contains("TestFlight") && text.contains("Android APK"));
            assert!(!text.to_lowercase().contains("experimental"), "{lang:?}");
            assert!(!text.contains("实验"), "{lang:?}");
        }
    }

    #[test]
    fn computer_name_and_mac_name_set_the_same_field() {
        for names in [
            ["--device-name", "--computer-name"],
            ["--computer-name", "--device-name"],
            ["--device-name", "--mac-name"],
            ["--mac-name", "--device-name"],
            ["--computer-name", "--mac-name"],
            ["--mac-name", "--computer-name"],
        ] {
            let args = [names[0], "First", names[1], "Second"].map(String::from);
            let parsed = parse_flags(&args, Lang::En).unwrap();
            assert_eq!(parsed.values.len(), 1);
            assert_eq!(parsed.values["mac-name"], "Second");
        }
    }

    #[test]
    fn ios_is_a_channel_name_like_the_others() {
        assert_eq!(canon("ios", Lang::En), Ok("ios"));
        assert_eq!(canon(" iOS ", Lang::En), Ok("ios"));
        assert_eq!(canon("mobile", Lang::En), Ok("ios"));
        assert_eq!(canon(" Mobile ", Lang::Zh), Ok("ios"));
        for lang in [Lang::Zh, Lang::En] {
            let error = canon("nope", lang).unwrap_err();
            assert!(error.contains("slack|ios"), "{lang:?}: {error}");
        }
    }

    #[test]
    fn the_wizard_tip_about_detect_is_for_the_im_channels_only() {
        for lang in [Lang::Zh, Lang::En] {
            for name in CHANNELS {
                let tip = saved_tip(name, lang).unwrap_or_default();
                assert!(tip.contains("channel detect"), "{name} {lang:?}: {tip}");
            }
            assert_eq!(saved_tip("ios", lang), None, "{lang:?}");
        }
    }

    #[test]
    fn the_im_list_stays_four_channels_for_the_wizard_and_doctor() {
        // The onboarding wizard and `doctor` iterate `CHANNELS`: iOS is appended by `channel list`.
        assert_eq!(CHANNELS, ["telegram", "dingding", "feishu", "slack"]);
    }
}
