//! `AskHuman channel ios <status|devices|pair|allow|deny|test-question|revoke|rename|export|import|--agent-guide>` —
//! management of the mobile channel for headless use. Pairing state lives in the daemon's gateway; the
//! commands talk to it through `ClientMsg::Ios`.

use super::cfgio;
use super::ios_guide;
use crate::config::AppConfig;
use crate::config_store::{self, ConfigPatchOp, SecretEdit};
use crate::i18n::Lang;
use crate::ios::gateway::{GatewayState, MacPeerView, PhoneView};
use crate::ios::multiplex::store::{InviteStage, JoinStage, PeerState};
use crate::ipc::{IosOp, IosResult};
use crate::onboarding::probe::{self, Outcome, ProbeTarget};
use crate::onboarding::probe_run::ASK_TIMEOUT;
use std::collections::HashSet;
use std::time::{Duration, Instant};

pub fn dispatch(args: &[String], lang: Lang) -> Result<(), String> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = &args[args.len().min(1)..];
    match sub {
        "status" => status(rest, lang),
        "devices" | "ls" => devices(rest, false, lang),
        "pair" => pair(rest, lang),
        "allow" => decide(true, lang),
        "deny" => decide(false, lang),
        "test-question" => test_question(lang),
        "revoke" => revoke(rest, false, lang),
        "rename" => rename(rest, lang),
        "export" => export(lang),
        "import" => import(rest, lang),
        "mac" | "peer" => mac_dispatch(rest, lang),
        "--agent-guide" => agent_guide(lang),
        "help" | "-h" | "--help" => {
            print_line(&help(lang));
            Ok(())
        }
        other => Err(cfgio::t(
            lang,
            &format!("unknown subcommand: {other}\n\n{}", help(lang)),
            &format!("未知子命令: {other}\n\n{}", help(lang)),
        )),
    }
}

/// Read the live gateway without starting the daemon or the channel.
pub(crate) fn fetch_state() -> Result<Option<GatewayState>, String> {
    match cfgio::block_on(crate::client::ios_op_if_running(IosOp::State))? {
        None => Ok(None),
        Some(IosResult::State { state }) => Ok(state.map(|state| *state)),
        Some(_) => Err("unexpected reply from the daemon".to_string()),
    }
}

/// Commands that resolve a device or ticket before acting can start the daemon.
fn action_state(lang: Lang) -> Result<GatewayState, String> {
    cfgio::block_on(crate::client::ensure_running()).map_err(|e| e.to_string())?;
    running_state(lang)
}

fn running_state(lang: Lang) -> Result<GatewayState, String> {
    fetch_state()?.ok_or_else(|| {
        cfgio::t(
            lang,
            "the mobile channel is not running. Check the daemon and channel settings.",
            "手机渠道未运行。请检查守护进程和渠道设置。",
        )
    })
}

// ——— status / devices ———

fn status_json_value(
    state: Option<&GatewayState>,
    host: &str,
    username: &str,
) -> serde_json::Value {
    match state {
        Some(s) => {
            let mut value = serde_json::to_value(s).unwrap_or_default();
            // The pairing code carries the broker password: never part of a status dump.
            if let Some(code) = value.pointer_mut("/pairing/code") {
                *code = serde_json::Value::String("<redacted>".into());
            }
            if let Some(obj) = value.as_object_mut().filter(|_| s.direct_port.is_none()) {
                let host = host.trim();
                let username = username.trim();
                if !host.is_empty() {
                    obj.insert("brokerHost".into(), serde_json::Value::String(host.into()));
                }
                if !username.is_empty() {
                    obj.insert(
                        "brokerUsername".into(),
                        serde_json::Value::String(username.into()),
                    );
                }
            }
            value
        }
        None => serde_json::Value::Null,
    }
}

fn status(args: &[String], lang: Lang) -> Result<(), String> {
    let json = parse_json_only_flag(args, "channel ios status [--json]", lang)?;
    let state = fetch_state()?;
    let cfg = AppConfig::load_without_secrets();
    let broker_host = cfg.channels.ios.host.trim();
    let broker_user = cfg.channels.ios.username.trim();
    if json {
        let value = status_json_value(state.as_ref(), broker_host, broker_user);
        print_line(&serde_json::to_string_pretty(&value).unwrap_or_default());
        return Ok(());
    }
    let Some(state) = state else {
        print_line(&cfgio::t(
            lang,
            "Mobile channel: not running",
            "手机渠道：未运行",
        ));
        return Ok(());
    };
    let online = state.phones.iter().filter(|p| p.online).count();
    let macs_online = state.mac_peers.iter().filter(|m| m.online).count();
    let macs_paused = state.mac_peers.iter().filter(|m| m.receive_paused).count();
    print_line(&format!(
        "{}: {} ({})",
        cfgio::t(lang, "This device", "本机"),
        state.mac_name,
        state.mac_id
    ));
    if let Some(port) = state.direct_port {
        let mut hosts = state.direct_hosts.clone();
        if let Some(host) = cfg.channels.ios.fixed_host() {
            hosts.insert(0, host);
        }
        let bonjour = crate::i18n::tr(
            lang,
            if state.bonjour {
                "cmd.iosDirectAvailable"
            } else {
                "cmd.iosDirectUnavailable"
            },
        );
        print_line(&format!(
            "{} TCP {port} · {} · Bonjour {bonjour}",
            cfgio::t(lang, "Direct", "直连"),
            hosts.join(", ")
        ));
    } else if cfg.channels.ios.mode.is_direct() {
        print_line(&cfgio::t(lang, "Direct listener offline", "直连监听未启动"));
    } else {
        let broker_detail = match (broker_host.is_empty(), broker_user.is_empty()) {
            (false, false) => format!(" · {broker_host} / {broker_user}"),
            (false, true) => format!(" · {broker_host}"),
            _ => String::new(),
        };
        print_line(&format!(
            "{}: {}",
            cfgio::t(lang, "Broker", "Broker"),
            if state.connected {
                cfgio::t(
                    lang,
                    &format!(
                        "connected via {}{broker_detail}",
                        state.via.as_deref().unwrap_or("?")
                    ),
                    &format!(
                        "已连接（{}{broker_detail}）",
                        state.via.as_deref().unwrap_or("?")
                    ),
                )
            } else {
                cfgio::t(
                    lang,
                    &format!("disconnected{broker_detail}"),
                    &format!("未连接{broker_detail}"),
                )
            }
        ));
    }
    if let Some(error) = &state.last_error {
        eprintln!("{}: {error}", cfgio::t(lang, "Gateway error", "网关错误"));
    }
    if state
        .phones
        .iter()
        .any(|p| p.key_backend.as_deref() == Some("file"))
    {
        eprintln!(
            "{}",
            cfgio::t(
                lang,
                "Some phone pairing keys are stored in a plaintext file. Check that the system keyring is available and unlocked.",
                "部分手机配对密钥保存在明文文件中。请检查系统密钥环是否可用且已解锁。",
            )
        );
    }
    print_line(&cfgio::t(
        lang,
        &format!(
            "Paired phones: {} ({online} online), Linked devices: {} ({macs_online} online, {macs_paused} paused), pending requests: {}",
            state.phones.len(),
            state.mac_peers.len(),
            state.pending_requests
        ),
        &format!(
            "已配对的手机：{} 台（{online} 台在线），关联设备：{} 台（{macs_online} 台在线，{macs_paused} 台暂停弹窗），待回答请求：{}",
            state.phones.len(),
            state.mac_peers.len(),
            state.pending_requests
        ),
    ));
    let pending_invites = state
        .mac_invites
        .iter()
        .filter(|i| i.stage.pending())
        .count();
    let pending_approvals: usize = state
        .mac_invites
        .iter()
        .filter(|i| i.stage == InviteStage::Requested)
        .map(|i| i.claims.len())
        .sum();
    if pending_invites > 0 || pending_approvals > 0 {
        print_line(&cfgio::t(
            lang,
            &format!(
                "Device invitations: {pending_invites} active ({pending_approvals} awaiting approval)"
            ),
            &format!("设备邀请：{pending_invites} 个有效（{pending_approvals} 个待批准）"),
        ));
    }
    if let Some(idle) = state.mac_idle_secs {
        print_line(&cfgio::t(
            lang,
            &format!(
                "This device has been idle for {}",
                idle_text(idle, Lang::En)
            ),
            &format!("本机已空闲 {}", idle_text(idle, Lang::Zh)),
        ));
    }
    if let Some(pairing) = &state.pairing {
        print_line(&cfgio::t(
            lang,
            &format!("Pairing in progress: {}", pairing.stage),
            &format!("配对进行中：{}", pairing.stage),
        ));
    }
    Ok(())
}

/// `45 s` / `12 min` (or the Chinese forms): the idle time shown by `status`.
fn idle_text(secs: u64, lang: Lang) -> String {
    let (value, unit_en, unit_zh) = if secs < 60 {
        (secs, "s", "秒")
    } else {
        (secs / 60, "min", "分钟")
    };
    match lang {
        Lang::En => format!("{value} {unit_en}"),
        Lang::Zh => format!("{value} {unit_zh}"),
    }
}

fn devices(args: &[String], peers_only: bool, lang: Lang) -> Result<(), String> {
    let json = if peers_only {
        parse_json_only_flag(args, "channel mobile peer list [--json]", lang)?
    } else {
        args.iter().any(|a| a == "--json")
    };
    let state = running_state(lang)?;
    let phones: &[PhoneView] = if peers_only { &[] } else { &state.phones };
    let peers = &state.mac_peers;
    if json {
        print_line(
            &serde_json::to_string_pretty(&device_entries(phones, peers))
                .map_err(|e| e.to_string())?,
        );
    } else if phones.is_empty() && peers.is_empty() {
        print_line(&if peers_only {
            cfgio::t(lang, "No linked devices.", "暂无关联设备。")
        } else {
            cfgio::t(
                lang,
                "No paired devices. Run 'channel ios pair' to pair a phone or 'channel mobile peer invite' to link another device.",
                "还没有配对的设备。运行 'channel ios pair' 配对手机或 'channel mobile peer invite' 关联另一台设备。",
            )
        });
    } else {
        for line in format_devices_table(phones, peers, lang) {
            print_line(&line);
        }
    }
    Ok(())
}

fn device_entries(phones: &[PhoneView], peers: &[MacPeerView]) -> Vec<serde_json::Value> {
    let mut entries = Vec::with_capacity(phones.len() + peers.len());
    for phone in phones {
        let mut entry = serde_json::json!(phone);
        entry["type"] = "phone".into();
        entries.push(entry);
    }
    for peer in peers {
        let mut entry = serde_json::json!(peer);
        entry["type"] = "mac".into();
        entries.push(entry);
    }
    entries
}

fn format_devices_table(phones: &[PhoneView], peers: &[MacPeerView], lang: Lang) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(cfgio::t(
        lang,
        "id        type     name                     state          online  last seen",
        "id        类型     名称                     状态           在线    最近在线",
    ));
    let type_width = match lang {
        Lang::En => 8,
        Lang::Zh => 6,
    };
    for phone in phones {
        lines.push(format!(
            "{:<9} {:<type_width$} {:<24} {:<14} {:<7} {}",
            short_id(&phone.phone_id),
            cfgio::t(lang, "Phone", "手机"),
            display_name(phone),
            phone.state,
            if phone.online { "yes" } else { "no" },
            format_time(phone.last_seen_at)
        ));
    }
    for mac in peers {
        let peer_state = match (mac.state, mac.receive_paused) {
            (PeerState::Active, true) => "paused",
            (PeerState::Active, false) => "active",
            (PeerState::PendingConfirm, _) => "pendingConfirm",
        };
        lines.push(format!(
            "{:<9} {:<type_width$} {:<24} {:<14} {:<7} {}",
            short_id(&mac.host_id),
            cfgio::t(lang, "Device", "设备"),
            mac_display_name(mac),
            peer_state,
            if mac.online { "yes" } else { "no" },
            format_time(mac.last_seen_at_ms)
        ));
    }
    lines
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn display_name(phone: &PhoneView) -> String {
    phone
        .alias_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| phone.name.clone())
}

pub(crate) fn mac_display_name(mac: &MacPeerView) -> String {
    mac.alias
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| mac.name.clone())
}

#[derive(Debug, Clone)]
enum ResolvedDevice {
    Phone(PhoneView),
    Mac(MacPeerView),
}

impl ResolvedDevice {
    fn label(&self) -> String {
        match self {
            Self::Phone(p) => display_name(p),
            Self::Mac(m) => mac_display_name(m),
        }
    }
}

/// Finds a linked computer by full host id, prefix or display name.
fn resolve_mac(state: &GatewayState, query: &str, lang: Lang) -> Result<MacPeerView, String> {
    let query = query.trim();
    let by_id: Vec<&MacPeerView> = state
        .mac_peers
        .iter()
        .filter(|m| m.host_id == query || (query.len() >= 4 && m.host_id.starts_with(query)))
        .collect();
    let candidates: Vec<&MacPeerView> = if by_id.is_empty() {
        state
            .mac_peers
            .iter()
            .filter(|m| {
                mac_display_name(m).eq_ignore_ascii_case(query)
                    || m.name.eq_ignore_ascii_case(query)
            })
            .collect()
    } else {
        by_id
    };
    match candidates.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(cfgio::t(
            lang,
            &format!("no such device: {query} (see 'channel ios devices')"),
            &format!("没有这台设备：{query}（见 'channel ios devices'）"),
        )),
        _ => Err(cfgio::t(
            lang,
            &format!("more than one device matches: {query}; use its id"),
            &format!("多台设备匹配：{query}；请改用 id"),
        )),
    }
}

/// Finds a phone or computer by full id, id prefix or name (alias first).
fn resolve_device(state: &GatewayState, query: &str, lang: Lang) -> Result<ResolvedDevice, String> {
    let query = query.trim();
    let mut by_id: Vec<ResolvedDevice> = state
        .phones
        .iter()
        .filter(|p| p.phone_id == query || (query.len() >= 4 && p.phone_id.starts_with(query)))
        .cloned()
        .map(ResolvedDevice::Phone)
        .collect();
    by_id.extend(
        state
            .mac_peers
            .iter()
            .filter(|m| m.host_id == query || (query.len() >= 4 && m.host_id.starts_with(query)))
            .cloned()
            .map(ResolvedDevice::Mac),
    );
    let candidates: Vec<ResolvedDevice> = if !by_id.is_empty() {
        by_id
    } else {
        let mut by_name: Vec<ResolvedDevice> = state
            .phones
            .iter()
            .filter(|p| {
                display_name(p).eq_ignore_ascii_case(query) || p.name.eq_ignore_ascii_case(query)
            })
            .cloned()
            .map(ResolvedDevice::Phone)
            .collect();
        by_name.extend(
            state
                .mac_peers
                .iter()
                .filter(|m| {
                    mac_display_name(m).eq_ignore_ascii_case(query)
                        || m.name.eq_ignore_ascii_case(query)
                })
                .cloned()
                .map(ResolvedDevice::Mac),
        );
        by_name
    };
    match candidates.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(cfgio::t(
            lang,
            &format!("no such device: {query} (see 'channel ios devices')"),
            &format!("没有这台设备：{query}（见 'channel ios devices'）"),
        )),
        _ => Err(cfgio::t(
            lang,
            &format!("more than one device matches: {query}; use its id"),
            &format!("多台设备匹配：{query}；请改用 id"),
        )),
    }
}

fn format_time(ms: i64) -> String {
    use chrono::TimeZone;
    if ms <= 0 {
        return "-".to_string();
    }
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".to_string())
}

/// Finds a phone device by full id, id prefix or name (alias first).
#[cfg(test)]
fn resolve_phone(state: &GatewayState, query: &str, lang: Lang) -> Result<PhoneView, String> {
    let query = query.trim();
    let by_id: Vec<&PhoneView> = state
        .phones
        .iter()
        .filter(|p| p.phone_id == query || (query.len() >= 4 && p.phone_id.starts_with(query)))
        .collect();
    let candidates: Vec<&PhoneView> = if by_id.is_empty() {
        state
            .phones
            .iter()
            .filter(|p| {
                display_name(p).eq_ignore_ascii_case(query) || p.name.eq_ignore_ascii_case(query)
            })
            .collect()
    } else {
        by_id
    };
    match candidates.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(cfgio::t(
            lang,
            &format!("no such device: {query} (see 'channel ios devices')"),
            &format!("没有这台设备：{query}（见 'channel ios devices'）"),
        )),
        _ => Err(cfgio::t(
            lang,
            &format!("more than one device matches: {query}; use its id"),
            &format!("多台设备匹配：{query}；请改用 id"),
        )),
    }
}

fn revoke(args: &[String], peers_only: bool, lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let device = if peers_only {
        let &[query] = mac_id_args(args, false, lang)?.0.as_slice() else {
            return Err(cfgio::t(
                lang,
                "usage: channel mobile peer revoke <name-or-id>",
                "用法: channel mobile peer revoke <名称或id>",
            ));
        };
        ResolvedDevice::Mac(resolve_mac(&action_state(lang)?, query, lang)?)
    } else {
        let query = args.first().ok_or_else(|| {
            cfgio::t(
                lang,
                "usage: channel ios revoke <device>",
                "用法: channel ios revoke <设备>",
            )
        })?;
        resolve_device(&action_state(lang)?, query, lang)?
    };
    match &device {
        ResolvedDevice::Phone(phone) => {
            cfgio::block_on(crate::client::ios_op(IosOp::Revoke {
                phone_id: phone.phone_id.clone(),
            }))?;
        }
        ResolvedDevice::Mac(mac) => {
            cfgio::block_on(crate::client::ios_op(IosOp::MacRevoke {
                host_id: mac.host_id.clone(),
            }))?;
        }
    }
    print_line(&cfgio::t(
        lang,
        &format!("revoked {}", device.label()),
        &format!("已撤销 {}", device.label()),
    ));
    Ok(())
}

fn rename(args: &[String], lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let (Some(query), Some(name)) = (args.first(), args.get(1)) else {
        return Err(cfgio::t(
            lang,
            "usage: channel ios rename <device> <new name>",
            "用法: channel ios rename <设备> <新名称>",
        ));
    };
    let state = action_state(lang)?;
    match resolve_device(&state, query, lang)? {
        ResolvedDevice::Phone(phone) => {
            cfgio::block_on(crate::client::ios_op(IosOp::Rename {
                phone_id: phone.phone_id,
                name: name.clone(),
            }))?;
        }
        ResolvedDevice::Mac(mac) => {
            cfgio::block_on(crate::client::ios_op(IosOp::MacRename {
                host_id: mac.host_id.clone(),
                alias: name.clone(),
            }))?;
        }
    }
    print_line(&cfgio::t(lang, "renamed", "已重命名"));
    Ok(())
}

// ——— Mac Multiplex pairing & peer management ———

fn parse_json_only_flag(args: &[String], usage: &str, lang: Lang) -> Result<bool, String> {
    let mut json = false;
    for arg in args {
        if arg == "--json" {
            json = true;
        } else {
            return Err(cfgio::t(
                lang,
                &format!("unknown argument: {arg}\nusage: {usage}"),
                &format!("未知参数: {arg}\n用法: {usage}"),
            ));
        }
    }
    Ok(json)
}

/// A base64url id can start with a dash. Reserve long options until the delimiter.
fn mac_id_args(args: &[String], approve: bool, lang: Lang) -> Result<(Vec<&String>, bool), String> {
    let mut positional = Vec::new();
    let mut options = true;
    let mut deny = false;
    for arg in args {
        if !options {
            positional.push(arg);
        } else if arg == "--" {
            options = false;
        } else if approve && arg == "--deny" {
            deny = true;
        } else if positional.is_empty()
            && arg.starts_with('-')
            && (arg.starts_with("--")
                || arg.len() < 4
                || !arg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return Err(cfgio::t(
                lang,
                &format!("unknown option: {arg}\nUse -- before a literal id, e.g. -- {arg}"),
                &format!("未知选项: {arg}\n如需按原样传入 id，请在前面加 --，例如 -- {arg}"),
            ));
        } else {
            positional.push(arg);
        }
    }
    Ok((positional, deny))
}

fn parse_mac_approve_args(
    args: &[String],
    deny_command: bool,
    lang: Lang,
) -> Result<(String, bool), String> {
    let (positional, deny) = mac_id_args(args, !deny_command, lang)?;
    let [query] = positional.as_slice() else {
        return Err(cfgio::t(
            lang,
            "usage: channel mobile peer approve|deny [--] <id>  (use the claim or ticket id from 'channel mobile peer status')",
            "用法: channel mobile peer approve|deny [--] <id>（请提供 'channel mobile peer status' 中的 claim id 或票据 id）",
        ));
    };
    let query = query.trim();
    if query.is_empty() {
        return Err(cfgio::t(
            lang,
            "missing claim or ticket id",
            "缺少 claim id 或票据 id",
        ));
    }
    Ok((query.to_string(), deny_command || deny))
}

fn mac_dispatch(args: &[String], lang: Lang) -> Result<(), String> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = &args[args.len().min(1)..];
    if matches!(
        sub,
        "invite"
            | "invite-cancel"
            | "join"
            | "join-cancel"
            | "approve"
            | "deny"
            | "cancel"
            | "list"
            | "revoke"
            | "pause"
            | "resume"
            | "rename"
            | "status"
            | "pending"
    ) && super::help::has_help_flag(rest)
    {
        print_line(&mac_help(lang));
        return Ok(());
    }
    match sub {
        "invite" => mac_invite(rest, lang),
        "join" => mac_join(rest, lang),
        "cancel" | "invite-cancel" | "join-cancel" => mac_cancel(sub, rest, lang),
        "approve" | "deny" => mac_approve(rest, sub == "deny", lang),
        "list" => devices(rest, true, lang),
        "revoke" => revoke(rest, true, lang),
        "pause" => mac_set_paused(rest, true, lang),
        "resume" => mac_set_paused(rest, false, lang),
        "rename" => mac_rename(rest, lang),
        "status" | "pending" => mac_status(rest, lang),
        "help" | "-h" | "--help" => {
            print_line(&mac_help(lang));
            Ok(())
        }
        other => Err(cfgio::t(
            lang,
            &format!("unknown peer subcommand: {other}\n\n{}", mac_help(lang)),
            &format!("未知 peer 子命令: {other}\n\n{}", mac_help(lang)),
        )),
    }
}

fn mac_invite(args: &[String], lang: Lang) -> Result<(), String> {
    let json = parse_json_only_flag(args, "channel mobile peer invite [--json]", lang)?;
    crate::development::routing::require_config_writes()?;
    match cfgio::block_on(crate::client::ios_op(IosOp::MacInvite))? {
        IosResult::MacInvitation {
            ticket_id,
            code,
            expires_at_ms,
        } => {
            if json {
                write_code(
                    &serde_json::to_string_pretty(&serde_json::json!({
                        "ticketId": ticket_id,
                        "code": code,
                        "expiresAtMs": expires_at_ms,
                    }))
                    .map_err(|error| error.to_string())?,
                )
            } else {
                eprintln!(
                    "{}",
                    cfgio::t(
                        lang,
                        &format!(
                            "Invitation created (ticket {}, valid until {}). Paste this code on the other device (stdin via 'channel mobile peer join -'):",
                            short_id(&ticket_id),
                            format_time(expires_at_ms)
                        ),
                        &format!(
                            "已生成设备邀请码（票据 {}，有效期至 {}）。请在另一台设备上通过 'channel mobile peer join -'（stdin）粘贴：",
                            short_id(&ticket_id),
                            format_time(expires_at_ms)
                        ),
                    )
                );
                // The invite code carries a one-time pairing secret: stdout only, never logged.
                write_code(&code)
            }
        }
        _ => Err("unexpected reply from the daemon".into()),
    }
}

fn mac_cancel(action: &str, args: &[String], lang: Lang) -> Result<(), String> {
    let &[query] = mac_id_args(args, false, lang)?.0.as_slice() else {
        return Err(cfgio::t(
            lang,
            &format!("usage: channel mobile peer {action} <ticket-id>"),
            &format!("用法: channel mobile peer {action} <票据id>"),
        ));
    };
    crate::development::routing::require_config_writes()?;
    let op = resolve_cancel(&action_state(lang)?, action, query, lang)?;
    let invite = matches!(op, IosOp::MacInviteCancel { .. });
    cfgio::block_on(crate::client::ios_op(op))?;
    print_line(&if invite {
        cfgio::t(lang, "invite cancelled", "邀请已取消")
    } else {
        cfgio::t(lang, "join cancelled", "加入请求已取消")
    });
    Ok(())
}

fn resolve_cancel(
    state: &GatewayState,
    action: &str,
    query: &str,
    lang: Lang,
) -> Result<IosOp, String> {
    let invites = state
        .mac_invites
        .iter()
        .map(|i| ("invite-cancel", i.ticket_id.as_str()));
    let joins = state
        .mac_joins
        .iter()
        .map(|j| ("join-cancel", j.ticket_id.as_str()));
    let mut matches = invites.chain(joins).filter(|(kind, id)| {
        (action == "cancel" || action == *kind)
            && (*id == query || (query.len() >= 4 && id.starts_with(query)))
    });
    let (kind, id) = match (matches.next(), matches.next()) {
        (Some(ticket), None) => ticket,
        (None, _) if action != "cancel" => (action, query),
        (None, _) => {
            return Err(cfgio::t(
                lang,
                &format!("no matching invitation or join request: {query}"),
                &format!("没有匹配的邀请或加入请求：{query}"),
            ))
        }
        _ => {
            return Err(cfgio::t(
                lang,
                &format!("more than one ticket matches: {query}"),
                &format!("多个票据匹配：{query}"),
            ))
        }
    };
    let ticket_id = id.to_string();
    Ok(if kind == "invite-cancel" {
        IosOp::MacInviteCancel { ticket_id }
    } else {
        IosOp::MacJoinCancel { ticket_id }
    })
}

fn mac_join(args: &[String], lang: Lang) -> Result<(), String> {
    match args {
        [flag] if flag == "-" => {}
        [] if !cfgio::stdin_is_tty() => {}
        _ => {
            return Err(cfgio::t(
                lang,
                "usage: channel mobile peer join -  (pass the ahmac1. invite code on stdin so it never enters shell history)",
                "用法: channel mobile peer join -（请经 stdin 传入 ahmac1. 邀请码，避免进入命令行历史）",
            ));
        }
    }
    crate::development::routing::require_config_writes()?;
    let code = if cfgio::stdin_is_tty() {
        cfgio::read_secret(
            &cfgio::SecretSource::Prompt(cfgio::t(
                lang,
                "Paste invite code (ahmac1.…)",
                "粘贴邀请码（ahmac1.…）",
            )),
            lang,
        )?
    } else {
        cfgio::read_secret(&cfgio::SecretSource::Stdin, lang)?
    };
    match cfgio::block_on(crate::client::ios_op(IosOp::MacJoin { code }))? {
        IosResult::MacJoinState { join } => {
            print_line(&cfgio::t(
                lang,
                &format!(
                    "Join request sent to \"{}\" (ticket {}). Confirm check code: {}",
                    join.inviter_name,
                    short_id(&join.ticket_id),
                    format_sas(&join.sas)
                ),
                &format!(
                    "已向「{}」发起加入请求（票据 {}）。请核对安全码：{}",
                    join.inviter_name,
                    short_id(&join.ticket_id),
                    format_sas(&join.sas)
                ),
            ));
            Ok(())
        }
        _ => Err("unexpected reply from the daemon".into()),
    }
}

fn resolve_mac_claim(
    state: &GatewayState,
    query: Option<&str>,
    lang: Lang,
) -> Result<(String, String, String), String> {
    let mut all: Vec<(String, String, String, String)> = Vec::new();
    for inv in &state.mac_invites {
        if inv.stage != InviteStage::Requested {
            continue;
        }
        for (claim_id, claim) in &inv.claims {
            all.push((
                inv.ticket_id.clone(),
                claim_id.clone(),
                claim.name.clone(),
                claim.mac_id.clone(),
            ));
        }
    }
    let matched: Vec<_> = match query.map(str::trim).filter(|q| !q.is_empty()) {
        None => all,
        Some(q) => all
            .into_iter()
            .filter(|(ticket_id, claim_id, name, mac_id)| {
                claim_id == q
                    || ticket_id == q
                    || mac_id == q
                    || (q.len() >= 4
                        && (claim_id.starts_with(q)
                            || ticket_id.starts_with(q)
                            || mac_id.starts_with(q)))
                    || name.eq_ignore_ascii_case(q)
            })
            .collect(),
    };
    match matched.as_slice() {
        [(ticket_id, claim_id, name, _)] => Ok((ticket_id.clone(), claim_id.clone(), name.clone())),
        [] => Err(cfgio::t(
            lang,
            "no matching device link request awaiting approval (see 'channel mobile peer status')",
            "没有匹配的待批准的设备关联请求（见 'channel mobile peer status'）",
        )),
        _ => Err(cfgio::t(
            lang,
            "more than one device link request matches; specify its claim or ticket id",
            "有多个待批准的设备关联请求，请指定 claim id 或票据 id",
        )),
    }
}

fn mac_approve(args: &[String], deny_command: bool, lang: Lang) -> Result<(), String> {
    let (query, deny) = parse_mac_approve_args(args, deny_command, lang)?;
    crate::development::routing::require_config_writes()?;
    let state = action_state(lang)?;
    let (ticket_id, claim_id, name) = resolve_mac_claim(&state, Some(&query), lang)?;
    cfgio::block_on(crate::client::ios_op(IosOp::MacDecision {
        ticket_id,
        claim_id,
        allow: !deny,
    }))?;
    print_line(&if deny {
        cfgio::t(lang, &format!("denied {name}"), &format!("已拒绝 {name}"))
    } else {
        cfgio::t(lang, &format!("approved {name}"), &format!("已批准 {name}"))
    });
    Ok(())
}

fn mac_set_paused(args: &[String], paused: bool, lang: Lang) -> Result<(), String> {
    let &[query] = mac_id_args(args, false, lang)?.0.as_slice() else {
        return Err(cfgio::t(
            lang,
            if paused {
                "usage: channel mobile peer pause <name-or-id>"
            } else {
                "usage: channel mobile peer resume <name-or-id>"
            },
            if paused {
                "用法: channel mobile peer pause <名称或id>"
            } else {
                "用法: channel mobile peer resume <名称或id>"
            },
        ));
    };
    crate::development::routing::require_config_writes()?;
    let state = action_state(lang)?;
    let mac = resolve_mac(&state, query, lang)?;
    cfgio::block_on(crate::client::ios_op(IosOp::MacSetReceivePaused {
        host_id: mac.host_id.clone(),
        paused,
    }))?;
    print_line(&if paused {
        cfgio::t(
            lang,
            &format!("paused desktop popups from {}", mac_display_name(&mac)),
            &format!("已暂停接收来自 {} 的桌面弹窗", mac_display_name(&mac)),
        )
    } else {
        cfgio::t(
            lang,
            &format!("resumed desktop popups from {}", mac_display_name(&mac)),
            &format!("已恢复接收来自 {} 的桌面弹窗", mac_display_name(&mac)),
        )
    });
    Ok(())
}

fn mac_rename(args: &[String], lang: Lang) -> Result<(), String> {
    let &[query, alias] = mac_id_args(args, false, lang)?.0.as_slice() else {
        return Err(cfgio::t(
            lang,
            "usage: channel mobile peer rename <name-or-id> <alias>",
            "用法: channel mobile peer rename <名称或id> <别名>",
        ));
    };
    crate::development::routing::require_config_writes()?;
    let state = action_state(lang)?;
    let mac = resolve_mac(&state, query, lang)?;
    cfgio::block_on(crate::client::ios_op(IosOp::MacRename {
        host_id: mac.host_id.clone(),
        alias: alias.clone(),
    }))?;
    print_line(&cfgio::t(lang, "renamed", "已重命名"));
    Ok(())
}

fn mac_status(args: &[String], lang: Lang) -> Result<(), String> {
    let json = parse_json_only_flag(args, "channel mobile peer status [--json]", lang)?;
    let state = running_state(lang)?;
    if json {
        print_line(
            &serde_json::to_string_pretty(&serde_json::json!({
                "peers": state.mac_peers,
                "invites": state.mac_invites,
                "joins": state.mac_joins,
            }))
            .unwrap_or_default(),
        );
        return Ok(());
    }
    let active_invites: Vec<_> = state
        .mac_invites
        .iter()
        .filter(|i| i.stage.pending())
        .collect();
    let active_joins: Vec<_> = state
        .mac_joins
        .iter()
        .filter(|j| {
            j.stage.pending() || matches!(j.stage, JoinStage::Rejected | JoinStage::Expired)
        })
        .collect();
    if active_invites.is_empty() && active_joins.is_empty() && state.mac_peers.is_empty() {
        print_line(&cfgio::t(
            lang,
            "No linked devices or active invitations.",
            "暂无关联设备或进行中的邀请。",
        ));
        return Ok(());
    }
    if !state.mac_peers.is_empty() {
        for line in format_devices_table(&[], &state.mac_peers, lang) {
            print_line(&line);
        }
    }
    for inv in active_invites {
        print_line(&format!(
            "invite {}  stage={:?}  expires={}",
            short_id(&inv.ticket_id),
            inv.stage,
            format_time(inv.expires_at_ms)
        ));
        for (claim_id, claim) in &inv.claims {
            print_line(&format!(
                "  claim {}  from=\"{}\"  sas={}",
                short_id(claim_id),
                claim.name,
                format_sas(&claim.sas)
            ));
        }
    }
    for join in active_joins {
        print_line(&format!(
            "join {}  to=\"{}\"  stage={:?}  sas={}",
            short_id(&join.ticket_id),
            join.inviter_name,
            join.stage,
            format_sas(&join.sas)
        ));
    }
    Ok(())
}

fn format_sas(sas: &str) -> String {
    if sas.len() == 6 {
        format!("{} {}", &sas[..3], &sas[3..])
    } else {
        sas.to_string()
    }
}

fn mac_help(lang: Lang) -> String {
    cfgio::t(
        lang,
        "AskHuman channel mobile peer — Linked devices
The aliases 'ios' for 'mobile' and 'mac' for 'peer' also work in any combination.
Linking devices requires Broker mode on both devices.

  channel mobile peer invite [--json]       Create a one-time invitation valid for 24 hours
  channel mobile peer join -                Read the ahmac1. invitation from stdin
  channel mobile peer approve <id> [--deny] Approve or deny a join request after checking the code
  channel mobile peer deny <id>             Deny a join request
  channel mobile peer cancel <ticket>       Cancel an invitation or an outgoing join request
  channel mobile peer invite-cancel <ticket> Cancel an invitation
  channel mobile peer join-cancel <ticket>   Cancel an outgoing join request
  channel mobile peer list [--json]          List linked devices
  channel mobile peer status [--json]        Show linked devices, invitations and join requests
  channel mobile peer pause <name-or-id>     Pause desktop popups from a device
  channel mobile peer resume <name-or-id>    Resume desktop popups from a device
  channel mobile peer rename <name> <alias>  Set a local alias for a linked device
  channel mobile peer revoke <name-or-id>    Unlink a device
  Put -- before IDs starting with --, e.g. channel mobile peer deny -- --abc123",
        "AskHuman channel mobile peer —— 关联设备
mobile 和 peer 可分别替换为 ios 和 mac，任意组合均可。
关联设备要求两台设备都使用 Broker 模式。

  channel mobile peer invite [--json]        生成 24 小时内有效的一次性邀请码
  channel mobile peer join -                 经 stdin 读入 ahmac1. 邀请码
  channel mobile peer approve <id> [--deny]  核对安全码后批准或拒绝加入请求
  channel mobile peer deny <id>              拒绝加入请求
  channel mobile peer cancel <票据>          取消邀请或已发出的加入请求
  channel mobile peer invite-cancel <票据>   取消邀请
  channel mobile peer join-cancel <票据>     取消已发出的加入请求
  channel mobile peer list [--json]          列出关联设备
  channel mobile peer status [--json]        查看关联设备、邀请和加入请求
  channel mobile peer pause <名称或id>       暂停接收某台设备的桌面弹窗
  channel mobile peer resume <名称或id>      恢复接收某台设备的桌面弹窗
  channel mobile peer rename <名称> <别名>   为关联设备设置本地别名
  channel mobile peer revoke <名称或id>      解除设备关联
  以 -- 开头的 id 前请加 --，例如 channel mobile peer deny -- --abc123",
    )
}

// ——— pairing ———

fn start_pairing() -> Result<(String, String, i64), String> {
    match cfgio::block_on(crate::client::ios_op(IosOp::PairStart))? {
        IosResult::Pairing {
            ticket_id,
            code,
            expires_at_ms,
        } => Ok((ticket_id, code, expires_at_ms)),
        _ => Err("unexpected reply from the daemon".to_string()),
    }
}

/// What `channel ios pair` was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PairOptions {
    /// Print the code and return instead of waiting for the phone. An Agent pipes the code to the
    /// clipboard, then reads the check code from `status --json` once the phone has knocked.
    no_wait: bool,
}

fn pair_options(args: &[String], lang: Lang) -> Result<PairOptions, String> {
    let mut options = PairOptions { no_wait: false };
    for arg in args {
        match arg.as_str() {
            "--no-wait" => options.no_wait = true,
            other => {
                return Err(cfgio::t(
                    lang,
                    &format!("unknown option: {other}"),
                    &format!("未知选项: {other}"),
                ))
            }
        }
    }
    Ok(options)
}

fn completed_phone_name(
    state: &GatewayState,
    ticket_id: &str,
    known: &HashSet<String>,
) -> Option<String> {
    if let Some(completed) = state.last_paired_ticket.as_deref() {
        return (completed == ticket_id).then(|| {
            state
                .last_paired_phone_name
                .clone()
                .unwrap_or_else(|| "iPhone".into())
        });
    }
    // Older daemons report only the device list.
    state
        .phones
        .iter()
        .find(|p| p.state == "active" && !known.contains(&p.phone_id))
        .map(display_name)
}

fn pair(args: &[String], lang: Lang) -> Result<(), String> {
    let options = pair_options(args, lang)?;
    crate::development::routing::require_config_writes()?;
    let (ticket_id, code, expires_at_ms) = start_pairing()?;
    let remaining = ((expires_at_ms - chrono::Utc::now().timestamp_millis()) / 1000).max(0);
    if options.no_wait {
        // The code alone goes to stdout, so `| pbcopy` keeps it out of an Agent's output. The QR
        // code is the same secret in another form and stays out too; the ticket lives in the
        // daemon, so it stays valid after this process returns.
        eprintln!(
            "{}",
            cfgio::t(
                lang,
                &format!("Pairing code valid for {remaining} s (on stdout). When the phone asks, 'channel ios status --json' shows pairing.sas; then run 'channel ios allow' or 'channel ios deny'."),
                &format!("配对码 {remaining} 秒内有效（在 stdout）。手机发起配对后，'channel ios status --json' 里的 pairing.sas 是确认码；再运行 'channel ios allow' 或 'channel ios deny'。"),
            )
        );
        return write_code(&code);
    }
    let known: HashSet<String> = running_state(lang)?
        .phones
        .iter()
        .map(|p| p.phone_id.clone())
        .collect();
    if let Ok(qr) = crate::ios::qr::text(&code) {
        eprintln!("{qr}");
    }
    eprintln!(
        "{}",
        cfgio::t(
            lang,
            &format!("Scan the code with the AskHuman app (valid for {remaining} s), or paste this pairing code into the app:"),
            &format!("用 AskHuman App 扫描二维码（{remaining} 秒内有效），或把下面的配对码粘贴到 App 中："),
        )
    );
    // The code carries the broker password: stdout only, never to a log.
    write_code(&code)?;

    let interactive = cfgio::stdin_is_tty();
    let hard_deadline = Instant::now() + Duration::from_secs(remaining as u64 + 150);
    let mut asked = false;
    loop {
        std::thread::sleep(Duration::from_millis(800));
        let state = running_state(lang)?;
        match state.pairing.as_ref().filter(|p| p.ticket_id == ticket_id) {
            Some(pairing) if pairing.stage == "pending" && !asked => {
                asked = true;
                eprintln!(
                    "{}",
                    cfgio::t(
                        lang,
                        &format!(
                            "\n\"{}\" wants to pair. Confirm that the app shows this code: {}",
                            pairing.phone_name.as_deref().unwrap_or("Phone"),
                            pairing.sas.as_deref().unwrap_or("?")
                        ),
                        &format!(
                            "\n「{}」请求配对。请确认 App 上显示的确认码一致：{}",
                            pairing.phone_name.as_deref().unwrap_or("手机"),
                            pairing.sas.as_deref().unwrap_or("?")
                        ),
                    )
                );
                if !interactive {
                    eprintln!(
                        "{}",
                        cfgio::t(
                            lang,
                            "Not a terminal: finish with 'channel ios allow' or 'channel ios deny'.",
                            "当前不是终端：请用 'channel ios allow' 或 'channel ios deny' 完成。",
                        )
                    );
                    return Ok(());
                }
                let answer = cfgio::prompt_line(
                    &cfgio::t(lang, "Allow this device? [y/N]", "允许这台设备？[y/N]"),
                    "",
                )?;
                let allow = matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
                cfgio::block_on(crate::client::ios_op(IosOp::PairDecision {
                    ticket_id: ticket_id.clone(),
                    allow,
                }))?;
                if !allow {
                    print_line(&cfgio::t(lang, "denied", "已拒绝"));
                    return Ok(());
                }
            }
            Some(pairing) if pairing.stage == "waiting" => {
                if chrono::Utc::now().timestamp_millis() > expires_at_ms {
                    return Err(cfgio::t(lang, "the pairing code expired", "配对码已过期"));
                }
            }
            Some(_) => {}
            None => {
                return match completed_phone_name(&state, &ticket_id, &known) {
                    Some(name) => {
                        print_line(&cfgio::t(
                            lang,
                            &format!("paired: {name}"),
                            &format!("配对成功：{name}"),
                        ));
                        Ok(())
                    }
                    None => Err(cfgio::t(
                        lang,
                        "pairing ended without a new device (expired, denied or cancelled)",
                        "配对结束，没有新增设备（已过期、被拒绝或被取消）",
                    )),
                };
            }
        }
        if Instant::now() > hard_deadline {
            return Err(cfgio::t(lang, "pairing timed out", "配对超时"));
        }
    }
}

fn decide(allow: bool, lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let state = action_state(lang)?;
    let Some(pairing) = state.pairing.filter(|p| p.stage == "pending") else {
        return Err(cfgio::t(
            lang,
            "no pairing request is waiting for a decision",
            "没有等待确认的配对请求",
        ));
    };
    cfgio::block_on(crate::client::ios_op(IosOp::PairDecision {
        ticket_id: pairing.ticket_id,
        allow,
    }))?;
    print_line(&if allow {
        cfgio::t(lang, "allowed", "已允许")
    } else {
        cfgio::t(lang, "denied", "已拒绝")
    });
    Ok(())
}

// ——— test question ———

/// The settings card's test question, sent from the command line: one question that only the mobile
/// channel carries, answered on the phone (`docs/specs/ios-setup-experience.md` §9).
fn test_question(lang: Lang) -> Result<(), String> {
    let state = action_state(lang)?;
    if !state.phones.iter().any(|p| p.state == "active") {
        return Err(cfgio::t(
            lang,
            "no paired phone yet: pair one first ('channel ios pair')",
            "还没有配对的手机：请先配对（'channel ios pair'）",
        ));
    }
    let seconds = ASK_TIMEOUT.as_secs();
    eprintln!(
        "{}",
        cfgio::t(
            lang,
            &format!("Test question sent to the phone; waiting up to {seconds} s for the answer…"),
            &format!("测试问题已发到手机，最多等 {seconds} 秒…"),
        )
    );
    let task = probe::build_task(
        ProbeTarget::Channel(probe::IOS),
        &uuid::Uuid::new_v4().to_string(),
        lang,
    );
    let accepted = std::sync::Mutex::new(None);
    let outcome = cfgio::block_on(async {
        match tokio::time::timeout(ASK_TIMEOUT, crate::client::internal_ask(task, &accepted)).await
        {
            Ok((stdout, exit_code)) => probe::outcome_of(exit_code, &stdout),
            // Dropping the question closes its connection and the daemon withdraws it everywhere.
            Err(_) => Outcome::Timeout,
        }
    });
    print_line(&test_question_result(outcome, lang, seconds)?);
    Ok(())
}

/// What the person running the command is told, with the same words as the card's test row.
fn test_question_result(outcome: Outcome, lang: Lang, seconds: u64) -> Result<String, String> {
    match outcome {
        Outcome::Ok => Ok(cfgio::t(
            lang,
            "Answered on the phone: the question arrived and the answer came back.",
            "已收到回答，一切正常。",
        )),
        Outcome::Timeout => Err(cfgio::t(
            lang,
            &format!("No answer within {seconds} s. Check that the phone is online and notifications are allowed."),
            &format!("{seconds} 秒内没有收到回答。请确认手机在线并已允许通知。"),
        )),
        Outcome::Cancelled => Err(cfgio::t(lang, "The test was cancelled.", "测试已取消。")),
        Outcome::Failed => Err(cfgio::t(
            lang,
            "The test question could not be sent. Check the connection with 'channel ios status'.",
            "测试问题没能发出。用 'channel ios status' 检查连接。",
        )),
    }
}

// ——— Agent guide ———

/// Prints the setup guide for an Agent (`docs/specs/ios-setup-experience.md` §7.3). It reads the
/// state without starting the daemon and without the keychain, so it carries no credential.
fn agent_guide(lang: Lang) -> Result<(), String> {
    let daemon = match cfgio::block_on(crate::client::ios_op_if_running(IosOp::State)) {
        Ok(None) => ios_guide::DaemonView::NotRunning,
        Ok(Some(IosResult::State { state })) => ios_guide::DaemonView::Running(
            state.map(|state| ios_guide::Gateway::from_state(&state)),
        ),
        Ok(Some(_)) => ios_guide::DaemonView::Unreadable("unexpected reply from the daemon".into()),
        Err(error) => ios_guide::DaemonView::Unreadable(error),
    };
    let state = ios_guide::GuideState::collect(&AppConfig::load_without_secrets(), daemon);
    print_line(ios_guide::render(&state, lang).trim_end());
    Ok(())
}

// ——— connection strings ———

fn export(lang: Lang) -> Result<(), String> {
    let cfg = AppConfig::load();
    let ios = &cfg.channels.ios;
    if ios.host.trim().is_empty() || ios.username.trim().is_empty() {
        return Err(cfgio::t(
            lang,
            "broker host and username are not configured yet",
            "尚未配置 Broker 主机和用户名",
        ));
    }
    eprintln!(
        "{}",
        cfgio::t(
            lang,
            "The connection string contains the broker password: share it only with your own devices.",
            "连接串包含 Broker 密码：只在你自己的设备之间传递。",
        )
    );
    write_code(&crate::ios::connstr::Connection::from_config(ios).encode())
}

pub(super) fn validate_broker_ports(
    ios: &crate::config::IosChannelConfig,
    lang: Lang,
) -> Result<(), String> {
    if ios.port == 0 && ios.ws_port == 0 {
        return Err(cfgio::t(
            lang,
            "at least one of --port or --ws-port must be non-zero",
            "--port 和 --ws-port 至少要有一个不为 0",
        ));
    }
    Ok(())
}

fn import(args: &[String], lang: Lang) -> Result<(), String> {
    crate::development::routing::require_config_writes()?;
    let text = match args.first().map(|s| s.as_str()) {
        Some("-") | None => {
            if args.is_empty() && cfgio::stdin_is_tty() {
                return Err(cfgio::t(
                    lang,
                    "usage: channel ios import <ahconn1.…|->  (use - to read it from stdin)",
                    "用法: channel ios import <ahconn1.…|->（用 - 从 stdin 读取）",
                ));
            }
            cfgio::read_secret(&cfgio::SecretSource::Stdin, lang)?
        }
        Some(text) => text.to_string(),
    };
    let (ops, password) = connection_edits(&text)?;
    config_store::preflight_ops(&ops, false, |_, after| {
        validate_broker_ports(&after.channels.ios, lang)
    })?;
    let outcome = config_store::edit_raw(&ops, &[password], false, |_, after| {
        validate_broker_ports(&after.channels.ios, lang)
    })?;
    print_line(&if outcome.after.channels.ios.enabled {
        cfgio::t(lang, "Broker settings imported.", "已导入 Broker 设置。")
    } else {
        cfgio::t(
            lang,
            "Broker settings imported. Run 'channel enable ios' to enable the channel.",
            "已导入 Broker 设置。运行 'channel enable ios' 启用渠道。",
        )
    });
    Ok(())
}

/// Import only broker fields. A passwordless broker must not inherit the previous credential.
pub(super) fn connection_edits(text: &str) -> Result<(Vec<ConfigPatchOp>, SecretEdit), String> {
    let connection = crate::ios::connstr::Connection::decode(text)?;
    let ops = [
        ("mode", "broker".into()),
        ("host", connection.host.into()),
        ("port", connection.port.into()),
        ("wsPort", connection.ws_port.into()),
        ("username", connection.username.into()),
        ("relayUrl", connection.relay_url.into()),
    ]
    .into_iter()
    .map(|(field, value)| ConfigPatchOp::Set {
        path: format!("channels.ios.{field}"),
        value,
    })
    .collect();
    let password = cfgio::explicit_secret_edit(
        crate::secrets::ACCOUNT_IOS_BROKER_PASSWORD,
        connection.password,
    );
    Ok((ops, password))
}

pub(crate) fn help(lang: Lang) -> String {
    cfgio::t(
        lang,
        "AskHuman channel ios — Multi-Device Interconnect (iOS / Android / linked devices)\n\
  Alias: AskHuman channel mobile <subcommand>\n\
  Install via iOS TestFlight or download the Android APK from GitHub Releases.\n\
\n\
  channel ios --agent-guide          Setup guide for an Agent, with the current state\n\
  channel ios status [--json]        Connection, devices and pending requests\n\
  channel ios devices [--json]       Paired devices\n\
  channel ios pair [--no-wait]       Show a pairing QR code / code and confirm the device here;\n\
                                     --no-wait prints only the code and returns (for an Agent)\n\
  channel ios allow | deny           Decide a waiting pairing request (when not in a terminal)\n\
  channel ios test-question          Send a test question to the phone and wait for the answer\n\
  channel ios revoke <device>        Unpair a phone or device (id, id prefix or name)\n\
  channel ios rename <device> <name> Rename a phone or device\n\
  channel mobile peer <subcommand>   Link another device and manage linked devices (alias: channel ios mac)\n\
  channel ios export                 Print the connection string (includes the broker password)\n\
  channel ios import <text|->        Import another device’s settings and switch to Broker mode\n\
\n\
  Direct mode supports iOS and Android. Linked devices require Broker mode.\n\
  Device name:     AskHuman channel set mobile --device-name <name> (aliases: --computer-name, --mac-name)\n\
  Broker settings: AskHuman channel set ios --host <h> --username <u>\n\
                   --password-{env <VAR>|file <path>|stdin}  (or --connection-{env|file|stdin})\n\
  Push relay:      APNs / FCM use the public relay or --relay-url <url>. Background MQTT needs no relay.",
        "AskHuman channel ios —— 多设备互联（iOS / Android / 关联设备）\n\
  别名：AskHuman channel mobile <子命令>\n\
  iOS 通过 TestFlight 安装，Android APK 从 GitHub Releases 下载。\n\
\n\
  channel ios --agent-guide          给 Agent 的配置指南（含当前状态）\n\
  channel ios status [--json]        连接状态、设备与待回答请求\n\
  channel ios devices [--json]       已配对设备\n\
  channel ios pair [--no-wait]       显示配对二维码 / 配对码，并在此确认设备；\n\
                                     --no-wait 只打印配对码就返回（给 Agent 用）\n\
  channel ios allow | deny           处理等待中的配对请求（不在终端时）\n\
  channel ios test-question          给手机发一条测试问题，等待回答\n\
  channel ios revoke <设备>          解除某台手机或设备的配对（id、id 前缀或名称）\n\
  channel ios rename <设备> <名称>   重命名手机或设备\n\
  channel mobile peer <子命令>       关联另一台设备或管理关联设备（别名：channel ios mac）\n\
  channel ios export                 打印连接串（包含 Broker 密码）\n\
  channel ios import <文本|->        导入另一台设备的设置并切换到 Broker 模式\n\
\n\
  直连模式支持 iOS 和 Android。关联设备需要使用 Broker 模式。\n\
  设备名称:    AskHuman channel set mobile --device-name <名称>（别名：--computer-name、--mac-name）\n\
  Broker 设置: AskHuman channel set ios --host <主机> --username <用户名>\n\
               --password-{env <变量>|file <路径>|stdin}（或 --connection-{env|file|stdin}）\n\
  推送中继:    APNs / FCM 默认用公共中继，可用 --relay-url <地址> 指定自建中继。后台 MQTT 无需中继。",
    )
}

/// Report a broken pipe when sending a code to another computer or a clipboard command.
fn write_code(value: &str) -> Result<(), String> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    writeln!(out, "{value}")
        .and_then(|_| out.flush())
        .map_err(|e| e.to_string())
}

fn print_line(s: &str) {
    super::print_line(s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ios::store::Traffic;

    fn phone(id: &str, name: &str, alias: Option<&str>) -> PhoneView {
        PhoneView {
            platform: None,
            push_transport: None,
            phone_id: id.into(),
            name: name.into(),
            alias_name: alias.map(str::to_string),
            icon: None,
            icon_override: None,
            state: "active".into(),
            online: true,
            foreground: false,
            direct: false,
            created_at: 0,
            last_seen_at: 0,
            push: None,
            key_backend: None,
        }
    }

    fn state(phones: Vec<PhoneView>) -> GatewayState {
        GatewayState {
            last_paired_ticket: None,
            last_paired_phone_name: None,
            direct_port: None,
            direct_hosts: vec![],
            bonjour: false,
            failed_subscriptions: Default::default(),
            mac_peers: Vec::new(),
            mac_invites: Vec::new(),
            mac_joins: Vec::new(),
            connected: true,
            via: None,
            last_error: None,
            mac_id: "mac".into(),
            mac_name: "Workstation".into(),
            mac_icon: None,
            detected_mac_icon: None,
            phones,
            pairing: None,
            traffic: Traffic::default(),
            traffic_breakdown: Default::default(),
            traffic_records: Vec::new(),
            traffic_storage_issue: false,
            traffic_synced_at: Default::default(),
            usage_records: Vec::new(),
            pending_requests: 0,
            mac_idle_secs: None,
        }
    }

    #[test]
    fn the_help_names_the_agent_guide_in_both_languages() {
        for lang in [Lang::Zh, Lang::En] {
            assert!(help(lang).contains("channel ios --agent-guide"), "{lang:?}");
        }
    }

    #[test]
    fn the_help_names_what_an_agent_drives_the_pairing_with() {
        for lang in [Lang::Zh, Lang::En] {
            let text = help(lang);
            assert!(text.contains("channel ios pair [--no-wait]"), "{lang:?}");
            assert!(text.contains("channel ios test-question"), "{lang:?}");
        }
    }

    #[test]
    fn pair_takes_only_the_no_wait_option() {
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(
            pair_options(&args(&[]), Lang::En),
            Ok(PairOptions { no_wait: false })
        );
        assert_eq!(
            pair_options(&args(&["--no-wait"]), Lang::En),
            Ok(PairOptions { no_wait: true })
        );
        let error = pair_options(&args(&["--wait"]), Lang::En).unwrap_err();
        assert!(error.contains("--wait"), "{error}");
    }

    #[test]
    fn the_test_question_reports_each_outcome_in_the_cards_words() {
        let ok = test_question_result(Outcome::Ok, Lang::Zh, 120).unwrap();
        assert_eq!(ok, "已收到回答，一切正常。");
        assert_eq!(
            test_question_result(Outcome::Timeout, Lang::Zh, 120).unwrap_err(),
            "120 秒内没有收到回答。请确认手机在线并已允许通知。"
        );
        assert_eq!(
            test_question_result(Outcome::Cancelled, Lang::Zh, 120).unwrap_err(),
            "测试已取消。"
        );
        for lang in [Lang::Zh, Lang::En] {
            let failed = test_question_result(Outcome::Failed, lang, 120).unwrap_err();
            assert!(failed.contains("channel ios status"), "{lang:?}: {failed}");
        }
        assert!(test_question_result(Outcome::Timeout, Lang::En, 90)
            .unwrap_err()
            .contains("90 s"));
    }

    #[test]
    fn devices_resolve_by_id_prefix_or_name() {
        let state = state(vec![
            phone("aaaa1111bbbb", "iPhone 16", None),
            phone("aaaa2222cccc", "iPad", Some("Work iPad")),
        ]);
        let find = |q: &str| resolve_phone(&state, q, Lang::En);
        assert_eq!(find("aaaa1111").unwrap().name, "iPhone 16");
        assert_eq!(find("aaaa1111bbbb").unwrap().name, "iPhone 16");
        assert_eq!(find("work ipad").unwrap().name, "iPad");
        assert_eq!(find("IPAD").unwrap().name, "iPad");
        assert!(find("aaaa").unwrap_err().contains("more than one"));
        assert!(find("nobody").unwrap_err().contains("no such device"));
    }

    fn sample_connection() -> crate::ios::connstr::Connection {
        crate::ios::connstr::Connection {
            host: "broker.example.com".into(),
            port: 8883,
            ws_port: 8084,
            username: "abc123".into(),
            password: "pw".into(),
            relay_url: "https://relay.example.com".into(),
        }
    }

    #[test]
    fn broker_credentials_are_replaced_or_strictly_cleared_on_import() {
        use crate::config_store::SecretOp;
        let mut connection = sample_connection();
        let (_, edit) = connection_edits(&connection.encode()).unwrap();
        assert_eq!(edit.account, crate::secrets::ACCOUNT_IOS_BROKER_PASSWORD);
        assert_eq!(edit.op, SecretOp::Set("pw".into()));
        for empty in ["", " \t "] {
            connection.password = empty.into();
            let (_, edit) = connection_edits(&connection.encode()).unwrap();
            assert_eq!(edit.op, SecretOp::Clear { strict: true });
        }
        assert!(connection_edits("nonsense").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn importing_a_connection_selects_broker_and_preserves_local_settings() {
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "importing_a_connection_selects_broker_and_preserves_local_settings",
            );
        }
        let path = crate::paths::config_file();
        let raw = json!({"channels":{"ios":{
            "mode":"direct", "directPort":48793, "enabled":true, "macName":"Home", "future":42
        }}});
        config_store::write_raw_to(&path, &raw).unwrap();
        let mut connection = sample_connection();
        import(&[connection.encode()], Lang::En).unwrap();
        let ios = AppConfig::try_load_from(&path).unwrap().channels.ios;
        assert!(ios.mode.is_broker());
        assert_eq!(ios.direct_port, 48793);
        assert!(ios.enabled);
        assert_eq!(ios.mac_name, "Home");
        assert_eq!(ios.host, "broker.example.com");
        assert_eq!(ios.password, "pw");

        connection.password = "  \t".into();
        connection.host = "other.example.com".into();
        let mut invalid = connection.clone();
        invalid.port = 0;
        invalid.ws_port = 0;
        let before = std::fs::read(&path).unwrap();
        assert!(import(&[invalid.encode()], Lang::En)
            .unwrap_err()
            .contains("non-zero"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        import(&[connection.encode()], Lang::En).unwrap();
        assert!(import(&["nonsense".into()], Lang::En).is_err());
        assert_eq!(
            config_store::read_raw_strict_at(&path).unwrap(),
            json!({"channels":{"ios":{
                "mode":"broker", "directPort":48793, "enabled":true, "macName":"Home", "future":42,
                "host":"other.example.com", "port":8883, "wsPort":8084, "username":"abc123",
                "relayUrl":"https://relay.example.com"
            }}})
        );
    }

    #[test]
    fn mac_devices_table_and_resolution_support_phones_and_macs() {
        let mut s = state(vec![phone("aaaa1111bbbb", "iPhone 16", None)]);
        s.mac_peers.push(MacPeerView {
            peer: crate::ios::multiplex::store::MacPeer {
                broker_fingerprint: "bf".into(),
                broker_username: "u".into(),
                host_id: "mmmm1111nnnn".into(),
                peer_id: "p".into(),
                name: "Studio".into(),
                alias: Some("Home".into()),
                icon: None,
                icon_override: None,
                state: PeerState::Active,
                created_at_ms: 1,
                last_seen_at_ms: 2,
                receive_paused: true,
                last_enqueue_seq: 0,
                sas_verified_at_ms: Some(1),
            },
            online: true,
            hello_ready: true,
        });
        let lines = format_devices_table(&s.phones, &s.mac_peers, Lang::En);
        assert!(lines[0].contains("type"));
        assert!(lines[1].contains("Phone"));
        assert!(lines[2].contains("Device"));
        assert!(lines[2].contains("paused"));
        let zh = format_devices_table(&[], &s.mac_peers, Lang::Zh);
        assert_eq!(zh.len(), 2);
        assert!(zh[1].contains("设备"));
        let devices = device_entries(&s.phones, &s.mac_peers);
        assert_eq!(devices[0]["type"], "phone");
        assert_eq!(devices[1]["type"], "mac");
        assert_eq!(device_entries(&[], &s.mac_peers), devices[1..]);
        assert!(resolve_mac(&s, "aaaa1111", Lang::En).is_err());
        assert!(matches!(
            resolve_device(&s, "home", Lang::En).unwrap(),
            ResolvedDevice::Mac(m) if m.host_id == "mmmm1111nnnn"
        ));
        assert!(matches!(
            resolve_device(&s, "mmmm1111", Lang::En).unwrap(),
            ResolvedDevice::Mac(m) if m.host_id == "mmmm1111nnnn"
        ));
        assert!(help(Lang::En).contains("channel ios mac"));
        assert!(help(Lang::Zh).contains("channel ios mac"));
    }

    #[test]
    fn mac_claim_resolution_matches_claim_or_ticket_prefix() {
        let mut s = state(vec![]);
        let mut claims = std::collections::BTreeMap::new();
        claims.insert(
            "claim123456".into(),
            crate::ios::multiplex::store::ClaimInfo {
                mac_id: "mac9999".into(),
                name: "Laptop".into(),
                ek: "ek".into(),
                sas: "123456".into(),
            },
        );
        s.mac_invites
            .push(crate::ios::multiplex::store::InviteRecord {
                broker_fingerprint: "bf".into(),
                broker_username: "u".into(),
                ticket_id: "tkt99998888".into(),
                created_at_ms: 1,
                expires_at_ms: 2,
                stage: InviteStage::Requested,
                claims,
                respond_until_expiry: false,
                selected_claim_id: None,
            });
        let (t, c, n) = resolve_mac_claim(&s, Some("claim12"), Lang::En).unwrap();
        assert_eq!(
            (t.as_str(), c.as_str(), n.as_str()),
            ("tkt99998888", "claim123456", "Laptop")
        );
        let (t2, _, _) = resolve_mac_claim(&s, Some("tkt9999"), Lang::En).unwrap();
        assert_eq!(t2, "tkt99998888");
        assert!(mac_join(&["ahmac1.literal-secret".into()], Lang::En).is_err());
        assert!(mac_approve(&[], false, Lang::En).is_err());
        assert!(mac_approve(&["".into()], false, Lang::En).is_err());
        assert!(mac_approve(&["--deny".into()], false, Lang::En).is_err());
    }

    #[test]
    fn cancel_selects_the_ticket_kind_and_rejects_ambiguous_prefixes() {
        use crate::ios::multiplex::store::{InviteRecord, JoinRecord};
        let mut s = state(vec![]);
        s.mac_invites.push(InviteRecord {
            broker_fingerprint: "bf".into(),
            broker_username: "u".into(),
            ticket_id: "sameInvite".into(),
            created_at_ms: 1,
            expires_at_ms: 2,
            stage: InviteStage::Waiting,
            claims: Default::default(),
            respond_until_expiry: false,
            selected_claim_id: None,
        });
        s.mac_joins.push(JoinRecord {
            broker_fingerprint: "bf".into(),
            broker_username: "u".into(),
            ticket_id: "sameJoin".into(),
            inviter_mac_id: "host".into(),
            inviter_name: "Laptop".into(),
            inviter_ek: "ek".into(),
            claim_id: "claim".into(),
            sas: "123456".into(),
            created_at_ms: 1,
            expires_at_ms: 2,
            stage: JoinStage::Joining,
            reason: None,
        });
        for (action, query) in [("cancel", "sameI"), ("invite-cancel", "same")] {
            assert!(matches!(
                resolve_cancel(&s, action, query, Lang::En).unwrap(),
                IosOp::MacInviteCancel { ticket_id } if ticket_id == "sameInvite"
            ));
        }
        for (action, query) in [("cancel", "sameJ"), ("join-cancel", "same")] {
            assert!(matches!(
                resolve_cancel(&s, action, query, Lang::En).unwrap(),
                IosOp::MacJoinCancel { ticket_id } if ticket_id == "sameJoin"
            ));
        }
        assert!(resolve_cancel(&s, "cancel", "same", Lang::En).is_err());
        assert!(resolve_cancel(&s, "cancel", "missing", Lang::En).is_err());
    }

    #[test]
    fn mac_ids_may_start_with_dashes() {
        for (args, id, deny) in [
            (vec!["-abc123"], "-abc123", false),
            (vec!["--", "-abc123"], "-abc123", false),
            (vec!["--", "--abc123"], "--abc123", false),
            (vec!["-abc123_XYZ", "--deny"], "-abc123_XYZ", true),
            (vec!["--deny", "--", "--abc123"], "--abc123", true),
            (vec!["--", "--deny"], "--deny", false),
        ] {
            let args: Vec<_> = args.into_iter().map(String::from).collect();
            assert_eq!(
                parse_mac_approve_args(&args, false, Lang::En).unwrap(),
                (id.into(), deny)
            );
        }
        for option in ["--bogus", "-x", "-abc!"] {
            let err = parse_mac_approve_args(&[option.into()], false, Lang::En).unwrap_err();
            assert!(err.contains("Use --"));
        }
        let args = ["--".into(), "--help".into(), "--alias".into()];
        assert!(!super::super::help::has_help_flag(&args));
        assert_eq!(
            mac_id_args(&args, false, Lang::En).unwrap().0,
            [&args[1], &args[2]]
        );
        assert!(mac_id_args(&["--deny".into()], false, Lang::En).is_err());
    }

    #[test]
    fn mac_rename_accepts_dash_prefixed_aliases_without_a_delimiter() {
        for peer in ["peer", "-peer123"] {
            let args = [peer.to_string(), "-alias".to_string()];
            assert_eq!(
                mac_id_args(&args, false, Lang::En).unwrap().0,
                [&args[0], &args[1]]
            );
        }
    }

    #[test]
    fn mac_subcommands_handle_help_without_side_effects_and_reject_unknown_flags() {
        for sub in [
            "invite",
            "invite-cancel",
            "join",
            "join-cancel",
            "approve",
            "deny",
            "cancel",
            "list",
            "revoke",
            "pause",
            "resume",
            "rename",
            "status",
        ] {
            assert!(
                dispatch(&["mac".into(), sub.into(), "--help".into()], Lang::En).is_ok(),
                "mac {sub} --help must succeed without touching daemon"
            );
            assert!(
                dispatch(&["peer".into(), sub.into(), "-h".into()], Lang::Zh).is_ok(),
                "peer {sub} -h must succeed without touching daemon"
            );
        }
        assert!(
            !parse_json_only_flag(&[], "u", Lang::En).unwrap()
                && parse_json_only_flag(&["--json".into()], "u", Lang::En).unwrap()
        );
        assert!(parse_json_only_flag(&["--raw".into()], "u", Lang::En).is_err());
        assert!(parse_json_only_flag(&["extra".into()], "u", Lang::En).is_err());
        assert!(parse_mac_approve_args(&["--unknown".into()], false, Lang::En).is_err());
        assert_eq!(
            parse_mac_approve_args(&["claim1".into()], true, Lang::En).unwrap(),
            ("claim1".into(), true)
        );
        assert_eq!(
            parse_mac_approve_args(&["claim1".into(), "--deny".into()], false, Lang::En).unwrap(),
            ("claim1".into(), true)
        );
    }

    #[test]
    fn pairing_completion_uses_the_ticket_even_for_a_known_phone() {
        let mut state = state(vec![phone("device", "Old", None)]);
        let known = HashSet::from(["device".to_string()]);
        state.last_paired_ticket = Some("done".into());
        state.last_paired_phone_name = Some("New".into());
        assert_eq!(
            completed_phone_name(&state, "done", &known).as_deref(),
            Some("New")
        );
        assert_eq!(completed_phone_name(&state, "other", &known), None);
    }

    #[cfg(unix)]
    #[test]
    fn status_and_device_lists_leave_a_stopped_daemon_alone() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            testutil::run_in_child(
                module_path!(),
                "status_and_device_lists_leave_a_stopped_daemon_alone",
            );
            return;
        }
        let json = ["--json".into()];
        status(&json, Lang::En).unwrap();
        for result in [
            devices(&json, false, Lang::En),
            devices(&json, true, Lang::En),
            mac_status(&json, Lang::En),
        ] {
            assert!(result.unwrap_err().contains("not running"));
        }
        assert!(!crate::daemon::lifecycle::spawn_lock_path().exists());
    }

    #[test]
    fn status_json_includes_broker_host_and_username_without_leaking_secrets() {
        let mut s = state(vec![]);
        s.pairing = Some(crate::ios::gateway::PairingView {
            ticket_id: "t1".into(),
            code: "SECRET-CODE".into(),
            stage: "waiting".into(),
            phone_name: None,
            sas: None,
            expires_at_ms: 0,
        });
        let val = status_json_value(Some(&s), "x.emqxsl.cn", "u123");
        assert_eq!(val["brokerHost"], "x.emqxsl.cn");
        assert_eq!(val["brokerUsername"], "u123");
        assert_eq!(val["pairing"]["code"], "<redacted>");
    }
}
