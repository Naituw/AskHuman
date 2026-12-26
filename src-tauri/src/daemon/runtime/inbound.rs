//! IM inbound listeners, message extraction, shared commands, and replies.

use super::task_launch::{
    resolve_task_body, start_task, task_gate_now, StartError, Started, TaskBlock, TaskSpec,
};
use super::*;
use crate::agents::messenger::{DeliveryOutcome, DeliveryTier};
use crate::config::FeishuChannelConfig;

#[cfg(target_os = "macos")]
mod feishu_cli;

pub(super) async fn status_snapshot(state: &ServerState, channel: &str) -> serde_json::Value {
    #[cfg(target_os = "macos")]
    if channel == "feishu" {
        return feishu_cli::status(state).await;
    }
    let _ = channel;
    state.agents.snapshot()
}

fn status_pages(
    channel_id: &str,
    title: String,
    options: Vec<crate::select::SelectOption>,
) -> Vec<(String, Vec<crate::select::SelectOption>)> {
    use crate::select::SELECT_MAX_OPTIONS;
    if !cfg!(target_os = "macos") || channel_id != "feishu" || options.len() <= SELECT_MAX_OPTIONS {
        return vec![(title, options)];
    }

    // Split the final working-first order before the shared picker truncates its view.
    let total = options.len().div_ceil(SELECT_MAX_OPTIONS);
    let mut options = options.into_iter();
    (1..=total)
        .map(|page| {
            let rows = options.by_ref().take(SELECT_MAX_OPTIONS).collect();
            (format!("{title} ({page}/{total})"), rows)
        })
        .collect()
}

// A queued query or message can outlive its original listener and credentials.
fn same_feishu_binding(bot: &FeishuChannelConfig, current: &FeishuChannelConfig) -> bool {
    bot.enabled
        && current.enabled
        && !bot.app_id.trim().is_empty()
        && !bot.app_secret.trim().is_empty()
        && !bot.open_id.trim().is_empty()
        && bot.app_id == current.app_id
        && bot.app_secret == current.app_secret
        && bot.base_url == current.base_url
        && bot.open_id == current.open_id
}

pub(super) fn status_binding_current(
    state: &ServerState,
    channel_id: &str,
    config: &AppConfig,
) -> bool {
    !cfg!(target_os = "macos")
        || channel_id != "feishu"
        || same_feishu_binding(
            &config.channels.feishu,
            &state.config.lock().unwrap().channels.feishu,
        )
}

pub(super) fn action_binding_current(
    state: &ServerState,
    channel_id: &str,
    config: &AppConfig,
) -> bool {
    if !cfg!(target_os = "macos") || channel_id != "feishu" {
        return true;
    }
    let live = state.config.lock().unwrap();
    config.channels.auto_activation
        && live.channels.auto_activation
        && same_feishu_binding(&config.channels.feishu, &live.channels.feishu)
}

// Do not start discovery on behalf of a former recipient or use a result obtained
// after that recipient lost access. The final send checks again after rendering.
pub(super) async fn checked_status_snapshot(
    state: &ServerState,
    channel: &str,
    config: &AppConfig,
    load: impl std::future::Future<Output = serde_json::Value>,
) -> Option<serde_json::Value> {
    if !status_binding_current(state, channel, config) {
        return None;
    }
    let snapshot = load.await;
    status_binding_current(state, channel, config).then_some(snapshot)
}

#[cfg(target_os = "macos")]
fn feishu_command_current(
    state: &ServerState,
    config: &AppConfig,
    event: &serde_json::Value,
) -> bool {
    feishu_cli::authorized(event, config) && status_binding_current(state, "feishu", config)
}

async fn send_status_list(
    state: &Arc<ServerState>,
    channel_id: &str,
    config: &AppConfig,
    snapshot: &serde_json::Value,
    lang: Lang,
) {
    let options = crate::select::agent_options(snapshot, &Default::default(), now_secs(), lang);
    let pages = status_pages(channel_id, crate::select::title_status(lang), options);
    let paginated = pages.len() > 1;
    // A successful page joins this response immediately, even if a later page falls back to text.
    let status_group = (cfg!(target_os = "macos") && channel_id == "feishu")
        .then(|| uuid::Uuid::new_v4().to_string());
    for (title, options) in pages {
        if !status_binding_current(state, channel_id, config) {
            return;
        }
        // Each picker owns its button indices. Keep only the stable snapshot numbers for fallback.
        let numbers = paginated.then(|| options.iter().filter_map(|o| o.seq).collect::<Vec<_>>());
        if send_agent_picker(
            state,
            channel_id,
            config,
            PickerKind::Status,
            title.clone(),
            options,
            status_group.clone(),
            lang,
        )
        .await
        {
            continue;
        }

        let text = if let Some(numbers) = numbers {
            let records = numbers
                .into_iter()
                .filter_map(|seq| crate::autochannel::find_by_seq(snapshot, seq))
                .cloned()
                .collect();
            let body = crate::autochannel::status_text(&serde_json::Value::Array(records), lang);
            format!("{title}\n\n{body}")
        } else {
            crate::autochannel::status_text(snapshot, lang)
        };
        if !status_binding_current(state, channel_id, config) {
            return;
        }
        let _ = reply_channel_text(channel_id, config, &text).await;
    }
}

// ===== IM 入站消费（命令 /here、/status…）/ 活跃槽 / 补推在途 =====

/// 确保各已启用 IM 的入站消费任务在线，使守护进程**在世期间**能收到任何入站消息（命令 / 引导 / 作答确认）。
/// 触发条件 = **daemon 存活 + 有启用 IM**（「存活即监听」，spec R1）：与工作中 agent / 在途提问 / 自动激活
/// 开关全部无关。连接随 daemon 退出而释放（serve 收尾丢弃 Router → Drop 关长连接），故无需主动断连；
/// 监听不计入保活、不阻止空闲退出。在 `serve()` 启动后台调用一次，并在受理 / 配置变更处幂等重调。
/// 各渠道只提供「连接 Router + 取原始消息观察者 + 抽取 (发送者, 文本?) + 期望发送者」这几样传输原语；
/// All channels share the listener loop and command dispatcher. Repeated setup is idempotent.
pub(super) async fn ensure_inbound_listeners(state: &Arc<ServerState>) {
    // 「存活即监听」：不再用「有工作中 agent」门控——只要 daemon 存活且有启用 IM 就监听，与工作中 agent /
    // 在途提问 / 自动激活开关全部无关（使任何消息在世期间都能被收到并回复）。
    // 读缓存快照（密钥已解析、config_watch 保鲜），无任何启用的 IM 渠道则无须建监听。
    let config = state.config_snapshot();
    if !any_im_enabled(&config) {
        return;
    }

    if crate::app::is_feishu_active(&config) {
        if let Some(stop) = state.inbound_listeners.claim("feishu") {
            match ensure_fs_router(state, &config.channels.feishu).await {
                Some(r) => {
                    spawn_listener(
                        state,
                        "feishu",
                        r.observe_message(),
                        extract_feishu,
                        &config,
                        stop,
                    );
                }
                None => state.inbound_listeners.release("feishu", &stop),
            }
        }
    }

    if crate::app::is_dingding_active(&config) {
        if let Some(stop) = state.inbound_listeners.claim("dingding") {
            let dd = &config.channels.dingding;
            match ensure_dd_router(state, dd.client_id.trim(), dd.client_secret.trim()).await {
                Some(r) => {
                    spawn_listener(
                        state,
                        "dingding",
                        r.observe_bot(),
                        extract_dingtalk,
                        &config,
                        stop,
                    );
                }
                None => state.inbound_listeners.release("dingding", &stop),
            }
        }
    }

    if crate::app::is_slack_active(&config) {
        if let Some(stop) = state.inbound_listeners.claim("slack") {
            match ensure_sl_router(state, &config.channels.slack).await {
                Some(r) => {
                    spawn_listener(
                        state,
                        "slack",
                        r.observe_message(),
                        extract_slack,
                        &config,
                        stop,
                    );
                }
                None => state.inbound_listeners.release("slack", &stop),
            }
        }
    }

    if crate::app::is_telegram_active(&config) {
        if let Some(stop) = state.inbound_listeners.claim("telegram") {
            match ensure_tg_router(state, &config.channels.telegram).await {
                Some(r) => {
                    spawn_listener(
                        state,
                        "telegram",
                        r.observe_message(),
                        extract_telegram,
                        &config,
                        stop,
                    );
                }
                None => state.inbound_listeners.release("telegram", &stop),
            }
        }
    }

    // 兜底：随 Router 重建恢复活动单选卡的按钮回调路由（无 picker 时为 no-op）。
    ensure_select_routes(state).await;
}

pub(super) fn spawn_listener(
    state: &Arc<ServerState>,
    channel_id: &'static str,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    extract: fn(&serde_json::Value) -> Option<Inbound>,
    config: &AppConfig,
    stop: Arc<tokio::sync::Notify>,
) -> tokio::task::JoinHandle<()> {
    let expected_sender = task_source_target(config, channel_id);
    let binding = (cfg!(target_os = "macos") && channel_id == "feishu")
        .then(|| config.channels.feishu.clone());
    let state = state.clone();
    tokio::spawn(async move {
        let expected_sender = expected_sender.trim();
        loop {
            tokio::select! {
                _ = stop.notified() => break,
                ev = rx.recv() => match ev {
                    Some(ev) => {
                        if let Some(inb) = extract(&ev) {
                            // 单聊机器人：仅处理已配置的期望发送者发来的消息（未配置则 fail-closed 拒收）。
                            if expected_sender.is_empty() || inb.sender != expected_sender {
                                continue;
                            }
                            // ForceReply 的 `/msg` 作答同时会进入 Telegram 原始观察者；由 compose
                            // 精确路由独占处理，避免又被当成普通聊天消息触发 autochannel。
                            if channel_id == "telegram"
                                && is_telegram_msg_compose_reply(&state, &ev)
                            {
                                continue;
                            }
                            // An old listener can dequeue an event while its stop signal is ready.
                            // Bind dispatch to the exact snapshot checked against this connection.
                            let config = state.config_snapshot();
                            if binding.as_ref().is_some_and(|bot| {
                                !same_feishu_binding(bot, &config.channels.feishu)
                            }) {
                                break;
                            }
                            dispatch_inbound(&state, channel_id, inb.text.as_deref(), &ev, config).await;
                        }
                    }
                    None => break,
                },
            }
        }
        state.inbound_listeners.release(channel_id, &stop);
    })
}

fn is_telegram_msg_compose_reply(state: &Arc<ServerState>, ev: &serde_json::Value) -> bool {
    let Some(reply_mid) = ev
        .get("reply_to_message")
        .and_then(|message| message.get("message_id"))
        .and_then(|value| value.as_i64())
    else {
        return false;
    };
    if state.select.pickers.lock().unwrap().iter().any(|picker| {
        picker.channel == "telegram"
            && picker.kind == PickerKind::MsgCompose
            && picker.message_id == reply_mid.to_string()
    }) {
        return true;
    }
    let now = now_secs();
    let mut tombstones = state.select.msg_compose_tombstones.lock().unwrap();
    tombstones.retain(|_, expires_at| *expires_at > now);
    tombstones.contains_key(&format!("telegram\n{}", reply_mid))
}

/// Fail-closed actor verification for interactive card callbacks across IM channels.
pub(super) fn feishu_callback_authorized(data: &serde_json::Value, config: &AppConfig) -> bool {
    let expected = config.channels.feishu.open_id.trim();
    !expected.is_empty()
        && data
            .get("operator")
            .and_then(|o| o.get("open_id"))
            .and_then(|v| v.as_str())
            == Some(expected)
}

pub(super) fn dingtalk_callback_authorized(data: &serde_json::Value, config: &AppConfig) -> bool {
    let expected = config.channels.dingding.user_id.trim();
    !expected.is_empty() && data.get("userId").and_then(|v| v.as_str()) == Some(expected)
}

pub(super) fn slack_callback_authorized(payload: &serde_json::Value, config: &AppConfig) -> bool {
    let expected = config.channels.slack.user_id.trim();
    !expected.is_empty()
        && payload
            .get("user")
            .and_then(|u| u.get("id"))
            .and_then(|v| v.as_str())
            == Some(expected)
}

pub(super) fn telegram_callback_authorized(cb: &serde_json::Value, config: &AppConfig) -> bool {
    let Ok(expected) = config.channels.telegram.chat_id.trim().parse::<i64>() else {
        return false;
    };
    expected > 0
        && cb
            .get("from")
            .and_then(|f| f.get("id"))
            .and_then(|v| v.as_i64())
            == Some(expected)
        && cb
            .get("message")
            .and_then(|m| m.get("chat"))
            .and_then(|c| c.get("id"))
            .and_then(|v| v.as_i64())
            == Some(expected)
}

/// 飞书原始消息 → `Inbound`（仅 1:1 单聊 `chat_type == "p2p"`；发送者 open_id + 文本？）。
pub(super) fn extract_feishu(ev: &serde_json::Value) -> Option<Inbound> {
    let open_id = ev
        .get("sender")
        .and_then(|s| s.get("sender_id"))
        .and_then(|i| i.get("open_id"))
        .and_then(|v| v.as_str())?
        .to_string();
    let message = ev.get("message")?; // 确保是一条消息事件
    if message.get("chat_type").and_then(|v| v.as_str()) != Some("p2p") {
        return None;
    }
    let text = crate::channels::feishu::parse_message_text(ev);
    Some(Inbound {
        sender: open_id,
        text,
    })
}

/// 钉钉原始 bot 消息 → `Inbound`（仅 1:1 单聊 `conversationType == "1"`；senderStaffId + 文本？）。
pub(super) fn extract_dingtalk(ev: &serde_json::Value) -> Option<Inbound> {
    if ev.get("conversationType").and_then(|v| v.as_str()) != Some("1") {
        return None;
    }
    let sender = ev
        .get("senderStaffId")
        .and_then(|v| v.as_str())?
        .to_string();
    let text = ev
        .get("text")
        .and_then(|t| t.get("content"))
        .and_then(|c| c.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    Some(Inbound { sender, text })
}

/// Slack 原始消息事件 → `Inbound`（仅 1:1 DM `channel_type == "im"`；user + 文本？）。
pub(super) fn extract_slack(ev: &serde_json::Value) -> Option<Inbound> {
    if ev.get("channel_type").and_then(|v| v.as_str()) != Some("im") {
        return None;
    }
    let user = ev.get("user").and_then(|v| v.as_str())?.to_string();
    let text = ev
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    Some(Inbound { sender: user, text })
}

/// Telegram 原始 `message` 对象 → `Inbound`（仅 1:1 DM：`chat.id > 0` 且 `from.id == chat.id`）。
pub(super) fn extract_telegram(ev: &serde_json::Value) -> Option<Inbound> {
    let chat_id = ev
        .get("chat")
        .and_then(|c| c.get("id"))
        .and_then(|v| v.as_i64())?;
    let from_id = ev
        .get("from")
        .and_then(|f| f.get("id"))
        .and_then(|v| v.as_i64())?;
    if chat_id <= 0 || from_id != chat_id {
        return None;
    }
    let text = ev
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    Some(Inbound {
        sender: from_id.to_string(),
        text,
    })
}

/// 该渠道当前是否有「活动在途提问」（即有在途请求把本渠道挂进了协调器）。
/// 用于「普通文本退避」判定：有则交渠道会话确认/引导，观察者不重复回复（spec 协调原则）。
pub(super) fn has_active_question_on(state: &Arc<ServerState>, channel_id: &str) -> bool {
    let ask = state
        .registry
        .in_flight_entries()
        .iter()
        .any(|e| !e.request().r#async && e.coordinator.has_channel(channel_id));
    ask || state
        .registry
        .in_flight_confirm_entries()
        .iter()
        .any(|entry| entry.has_live_delivery(channel_id))
}

/// 该渠道当前是否有在途单选卡（picker 未被消费）。用于 `remove_picker` 判定是否仍有单选卡残留。
pub(super) fn has_active_select_on(state: &Arc<ServerState>, channel_id: &str) -> bool {
    state
        .select
        .pickers
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.channel == channel_id)
}

/// 该渠道是否有「仍位于会话底部」的单选卡：picker 发出后未再出现非 watch 消息（`posted_ms >=`
/// 渠道 disturb 水位）。**仅当单选卡还是最后一条消息时才抑制 watch 跟底**（免打断正在进行的单选）；
/// 一旦被其它消息淹没即放开跟底（用户定案：忘记选择的旧单选卡不该长期卡住 watch 跟底）。
pub(super) fn select_is_last_on(state: &Arc<ServerState>, channel_id: &str) -> bool {
    let disturb = state
        .watch
        .disturb
        .lock()
        .unwrap()
        .get(channel_id)
        .copied()
        .unwrap_or(0);
    state
        .select
        .pickers
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.channel == channel_id && p.posted_ms >= disturb)
}

// ===== /watch 实时关注引擎（spec docs/specs/im-watch.md，P1 仅飞书）=====

/// 从注册表快照数组中按 session_id 找记录。
pub(super) fn find_agent_by_session<'a>(
    snapshot: &'a serde_json::Value,
    session_id: &str,
) -> Option<&'a serde_json::Value> {
    snapshot
        .as_array()?
        .iter()
        .find(|r| r.get("sessionId").and_then(|v| v.as_str()) == Some(session_id))
}

enum MsgAction {
    Send(String),
    Inspect,
    Withdraw,
}

#[cfg(target_os = "macos")]
fn feishu_queue_control(state: &ServerState, seq: u64, config: &AppConfig) -> bool {
    state.agents.codex_queue_control(seq, |sid| {
        state
            .interject
            .view_numbered_feishu(sid, &feishu_queue_owner(config))
            .0
            > 0
    })
}

/// Resolve a stable session number and check the delivery channel when sending.
/// Queue inspection and withdrawal can also address sessions without an active channel.
async fn resolve_msg_target(
    state: &Arc<ServerState>,
    channel_id: &str,
    sel: Option<u64>,
    action: &MsgAction,
    _request: &mut Option<FeishuRequest>,
    config: &AppConfig,
    lang: Lang,
) -> Option<(AgentKind, String)> {
    let prefix = crate::autochannel::cmd_prefix(channel_id);
    let Some(id) = sel else {
        let text = crate::i18n::tr(lang, "autoChannel.msgUsage").replace("{p}", prefix);
        let _ = reply_channel_text(channel_id, config, &text).await;
        return None;
    };
    #[cfg(target_os = "macos")]
    let snapshot = if channel_id == "feishu" && !matches!(action, MsgAction::Send(_)) {
        let (snapshot, retired) = state.agents.feishu_snapshot();
        let row = retired.iter().find(|row| row["seq"] == id);
        // The number may have retired or gained unread input while waiting.
        // The caller owns the guard through the final reply even after revival.
        if _request.is_none() && (row.is_some() || feishu_queue_control(state, id, config)) {
            *_request = state.begin_feishu_request(channel_id).ok()?;
        }
        if let Some(row) = row {
            if let Some(text) = feishu_cli::retired_queue_reply(state, row, action, config, lang) {
                if status_binding_current(state, channel_id, config) {
                    let _ = reply_channel_text(channel_id, config, &text).await;
                }
            }
            return None;
        }
        snapshot
    } else {
        state.agents.snapshot()
    };
    #[cfg(not(target_os = "macos"))]
    let snapshot = state.agents.snapshot();
    let Some(rec) = crate::autochannel::find_by_seq(&snapshot, id) else {
        let text = crate::i18n::tr(lang, "autoChannel.statusDetailNotFound")
            .replace("{id}", &id.to_string())
            .replace("{p}", prefix);
        let _ = reply_channel_text(channel_id, config, &text).await;
        return None;
    };
    if matches!(action, MsgAction::Send(_)) {
        let can = super::agent_control::can_send(state, rec);
        if !can.ok {
            let message = super::agent_control::message_refusal(
                can.reason.as_deref().unwrap_or("nativeUnavailable"),
                lang,
            );
            let _ = reply_channel_text(channel_id, config, &message).await;
            return None;
        }
    }
    Some((
        AgentKind::parse(rec["kind"].as_str()?)?,
        rec["sessionId"].as_str()?.to_owned(),
    ))
}

/// `/msg <编号> [内容]`（spec agent-interject D2/D9）：有内容 → **追加**排队；工作中目标无内容 →
/// 打开一次性输入卡；空闲目标无内容仍回显当前待送达全文。
async fn handle_msg_cmd(
    state: &Arc<ServerState>,
    channel_id: &str,
    sel: Option<u64>,
    action: MsgAction,
    config: &AppConfig,
    lang: Lang,
    _event: &serde_json::Value,
) {
    let numbered = cfg!(target_os = "macos") && channel_id == "feishu" && sel.is_some();
    // Protect submissions and numbered queue controls before the first wait.
    // Ordinary usage and composer replies leave the idle timer alone.
    #[cfg(target_os = "macos")]
    let protected = numbered
        && (matches!(action, MsgAction::Send(_))
            || sel.is_some_and(|seq| feishu_queue_control(state, seq, config)));
    #[cfg(not(target_os = "macos"))]
    let protected = false;
    let mut request = if protected {
        let Ok(request) = state.begin_feishu_request(channel_id) else {
            return;
        };
        request
    } else {
        None
    };
    let _order = if numbered {
        Some(state.inbound_listeners.feishu_numbered.lock().await)
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    if numbered && !feishu_command_current(state, config, _event) {
        return;
    }
    #[cfg(target_os = "macos")]
    if numbered && matches!(action, MsgAction::Withdraw) {
        // A replay must not erase messages queued after the original withdrawal,
        // even if the number was unknown or belonged to a different session.
        let bot = &config.channels.feishu;
        let id = _event["message"]["message_id"].as_str().unwrap_or_default();
        let claimed = {
            // Even an unknown number needs admission for the durable claim itself.
            let _admission = if request.is_none() {
                let Ok(admission) = state.begin_feishu_request(channel_id) else {
                    return;
                };
                admission
            } else {
                None
            };
            feishu_cli::claim(
                &state.feishu_claims,
                bot.app_id.trim(),
                bot.open_id.trim(),
                id,
            )
        };
        match claimed {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => {
                let text = match lang {
                    Lang::Zh => "撤回失败，无法确认飞书消息编号是否已处理。",
                    Lang::En => "Withdrawal failed. Could not verify the Feishu message ID.",
                };
                if status_binding_current(state, channel_id, config) {
                    let _ = reply_channel_text(channel_id, config, text).await;
                }
                return;
            }
        }
    }
    // `/msg` 插话＝在该渠道主动参与 → 设为活跃槽（用户决策）。
    if !numbered || action_binding_current(state, channel_id, config) {
        activate_channel_on_action(state, channel_id, config, lang).await;
    }
    if numbered && !status_binding_current(state, channel_id, config) {
        return;
    }
    match (sel, action) {
        // An explicit target uses its currently available delivery channel.
        (Some(_seq), ref action @ MsgAction::Send(ref content)) => {
            #[cfg(target_os = "macos")]
            if channel_id == "feishu" {
                let outcome = feishu_cli::dispatch(
                    state,
                    config,
                    _event,
                    _seq,
                    content,
                    lang,
                    &state.feishu_claims,
                )
                .await;
                if !feishu_command_current(state, config, _event) {
                    return;
                }
                match outcome {
                    feishu_cli::Handled::Idle(outcome) => {
                        feishu_cli::send_idle_receipt(config, outcome, lang).await;
                        return;
                    }
                    feishu_cli::Handled::Reply(text, queued) => {
                        send_explicit_reply(queued, async {
                            if !feishu_command_current(state, config, _event) {
                                return Ok(());
                            }
                            reply_channel_text(channel_id, config, &text).await
                        })
                        .await;
                        return;
                    }
                    feishu_cli::Handled::Silent => return,
                    feishu_cli::Handled::Other => {}
                }
            }
            let Some((kind, sid)) =
                resolve_msg_target(state, channel_id, sel, action, &mut request, config, lang)
                    .await
            else {
                return;
            };
            let text = deliver_msg_with_receipt(
                state,
                channel_id,
                (Some(kind), &sid),
                content,
                lang,
                request.as_ref().map(|_| config.clone()),
            )
            .unwrap_or_else(|message| message);
            if status_binding_current(state, channel_id, config) {
                let _ = reply_channel_text(channel_id, config, &text).await;
            }
        }
        // Open a composer for a messageable session, or show its pending queue.
        (Some(_), action @ MsgAction::Inspect) => {
            let Some((kind, sid)) =
                resolve_msg_target(state, channel_id, sel, &action, &mut request, config, lang)
                    .await
            else {
                return;
            };
            let snapshot = state.agents.snapshot();
            // The composer callback carries only the session ID. Keep an
            // ambiguous query on the selected agent's own queue view.
            let unique = snapshot
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["sessionId"] == sid)
                .all(|row| row["kind"] == kind.as_str());
            if unique && can_message_session(state, &snapshot, &sid) {
                open_msg_compose_or_reply(state, channel_id, config, &sid, lang).await;
            } else {
                let owner = im_queue_owner(channel_id, config);
                let text = msg_echo_text(state, &sid, kind.into(), owner.as_deref(), lang);
                if status_binding_current(state, channel_id, config) {
                    let _ = reply_channel_text(channel_id, config, &text).await;
                }
            }
        }
        // 无编号 + 内容 → 自动选择（关注恰 1 个且工作中直发；否则弹选择卡）。
        (None, MsgAction::Send(content)) => {
            handle_msg_auto(state, channel_id, content, config, lang).await;
        }
        // 无编号无内容：唯一关注目标可发则直开输入卡，否则先选目标。
        (None, MsgAction::Inspect) => {
            handle_msg_compose_auto(state, channel_id, config, lang).await;
        }
        (_, MsgAction::Withdraw) => {
            handle_msg_clear_cmd(state, channel_id, sel, &mut request, config, lang).await;
        }
    }
}

async fn open_msg_compose_or_reply(
    state: &Arc<ServerState>,
    channel_id: &str,
    config: &AppConfig,
    session_id: &str,
    lang: Lang,
) {
    if send_msg_compose_card(state, channel_id, config, session_id, lang).await {
        return;
    }
    let snapshot = state.agents.snapshot();
    let id = find_agent_by_session(&snapshot, session_id)
        .and_then(|rec| rec.get("seq").and_then(|value| value.as_u64()))
        .unwrap_or(0);
    let text = crate::i18n::tr(lang, "msgCard.openFailed")
        .replace("{p}", crate::autochannel::cmd_prefix(channel_id))
        .replace("{id}", &id.to_string());
    let _ = reply_channel_text(channel_id, config, &text).await;
}

async fn handle_msg_compose_auto(
    state: &Arc<ServerState>,
    channel_id: &str,
    config: &AppConfig,
    lang: Lang,
) {
    let snapshot = state.agents.snapshot();
    let watching = watching_sessions(state, channel_id);
    if watching.len() == 1 {
        if let Some(session_id) = watching.iter().next() {
            if can_message_session(state, &snapshot, session_id) {
                open_msg_compose_or_reply(state, channel_id, config, session_id, lang).await;
                return;
            }
        }
    }
    let options = crate::select::msg_options(&snapshot, &watching, now_secs(), lang, |record| {
        super::agent_control::can_send(state, record).ok
    });
    if options.is_empty() {
        let _ = reply_channel_text(
            channel_id,
            config,
            crate::i18n::tr(lang, "select.msgNoWorking"),
        )
        .await;
        return;
    }
    if !send_agent_picker(
        state,
        channel_id,
        config,
        PickerKind::Msg,
        crate::select::title_msg(lang),
        options,
        None,
        lang,
    )
    .await
    {
        let text = msg_usage_hint(state, channel_id, lang);
        let _ = reply_channel_text(channel_id, config, &text).await;
    }
}

/// IM callers acknowledge submission now and receive the final transport receipt separately.
pub(super) fn deliver_msg(
    state: &Arc<ServerState>,
    channel_id: &str,
    session_id: &str,
    content: &str,
    lang: Lang,
) -> Result<String, String> {
    deliver_msg_with_receipt(state, channel_id, (None, session_id), content, lang, None)
}

pub(super) type PendingReceipts = Vec<tokio::sync::watch::Receiver<()>>;

/// Only the owner of a pending count holds its sender. Closing it releases
/// every later count and read, including when a request fails or is cancelled.
struct QueuedReceipt {
    state: Arc<ServerState>,
    session_id: String,
    done: tokio::sync::watch::Sender<()>,
    earlier: PendingReceipts,
}

#[cfg(target_os = "macos")]
impl QueuedReceipt {
    fn append(
        state: &Arc<ServerState>,
        session_id: &str,
        text: &str,
        (owner, operation_id): (&str, &str),
        lang: Lang,
        observed: Option<(u64, &str)>,
        authorized: impl FnOnce() -> bool,
    ) -> Result<(usize, Self), String> {
        let reserve = || {
            (
                state.feishu_queued.lock().unwrap(),
                state.interject.reserve_feishu_append(),
            )
        };
        let waiting = || {
            state
                .registry
                .waiting_on_known_agent(session_id, AgentKind::Codex)
        };
        let pending = waiting();
        let (mut sessions, enqueue) = if pending {
            state
                .agents
                .with_waiting_codex(session_id, observed, reserve)
        } else {
            state
                .agents
                .with_codex_interjection(session_id, observed, reserve)
        }
        .map_err(|status| feishu_cli::work_refusal(status, lang))?;
        // Acquiring the queue can wait for an unrelated snapshot. Recheck
        // the listener and any pending request without locking the agent registry.
        if !authorized() || (pending && !waiting()) {
            return Err(agent_control::message_refusal("stateChanged", lang));
        }
        let count = enqueue(session_id, text, owner, operation_id).map_err(|_| match lang {
            Lang::Zh => "消息未发送，无法保存到原会话的待送达队列。",
            Lang::En => "Message not sent. Could not save the input to the conversation queue.",
        })?;
        let (done, wait) = tokio::sync::watch::channel(());
        let pending = sessions.entry(session_id.to_owned()).or_default();
        let earlier = pending.clone();
        pending.push(wait);
        drop(sessions);
        let receipt = Self {
            state: state.clone(),
            session_id: session_id.to_owned(),
            done,
            earlier,
        };
        Ok((count, receipt))
    }
}

/// Keep the in-memory dequeue and its receipt snapshot indivisible with respect
/// to explicit appends. A later batch may arrive during the IPC write.
pub(super) fn take_with_receipts<T>(
    state: &ServerState,
    session_id: &str,
    take: impl FnOnce() -> T,
) -> (T, PendingReceipts) {
    if !cfg!(target_os = "macos") {
        return (take(), Vec::new());
    }
    let sessions = state.feishu_queued.lock().unwrap();
    let result = take();
    let pending = sessions.get(session_id).cloned().unwrap_or_default();
    (result, pending)
}

impl Drop for QueuedReceipt {
    fn drop(&mut self) {
        let own = self.done.subscribe();
        let mut sessions = self.state.feishu_queued.lock().unwrap();
        if let Some(pending) = sessions.get_mut(&self.session_id) {
            pending.retain(|receipt| !receipt.same_channel(&own));
            if pending.is_empty() {
                sessions.remove(&self.session_id);
            }
        }
    }
}

async fn wait_for_queued(pending: &mut [tokio::sync::watch::Receiver<()>]) {
    for receipt in pending {
        let _ = receipt.changed().await;
    }
}

#[cfg(any(target_os = "macos", test))]
async fn send_explicit_reply(
    mut queued: Option<QueuedReceipt>,
    send: impl std::future::Future<Output = Result<(), String>>,
) {
    if let Some(receipt) = &mut queued {
        wait_for_queued(&mut receipt.earlier).await;
    }
    let _ = send.await;
}

pub(super) fn im_queue_owner(channel_id: &str, config: &AppConfig) -> Option<String> {
    let bot = &config.channels.feishu;
    (cfg!(target_os = "macos")
        && channel_id == "feishu"
        && !bot.app_id.trim().is_empty()
        && !bot.open_id.trim().is_empty())
    .then(|| feishu_queue_owner(config))
}

fn feishu_queue_owner(config: &AppConfig) -> String {
    let bot = &config.channels.feishu;
    super::agent_control::operation_id(
        &format!("feishu-queue:{}", bot.app_id.trim()),
        bot.open_id.trim(),
    )
}

fn deliver_msg_with_receipt(
    state: &Arc<ServerState>,
    channel_id: &str,
    (kind, session_id): (Option<AgentKind>, &str),
    content: &str,
    lang: Lang,
    receipt_config: Option<AppConfig>,
) -> Result<String, String> {
    let snapshot = state.agents.snapshot();
    let Some(record) = snapshot.as_array().into_iter().flatten().find(|row| {
        row["sessionId"] == session_id && kind.is_none_or(|kind| row["kind"] == kind.as_str())
    }) else {
        return Err(super::agent_control::message_refusal("notFound", lang));
    };
    use crate::agents::messenger::{MessageRequest, Sender};
    let channel = channel_id.to_string();
    let sender = Sender::Human {
        surface: format!("im:{channel}"),
        receipt_channel: Some(channel.clone()),
    };
    let target = agent_control::messenger(state, record, &agent_control::cached_chat)
        .ok_or_else(|| agent_control::message_refusal("notFound", lang))?;
    let first = target
        .can_send(&sender)
        .map_err(|reason| agent_control::message_refusal(reason, lang))?;
    let request = MessageRequest::new(target.kind, session_id, sender, content, vec![]);
    match first.send_hook(&request, &state.interject) {
        Some(sent @ DeliveryOutcome::HookQueued { .. }) => {
            broadcast_agents_state(state);
            return Ok(msg_receipt(sent, lang));
        }
        Some(DeliveryOutcome::Rejected { reason }) => {
            return Err(agent_control::message_refusal(&reason, lang))
        }
        _ => {}
    }
    // The outer guard covers the immediate reply. A native send can outlive it.
    let receipt_request = if receipt_config.is_some() {
        state
            .begin_feishu_request(channel_id)
            .map_err(|_| agent_control::message_refusal("nativeUnavailable", lang))?
    } else {
        None
    };
    let state = state.clone();
    tokio::spawn(async move {
        let _request = receipt_request;
        let config = receipt_config.as_ref();
        if config.is_some_and(|config| !status_binding_current(&state, &channel, config)) {
            return;
        }
        let sent = agent_control::deliver(&state, &request, &agent_control::LiveChats).await;
        let receipt = msg_receipt(sent, lang);
        let current = state.config_snapshot();
        let config = config.unwrap_or(&current);
        if !status_binding_current(&state, &channel, config) {
            return;
        }
        if let Err(error) = reply_channel_text(&channel, config, &receipt).await {
            log(&format!("cannot return message receipt: {error}"));
        }
    });
    Ok(crate::i18n::tr(lang, "autoChannel.msgSubmitting").into())
}

fn msg_receipt(sent: DeliveryOutcome, lang: Lang) -> String {
    use crate::i18n::tr;
    match sent {
        DeliveryOutcome::Delivered {
            tier: DeliveryTier::RexTerminal,
            ..
        }
        | DeliveryOutcome::NativeQueued {
            tier: DeliveryTier::RexTerminal,
            ..
        } => tr(lang, "autoChannel.msgTerminalSent").into(),
        DeliveryOutcome::Delivered { .. } => tr(lang, "autoChannel.msgDeliveredNow").into(),
        DeliveryOutcome::NativeQueued { .. } => tr(lang, "autoChannel.msgNativeQueued").into(),
        DeliveryOutcome::HookQueued { pending, .. } => {
            tr(lang, "autoChannel.msgQueued").replace("{n}", &pending.to_string())
        }
        DeliveryOutcome::Rejected { reason } if reason == "controlUnknown" => {
            agent_control::message_unknown(lang)
        }
        DeliveryOutcome::Unknown { .. } => agent_control::message_unknown(lang),
        DeliveryOutcome::Rejected { reason } => agent_control::message_refusal(&reason, lang),
    }
}

/// 排队插话被消费后，给各来源渠道回推一条「已阅读」回执（编号按当前快照现算）。仅在有待回执
/// 渠道时才 spawn（罕见），不拖慢 hook 热路径。
pub(super) fn spawn_read_receipts(
    state: &Arc<ServerState>,
    session_id: &str,
    receipts: crate::agents::interject::ReadReceipts,
    pending: PendingReceipts,
) {
    if receipts.channels.is_empty() {
        return;
    }
    #[cfg(test)]
    state
        .interject_receipt_trace
        .lock()
        .unwrap()
        .push((session_id.to_owned(), receipts.channels.clone()));
    tokio::spawn(read_receipts(
        state,
        session_id,
        receipts,
        pending,
        reply_channel_text,
    ));
}

fn read_receipts(
    state: &Arc<ServerState>,
    session_id: &str,
    receipts: crate::agents::interject::ReadReceipts,
    mut pending: PendingReceipts,
    send: impl AsyncFn(&str, &AppConfig, &str) -> Result<(), String>,
) -> impl std::future::Future<Output = ()> {
    // Queueing is complete. Protect the separate read notification from the
    // moment the hook hands it off until Feishu responds or the task is dropped.
    let crate::agents::interject::ReadReceipts {
        channels,
        feishu_owners,
        unscoped_feishu,
    } = receipts;
    let feishu = channels
        .iter()
        .find_map(|ch| state.begin_feishu_request(ch).transpose());
    let state = state.clone();
    let session_id = session_id.to_string();
    async move {
        let lang = Lang::current();
        // Numbered Feishu reads do not need title and terminal metadata for every agent.
        let snapshot = std::sync::LazyLock::new(|| state.agents.snapshot());
        let legacy_seq =
            || find_agent_by_session(&snapshot, &session_id).and_then(|r| r["seq"].as_u64());
        #[cfg(target_os = "macos")]
        let seq = if feishu_owners.is_empty() {
            legacy_seq()
        } else {
            state.agents.codex_read_seq(&session_id)
        };
        #[cfg(not(target_os = "macos"))]
        let seq = legacy_seq();
        let seq = seq.unwrap_or(0);
        let text =
            crate::i18n::tr(lang, "autoChannel.msgReadReceipt").replace("{id}", &seq.to_string());
        let config = state.config_snapshot();
        let separate = feishu.is_some();
        let read = async {
            if let Some(Ok(_request)) = feishu {
                wait_for_queued(&mut pending).await;
                // A batch may span a rebind. Check the current sender after the wait.
                let current = state.config_snapshot();
                let numbered = !feishu_owners.is_empty()
                    && current.channels.feishu.enabled
                    && feishu_owners.contains(&feishu_queue_owner(&current))
                    && crate::development::session::native_binding_allowed(
                        AgentKind::Codex,
                        &session_id,
                    );
                if unscoped_feishu || feishu_owners.is_empty() || numbered {
                    // An answer can consume restored input before a hook registers
                    // the evicted CLI. No other agent's number identifies that thread.
                    let receipt = if numbered && seq == 0 {
                        match lang {
                            Lang::Zh => "✅ Agent 已阅读你的插话。",
                            Lang::En => "✅ The Agent has read your message.",
                        }
                    } else {
                        text.as_str()
                    };
                    let _ = send("feishu", &current, receipt).await;
                }
            }
        };
        let others = async {
            for ch in channels {
                if separate && ch == "feishu" {
                    continue;
                }
                // A phone is told through its gateway; it words the receipt itself.
                if let Some(phone_id) = super::ios_agents::receipt_phone(&ch) {
                    let kind = if feishu_owners.is_empty() {
                        find_agent_by_session(&snapshot, &session_id)
                            .and_then(|rec| rec.get("kind").and_then(|v| v.as_str()))
                            .and_then(AgentKind::parse)
                    } else {
                        Some(AgentKind::Codex)
                    };
                    let key = kind.map(|kind| super::ios_agents::agent_key(kind, &session_id));
                    if let (Some(key), Some(gateway)) = (key, ios_gateway(&state)) {
                        gateway.interject_consumed(phone_id, &key);
                    }
                    continue;
                }
                let _ = send(&ch, &config, &text).await;
            }
        };
        tokio::join!(read, others);
    }
}

// Drive exactly one poll at each boundary with no timers or executor races.
#[cfg(all(test, target_os = "macos"))]
fn receipt_ready(send: std::pin::Pin<&mut impl std::future::Future<Output = ()>>) -> bool {
    use std::task::{Context, Waker};
    send.poll(&mut Context::from_waker(Waker::noop()))
        .is_ready()
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn idle_exit_rejects_feishu_commands_before_their_first_reply() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    state.active.store(0, Ordering::SeqCst);
    {
        let mut config = state.config.lock().unwrap();
        config.channels.auto_activation = false;
        let bot = &mut config.channels.feishu;
        bot.enabled = true;
        bot.base_url = "http://127.0.0.1:0".into();
        bot.app_id = "idle-exit".into();
        bot.app_secret = "test".into();
        bot.open_id = "owner".into();
    }
    // A missing ID would require a refusal reply without creating a claim on disk.
    let event = serde_json::json!({
        "sender": {"sender_id": {"open_id": "owner"}},
        "message": {"chat_type": "p2p", "message_type": "text"}
    });
    assert!(begin_idle_exit(&state, Duration::ZERO));
    // No executor or I/O driver: all three handlers must return on their first poll.
    for command in ["/status", "/status 7", "/msg 7 hello"] {
        let mut request = std::pin::pin!(handle_inbound(&state, "feishu", Some(command), &event));
        assert!(receipt_ready(request.as_mut()), "{command}");
        assert_eq!(state.active.load(Ordering::SeqCst), 0);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn idle_exit_skips_only_feishu_in_a_mixed_read_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    state.active.store(0, Ordering::SeqCst);
    assert!(begin_idle_exit(&state, Duration::ZERO));

    // A skipped Feishu notification must not wait on its outstanding queue receipt.
    let (_outstanding, pending) = tokio::sync::watch::channel(());
    let sent = Mutex::new(Vec::new());
    let mut reads = std::pin::pin!(read_receipts(
        &state,
        "session",
        crate::agents::interject::ReadReceipts {
            channels: vec!["slack".into(), "feishu".into(), "telegram".into()],
            ..Default::default()
        },
        vec![pending],
        async |ch: &str, _: &AppConfig, _: &str| {
            sent.lock().unwrap().push(ch.to_owned());
            Ok(())
        },
    ));
    assert!(receipt_ready(reads.as_mut()));
    assert_eq!(*sent.lock().unwrap(), ["slack", "telegram"]);
    assert_eq!(state.active.load(Ordering::SeqCst), 0);
}

#[cfg(all(test, target_os = "macos"))]
fn queue_numbered_for_test(state: &Arc<ServerState>, sid: &str, text: &str) -> QueuedReceipt {
    QueuedReceipt::append(
        state,
        sid,
        text,
        (
            &feishu_queue_owner(&state.config_snapshot()),
            &uuid::Uuid::new_v4().to_string(),
        ),
        Lang::En,
        None,
        || true,
    )
    .expect("queue numbered message")
    .1
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn an_empty_hook_returns_immediately_and_a_stale_poll_cannot_consume_later_feishu_messages() {
    use crate::agents::interject::PollOutcome;
    use crate::agents::{result::observation, LifecycleEvent};

    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    let sid = "test/empty-hook";
    let kind = AgentKind::Codex;
    let apply = |event, id: &str| {
        let report = observation(kind, event, Some(&serde_json::json!({"turn_id": id})));
        assert!(
            state
                .agents
                .apply_observed(kind, event, sid, None, None, 0, Some(&report))
                .accepted
        );
    };
    let poll = |id: &str| {
        let report = observation(
            kind,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({"turn_id": id})),
        );
        state
            .agents
            .with_codex_poll_for(sid, &report, false, |turn, _| {
                take_with_receipts(&state, sid, || {
                    state.interject.poll_for_turn(sid, turn, false)
                })
            })
    };

    apply(LifecycleEvent::TurnStart, "first");
    assert!(matches!(poll("first"), Some((PollOutcome::None, _))));
    apply(LifecycleEvent::TurnEnd, "first");
    apply(LifecycleEvent::TurnStart, "second");
    let _first = queue_numbered_for_test(&state, sid, "one");
    let _second = queue_numbered_for_test(&state, sid, "two");
    assert!(poll("first").is_none());
    let Some((
        PollOutcome::Message {
            delivery,
            receipt_channels,
        },
        pending,
    )) = poll("second")
    else {
        panic!("the current hook must receive both messages");
    };
    assert_eq!(delivery.text, "one\n\ntwo");
    assert_eq!(receipt_channels, ["feishu"]);
    assert_eq!(pending.len(), 2);
    assert_eq!(state.interject.pending_for(sid, QueueScope::Codex), 0);
    assert!(matches!(poll("second"), Some((PollOutcome::None, _))));
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn restored_codex_answer_sends_an_unnumbered_read_before_the_first_poll() {
    let sid = "test/restored";
    for (other_agent, rebind) in [(false, false), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let state = restored_codex_queue(dir.path(), sid);
        if other_agent {
            state
                .agents
                .upsert_working(AgentKind::Claude, sid, None, None);
        }
        assert_eq!(state.agents.codex_read_seq(sid), None);
        let guard = Arc::new(());
        let batch =
            state
                .interject
                .reserve_answer(sid, QueueScope::Codex, Arc::downgrade(&guard), None);
        assert_eq!(batch.numbered_ids.len(), 1);
        let receipts = state
            .interject
            .remove_delivered(sid, QueueScope::Codex, &batch.numbered_ids)
            .unwrap();
        let sent = Mutex::new(Vec::new());
        let (queued, pending) = tokio::sync::watch::channel(());
        let mut read = Box::pin(read_receipts(
            &state,
            sid,
            receipts,
            vec![pending],
            async |channel: &str, to: &AppConfig, text: &str| {
                assert_eq!(channel, "feishu");
                assert_eq!(to.channels.feishu.app_id, "example");
                assert_eq!(to.channels.feishu.open_id, "sender");
                sent.lock().unwrap().push(text.to_owned());
                Ok(())
            },
        ));
        assert!(!receipt_ready(read.as_mut()));
        if rebind {
            state.config.lock().unwrap().channels.feishu.open_id = "other".into();
        }
        drop(queued);
        read.await;
        if rebind {
            assert!(sent.lock().unwrap().is_empty());
        } else {
            let expected = match Lang::current() {
                Lang::Zh => "✅ Agent 已阅读你的插话。",
                Lang::En => "✅ The Agent has read your message.",
            };
            assert_eq!(*sent.lock().unwrap(), [expected]);
        }
        assert_eq!(state.agents.codex_read_seq(sid), None);
        assert!(!state.agents.knows_session(AgentKind::Codex, sid));
    }
}

#[cfg(all(test, target_os = "macos"))]
fn restored_codex_queue(dir: &std::path::Path, sid: &str) -> Arc<ServerState> {
    let state = test_state(dir);
    let mut config = state.config_snapshot();
    let bot = &mut config.channels.feishu;
    bot.enabled = true;
    bot.app_id = "example".into();
    bot.app_secret = "secret".into();
    bot.open_id = "sender".into();
    state.interject.reserve_feishu_append()(
        sid,
        "queued",
        &feishu_queue_owner(&config),
        &uuid::Uuid::new_v4().to_string(),
    )
    .unwrap();
    drop(state);

    let state = test_state(dir);
    *state.config.lock().unwrap() = config;
    state
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn restored_codex_read_reserves_the_current_number_before_tool_registration() {
    use crate::agents::{interject::PollOutcome, result::Observation, LifecycleEvent};

    let dir = tempfile::tempdir().unwrap();
    let sid = "test/restored";
    let state = restored_codex_queue(dir.path(), sid);
    // Another agent already has number 1 and even shares the opaque session ID.
    let agents = &state.agents;
    agents.upsert_working(AgentKind::Claude, sid, None, None);
    assert!(matches!(state.interject.poll(sid), PollOutcome::None));
    let mut report = Observation {
        turn_id: Some("first".into()),
        tool_started: true,
        subagent: true,
        ..Default::default()
    };
    assert!(agents.with_codex_poll(sid, &report, |_, _| ()).is_none());
    assert_eq!(agents.codex_read_seq(sid), None);
    report.subagent = false;
    let (outcome, first) = agents
        .with_codex_poll(sid, &report, |turn, display| {
            (state.interject.poll_for_turn(sid, turn, false), display)
        })
        .unwrap();
    let PollOutcome::Message {
        delivery,
        receipt_channels,
    } = outcome
    else {
        panic!("the first tool must receive the restored input")
    };
    assert!(state.interject.checkpoint_hook(sid, &delivery));
    let receipts = delivery.read_receipts(receipt_channels);
    state.interject.commit_hook(sid, delivery);
    state.interject.persist();
    // Complete the read before either tool has finished its optional metadata lookup.
    let latest = agents
        .with_codex_poll(sid, &report, |_, display| display)
        .unwrap();
    assert_eq!(first.strong_count(), 0);
    let sent = Mutex::new(Vec::new());
    let active = state.active.load(Ordering::SeqCst);
    let read = read_receipts(
        &state,
        sid,
        receipts,
        Vec::new(),
        async |channel: &str, to: &AppConfig, text: &str| {
            assert_eq!(channel, "feishu");
            assert_eq!(to.channels.feishu.open_id, "sender");
            sent.lock().unwrap().push(text.to_owned());
            Ok(())
        },
    );
    assert_eq!(state.active.load(Ordering::SeqCst), active + 1);
    read.await;
    assert_eq!(state.active.load(Ordering::SeqCst), active);
    let expected =
        crate::i18n::tr(Lang::current(), "autoChannel.msgReadReceipt").replace("{id}", "2");
    assert_eq!(*sent.lock().unwrap(), [expected]);
    assert_eq!(agents.codex_read_seq(sid), Some(2));
    assert!(agents.begin_codex_check(sid).is_none());
    assert!(!agents.knows_session(AgentKind::Codex, sid));

    agents.upsert_working(AgentKind::Claude, "other", None, None);
    assert!(
        agents
            .apply_observed_after_poll(
                AgentKind::Codex,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                0,
                Some(&report),
                Some(&latest),
            )
            .accepted
    );
    let rows = agents.snapshot();
    assert_eq!(
        crate::autochannel::find_by_seq(&rows, 2).unwrap()["kind"],
        "codex"
    );
    assert_eq!(
        crate::autochannel::find_by_seq(&rows, 3).unwrap()["sessionId"],
        "other"
    );
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn feishu_read_waits_for_every_queued_reply_without_holding_other_channels() {
    use crate::agents::interject::PollOutcome;

    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    {
        let mut config = state.config.lock().unwrap();
        let bot = &mut config.channels.feishu;
        bot.enabled = true;
        bot.app_id = "example".into();
        bot.open_id = "sender".into();
    }
    let sid = "working";
    state
        .agents
        .upsert_working(AgentKind::Codex, sid, None, None);
    let queue = || queue_numbered_for_test(&state, sid, "hello");
    let first = queue();
    let second = queue();
    state
        .interject
        .append(sid, "world", Vec::new(), Some("slack"));
    let (outcome, pending) = take_with_receipts(&state, sid, || state.interject.poll_codex(sid));
    let PollOutcome::Message {
        receipt_channels,
        delivery,
    } = outcome
    else {
        panic!("the hook must not wait for a receipt")
    };
    assert_eq!(receipt_channels, ["feishu", "slack"]);
    // A new append while the hook is writing to IPC belongs to the next batch.
    let _later = queue();
    let sent = Mutex::new(Vec::new());
    let active = state.active.load(Ordering::SeqCst);
    let mut reads = std::pin::pin!(read_receipts(
        &state,
        sid,
        delivery.read_receipts(receipt_channels),
        pending,
        async |ch: &str, _: &AppConfig, _: &str| {
            sent.lock().unwrap().push(ch.to_owned());
            Ok(())
        },
    ));
    for reply in [second, first] {
        assert!(
            !receipt_ready(reads.as_mut()),
            "read sent while a queued reply is outstanding"
        );
        assert_eq!(state.active.load(Ordering::SeqCst), active + 1);
        assert_eq!(*sent.lock().unwrap(), ["slack"]);
        drop(reply);
    }
    assert!(
        receipt_ready(reads.as_mut()),
        "read waited for an unconsumed append"
    );
    assert_eq!(state.active.load(Ordering::SeqCst), active);
    assert_eq!(*sent.lock().unwrap(), ["slack", "feishu"]);
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn feishu_queue_replies_survive_a_cancelled_predecessor_and_a_failed_send() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    for sid in ["one", "other"] {
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
    }
    let queue = |sid| Some(queue_numbered_for_test(&state, sid, "hello"));
    let mut first = Box::pin(send_explicit_reply(queue("one"), std::future::pending()));
    assert!(!receipt_ready(first.as_mut()));
    let middle = queue("one");
    let mut failed = std::pin::pin!(send_explicit_reply(queue("one"), async {
        Err("offline".into())
    }));
    let mut last = std::pin::pin!(send_explicit_reply(queue("one"), async { Ok(()) }));
    let mut other = std::pin::pin!(send_explicit_reply(queue("other"), async { Ok(()) }));
    assert!(receipt_ready(other.as_mut()));
    assert!(!receipt_ready(failed.as_mut()));
    drop(middle);
    assert!(!receipt_ready(failed.as_mut()));
    drop(first);
    assert!(!receipt_ready(last.as_mut()));
    assert!(receipt_ready(failed.as_mut()));
    assert!(receipt_ready(last.as_mut()));
    assert!(state.feishu_queued.lock().unwrap().is_empty());
}

/// Show the pending text and attachment names for the selected agent.
pub(super) fn msg_echo_text(
    state: &Arc<ServerState>,
    session_id: &str,
    scope: QueueScope,
    feishu_owner: Option<&str>,
    lang: Lang,
) -> String {
    let (mut full, n, files) = state.interject.view_im(session_id, scope, feishu_owner);
    if full.is_empty() {
        full = files
            .iter()
            .map(|f| format!("- {}", f.name))
            .collect::<Vec<_>>()
            .join("\n");
    }
    pending_text((n, full), lang)
}

fn pending_text((n, full): (usize, String), lang: Lang) -> String {
    if full.is_empty() {
        crate::i18n::tr(lang, "autoChannel.msgNone").to_string()
    } else {
        format!(
            "{}\n{}",
            crate::i18n::tr(lang, "autoChannel.msgEchoHeader").replace("{n}", &n.to_string()),
            full
        )
    }
}

/// Whether this session has a native message channel or a working interjection hook.
pub(super) fn can_message_session(
    state: &Arc<ServerState>,
    snapshot: &serde_json::Value,
    session_id: &str,
) -> bool {
    find_agent_by_session(snapshot, session_id)
        .is_some_and(|record| super::agent_control::can_send(state, record).ok)
}

/// Messageable sessions for the text fallback of the IM picker.
pub(super) fn messageable_agent_lines(
    state: &Arc<ServerState>,
    snapshot: &serde_json::Value,
    lang: Lang,
) -> Vec<String> {
    snapshot
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| super::agent_control::can_send(state, record).ok)
        .map(|record| {
            let seq = record.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
            format!(
                "[{}] {}",
                seq,
                crate::autochannel::kind_title_project(record, lang)
            )
        })
        .collect()
}

/// Usage text plus the current messageable sessions and their stable numbers.
pub(super) fn msg_usage_hint(state: &Arc<ServerState>, channel_id: &str, lang: Lang) -> String {
    let prefix = crate::autochannel::cmd_prefix(channel_id);
    let mut out = crate::i18n::tr(lang, "autoChannel.msgUsage").replace("{p}", prefix);
    let snapshot = state.agents.snapshot();
    let lines = messageable_agent_lines(state, &snapshot, lang);
    out.push_str("\n\n");
    if lines.is_empty() {
        out.push_str(crate::i18n::tr(lang, "select.msgNoWorking"));
    } else {
        out.push_str(&lines.join("\n"));
    }
    out
}

/// An unnumbered message goes to the sole followed, messageable session or opens a picker.
pub(super) async fn handle_msg_auto(
    state: &Arc<ServerState>,
    channel_id: &str,
    content: String,
    config: &AppConfig,
    lang: Lang,
) {
    let snapshot = state.agents.snapshot();
    let watching = watching_sessions(state, channel_id);
    // An explicit sole follow identifies the destination when its channel is available.
    if watching.len() == 1 {
        if let Some(sid) = watching.iter().next().cloned() {
            if can_message_session(state, &snapshot, &sid) {
                let text = deliver_msg(state, channel_id, &sid, &content, lang)
                    .unwrap_or_else(|message| message);
                let _ = reply_channel_text(channel_id, config, &text).await;
                return;
            }
        }
    }
    // Otherwise offer every messageable destination, preserving follow badges.
    let opts = crate::select::msg_options(&snapshot, &watching, now_secs(), lang, |record| {
        super::agent_control::can_send(state, record).ok
    });
    if opts.is_empty() {
        let _ = reply_channel_text(
            channel_id,
            config,
            crate::i18n::tr(lang, "select.msgNoWorking"),
        )
        .await;
        return;
    }
    let sent = send_agent_picker(
        state,
        channel_id,
        config,
        PickerKind::Msg,
        crate::select::title_msg(lang),
        opts,
        Some(content),
        lang,
    )
    .await;
    if !sent {
        // 发卡失败（非支持渠道 / API 失败）：回工作中列表兜底，用户可 `/msg <编号> <内容>` 定向。
        let text = msg_usage_hint(state, channel_id, lang);
        let _ = reply_channel_text(channel_id, config, &text).await;
    }
}

/// `/msg-clear <编号>`（`/撤回`）：清空该 agent 的待送达插话 + 回执。
async fn handle_msg_clear_cmd(
    state: &Arc<ServerState>,
    channel_id: &str,
    sel: Option<u64>,
    request: &mut Option<FeishuRequest>,
    config: &AppConfig,
    lang: Lang,
) {
    let Some((kind, sid)) = resolve_msg_target(
        state,
        channel_id,
        sel,
        &MsgAction::Withdraw,
        request,
        config,
        lang,
    )
    .await
    else {
        return;
    };
    if !status_binding_current(state, channel_id, config) {
        return;
    }
    let owner = im_queue_owner(channel_id, config);
    let text = match state
        .interject
        .clear_im(&sid, kind.into(), owner.as_deref())
    {
        Ok(true) => {
            broadcast_agents_state(state);
            crate::i18n::tr(lang, "autoChannel.msgCleared")
        }
        Ok(false) => crate::i18n::tr(lang, "autoChannel.msgNone"),
        Err(error) => {
            log(&format!("IM withdrawal failed: {error:#}"));
            match lang {
                Lang::Zh => "撤回失败，无法保存待送达队列。请先检查队列再继续发送。",
                Lang::En => "Withdrawal failed. The queue could not be saved. Check pending messages before sending more.",
            }
        }
    };
    if status_binding_current(state, channel_id, config) {
        let _ = reply_channel_text(channel_id, config, text).await;
    }
}

pub(super) async fn start_new_task_flow(
    state: &Arc<ServerState>,
    channel_id: &str,
    config: &AppConfig,
    lang: Lang,
) {
    // `/new` always makes its source IM the active slot, independently of auto-activation.
    let _ = set_active_channel(state, channel_id).await;
    if let Err(block) = task_gate_now(config) {
        let text = match (block, lang) {
            (TaskBlock::Disabled, Lang::Zh) => {
                "尚未允许从手机 / IM 创建 Agent 任务。请先在设置中打开「允许从手机 / IM 创建 Agent 任务」。"
            }
            (TaskBlock::Disabled, Lang::En) => {
                "Creating Agent tasks from phone or IM is not allowed yet. Turn on \"Allow creating Agent tasks from phone or IM\" in Settings first."
            }
            (TaskBlock::NotReady, Lang::Zh) => {
                "功能尚未就绪：请在设置中重新保存此功能，以启用 Daemon 保活与登录项。"
            }
            (TaskBlock::NotReady, Lang::En) => {
                "This feature is not ready. Save it again in Settings to enable daemon keepalive and its login item."
            }
            (TaskBlock::NoTerminal, Lang::Zh) => {
                "没有找到受支持的系统终端（macOS Terminal.app 或 Windows 终端 / 控制台）。"
            }
            (TaskBlock::NoTerminal, Lang::En) => {
                "No supported system terminal was found (macOS Terminal.app or Windows terminal/console)."
            }
        };
        let _ = reply_channel_text(channel_id, config, text).await;
        return;
    }
    let probed = tokio::task::spawn_blocking(|| {
        (
            crate::agents::workspaces::refresh(),
            // Only families `/new` can start: the diagnostics below are shown to the user.
            crate::integrations::agent_launch::launchable_readiness(),
            crate::integrations::agent_start::LaunchStatuses::read(),
        )
    })
    .await
    .ok();
    let Some((workspaces, readiness, statuses)) = probed else {
        let _ = reply_channel_text(
            channel_id,
            config,
            "Failed to check this Mac's workspaces and Agents",
        )
        .await;
        return;
    };
    if workspaces.is_empty() {
        let text = match lang {
            Lang::Zh => {
                "没有找到可用工作目录。请先在电脑上的 Agent 中打开一个项目，或在设置中添加目录。"
            }
            Lang::En => {
                "No workspace is available. Open a project in a local Agent or add one in Settings."
            }
        };
        let _ = reply_channel_text(channel_id, config, text).await;
        return;
    }
    // The one rule every surface shares decides whether there is anything to pick; Codex, Cursor
    // and Antigravity have a route besides the CLI, so their routes explain a miss, not the CLI's
    // lines.
    let startable = readiness
        .iter()
        .any(|item| crate::integrations::agent_start::startable(item, &statuses));
    if !startable {
        let diagnostics = readiness
            .iter()
            .map(|item| match item.kind {
                AgentKind::Codex => statuses.codex.description(lang),
                AgentKind::Cursor => statuses.cursor.description(lang),
                AgentKind::Antigravity => statuses.antigravity.description(lang),
                AgentKind::Dsh => statuses.dsh.description(lang),
                _ => item.diagnostics.join("\n"),
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let title = match lang {
            Lang::Zh => "没有已就绪的 Agent。",
            Lang::En => "No Agent is ready.",
        };
        let _ = reply_channel_text(channel_id, config, &format!("{title}\n{diagnostics}")).await;
        return;
    }
    let options = task_workspace_options(workspaces, true, lang);
    let sent = send_agent_picker(
        state,
        channel_id,
        config,
        PickerKind::TaskWorkspace,
        crate::select::title_task_workspace(lang),
        options,
        Some(
            serde_json::to_string(&TaskPickerPayload {
                target: None,
                workspace: String::new(),
                kind: String::new(),
            })
            .unwrap_or_default(),
        ),
        lang,
    )
    .await;
    if !sent {
        let _ = reply_channel_text(channel_id, config, "Failed to send workspace picker").await;
    }
}

pub(super) fn task_workspace_options(
    workspaces: Vec<crate::agents::workspaces::Workspace>,
    recent_only: bool,
    lang: Lang,
) -> Vec<crate::select::SelectOption> {
    let total = workspaces.len();
    let visible = if recent_only { total.min(5) } else { total };
    let mut options: Vec<_> = workspaces
        .into_iter()
        .take(visible)
        .map(|workspace| {
            let parent = std::path::Path::new(&workspace.path)
                .parent()
                .map(|path| path.to_string_lossy().to_string())
                .unwrap_or_default();
            let home = crate::paths::home().to_string_lossy().to_string();
            let parent = parent
                .strip_prefix(&home)
                .map(|rest| format!("~{rest}"))
                .unwrap_or(parent);
            crate::select::SelectOption {
                id: workspace.path.clone(),
                dot: None,
                seq: None,
                primary: if workspace.pinned {
                    format!("★ {}", workspace.label)
                } else {
                    workspace.label
                },
                badge: None,
                elapsed: None,
                secondary: (!parent.is_empty()).then_some(parent),
            }
        })
        .collect();
    if recent_only && total > visible {
        options.push(crate::select::SelectOption {
            id: crate::select::MORE_OPTION_ID.to_string(),
            dot: None,
            seq: None,
            primary: match lang {
                Lang::Zh => "显示更多工作目录",
                Lang::En => "Show more workspaces",
            }
            .into(),
            badge: None,
            elapsed: None,
            secondary: Some(match lang {
                Lang::Zh => format!("还有 {} 个", total - visible),
                Lang::En => format!("{} more", total - visible),
            }),
        });
    }
    options
}

pub(super) async fn continue_task_picker(
    state: &Arc<ServerState>,
    channel_id: &str,
    picker: &PickerEntry,
    selected_id: &str,
    config: &AppConfig,
    lang: Lang,
) {
    if matches!(
        picker.kind,
        PickerKind::ForkSource | PickerKind::ForkPermission
    ) {
        continue_fork_picker(state, channel_id, picker, selected_id, config, lang).await;
        return;
    }
    if picker.kind == PickerKind::TaskInputSource {
        let Some(source): Option<TaskInputSourcePayload> = picker
            .payload
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok())
        else {
            return;
        };
        if selected_id == TASK_MANUAL_ACTION_ID {
            start_task_input_form(
                state,
                channel_id,
                source.task,
                source.permission,
                Vec::new(),
                None,
                None,
                config,
                lang,
            )
            .await;
            return;
        }
        let Some(todo_id) = selected_id.strip_prefix(TASK_TODO_ACTION_PREFIX) else {
            return;
        };
        let Some(todo) = source.todos.iter().find(|todo| todo.id == todo_id).cloned() else {
            return;
        };
        start_task_input_form(
            state,
            channel_id,
            source.task,
            source.permission,
            Vec::new(),
            None,
            Some(todo),
            config,
            lang,
        )
        .await;
        return;
    }
    let mut payload: TaskPickerPayload = picker
        .payload
        .as_deref()
        .and_then(|value| serde_json::from_str(value).ok())
        .unwrap_or(TaskPickerPayload {
            target: None,
            workspace: String::new(),
            kind: String::new(),
        });
    match picker.kind {
        PickerKind::TaskWorkspace => {
            if selected_id == crate::select::MORE_OPTION_ID {
                let workspaces = crate::agents::workspaces::list()
                    .into_iter()
                    .filter(|workspace| {
                        !workspace.hidden && std::path::Path::new(&workspace.path).is_dir()
                    })
                    .collect();
                let options = task_workspace_options(workspaces, false, lang);
                let _ = send_agent_picker(
                    state,
                    channel_id,
                    config,
                    PickerKind::TaskWorkspace,
                    crate::select::title_task_workspace(lang),
                    options,
                    picker.payload.clone(),
                    lang,
                )
                .await;
                return;
            }
            if !std::path::Path::new(selected_id).is_dir() {
                let _ = reply_channel_text(channel_id, config, "Workspace is no longer available")
                    .await;
                return;
            }
            payload.workspace = selected_id.to_string();
            let statuses = crate::integrations::agent_start::LaunchStatuses::read();
            let options = crate::integrations::agent_launch::launchable_readiness()
                .into_iter()
                .filter(|item| crate::integrations::agent_start::startable(item, &statuses))
                .map(|item| crate::select::SelectOption {
                    id: item.kind.as_str().to_string(),
                    dot: None,
                    seq: None,
                    primary: item.label,
                    badge: None,
                    elapsed: None,
                    secondary: Some(match item.kind {
                        AgentKind::Codex => statuses.codex.description(lang),
                        // The terminal route keeps the line it always had; only the Agents
                        // window needs saying.
                        AgentKind::Cursor
                            if statuses.cursor.target
                                == Some(crate::codex_desktop::LaunchTarget::Desktop) =>
                        {
                            statuses.cursor.description(lang)
                        }
                        // Its only route today is the App, and it says so.
                        AgentKind::Antigravity => statuses.antigravity.description(lang),
                        // A running host or `dsh web` in a terminal: the line says which.
                        AgentKind::Dsh => statuses.dsh.description(lang),
                        _ => format!(
                            "{} · {}",
                            item.integration_mode,
                            item.executable.unwrap_or_default()
                        ),
                    }),
                })
                .collect();
            let _ = send_agent_picker(
                state,
                channel_id,
                config,
                PickerKind::TaskAgent,
                crate::select::title_task_agent(lang),
                options,
                Some(serde_json::to_string(&payload).unwrap_or_default()),
                lang,
            )
            .await;
        }
        PickerKind::TaskAgent => {
            let Some(kind) = AgentKind::parse(selected_id) else {
                return;
            };
            payload.kind = kind.as_str().into();
            let ready = crate::integrations::agent_start::startable_now(
                &crate::integrations::agent_launch::readiness(kind),
            );
            if !ready {
                let _ =
                    reply_channel_text(channel_id, config, "Selected task location is unavailable")
                        .await;
                return;
            }
            if !crate::integrations::agent_launch::permission_choice(kind) {
                start_task_input(
                    state,
                    channel_id,
                    payload,
                    crate::integrations::agent_launch::LaunchPermission::AgentDefault,
                    config,
                    lang,
                )
                .await;
                return;
            }
            match config.agent_tasks.permission_prompt {
                crate::config::AgentTaskPermission::Ask => {
                    // In the Antigravity App "Agent default" is the folder's whitelist, which is
                    // not what the words say anywhere else, so the card says what it means.
                    let in_app = kind == AgentKind::Antigravity
                        && crate::antigravity_desktop::launch_status(false).target
                            == Some(crate::codex_desktop::LaunchTarget::Desktop);
                    let options = vec![
                        crate::select::SelectOption {
                            id: "agent-default".into(),
                            dot: None,
                            seq: None,
                            primary: match lang {
                                Lang::Zh => "Agent 默认",
                                Lang::En => "Agent default",
                            }
                            .into(),
                            badge: None,
                            elapsed: None,
                            secondary: Some(
                                match (in_app, lang) {
                                    (true, Lang::Zh) => {
                                        "只做该文件夹已允许的操作，其余自动拒绝"
                                    }
                                    (true, Lang::En) => {
                                        "Only what the folder allows; anything else is declined"
                                    }
                                    (false, Lang::Zh) => "不附加权限覆盖参数",
                                    (false, Lang::En) => "Do not override Agent permissions",
                                }
                                .into(),
                            ),
                        },
                        crate::select::SelectOption {
                            id: "yolo".into(),
                            dot: None,
                            seq: None,
                            primary: "YOLO".into(),
                            badge: Some(
                                match lang {
                                    Lang::Zh => "危险",
                                    Lang::En => "Danger",
                                }
                                .into(),
                            ),
                            elapsed: None,
                            secondary: Some(
                                match (in_app, lang) {
                                    (true, Lang::Zh) => {
                                        "为该文件夹建一个宽授权 sidecar：命令、读写文件、联网都不再询问"
                                    }
                                    (true, Lang::En) => {
                                        "Makes a wide-grant sidecar for the folder: commands, file access and the network are not asked about"
                                    }
                                    (false, Lang::Zh) => "自动批准操作并绕过沙箱限制",
                                    (false, Lang::En) => {
                                        "Auto-approve operations and bypass sandbox restrictions"
                                    }
                                }
                                .into(),
                            ),
                        },
                    ];
                    let _ = send_agent_picker(
                        state,
                        channel_id,
                        config,
                        PickerKind::TaskPermission,
                        crate::select::title_task_permission(lang),
                        options,
                        Some(serde_json::to_string(&payload).unwrap_or_default()),
                        lang,
                    )
                    .await;
                }
                crate::config::AgentTaskPermission::AgentDefault => {
                    start_task_input(
                        state,
                        channel_id,
                        payload,
                        crate::integrations::agent_launch::LaunchPermission::AgentDefault,
                        config,
                        lang,
                    )
                    .await;
                }
                crate::config::AgentTaskPermission::Yolo => {
                    start_task_input(
                        state,
                        channel_id,
                        payload,
                        crate::integrations::agent_launch::LaunchPermission::Yolo,
                        config,
                        lang,
                    )
                    .await;
                }
            }
        }
        PickerKind::TaskPermission => {
            let permission = match selected_id {
                "agent-default" => {
                    crate::integrations::agent_launch::LaunchPermission::AgentDefault
                }
                "yolo" => crate::integrations::agent_launch::LaunchPermission::Yolo,
                _ => return,
            };
            start_task_input(state, channel_id, payload, permission, config, lang).await;
        }
        PickerKind::TaskInputSource => {}
        _ => {}
    }
}

pub(super) async fn start_task_input(
    state: &Arc<ServerState>,
    channel_id: &str,
    payload: TaskPickerPayload,
    permission: crate::integrations::agent_launch::LaunchPermission,
    config: &AppConfig,
    lang: Lang,
) {
    let project = crate::project::detect_from(std::path::Path::new(&payload.workspace));
    crate::todo_sync::service::before_read(&project);
    let mut todos = crate::todos::list(&project);
    let overflow_note = crate::todos::overflow_note(todos.len(), lang);
    todos.truncate(crate::todos::MAX_OPTION_TODOS);
    if channel_id == "telegram" && !todos.is_empty() {
        let mut options = Vec::with_capacity(todos.len() + 1);
        options.push(crate::select::SelectOption {
            id: TASK_MANUAL_ACTION_ID.into(),
            dot: None,
            seq: None,
            primary: match lang {
                Lang::Zh => "输入新任务",
                Lang::En => "Enter a new task",
            }
            .into(),
            badge: None,
            elapsed: None,
            secondary: Some(
                match lang {
                    Lang::Zh => "回复 ForceReply 输入任务",
                    Lang::En => "Reply to a ForceReply prompt",
                }
                .into(),
            ),
        });
        options.extend(
            todos
                .iter()
                .enumerate()
                .map(|(index, todo)| crate::select::SelectOption {
                    id: format!("{TASK_TODO_ACTION_PREFIX}{}", todo.id),
                    dot: None,
                    seq: Some((index + 1) as u64),
                    primary: task_todo_label(todo, lang),
                    badge: None,
                    elapsed: None,
                    secondary: None,
                }),
        );
        let title = match overflow_note.as_deref() {
            Some(note) => format!("{} · {note}", crate::select::title_task_input_source(lang)),
            None => crate::select::title_task_input_source(lang),
        };
        let source = TaskInputSourcePayload {
            task: payload,
            permission,
            todos,
            overflow_note,
        };
        let sent = send_agent_picker(
            state,
            channel_id,
            config,
            PickerKind::TaskInputSource,
            title,
            options,
            Some(serde_json::to_string(&source).unwrap_or_default()),
            lang,
        )
        .await;
        if !sent {
            let _ =
                reply_channel_text(channel_id, config, "Failed to send task source picker").await;
        }
        return;
    }
    start_task_input_form(
        state,
        channel_id,
        payload,
        permission,
        todos,
        overflow_note,
        None,
        config,
        lang,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn start_task_input_form(
    state: &Arc<ServerState>,
    channel_id: &str,
    payload: TaskPickerPayload,
    permission: crate::integrations::agent_launch::LaunchPermission,
    todos: Vec<crate::todos::TodoEntry>,
    overflow_note: Option<String>,
    selected_todo: Option<crate::todos::TodoEntry>,
    config: &AppConfig,
    lang: Lang,
) {
    use crate::models::{
        ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmFieldKind, ConfirmInput,
        ConfirmPresentation, ConfirmSpec,
    };
    let Some(kind) = AgentKind::parse(&payload.kind) else {
        return;
    };
    let todo_confirmation = selected_todo.is_some();
    let has_todo_choices = !todos.is_empty();
    let permission_label = match permission {
        crate::integrations::agent_launch::LaunchPermission::AgentDefault => match lang {
            Lang::Zh => "Agent 默认",
            Lang::En => "Agent default",
        },
        crate::integrations::agent_launch::LaunchPermission::Yolo => "YOLO",
    };
    let title = match (todo_confirmation, lang) {
        (true, Lang::Zh) => "确认 TODO 任务",
        (true, Lang::En) => "Confirm the TODO task",
        (false, Lang::Zh) => "输入新任务",
        (false, Lang::En) => "Enter the new task",
    };
    let workspace_label = crate::autochannel::project_name(&payload.workspace)
        .unwrap_or_else(|| payload.workspace.clone());
    let mut task_prompt = match (selected_todo.as_ref(), lang) {
        (Some(todo), Lang::Zh) => format!(
            "**将启动以下 TODO；可直接启动，或回复本卡补充说明。**\n\n{}\n\n- **Agent：** {}\n- **工作目录：** {}\n- **权限模式：** {}\n\n提交后将在 Mac 上通过新 Terminal 窗口启动 Agent。",
            todo.text,
            kind.label(),
            workspace_label,
            permission_label
        ),
        (Some(todo), Lang::En) => format!(
            "**Start this TODO directly, or reply with extra instructions first.**\n\n{}\n\n- **Agent:** {}\n- **Workspace:** {}\n- **Permission mode:** {}\n\nSubmitting starts the Agent on your Mac in a new Terminal window.",
            todo.text,
            kind.label(),
            workspace_label,
            permission_label
        ),
        (None, Lang::Zh) => format!(
            "**{}**\n\n- **Agent：** {}\n- **工作目录：** {}\n- **权限模式：** {}\n\n提交后将在 Mac 上通过新 Terminal 窗口启动 Agent。",
            if has_todo_choices {
                "请输入需要 Agent 执行的任务，或选择一个项目 TODO。"
            } else {
                "请输入需要 Agent 执行的任务。"
            },
            kind.label(), workspace_label, permission_label
        ),
        (None, Lang::En) => format!(
            "**{}**\n\n- **Agent:** {}\n- **Workspace:** {}\n- **Permission mode:** {}\n\nSubmitting starts the Agent on your Mac in a new Terminal window.",
            if has_todo_choices {
                "Enter a task for the Agent, or select a project TODO."
            } else {
                "Enter the task for the Agent to perform."
            },
            kind.label(), workspace_label, permission_label
        ),
    };
    if !todo_confirmation {
        if let Some(note) = overflow_note.as_deref() {
            task_prompt.push_str("\n\n");
            task_prompt.push_str(note);
        }
    }
    let mut choices = vec![ConfirmChoice {
        id: TASK_MANUAL_ACTION_ID.into(),
        label: match (has_todo_choices, lang) {
            (true, Lang::Zh) => "直接输入新任务",
            (true, Lang::En) => "Enter a new task",
            (false, Lang::Zh) => "启动任务",
            (false, Lang::En) => "Start task",
        }
        .into(),
        description: String::new(),
        role: crate::confirm::ActionRole::Primary,
        variant: None,
    }];
    if !todo_confirmation {
        choices.extend(todos.iter().map(|todo| ConfirmChoice {
            id: format!("{TASK_TODO_ACTION_PREFIX}{}", todo.id),
            label: task_todo_label(todo, lang),
            description: String::new(),
            role: crate::confirm::ActionRole::Default,
            variant: None,
        }));
    }
    choices.push(ConfirmChoice {
        id: "cancel".into(),
        label: match lang {
            Lang::Zh => "取消",
            Lang::En => "Cancel",
        }
        .into(),
        description: String::new(),
        role: crate::confirm::ActionRole::Destructive,
        variant: None,
    });
    let spec = ConfirmSpec {
        title: title.into(),
        context: vec![
            ConfirmField {
                id: "agent".into(),
                label: "Agent".into(),
                value: kind.label().into(),
                kind: ConfirmFieldKind::Text,
            },
            ConfirmField {
                id: "workspace".into(),
                label: match lang {
                    Lang::Zh => "工作目录",
                    Lang::En => "Workspace",
                }
                .into(),
                value: payload.workspace.clone(),
                kind: ConfirmFieldKind::Path,
            },
            ConfirmField {
                id: "permission".into(),
                label: match lang {
                    Lang::Zh => "权限",
                    Lang::En => "Permission",
                }
                .into(),
                value: permission_label.into(),
                kind: ConfirmFieldKind::Text,
            },
        ],
        detail: ConfirmDetail {
            summary: task_prompt,
            body_md: String::new(),
        },
        choices,
        presentation: ConfirmPresentation::SingleSelectSubmit {
            input: Some(ConfirmInput {
                id: "task".into(),
                visible_when_action_id: TASK_MANUAL_ACTION_ID.into(),
                visible_when_action_ids: Vec::new(),
                always_visible: todo_confirmation || has_todo_choices,
                required: !todo_confirmation,
                prefix_chars_by_action_id: todos
                    .iter()
                    .map(|todo| {
                        (
                            format!("{TASK_TODO_ACTION_PREFIX}{}", todo.id),
                            crate::todo_refs::assignment(lang, &todo.text, &todo.id).chars().count(),
                        )
                    })
                    .chain(selected_todo.iter().map(|todo| {
                        (
                            TASK_MANUAL_ACTION_ID.to_string(),
                            crate::todo_refs::assignment(lang, &todo.text, &todo.id).chars().count(),
                        )
                    }))
                    .collect(),
                label: match (todo_confirmation || has_todo_choices, lang) {
                    (true, Lang::Zh) => "任务描述或补充说明",
                    (true, Lang::En) => "Task or extra instructions",
                    (false, Lang::Zh) => "任务描述",
                    (false, Lang::En) => "Task",
                }
                .into(),
                placeholder: match (todo_confirmation, lang) {
                    (true, Lang::Zh) => "可选：补充对该 TODO 的要求",
                    (true, Lang::En) => "Optional: add instructions for this TODO",
                    (false, Lang::Zh) => "输入新任务，或选择 TODO 后补充要求（最多 3000 字）",
                    (false, Lang::En) => {
                        "Enter a task, or add instructions after selecting a TODO (up to 3000 characters)"
                    }
                }
                .into(),
                max_chars: 3000,
            }),
            submit_label: match lang {
                Lang::Zh => "启动任务",
                Lang::En => "Start task",
            }
            .into(),
            default_action_id: Some(TASK_MANUAL_ACTION_ID.into()),
        },
        dismiss_action_id: "cancel".into(),
    };
    let Ok((entry, mut outcome)) = request::create_internal_confirm(
        spec,
        channel_id,
        lang.code(),
        &payload.workspace,
        kind.as_str(),
        Duration::from_secs(30 * 60),
    ) else {
        let _ = reply_channel_text(channel_id, config, "Failed to create task input").await;
        return;
    };
    let started = match channel_id {
        "feishu" => ensure_fs_router(state, &config.channels.feishu)
            .await
            .map(|router| {
                crate::channels::confirm::start_feishu(
                    entry.clone(),
                    config.channels.feishu.clone(),
                    router,
                );
            }),
        "dingding" => ensure_dd_router(
            state,
            config.channels.dingding.client_id.trim(),
            config.channels.dingding.client_secret.trim(),
        )
        .await
        .map(|router| {
            crate::channels::confirm::start_dingtalk(
                entry.clone(),
                config.channels.dingding.clone(),
                router,
            );
        }),
        "telegram" => ensure_tg_router(state, &config.channels.telegram)
            .await
            .map(|router| {
                crate::channels::confirm::start_telegram(
                    entry.clone(),
                    config.channels.telegram.clone(),
                    router,
                );
            }),
        "slack" => ensure_sl_router(state, &config.channels.slack)
            .await
            .map(|router| {
                crate::channels::confirm::start_slack(
                    entry.clone(),
                    config.channels.slack.clone(),
                    router,
                );
            }),
        _ => None,
    }
    .is_some();
    if !started {
        entry
            .coordinator
            .fallback(ConfirmFallbackReason::NoAvailableChannel);
        let _ = reply_channel_text(channel_id, config, "Task input channel is unavailable").await;
        return;
    }
    let state = state.clone();
    let config = config.clone();
    let channel = channel_id.to_string();
    tokio::spawn(async move {
        let Some(ConfirmOutcome::Final(result)) = outcome.recv().await else {
            return;
        };
        if result.action_id == "cancel" {
            return;
        }
        let todo = selected_todo.or_else(|| {
            result
                .action_id
                .strip_prefix(TASK_TODO_ACTION_PREFIX)
                .and_then(|todo_id| todos.iter().find(|todo| todo.id == todo_id).cloned())
        });
        let task = match resolve_task_body(lang, todo.as_ref(), result.comment.as_deref(), false) {
            Ok(task) => task,
            Err(error) => {
                let _ = reply_channel_text(&channel, &config, &error).await;
                return;
            }
        };
        let spec = TaskSpec {
            files: Vec::new(),
            channel: channel.clone(),
            source_target: task_source_target(&config, &channel),
            workspace: payload.workspace,
            kind,
            permission,
            target: payload.target,
            task,
            skills: Vec::new(),
            // IM `/new` has no model choice yet.
            choice: crate::agents::model_catalog::ModelChoice::default(),
            // ...and no switch for Cursor's Max mode: the default policy applies.
            allow_max: false,
        };
        let started = start_task(&state, spec, |record| {
            register_pending_launch_watch(&state, record, &channel, &config, lang)
        })
        .await;
        let text = match started {
            Ok(Started::Desktop(value)) => {
                let session_id = value["sessionId"].as_str().unwrap_or_default();
                let snapshot = state.agents.snapshot();
                if let Some(seq) =
                    find_agent_by_session(&snapshot, session_id).and_then(|r| r["seq"].as_u64())
                {
                    handle_watch_cmd(&state, &channel, Some(seq), &config, lang).await;
                }
                match kind {
                    AgentKind::Cursor => match lang {
                        Lang::Zh => format!("Cursor 已在 Agents 窗口创建任务。会话：{session_id}"),
                        Lang::En => {
                            format!("Cursor created the task in its Agents window. Session: {session_id}")
                        }
                    },
                    AgentKind::Antigravity => {
                        super::task_launch::warn_when_unobserved(
                            &state, session_id, &channel, &config, lang,
                        );
                        match lang {
                            Lang::Zh => {
                                format!("Antigravity 已在 App 创建任务。会话：{session_id}")
                            }
                            Lang::En => format!(
                                "Antigravity created the task in its App. Session: {session_id}"
                            ),
                        }
                    }
                    AgentKind::Dsh => match lang {
                        Lang::Zh => {
                            format!("DeepSeek Harness 已创建任务。会话：{session_id}")
                        }
                        Lang::En => {
                            format!("DeepSeek Harness created the task. Session: {session_id}")
                        }
                    },
                    _ => match (value["status"].as_str(), lang) {
                        (Some("queued"), Lang::Zh) => {
                            format!("任务已加入 Codex App 队列。会话：{session_id}")
                        }
                        (Some("queued"), Lang::En) => {
                            format!("The task is queued in Codex App. Session: {session_id}")
                        }
                        (_, Lang::Zh) => format!("Codex App 已接受任务。会话：{session_id}"),
                        (_, Lang::En) => {
                            format!("Codex App accepted the task. Session: {session_id}")
                        }
                    },
                }
            }
            // `dsh web` takes no prompt: the task is created on it once it is up.
            Ok(Started::Terminal) if kind == AgentKind::Dsh => match lang {
                Lang::Zh => "已在电脑上打开新的终端窗口并启动 dsh web，任务会在它就绪后创建。",
                Lang::En => {
                    "Opened a new terminal window and started dsh web; the task is created once it is up."
                }
            }
            .to_string(),
            Ok(Started::Terminal) => match lang {
                Lang::Zh => "已在电脑上打开新的系统终端窗口并启动任务。",
                Lang::En => "Opened a new system terminal window and started the task.",
            }
            .to_string(),
            Err(StartError::Message(message)) => message,
            Err(StartError::Terminal(error)) => format!("Failed to launch task: {error:#}"),
            Err(StartError::MaxRequired(required)) => {
                super::task_launch::max_required_text(&required, lang)
            }
        };
        let _ = reply_channel_text(&channel, &config, &text).await;
        state.watch.notify.notify_one();
    });
}

pub(super) fn task_source_target(config: &AppConfig, channel_id: &str) -> String {
    match channel_id {
        "feishu" => config.channels.feishu.open_id.clone(),
        "dingding" => config.channels.dingding.user_id.clone(),
        "telegram" => config.channels.telegram.chat_id.clone(),
        "slack" => config.channels.slack.user_id.clone(),
        _ => String::new(),
    }
}

#[cfg(test)]
pub(super) async fn handle_inbound(
    state: &Arc<ServerState>,
    channel_id: &str,
    text: Option<&str>,
    event: &serde_json::Value,
) {
    dispatch_inbound(state, channel_id, text, event, state.config_snapshot()).await;
}

/// 统一入站分派（与渠道无关），spec R3/R4：
/// - `/status`：始终回状态文本（开关开且因此切槽时附激活回执）。
/// - `/here`：开关开时激活+补推+回执；开关关时改回**引导文案**（不再静默忽略）。
/// - `/help` 与未知 `/命令`：回**动态引导文案**（命令永不被卡片当答案，安全回）。
/// - 普通文本：该渠道**有活动在途提问**时退避（交渠道会话确认/引导，避免重复回复）；
///   否则开关开按现状切槽（切换则回激活回执），未切换/未开则回引导（liveness）。
/// - 非文本消息（`text=None`）：无活动在途提问时回引导（有则交会话确认附件）。
async fn dispatch_inbound(
    state: &Arc<ServerState>,
    channel_id: &str,
    text: Option<&str>,
    event: &serde_json::Value,
    config: AppConfig,
) {
    use crate::autochannel::{classify, help_view, Command, Parsed};
    let lang = Lang::current();
    let auto = config.channels.auto_activation;
    // `/watch` 渠道门控（spec docs/specs/im-watch.md）：决定 help 是否列 watch 命令。
    let watch_cmd = crate::watch::channel_supported(channel_id);
    // 命令展示前缀：Slack 客户端拦截 `/` 输入，提示用 `!`；其余渠道 `/`。
    let prefix = crate::autochannel::cmd_prefix(channel_id);
    // 任何用户入站消息都会把 watch 卡顶上去（机器人的文本回执紧随其后，同属一次扰动）。
    mark_watch_disturbed(state, channel_id);

    let Some(text) = text else {
        // 非文本消息（图片/文件）：有活动提问 → 交渠道会话确认；否则回引导（liveness）。
        if !has_active_question_on(state, channel_id) {
            let _ = reply_channel_help(
                channel_id,
                &config,
                &help_view(auto, false, watch_cmd, prefix, lang),
                lang,
            )
            .await;
        }
        return;
    };

    match classify(text) {
        Parsed::Command(Command::New { has_args }) => {
            if has_args {
                let prefix = crate::autochannel::cmd_prefix(channel_id);
                let text = match lang {
                    Lang::Zh => format!("用法：{prefix}new（任务内容请在后续输入卡中填写）"),
                    Lang::En => {
                        format!("Usage: {prefix}new (enter the task in the following form)")
                    }
                };
                let _ = reply_channel_text(channel_id, &config, &text).await;
            } else {
                start_new_task_flow(state, channel_id, &config, lang).await;
            }
        }
        Parsed::Command(Command::Fork {
            sel,
            has_invalid_args,
        }) => {
            if has_invalid_args {
                let prefix = crate::autochannel::cmd_prefix(channel_id);
                let text = match lang {
                    Lang::Zh => format!("用法：{prefix}fork [编号]（分支指令请在后续输入卡中填写）"),
                    Lang::En => format!(
                        "Usage: {prefix}fork [number] (enter branch instructions in the following form)"
                    ),
                };
                let _ = reply_channel_text(channel_id, &config, &text).await;
            } else {
                start_fork_flow(state, channel_id, sel, &config, lang).await;
            }
        }
        Parsed::Command(Command::Status(sel)) => {
            let Ok(request) = state.begin_feishu_request(channel_id) else {
                return;
            };
            // Queue before activation or discovery can yield. Keep the guard through the
            // last page (including text fallback), so an older list cannot evict a newer one.
            let _order = if request.is_some() && sel.is_none() {
                Some(state.inbound_listeners.feishu_status_list.lock().await)
            } else {
                None
            };
            #[cfg(target_os = "macos")]
            if request.is_some() && !feishu_command_current(state, &config, event) {
                return;
            }
            // 状态查询是独立功能：始终响应。仅当开关开、且本次因 /status 切了活跃槽时附激活回执。
            let (switched, n) = if auto && action_binding_current(state, channel_id, &config) {
                set_active_channel(state, channel_id).await
            } else {
                (false, 0)
            };
            let Some(snapshot) = checked_status_snapshot(
                state,
                channel_id,
                &config,
                status_snapshot(state, channel_id),
            )
            .await
            else {
                return;
            };
            match sel {
                // /status <编号>：单个 agent 的当前活动详情（直达，不弹卡）。
                Some(id) => {
                    let mut body = String::new();
                    if switched {
                        body.push_str(&crate::autochannel::activated_receipt(n, lang));
                        body.push_str("\n\n");
                    }
                    body.push_str(&crate::autochannel::status_detail_text(
                        &snapshot, id, prefix, lang,
                    ));
                    if status_binding_current(state, channel_id, &config) {
                        let _ = reply_channel_text(channel_id, &config, &body).await;
                    }
                }
                // /status（无参）：切槽回执（若有）作独立文本，随后推「选择要查看的 Agent」单选卡；
                // 无 agent / 非飞书 → 回既有工作中/空闲文本列表兜底。
                None => {
                    if switched && status_binding_current(state, channel_id, &config) {
                        let _ = reply_channel_text(
                            channel_id,
                            &config,
                            &crate::autochannel::activated_receipt(n, lang),
                        )
                        .await;
                    }
                    send_status_list(state, channel_id, &config, &snapshot, lang).await;
                }
            }
        }
        Parsed::Command(Command::Here) => {
            if !auto {
                // 关态无「活跃槽」概念：回引导（替代旧的静默忽略）。
                let has_q = has_active_question_on(state, channel_id);
                let _ = reply_channel_help(
                    channel_id,
                    &config,
                    &help_view(auto, has_q, watch_cmd, prefix, lang),
                    lang,
                )
                .await;
                return;
            }
            // 激活 + 补推（在 set_active_channel 内完成）；/here 始终回执（即便已是当前槽，n=0）。
            let (_switched, n) = set_active_channel(state, channel_id).await;
            let _ = reply_channel_text(
                channel_id,
                &config,
                &crate::autochannel::activated_receipt(n, lang),
            )
            .await;
        }
        // /watch、/unwatch：实时关注（P1 仅飞书；其余渠道回「暂仅支持飞书」提示）。
        Parsed::Command(Command::Watch(sel)) => {
            // `/watch` 属「在该渠道操作」→ 设为活跃槽（用户决策；配合 D2 让离开时自动结束 watch）。
            activate_channel_on_action(state, channel_id, &config, lang).await;
            match sel {
                // /watch <编号>：直达关注（不弹卡）。
                Some(_) => handle_watch_cmd(state, channel_id, sel, &config, lang).await,
                // /watch（无参）：推「选择要关注的 Agent」单选卡（仅工作中；已关注者带
                // 「· 关注中」徽标，点它＝换新卡）。无工作中 agent → 回文本列表兜底。
                None => {
                    let snapshot = state.agents.snapshot();
                    let watching = watching_sessions(state, channel_id);
                    let opts = crate::select::watch_options(&snapshot, &watching, now_secs(), lang);
                    let sent = send_agent_picker(
                        state,
                        channel_id,
                        &config,
                        PickerKind::Watch,
                        crate::select::title_watch(lang),
                        opts,
                        None,
                        lang,
                    )
                    .await;
                    if !sent {
                        handle_watch_cmd(state, channel_id, None, &config, lang).await;
                    }
                }
            }
        }
        Parsed::Command(Command::Unwatch(sel)) => {
            use crate::autochannel::WatchSel;
            // 仅「无参且本渠道有多个关注」时弹卡；0/1/编号/all 一律直达（行为不变）。
            let multi = matches!(sel, WatchSel::Auto)
                && state
                    .watch
                    .subs
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|s| s.channel == channel_id)
                    .count()
                    >= 2;
            let sent = if multi {
                let snapshot = state.agents.snapshot();
                let opts = unwatch_options(state, channel_id, &snapshot, lang);
                send_agent_picker(
                    state,
                    channel_id,
                    &config,
                    PickerKind::Unwatch,
                    crate::select::title_unwatch(lang),
                    opts,
                    None,
                    lang,
                )
                .await
            } else {
                false
            };
            if !sent {
                handle_unwatch_cmd(state, channel_id, sel, &config, lang).await;
            }
        }
        // /msg、/msg-clear：插话（spec agent-interject D9；与 /status 同门控，始终响应）。
        Parsed::Command(Command::Msg(sel, content)) => {
            let action = content.map_or(MsgAction::Inspect, MsgAction::Send);
            handle_msg_cmd(state, channel_id, sel, action, &config, lang, event).await;
        }
        Parsed::Command(Command::MsgClear(sel)) => {
            handle_msg_cmd(
                state,
                channel_id,
                sel,
                MsgAction::Withdraw,
                &config,
                lang,
                event,
            )
            .await;
        }
        // /diff · /stage · /transcript（spec im-diff-stage-transcript）。
        Parsed::Command(Command::Diff(sel)) => {
            handle_export_cmd(state, channel_id, sel, PickerKind::Diff, &config, lang).await;
        }
        Parsed::Command(Command::Stage(sel)) => {
            handle_export_cmd(state, channel_id, sel, PickerKind::Stage, &config, lang).await;
        }
        Parsed::Command(Command::Transcript(sel)) => {
            handle_export_cmd(
                state,
                channel_id,
                sel,
                PickerKind::Transcript,
                &config,
                lang,
            )
            .await;
        }
        // /todo · /todo-rm：项目待办（spec todo-whats-next D8；与 /status 同门控）。
        Parsed::Command(Command::Todo(sel, content)) => {
            handle_todo_cmd(state, channel_id, sel, content, &config, lang).await;
        }
        Parsed::Command(Command::TodoRm(sel)) => {
            handle_todo_rm_cmd(state, channel_id, sel, &config, lang).await;
        }
        // /yolo：Codex YOLO 模式管理（spec codex-permission-remember D53）。
        Parsed::Command(Command::Yolo(sel)) => {
            activate_channel_on_action(state, channel_id, &config, lang).await;
            handle_yolo_cmd(state, channel_id, sel, &config, lang).await;
        }
        // /away, /back: the global away switch (spec special-replies D40). Like /watch they count
        // as acting on this channel, so the receipt lands where the user is.
        Parsed::Command(Command::Away(note)) => {
            activate_channel_on_action(state, channel_id, &config, lang).await;
            let op = crate::daemon::away::AwayOp::Start { note: note.clone() };
            super::away_ops::apply_away_op(state, &op);
            let _ = reply_channel_text(
                channel_id,
                &config,
                &crate::autochannel::away_on_receipt(note.as_deref(), prefix, lang),
            )
            .await;
        }
        Parsed::Command(Command::Back) => {
            activate_channel_on_action(state, channel_id, &config, lang).await;
            let was_on = super::away_ops::away_snapshot(state).global.is_some();
            super::away_ops::apply_away_op(state, &crate::daemon::away::AwayOp::End);
            let _ = reply_channel_text(
                channel_id,
                &config,
                &crate::autochannel::away_off_receipt(was_on, lang),
            )
            .await;
        }
        Parsed::Command(Command::Help) | Parsed::UnknownCommand => {
            let has_q = has_active_question_on(state, channel_id);
            let _ = reply_channel_help(
                channel_id,
                &config,
                &help_view(auto, has_q, watch_cmd, prefix, lang),
                lang,
            )
            .await;
        }
        Parsed::Text => {
            let has_q = has_active_question_on(state, channel_id);
            if auto {
                let (switched, n) = set_active_channel(state, channel_id).await;
                if switched {
                    let _ = reply_channel_text(
                        channel_id,
                        &config,
                        &crate::autochannel::activated_receipt(n, lang),
                    )
                    .await;
                    return;
                }
            }
            if has_q {
                return;
            }
            let _ = reply_channel_help(
                channel_id,
                &config,
                &help_view(auto, false, watch_cmd, prefix, lang),
                lang,
            )
            .await;
        }
    }
}

/// 把活跃槽切到 `new_id`（IM id 或 "popup"）。统一入口：「在哪个渠道说话 / 作答就用哪个」。
/// 切换时：持久化 → 给**旧**渠道（若为 IM）发反激活提示 → 把**在途未答**问题补推给**新**渠道
/// （若为 IM）。补推是「渠道激活」的固有行为，与触发方式无关（`/here`、普通消息、`/status`、作答切槽均同）。
/// 返回 `(是否切换, 补推条数)`；新渠道激活回执文案由调用方按场景发送（弹窗无需）。
pub(super) async fn set_active_channel(state: &Arc<ServerState>, new_id: &str) -> (bool, usize) {
    activate_slot(state, new_id, true).await
}

pub(super) async fn activate_slot(
    state: &Arc<ServerState>,
    new_id: &str,
    end_previous_watch: bool,
) -> (bool, usize) {
    let prev = {
        let mut guard = state.active_channel.lock().unwrap();
        if guard.as_deref() == Some(new_id) {
            return (false, 0);
        }
        let prev = guard.take();
        *guard = Some(new_id.to_string());
        prev
    };
    crate::autochannel::save_active(Some(new_id));
    log(&format!("auto-channel: active slot -> {}", new_id));
    let cfg = state.config_snapshot();
    // 旧渠道反激活提示（仅真实 IM；"popup" / None 无收件端，跳过）。
    if let Some(old) = prev {
        if old != "popup" && old != new_id {
            let _ = reply_channel_text(
                &old,
                &cfg,
                &crate::autochannel::deactivated_receipt(new_id, Lang::current()),
            )
            .await;
            // 反激活提示可在无该渠道入站时发出（如在别的渠道作答切槽）→ 单独记扰动。
            mark_watch_disturbed(state, &old);
            // 「按需发送」子开关：活跃槽从某 IM 切走时自动结束该渠道的全部 watch（D1/D2，
            // spec docs/specs/im-auto-end-watch.md）。卡片定格「已切换到 {new} · 自动结束关注」，
            // 不额外发文字（D4，反激活提示已发）。
            if end_previous_watch && cfg.channels.auto_activation && cfg.channels.auto_end_watch {
                let targets: Vec<WatchEntry> = state
                    .watch
                    .subs
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|s| s.channel == old)
                    .cloned()
                    .collect();
                let final_kind = crate::watch::FinalKind::AutoStopped(
                    crate::autochannel::channel_label(new_id, Lang::current()),
                );
                finalize_and_drop_watches(state, &old, &targets, final_kind, &cfg, Lang::current())
                    .await;
            }
        }
    }
    // 激活即补推在途（仅真实 IM；弹窗无卡片概念）。
    let backfilled = if new_id != "popup" {
        backfill_inflight(state, new_id, &cfg).await
    } else {
        0
    };
    if backfilled > 0 {
        mark_watch_disturbed(state, new_id); // 补推的提问卡也是「非 watch」消息。
    }
    (true, backfilled)
}

/// 「在该渠道操作即激活」的统一入口：`auto_activation` 开时把活跃槽切到本渠道；真正切换了
/// 就回一条激活回执（与 `/here`、`/status`、普通文本一致）。用于 `/watch`、`/msg`、`/msg-clear`、
/// `/diff`/`/stage`/`/transcript` 及单选卡点选——这些本属「在渠道上说话」，理应设为活跃槽。
pub(super) async fn activate_channel_on_action(
    state: &Arc<ServerState>,
    channel_id: &str,
    config: &AppConfig,
    lang: Lang,
) {
    if !config.channels.auto_activation {
        return;
    }
    let (switched, n) = set_active_channel(state, channel_id).await;
    if switched {
        let _ = reply_channel_text(
            channel_id,
            config,
            &crate::autochannel::activated_receipt(n, lang),
        )
        .await;
    }
}

/// 把所有「在途未答」问题补推为 `channel_id` 的卡片（已挂接该渠道的请求跳过，避免重发）。返回补推数。
pub(super) async fn backfill_inflight(
    state: &Arc<ServerState>,
    channel_id: &str,
    config: &AppConfig,
) -> usize {
    let mut n = 0;
    for entry in state.registry.in_flight_entries() {
        // Skip requests that already ended (bookkeeping removes them a moment later) and those
        // that still hold a live surface on this channel. A surface dropped by `surface_lost`
        // is *not* held, so a reconnected channel legitimately re-delivers here.
        if entry.coordinator.is_finalizing() || entry.coordinator.has_channel(channel_id) {
            continue;
        }
        let direct_delivery = entry
            .request()
            .message
            .development
            .as_ref()
            .is_none_or(|info| {
                info.relay || info.delivery == crate::development::verification::Delivery::Channels
            });
        if !direct_delivery {
            continue;
        }
        let probe_policy = crate::onboarding::probe::policy(entry.probe);
        if channel_id == "ios" {
            if !probe_policy.im.reaches_ios() {
                continue;
            }
        } else {
            if matches!(probe_policy.im, crate::onboarding::probe::ImScope::Nothing) {
                continue;
            }
            if let Some(only) = probe_policy.im.only() {
                if only != channel_id {
                    continue;
                }
            }
        }
        if let Some(ch) = build_im_channel(channel_id, &entry, config, state).await {
            if !entry.coordinator.register(ch.clone()) {
                continue;
            }
            let origin = super::im_conversation_origin(&entry, None);
            ch.start(entry.request(), &origin, entry.coordinator.clone());
            n += 1;
        }
    }
    for entry in state.registry.in_flight_confirm_entries() {
        if entry.coordinator.is_terminal() || entry.has_delivery(channel_id) {
            continue;
        }
        let direct_delivery = entry.development.as_ref().is_none_or(|info| {
            info.relay || info.delivery == crate::development::verification::Delivery::Channels
        });
        if !direct_delivery {
            continue;
        }
        let popup_available = popup_should_dispatch(config, has_display());
        let eligible = confirm_im_candidates(&entry, state, config, popup_available);
        if !eligible.contains(&channel_id) {
            continue;
        }
        entry.start_delivery(channel_id);
        attach_confirm_im_channels(&entry, state, config, &[channel_id]).await;
        n += 1;
    }
    n
}

/// 为补推构造一个挂共享 Router 的渠道实例（各渠道仅此处差异：取对应 Router + 构造对应 Channel）。
pub(super) async fn build_im_channel(
    channel_id: &str,
    entry: &RequestEntry,
    config: &AppConfig,
    state: &Arc<ServerState>,
) -> Option<Arc<dyn Channel>> {
    let ch: Arc<dyn Channel> = match channel_id {
        "feishu" => {
            let router = ensure_fs_router(state, &config.channels.feishu).await?;
            Arc::new(FeishuChannel::shared(
                config.channels.feishu.clone(),
                router,
            ))
        }
        "dingding" => {
            let dd = &config.channels.dingding;
            let router =
                ensure_dd_router(state, dd.client_id.trim(), dd.client_secret.trim()).await?;
            Arc::new(DingTalkChannel::shared(dd.clone(), router))
        }
        "slack" => {
            let router = ensure_sl_router(state, &config.channels.slack).await?;
            Arc::new(SlackChannel::shared(config.channels.slack.clone(), router))
        }
        "telegram" => {
            let router = ensure_tg_router(state, &config.channels.telegram).await?;
            Arc::new(TelegramChannel::shared(
                config.channels.telegram.clone(),
                router,
            ))
        }
        "ios" => {
            if !ios_can_deliver(state, config) {
                return None;
            }
            let session = ios_session_ref(
                state,
                super::entry_agent_kind(entry, None),
                entry.agent_session_id.as_deref(),
            );
            ios_channel_for(state, entry, session)?
        }
        _ => return None,
    };
    Some(ch)
}

/// 向某渠道回一条纯文本（回执 / 状态）。各渠道仅此处差异：用对应 OpenAPI client 发文本。
pub(super) async fn reply_channel_text(
    channel_id: &str,
    config: &AppConfig,
    text: &str,
) -> Result<(), String> {
    match channel_id {
        "feishu" => {
            let client = crate::feishu::client::FeishuClient::new(&config.channels.feishu)
                .map_err(|e| e.to_string())?;
            client
                .send_text(text)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        "dingding" => {
            let client = crate::dingtalk::client::DingTalkClient::new(&config.channels.dingding)
                .map_err(|e| e.to_string())?;
            client.send_oto_text(text).await.map_err(|e| e.to_string())
        }
        "slack" => {
            let client = crate::slack::client::SlackClient::new(&config.channels.slack)
                .map_err(|e| e.to_string())?;
            let channel = client.open_dm().await.map_err(|e| e.to_string())?;
            client
                .post_text(&channel, text)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        "telegram" => {
            let tg = &config.channels.telegram;
            let client = crate::telegram::TelegramClient::new(
                tg.bot_token.clone(),
                tg.chat_id.clone(),
                tg.api_base_url.clone(),
            )
            .map_err(|e| e.to_string())?;
            client
                .send_message(text, None, None)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        _ => Err(format!("reply unsupported for channel: {}", channel_id)),
    }
}

/// Send structured help using each channel's richest native message type, then retry once as
/// grouped plain text if the rich payload is rejected.
pub(super) async fn reply_channel_help(
    channel_id: &str,
    config: &AppConfig,
    view: &crate::autochannel::HelpView,
    lang: Lang,
) -> Result<(), String> {
    let plain = crate::autochannel::render_help_plain(view, lang);
    match channel_id {
        "feishu" => {
            let client = crate::feishu::client::FeishuClient::new(&config.channels.feishu)
                .map_err(|e| e.to_string())?;
            let card = crate::feishu::card::build_help_card(view, lang);
            match client.send_card(&card).await {
                Ok(_) => Ok(()),
                Err(_) => client
                    .send_text(&plain)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            }
        }
        "dingding" => {
            let client = crate::dingtalk::client::DingTalkClient::new(&config.channels.dingding)
                .map_err(|e| e.to_string())?;
            let markdown = crate::dingtalk::help::render(view, lang);
            match client.send_oto_markdown(&view.title, &markdown).await {
                Ok(()) => Ok(()),
                Err(_) => client
                    .send_oto_text(&plain)
                    .await
                    .map_err(|e| e.to_string()),
            }
        }
        "slack" => {
            let client = crate::slack::client::SlackClient::new(&config.channels.slack)
                .map_err(|e| e.to_string())?;
            let channel = client.open_dm().await.map_err(|e| e.to_string())?;
            let blocks = crate::slack::blockkit::build_help_blocks(view, lang);
            match client.post_message(&channel, Some(&blocks), &plain).await {
                Ok(_) => Ok(()),
                Err(_) => client
                    .post_text(&channel, &plain)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            }
        }
        "telegram" => {
            let tg = &config.channels.telegram;
            let client = crate::telegram::TelegramClient::new(
                tg.bot_token.clone(),
                tg.chat_id.clone(),
                tg.api_base_url.clone(),
            )
            .map_err(|e| e.to_string())?;
            let html = crate::telegram::help::render(view, lang);
            match client.send_message(&html, Some("HTML"), None).await {
                Ok(_) => Ok(()),
                Err(_) => client
                    .send_message(&plain, None, None)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            }
        }
        _ => Err(format!(
            "help reply unsupported for channel: {}",
            channel_id
        )),
    }
}

// ── /yolo（spec codex-permission-remember D53）──

/// `/yolo`：列出开着 YOLO 的会话（带「关闭」按钮的选择卡）。`off <编号>` 按 Agent 编号直
/// 关；`off` 缺省编号且恰一个开着 → 直关，多个 → 弹同一张选择卡。卡片发送失败（渠道不支
/// 持）→ 文本列表兜底。
pub(super) async fn handle_yolo_cmd(
    state: &Arc<ServerState>,
    channel_id: &str,
    sel: crate::autochannel::YoloSel,
    config: &AppConfig,
    lang: Lang,
) {
    use crate::autochannel::YoloSel;
    let ids = tokio::task::spawn_blocking(crate::permission_rules::yolo_session_ids)
        .await
        .unwrap_or_default();
    if ids.is_empty() {
        let _ =
            reply_channel_text(channel_id, config, crate::i18n::tr(lang, "select.yoloNone")).await;
        return;
    }
    // 直达目标：`off <编号>` 用 agent 快照解析；`off` 缺省且唯一 → 该会话。
    // 编号解析不到（agent 已结束 / 编号漂移）→ 落到选择卡，点选兜底。
    let direct = match sel {
        YoloSel::Off(Some(seq)) => {
            let snapshot = state.agents.snapshot();
            crate::autochannel::find_by_seq(&snapshot, seq)
                .and_then(|rec| rec.get("sessionId").and_then(|v| v.as_str()))
                .map(str::to_string)
        }
        YoloSel::Off(None) if ids.len() == 1 => Some(ids[0].clone()),
        _ => None,
    };
    if let Some(session_id) = direct {
        let sid = session_id.clone();
        let removed =
            tokio::task::spawn_blocking(move || crate::permission_rules::disable_yolo(&sid))
                .await
                .unwrap_or(false);
        let text = if removed {
            log(&format!(
                "yolo turned off via {channel_id} for session {session_id}"
            ));
            crate::i18n::tr(lang, "select.yoloOffDone")
                .replace("{name}", &yolo_session_label(state, &session_id))
        } else {
            crate::i18n::tr(lang, "select.yoloOffGone").to_string()
        };
        let _ = reply_channel_text(channel_id, config, &text).await;
        return;
    }
    let opts = yolo_options(state, &ids, lang);
    let sent = send_agent_picker(
        state,
        channel_id,
        config,
        PickerKind::Yolo,
        crate::select::title_yolo(lang),
        opts,
        None,
        lang,
    )
    .await;
    if !sent {
        // 渠道不支持卡片：文本列表 + 用法提示兜底。
        let mut text = crate::select::title_yolo(lang);
        for session_id in &ids {
            text.push_str(&format!("\n• {}", yolo_session_label(state, session_id)));
        }
        let prefix = crate::autochannel::cmd_prefix(channel_id);
        text.push_str("\n\n");
        text.push_str(&crate::i18n::tr(lang, "select.yoloOffHint").replace("{p}", prefix));
        let _ = reply_channel_text(channel_id, config, &text).await;
    }
}

// ── /diff · /stage · /transcript（spec im-diff-stage-transcript）──

pub(super) async fn handle_export_cmd(
    state: &Arc<ServerState>,
    channel_id: &str,
    sel: Option<u64>,
    kind: PickerKind,
    config: &AppConfig,
    lang: Lang,
) {
    activate_channel_on_action(state, channel_id, config, lang).await;
    match sel {
        Some(n) => {
            let snapshot = state.agents.snapshot();
            let Some(rec) = crate::autochannel::find_by_seq(&snapshot, n) else {
                let prefix = crate::autochannel::cmd_prefix(channel_id);
                let text = crate::i18n::tr(lang, "export.notFound")
                    .replace("{n}", &n.to_string())
                    .replace("{p}", prefix);
                let _ = reply_channel_text(channel_id, config, &text).await;
                return;
            };
            let sid = rec
                .get("sessionId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if sid.is_empty() {
                let _ =
                    reply_channel_text(channel_id, config, crate::i18n::tr(lang, "export.noCwd"))
                        .await;
                return;
            }
            match kind {
                PickerKind::Diff => run_diff(state, channel_id, &sid, config, lang).await,
                PickerKind::Transcript => {
                    run_transcript(state, channel_id, &sid, config, lang).await
                }
                PickerKind::Stage => run_stage_confirm(state, channel_id, &sid, config, lang).await,
                _ => {}
            }
        }
        None => {
            let snapshot = state.agents.snapshot();
            let opts = crate::select::agent_options(
                &snapshot,
                &std::collections::HashSet::new(),
                now_secs(),
                lang,
            );
            let title = match kind {
                PickerKind::Diff => crate::select::title_diff(lang),
                PickerKind::Stage => crate::select::title_stage(lang),
                PickerKind::Transcript => crate::select::title_transcript(lang),
                _ => String::new(),
            };
            let sent =
                send_agent_picker(state, channel_id, config, kind, title, opts, None, lang).await;
            if !sent {
                let _ = reply_channel_text(
                    channel_id,
                    config,
                    &crate::autochannel::status_text(&snapshot, lang),
                )
                .await;
            }
        }
    }
}

pub(super) fn agent_export_meta(
    snapshot: &serde_json::Value,
    session_id: &str,
) -> Option<(u64, String, String, String, Option<String>)> {
    let rec = find_agent_by_session(snapshot, session_id)?;
    let seq = rec.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
    let kind = rec
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let title = rec
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let cwd = rec
        .get("cwd")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let project = cwd
        .as_deref()
        .and_then(crate::autochannel::project_name)
        .unwrap_or_else(|| "project".into());
    Some((seq, kind, title, project, cwd))
}

pub(super) async fn run_diff(
    state: &Arc<ServerState>,
    channel_id: &str,
    session_id: &str,
    config: &AppConfig,
    lang: Lang,
) {
    let snapshot = state.agents.snapshot();
    let Some((seq, kind, _title, project, cwd)) = agent_export_meta(&snapshot, session_id) else {
        let _ = reply_channel_text(channel_id, config, crate::i18n::tr(lang, "export.noCwd")).await;
        return;
    };
    let Some(cwd) = cwd else {
        let _ = reply_channel_text(channel_id, config, crate::i18n::tr(lang, "export.noCwd")).await;
        return;
    };
    let Some(root) = crate::gitutil::find_git_root(std::path::Path::new(&cwd)) else {
        let text = crate::i18n::tr(lang, "export.notGit").replace("{path}", &cwd);
        let _ = reply_channel_text(channel_id, config, &text).await;
        return;
    };
    let model = match crate::gitutil::build_diff_model(&root) {
        Ok(m) => m,
        Err(e) => {
            let _ = reply_channel_text(channel_id, config, &e).await;
            return;
        }
    };
    if model.total_paths == 0 {
        let _ = reply_channel_text(
            channel_id,
            config,
            crate::i18n::tr(lang, "export.noUnstaged"),
        )
        .await;
        return;
    }
    let meta = format!("Diff · [{seq}] {kind} · {project}");
    // 用户定案：直接发附件，不附摘要消息头。
    let (bytes, name) = match channel_id {
        "feishu" => {
            let diff = crate::export::render_diff_file(&model);
            (
                diff.into_bytes(),
                crate::export::diff_filename(seq, &project, "diff"),
            )
        }
        "dingding" | "slack" => match crate::export::render_diff_docx(&model, &meta) {
            Ok(b) => (b, crate::export::diff_filename(seq, &project, "docx")),
            Err(e) => {
                let t = crate::i18n::tr(lang, "export.sendFailed").replace("{err}", &e);
                let _ = reply_channel_text(channel_id, config, &t).await;
                return;
            }
        },
        _ => {
            // telegram (and any other)
            let html = crate::export::render_diff_html(&model, &meta);
            (
                html.into_bytes(),
                crate::export::diff_filename(seq, &project, "html"),
            )
        }
    };
    if let Err(e) = reply_channel_file(channel_id, config, &name, &bytes).await {
        let t = crate::i18n::tr(lang, "export.sendFailed").replace("{err}", &e);
        let _ = reply_channel_text(channel_id, config, &t).await;
    }
}

pub(super) async fn run_transcript(
    state: &Arc<ServerState>,
    channel_id: &str,
    session_id: &str,
    config: &AppConfig,
    lang: Lang,
) {
    let snapshot = state.agents.snapshot();
    let Some((seq, kind_s, title, project, _)) = agent_export_meta(&snapshot, session_id) else {
        let _ = reply_channel_text(channel_id, config, crate::i18n::tr(lang, "export.noCwd")).await;
        return;
    };
    let Some(akind) = crate::agents::AgentKind::parse(&kind_s) else {
        let _ = reply_channel_text(
            channel_id,
            config,
            crate::i18n::tr(lang, "export.noTranscript"),
        )
        .await;
        return;
    };
    let doc = match crate::agents::transcript_full::load_events(akind, session_id) {
        Ok(d) => d,
        Err(_) => {
            let _ = reply_channel_text(
                channel_id,
                config,
                crate::i18n::tr(lang, "export.noTranscript"),
            )
            .await;
            return;
        }
    };
    let meta = format!(
        "Transcript · [{seq}] {kind_s} · {}",
        if title.is_empty() { &project } else { &title }
    );
    // 用户定案：直接发附件，不附摘要消息头。
    let slug_src = if title.is_empty() { &project } else { &title };
    let (bytes, name) = match channel_id {
        "feishu" => {
            let md = crate::export::render_transcript_md(&doc, &meta);
            (
                md.into_bytes(),
                crate::export::transcript_filename(seq, slug_src, "md"),
            )
        }
        "dingding" | "slack" => match crate::export::render_transcript_docx(&doc, &meta) {
            Ok(b) => (b, crate::export::transcript_filename(seq, slug_src, "docx")),
            Err(e) => {
                let t = crate::i18n::tr(lang, "export.sendFailed").replace("{err}", &e);
                let _ = reply_channel_text(channel_id, config, &t).await;
                return;
            }
        },
        _ => {
            let html = crate::export::render_transcript_html(&doc, &meta);
            (
                html.into_bytes(),
                crate::export::transcript_filename(seq, slug_src, "html"),
            )
        }
    };
    if let Err(e) = reply_channel_file(channel_id, config, &name, &bytes).await {
        let t = crate::i18n::tr(lang, "export.sendFailed").replace("{err}", &e);
        let _ = reply_channel_text(channel_id, config, &t).await;
    }
}

pub(super) async fn run_stage_confirm(
    state: &Arc<ServerState>,
    channel_id: &str,
    session_id: &str,
    config: &AppConfig,
    lang: Lang,
) {
    let snapshot = state.agents.snapshot();
    let Some((_seq, _kind, _title, project, cwd)) = agent_export_meta(&snapshot, session_id) else {
        let _ = reply_channel_text(channel_id, config, crate::i18n::tr(lang, "export.noCwd")).await;
        return;
    };
    let Some(cwd) = cwd else {
        let _ = reply_channel_text(channel_id, config, crate::i18n::tr(lang, "export.noCwd")).await;
        return;
    };
    let Some(root) = crate::gitutil::find_git_root(std::path::Path::new(&cwd)) else {
        let text = crate::i18n::tr(lang, "export.notGit").replace("{path}", &cwd);
        let _ = reply_channel_text(channel_id, config, &text).await;
        return;
    };
    let preview = match crate::gitutil::preview_stage(&root) {
        Ok(p) => p,
        Err(e) => {
            let _ = reply_channel_text(channel_id, config, &e).await;
            return;
        }
    };
    if preview.paths.is_empty() {
        let _ = reply_channel_text(
            channel_id,
            config,
            crate::i18n::tr(lang, "export.noUnstaged"),
        )
        .await;
        return;
    }
    let view =
        crate::confirm::stage_confirm_view(lang, &project, &preview.paths, preview.paths.len());
    let Some(mid) = crate::confirm::transport::send(channel_id, config, &view).await else {
        let _ = reply_channel_text(channel_id, config, "Failed to send confirm card").await;
        return;
    };
    {
        let mut cs = state.select.confirms.lock().unwrap();
        let now = now_secs();
        cs.retain(|c| now.saturating_sub(c.created_at) < SELECT_PICKER_TTL_SECS);
        cs.push(ConfirmEntry {
            channel: channel_id.to_string(),
            message_id: mid,
            git_root: root,
            paths_fp: crate::gitutil::paths_fingerprint(&preview.paths),
            view,
            created_at: now,
        });
    }
    state.select.route_refresh.notify_one();
}

/// 钉钉 stage 确认（专用确认模板双按钮）：成功返回 true。
pub(super) async fn handle_stage_dd_submit(
    state: &Arc<ServerState>,
    data: &serde_json::Value,
) -> bool {
    if !dingtalk_callback_authorized(data, &state.config_snapshot()) {
        return false;
    }
    let Some((otid, slot)) = crate::dingtalk::confirm::parse_confirm_action(data) else {
        return false;
    };
    let has = {
        let cs = state.select.confirms.lock().unwrap();
        cs.iter()
            .any(|c| c.channel == "dingding" && c.message_id == otid)
    };
    if !has {
        return false;
    }
    handle_confirm_action(state, "dingding", &otid, slot, None).await;
    true
}

pub(super) async fn handle_confirm_action(
    state: &Arc<ServerState>,
    channel_id: &str,
    mid: &str,
    slot: crate::confirm::ConfirmSlot,
    ack: Option<crate::confirm::transport::FsAck>,
) {
    let lang = Lang::current();
    let config = state.config_snapshot();
    let entry = {
        let mut cs = state.select.confirms.lock().unwrap();
        let pos = cs
            .iter()
            .position(|c| c.channel == channel_id && c.message_id == mid);
        pos.map(|i| cs.remove(i))
    };
    let Some(entry) = entry else {
        if let Some(ack) = ack {
            let _ = ack.send(None);
        }
        return;
    };
    let action_id = entry.view.action_id_for_slot(slot).to_string();
    if action_id == crate::confirm::STAGE_CANCEL_ACTION_ID {
        let text = crate::i18n::tr(lang, "confirm.stageCancelled").to_string();
        let fv = crate::confirm::ConfirmFinalView {
            title: entry.view.title.clone(),
            body: text.clone(),
            label: crate::confirm::transport::truncate_for_label(&text),
        };
        crate::confirm::transport::finalize(channel_id, &config, mid, &fv, ack).await;
        state.select.route_refresh.notify_one();
        return;
    }
    if action_id != crate::confirm::STAGE_CONFIRM_ACTION_ID {
        if let Some(ack) = ack {
            let _ = ack.send(None);
        }
        return;
    }
    // Re-check paths fingerprint.
    let preview = match crate::gitutil::preview_stage(&entry.git_root) {
        Ok(p) => p,
        Err(e) => {
            let text = crate::i18n::tr(lang, "confirm.stageFailed").replace("{err}", &e);
            let fv = crate::confirm::ConfirmFinalView {
                title: entry.view.title.clone(),
                body: text.clone(),
                label: crate::confirm::transport::truncate_for_label(&text),
            };
            crate::confirm::transport::finalize(channel_id, &config, mid, &fv, ack).await;
            state.select.route_refresh.notify_one();
            return;
        }
    };
    let fp = crate::gitutil::paths_fingerprint(&preview.paths);
    if fp != entry.paths_fp {
        let text = crate::i18n::tr(lang, "confirm.stageChanged").to_string();
        let fv = crate::confirm::ConfirmFinalView {
            title: entry.view.title.clone(),
            body: text.clone(),
            label: crate::confirm::transport::truncate_for_label(&text),
        };
        crate::confirm::transport::finalize(channel_id, &config, mid, &fv, ack).await;
        let _ = reply_channel_text(channel_id, &config, &text).await;
        state.select.route_refresh.notify_one();
        return;
    }
    match crate::gitutil::stage_all(&entry.git_root) {
        Ok(r) => {
            let text = crate::i18n::tr(lang, "confirm.stageDone")
                .replace("{n}", &r.paths.len().to_string());
            let fv = crate::confirm::ConfirmFinalView {
                title: entry.view.title.clone(),
                body: text.clone(),
                label: crate::confirm::transport::truncate_for_label(&text),
            };
            crate::confirm::transport::finalize(channel_id, &config, mid, &fv, ack).await;
            let show: Vec<&str> = r
                .paths
                .iter()
                .take(crate::confirm::STAGE_LIST_MAX)
                .map(|s| s.as_str())
                .collect();
            let mut detail = text.clone();
            if !show.is_empty() {
                detail.push('\n');
                detail.push_str(&show.join("\n"));
                if r.paths.len() > show.len() {
                    detail.push_str(&format!("\n… +{}", r.paths.len() - show.len()));
                }
            }
            let _ = reply_channel_text(channel_id, &config, &detail).await;
        }
        Err(e) => {
            let text = crate::i18n::tr(lang, "confirm.stageFailed").replace("{err}", &e);
            let fv = crate::confirm::ConfirmFinalView {
                title: entry.view.title.clone(),
                body: text.clone(),
                label: crate::confirm::transport::truncate_for_label(&text),
            };
            crate::confirm::transport::finalize(channel_id, &config, mid, &fv, ack).await;
            let _ = reply_channel_text(channel_id, &config, &text).await;
        }
    }
    state.select.route_refresh.notify_one();
}

pub(super) async fn reply_channel_file(
    channel_id: &str,
    config: &AppConfig,
    file_name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let dir = crate::paths::request_temp_dir(&format!("export-{}", now_ms()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(file_name);
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let path_str = path.to_string_lossy().to_string();
    let result = match channel_id {
        "feishu" => {
            let client = crate::feishu::client::FeishuClient::new(&config.channels.feishu)
                .map_err(|e| e.to_string())?;
            let key = client
                .upload_file(&path_str, file_name)
                .await
                .map_err(|e| e.to_string())?;
            client
                .send_file(&key)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        "telegram" => {
            let tg = &config.channels.telegram;
            let client = crate::telegram::TelegramClient::new(
                tg.bot_token.clone(),
                tg.chat_id.clone(),
                tg.api_base_url.clone(),
            )
            .map_err(|e| e.to_string())?;
            client
                .send_document(&path_str, file_name)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        "slack" => {
            let client = crate::slack::client::SlackClient::new(&config.channels.slack)
                .map_err(|e| e.to_string())?;
            let dm = client.open_dm().await.map_err(|e| e.to_string())?;
            client
                .upload_file(&dm, &path_str, file_name)
                .await
                .map_err(|e| e.to_string())
        }
        "dingding" => {
            let client = crate::dingtalk::client::DingTalkClient::new(&config.channels.dingding)
                .map_err(|e| e.to_string())?;
            let media_id = client
                .upload_media(&path_str, "file")
                .await
                .map_err(|e| e.to_string())?;
            let ext = std::path::Path::new(file_name)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("docx");
            client
                .send_oto_file(&media_id, file_name, ext)
                .await
                .map_err(|e| e.to_string())
        }
        _ => Err(format!("file send unsupported for channel: {}", channel_id)),
    };
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(&dir);
    result
}

/// 从飞书 im.message.receive_v1 的 event 取 (发送者 open_id, 文本)。非文本消息返回 None。
pub(super) fn fs_text_and_sender(event: &serde_json::Value) -> Option<(String, String)> {
    let open_id = event
        .get("sender")
        .and_then(|s| s.get("sender_id"))
        .and_then(|i| i.get("open_id"))
        .and_then(|v| v.as_str())?;
    let text = crate::channels::feishu::parse_message_text(event)?;
    Some((open_id.to_string(), text))
}

#[cfg(test)]
mod status_page_tests {
    use super::*;
    use crate::select::{agent_options, title_status};
    use serde_json::{json, Value};

    fn snapshot(count: i32) -> Value {
        Value::Array(
            (1..=count)
                .map(|seq| {
                    json!({
                        "sessionId": format!("session-{seq}"),
                        "seq": seq,
                        "state": if seq % 2 == 0 { "working" } else { "idle" },
                    })
                })
                .collect(),
        )
    }

    #[test]
    fn status_pages_leave_empty_single_page_and_other_channels_unchanged() {
        let lang = Lang::Zh;
        let title = title_status(lang);
        for (channel, count) in [
            ("feishu", 0),
            ("feishu", 1),
            ("feishu", 20),
            ("dingding", 41),
            ("telegram", 41),
        ] {
            let options = agent_options(&snapshot(count), &Default::default(), 0, lang);
            assert_eq!(
                status_pages(channel, title.clone(), options.clone()),
                vec![(title.clone(), options)]
            );
        }
        #[cfg(not(target_os = "macos"))]
        {
            let options = agent_options(&snapshot(41), &Default::default(), 0, lang);
            assert_eq!(
                status_pages("feishu", title.clone(), options.clone()),
                vec![(title, options)]
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn feishu_status_pages_preserve_every_option_in_display_order() {
        use crate::select::{build_view, SelectAction};

        let lang = Lang::En;
        let snapshot = snapshot(41);
        let options = agent_options(&snapshot, &Default::default(), 0, lang);
        let title = title_status(lang);
        let views: Vec<_> = status_pages("feishu", title.clone(), options.clone())
            .into_iter()
            .map(|(title, page)| build_view(title, page, SelectAction::Status, lang))
            .collect();
        let displayed: Vec<_> = views.iter().flat_map(|view| &view.options).collect();
        assert_eq!(displayed.len(), 41);
        assert!(displayed.into_iter().eq(&options));
        assert_eq!(views.len(), 3);
        for (index, view) in views.iter().enumerate() {
            assert_eq!(view.title, format!("{title} ({}/3)", index + 1));
            assert_eq!(view.options.len(), [20, 20, 1][index]);
            assert!(view.truncated_note.is_none());
        }
    }

    #[cfg(target_os = "macos")]
    async fn send_to_fake_feishu(
        state: &Arc<ServerState>,
        snapshot: &Value,
        messages: &mut Vec<(String, Value)>,
        response_override: Option<(usize, &Value)>,
    ) {
        with_fake_feishu(state, messages, response_override, async {
            let config = state.config_snapshot();
            send_status_list(state, "feishu", &config, snapshot, Lang::Zh).await;
        })
        .await;
    }

    #[cfg(target_os = "macos")]
    async fn with_fake_feishu(
        state: &ServerState,
        messages: &mut Vec<(String, Value)>,
        response_override: Option<(usize, &Value)>,
        send: impl std::future::Future<Output = ()>,
    ) {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = state.config_snapshot();
        config.channels.auto_activation = false;
        let feishu = &mut config.channels.feishu;
        feishu.enabled = true;
        feishu.base_url = format!("http://{}", listener.local_addr().unwrap());
        feishu.app_id = "status-pages".into();
        feishu.app_secret = "test".into();
        feishu.open_id = "test-owner".into();
        *state.config.lock().unwrap() = config;

        let serve = async {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = super::help_transport_tests::read_request(&mut stream).await;
                let body: Value = serde_json::from_str(&request).unwrap();
                let response = if body["app_id"].is_string() {
                    json!({"code": 0, "tenant_access_token": "token", "expire": 7200})
                } else {
                    let content: Value =
                        serde_json::from_str(body["content"].as_str().unwrap()).unwrap();
                    messages.push((body["msg_type"].as_str().unwrap().to_owned(), content));
                    let n = messages.len();
                    match response_override {
                        Some((request, response)) if n == request => response.clone(),
                        _ => json!({"code": 0, "data": {"message_id": format!("message-{n}")}}),
                    }
                }
                .to_string();
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
                stream.write_all(wire.as_bytes()).await.unwrap();
            }
        };
        tokio::select! {
            _ = send => {},
            _ = serve => unreachable!(),
        }
    }

    #[cfg(target_os = "macos")]
    fn assert_status_buttons(
        state: &ServerState,
        messages: &[(String, Value)],
        first_message: usize,
        snapshot: &Value,
    ) {
        let expected = agent_options(snapshot, &Default::default(), 0, Lang::Zh);
        let pickers = state.select.pickers.lock().unwrap();
        let mut targets = Vec::new();
        for (i, (kind, card)) in messages.iter().enumerate().skip(first_message - 1) {
            assert_eq!(kind, "interactive");
            let elements = card["body"]["elements"].as_array().unwrap();
            for row in elements.iter().filter(|el| el["tag"] == "column_set") {
                let event = json!({
                    "context": {"open_message_id": format!("message-{}", i + 1)},
                    "action": row["columns"][1]["elements"][0]["behaviors"][0],
                });
                let (mid, index) = crate::feishu::card::parse_select_action(&event).unwrap();
                let picker = pickers
                    .iter()
                    .find(|p| p.channel == "feishu" && p.message_id == mid)
                    .unwrap_or_else(|| panic!("missing callback for {mid}"));
                assert_eq!(picker.kind, PickerKind::Status);
                targets.push(picker.options[index].parse::<u64>().unwrap());
            }
        }
        assert_eq!(
            targets,
            expected.iter().map(|o| o.seq.unwrap()).collect::<Vec<_>>()
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_buttons_distinguish_agents_with_the_same_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.select.pickers.lock().unwrap().clear();
        let rows = json!([
            {"kind":"claude","sessionId":"shared-test-id","seq":9,"state":"working"},
            {"kind":"codex","sessionId":"shared-test-id","seq":4,"state":"idle"}
        ]);
        let mut messages = Vec::new();
        send_to_fake_feishu(&state, &rows, &mut messages, None).await;
        assert_status_buttons(&state, &messages, 1, &rows);
        let targets = state.select.pickers.lock().unwrap()[0].options.clone();
        let detail =
            |snapshot, target: &str| status_detail_by_option(snapshot, target, "feishu", Lang::En);
        assert!(detail(&rows, &targets[1]).starts_with("[4]"));
        let reversed = json!([rows[1], rows[0]]);
        assert!(detail(&reversed, &targets[0]).starts_with("[9]"));
        let remaining = json!([rows[0]]);
        assert_eq!(
            detail(&remaining, &targets[1]),
            crate::autochannel::status_detail_text(&remaining, 4, "/", Lang::En)
        );
        assert!(
            status_detail_by_option(&remaining, "shared-test-id", "slack", Lang::En)
                .starts_with("[9]")
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_pages_keep_all_buttons_beyond_twenty_cards() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.select.pickers.lock().unwrap().clear();
        let rows = snapshot(401);
        let mut messages = Vec::new();
        send_to_fake_feishu(&state, &rows, &mut messages, None).await;
        assert_eq!(messages.len(), 21);
        assert_status_buttons(&state, &messages, 1, &rows);
    }

    #[cfg(target_os = "macos")]
    fn seed_pending_inputs(state: &ServerState, count: usize) {
        let now = now_secs();
        // Seed in memory only. Registering an input card would write the recovery file.
        *state.select.pickers.lock().unwrap() = (1..=count)
            .map(|i| PickerEntry {
                channel: "feishu".into(),
                message_id: format!("compose-{i}"),
                kind: PickerKind::MsgCompose,
                title: "Input".into(),
                options: Vec::new(),
                payload: crate::msg_card::encode_payload(&crate::msg_card::MsgComposePayload {
                    session_id: format!("target-{i}"),
                    expires_at: now + SELECT_PICKER_TTL_SECS,
                    recovered: false,
                }),
                created_at: now,
                posted_ms: now_ms(),
            })
            .collect();
    }

    #[cfg(target_os = "macos")]
    fn status_event() -> Value {
        json!({
            "sender": {"sender_id": {"open_id": "test-owner"}},
            "message": {"chat_type": "p2p", "message_type": "text", "content": r#"{"text":"/status"}"#}
        })
    }

    #[cfg(target_os = "macos")]
    fn queue_event(command: &str, id: &str) -> Value {
        let mut event = status_event();
        event["message"]["message_id"] = json!(id);
        event["message"]["content"] = json!({"text": command}).to_string().into();
        event
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn retained_queue_controls_hold_activity_before_the_first_wait() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        state.agents.apply_event(
            AgentKind::Codex,
            crate::agents::LifecycleEvent::TurnEnd,
            "retired",
            None,
            None,
            now_secs() - 7200,
        );
        assert!(state.agents.ttl_sweep(&mut Vec::new()));
        for sid in ["idle", "other-owner", "ordinary"] {
            state.agents.apply_event(
                AgentKind::Codex,
                crate::agents::LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                now_secs(),
            );
        }
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            state.config.lock().unwrap().channels.auto_activation = true;
            let owner = feishu_queue_owner(&state.config_snapshot());
            state.interject.append_feishu("idle", "unread", &owner);
            state
                .interject
                .append_feishu("other-owner", "private", "another");
            state
                .interject
                .append("ordinary", "other", vec![], Some("slack"));
            let _busy = state.inbound_listeners.feishu_numbered.lock().await;
            for (command, held) in [
                ("/msg 1", 1),
                ("/msg-clear 1", 1),
                ("/msg 2", 1),
                ("/msg-clear 2", 1),
                ("/msg 3", 0),
                ("/msg-clear 3", 0),
                ("/msg 4", 0),
                ("/msg-clear 4", 0),
                ("/msg 7", 0),
                ("/msg-clear 7", 0),
            ] {
                let event = queue_event(command, command);
                let mut request = Box::pin(handle_inbound(&state, "feishu", Some(command), &event));
                assert!(!receipt_ready(request.as_mut()));
                assert_eq!(state.active.load(Ordering::SeqCst), held, "{command}");
                drop(request);
                assert_eq!(state.active.load(Ordering::SeqCst), 0);
            }
        })
        .await;
        assert!(messages.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn withdrawal_keeps_activity_through_the_reply_across_retirement_and_revival() {
        use crate::agents::LifecycleEvent;
        for initially_retired in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            state.active.store(0, Ordering::SeqCst);
            let sid = "changing";
            state.agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                now_secs() - 7200,
            );
            if initially_retired {
                assert!(state.agents.ttl_sweep(&mut Vec::new()));
            }
            let mut messages = Vec::new();
            with_fake_feishu(&state, &mut messages, None, async {
                let command = "/msg-clear 1";
                let event = queue_event(command, "withdraw");
                let busy = state.inbound_listeners.feishu_numbered.lock().await;
                let mut request = Box::pin(handle_inbound(&state, "feishu", Some(command), &event));
                assert!(!receipt_ready(request.as_mut()));
                assert_eq!(
                    state.active.load(Ordering::SeqCst),
                    usize::from(initially_retired)
                );
                if initially_retired {
                    assert!(state
                        .agents
                        .upsert_working(AgentKind::Codex, sid, None, None));
                    assert!(state.agents.force_idle(sid));
                } else {
                    assert!(state.agents.ttl_sweep(&mut Vec::new()));
                }
                let owner = feishu_queue_owner(&state.config_snapshot());
                state.interject.append_feishu(sid, "pending", &owner);
                drop(busy);
                // The fake HTTP responder cannot run while this future is being polled.
                assert!(!receipt_ready(request.as_mut()));
                assert_eq!(state.interject.pending_count(sid), 0);
                assert_eq!(state.active.load(Ordering::SeqCst), 1);
                assert!(!idle_exit_due(&state, Duration::ZERO));
                request.await;
                assert!(idle_exit_due(&state, Duration::ZERO));
            })
            .await;
            assert_eq!(messages.len(), 1);
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn withdrawals_require_a_new_durable_identity_before_touching_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let command = "/msg-clear 1";
            let unknown = queue_event(command, "unknown");
            handle_inbound(&state, "feishu", Some(command), &unknown).await;
            let sid = "new";
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            assert!(state.agents.force_idle(sid));
            let owner = feishu_queue_owner(&state.config_snapshot());
            state.interject.append_feishu(sid, "later", &owner);
            handle_inbound(&state, "feishu", Some(command), &unknown).await;
            let mut missing = queue_event(command, "missing");
            missing["message"]
                .as_object_mut()
                .unwrap()
                .remove("message_id");
            handle_inbound(&state, "feishu", Some(command), &missing).await;
            let saved = dir.path().join("claims");
            std::fs::rename(&state.feishu_claims, &saved).unwrap();
            std::fs::write(&state.feishu_claims, b"").unwrap();
            let failed = queue_event(command, "failed");
            handle_inbound(&state, "feishu", Some(command), &failed).await;
            std::fs::remove_file(&state.feishu_claims).unwrap();
            std::fs::rename(&saved, &state.feishu_claims).unwrap();
            assert!(begin_idle_exit(&state, Duration::ZERO));
            let late = queue_event(command, "late");
            handle_inbound(&state, "feishu", Some(command), &late).await;
            assert_eq!(std::fs::read_dir(&state.feishu_claims).unwrap().count(), 1);
            assert_eq!(state.interject.view_numbered_feishu(sid, &owner).1, "later");
        })
        .await;
        assert_eq!(messages.len(), 3);
        for (_, message) in &messages[1..] {
            let text = message["text"].as_str().unwrap();
            assert!(text.contains("消息编号") || text.contains("message ID"));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn live_feishu_number_only_echoes_and_withdraws_the_current_binding_and_ordinary_items() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "shared";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        // The shared ID forces a text reply instead of a session-only composer.
        state
            .agents
            .upsert_working(AgentKind::Claude, sid, None, None);
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let config = state.config_snapshot();
            let mut old_app = config.clone();
            old_app.channels.feishu.app_id = "old-app".into();
            let mut old_sender = config.clone();
            old_sender.channels.feishu.open_id = "old-sender".into();
            for (binding, text) in [
                (&old_app, "other app"),
                (&config, "current"),
                (&old_sender, "other sender"),
            ] {
                state
                    .interject
                    .append_feishu(sid, text, &feishu_queue_owner(binding));
            }
            state
                .interject
                .append(sid, "ordinary", vec![], Some("slack"));
            for (i, cmd) in ["/msg 1", "/msg-clear 1", "/msg 1", "/msg-clear 1"]
                .into_iter()
                .enumerate()
            {
                let event = queue_event(cmd, &format!("command-{i}"));
                handle_inbound(&state, "feishu", Some(cmd), &event).await;
            }
        })
        .await;

        let lang = Lang::current();
        assert_eq!(messages.len(), 4);
        assert_eq!(
            messages[0].1["text"],
            pending_text((2, "current\n\nordinary".into()), lang)
        );
        assert_eq!(
            messages[1].1["text"],
            crate::i18n::tr(lang, "autoChannel.msgCleared")
        );
        for (_, message) in &messages[2..] {
            assert_eq!(
                message["text"],
                crate::i18n::tr(lang, "autoChannel.msgNone")
            );
        }
        let retained = "other app\n\nother sender";
        assert_eq!(state.interject.queued_text(sid), retained);
        let disk =
            crate::agents::interject::InterjectStore::load_from(&dir.path().join("interject.json"));
        assert_eq!(disk.queued_text(sid), retained);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn live_withdrawal_reports_a_failed_save_and_never_replays_a_success_after_restart() {
        use crate::agents::interject::InterjectStore;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let saved = dir.path().join("saved.json");
        let state = test_state(dir.path());
        let sid = "working";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let owner = feishu_queue_owner(&state.config_snapshot());
            state.interject.append_feishu(sid, "first", &owner);
            state.interject.persist();
            let event = queue_event("/msg-clear 1", "first-attempt");
            let before = state
                .interject
                .view_with_revision_for(sid, QueueScope::Codex, false);

            std::fs::rename(&path, &saved).unwrap();
            std::fs::create_dir(&path).unwrap();
            handle_inbound(&state, "feishu", Some("/msg-clear 1"), &event).await;
            assert_eq!(
                state
                    .interject
                    .view_with_revision_for(sid, QueueScope::Codex, false),
                before
            );
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&saved, &path).unwrap();
            assert_eq!(
                InterjectStore::load_from(&path).view_numbered_feishu(sid, &owner),
                (1, "first".to_owned())
            );

            let event = queue_event("/msg-clear 1", "second-attempt");
            handle_inbound(&state, "feishu", Some("/msg-clear 1"), &event).await;
            let restarted = InterjectStore::load_from(&path);
            assert!(restarted.recovery_available());
            assert!(restarted.take_idle_feishu(sid, &owner).unwrap().is_none());
        })
        .await;
        assert_eq!(messages.len(), 2);
        let lang = Lang::current();
        let failure = match lang {
            Lang::Zh => "撤回失败",
            Lang::En => "Withdrawal failed",
        };
        assert!(messages[0].1["text"].as_str().unwrap().starts_with(failure));
        assert_eq!(
            messages[1].1["text"],
            crate::i18n::tr(lang, "autoChannel.msgCleared")
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn retained_feishu_number_can_inspect_and_withdraw_before_the_next_submission() {
        for later in [0, 9, 10, 20] {
            check_retained_queue(later).await;
        }
    }

    #[cfg(target_os = "macos")]
    async fn check_retained_queue(later: usize) {
        use crate::agents::LifecycleEvent;
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "retired";
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            now_secs() - 7200,
        );
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let owner = feishu_queue_owner(&state.config_snapshot());
            state.interject.append_feishu(sid, "withdraw this", &owner);
            assert!(state.agents.ttl_sweep(&mut Vec::new()));
            for i in 0..later {
                state.agents.apply_event(
                    AgentKind::Claude,
                    LifecycleEvent::SessionEnd,
                    &format!("later-{i}"),
                    None,
                    None,
                    0,
                );
            }
            assert!(!state.agents.prune_interjections(&state.interject));
            let before = state.agents.snapshot();
            let event = queue_event("/msg-clear 1", "withdraw-retired");
            state
                .interject
                .append_feishu(sid, "another sender", "unrelated");
            state
                .interject
                .append(sid, "other channel", vec![], Some("slack"));
            let mut other = event.clone();
            other["sender"]["sender_id"]["open_id"] = json!("former-owner");
            handle_inbound(&state, "feishu", Some("/msg-clear 1"), &other).await;
            handle_inbound(
                &state,
                "feishu",
                Some("/msg 1"),
                &queue_event("/msg 1", "before"),
            )
            .await;
            handle_inbound(&state, "feishu", Some("/msg-clear 1"), &event).await;
            handle_inbound(
                &state,
                "feishu",
                Some("/msg 1"),
                &queue_event("/msg 1", "after"),
            )
            .await;
            assert_eq!(state.interject.view_numbered_feishu(sid, &owner).0, 0);
            assert_eq!(
                state.interject.queued_text(sid),
                "another sender\n\nother channel"
            );
            assert_eq!(
                crate::autochannel::find_by_seq(&state.agents.snapshot(), 1).is_some(),
                crate::autochannel::find_by_seq(&before, 1).is_some()
            );
            // Replaying the old withdrawal must not touch a later numbered message.
            state.interject.append_feishu(sid, "later", &owner);
            state.interject.persist();
            handle_inbound(&state, "feishu", Some("/msg-clear 1"), &event).await;
            assert_eq!(state.interject.view_numbered_feishu(sid, &owner).1, "later");
            let restarted = test_state(dir.path());
            assert_eq!(
                restarted.interject.view_numbered_feishu(sid, &owner).1,
                "later"
            );
        })
        .await;
        assert_eq!(messages.len(), 3);
        let echo = messages[0].1["text"].as_str().unwrap();
        assert!(echo.contains("withdraw this"));
        assert!(!echo.contains("another sender") && !echo.contains("other channel"));
        for (n, key) in [(1, "autoChannel.msgCleared"), (2, "autoChannel.msgNone")] {
            assert_eq!(messages[n].1["text"], crate::i18n::tr(Lang::current(), key));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn status_discovery_requires_the_original_feishu_binding_before_and_after_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let mut config = state.config_snapshot();
        let bot = &mut config.channels.feishu;
        bot.enabled = true;
        bot.app_id = "app".into();
        bot.app_secret = "test".into();
        bot.open_id = "test-owner".into();
        for change in ["none", "owner", "app", "secret", "endpoint", "disabled"] {
            *state.config.lock().unwrap() = config.clone();
            let (resume, wait) = tokio::sync::oneshot::channel();
            let mut lookup =
                std::pin::pin!(checked_status_snapshot(&state, "feishu", &config, async {
                    wait.await.unwrap();
                    snapshot(1)
                }));
            assert!(futures_util::poll!(lookup.as_mut()).is_pending());
            {
                let bot = &mut state.config.lock().unwrap().channels.feishu;
                match change {
                    "none" => {}
                    "owner" => bot.open_id = "another".into(),
                    "app" => bot.app_id = "other-app".into(),
                    "secret" => bot.app_secret = "replacement".into(),
                    "endpoint" => bot.base_url = "https://example.invalid".into(),
                    "disabled" => bot.enabled = false,
                    _ => unreachable!(),
                }
            }
            resume.send(()).unwrap();
            assert_eq!(lookup.await.is_some(), change == "none", "{change}");
            if change != "none" {
                assert!(checked_status_snapshot(&state, "feishu", &config, async {
                    panic!("a stale command must not begin discovery")
                })
                .await
                .is_none());
            }
            assert!(status_binding_current(&state, "telegram", &config));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "current_thread")]
    async fn queued_feishu_commands_cannot_adopt_replacement_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let enqueue = |text: &str| {
                let stop = state.inbound_listeners.claim("feishu").unwrap();
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                // Omit the ID so a regression can only trigger a refusal, never a real claim.
                let mut event = status_event();
                event["message"]["content"] = json!({"text": text}).to_string().into();
                tx.send(event).unwrap();
                spawn_listener(
                    &state,
                    "feishu",
                    rx,
                    extract_feishu,
                    &state.config_snapshot(),
                    stop,
                )
            };
            for (text, secret) in [("/msg 7 hello", "second"), ("/status 7", "third")] {
                let old = enqueue(text);
                // On this executor the first dequeue happens after the rebind. Keep the
                // sender unchanged and model the branch where recv wins over stop.
                state.config.lock().unwrap().channels.feishu.app_secret = secret.into();
                old.await.unwrap();
            }
            enqueue("/status 7").await.unwrap();
        })
        .await;
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].0, "text");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn stale_feishu_commands_stop_before_activation_or_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let mut event = status_event();
            event["sender"]["sender_id"]["open_id"] = json!("former-owner");
            handle_inbound(&state, "feishu", Some("/status 7"), &event).await;
            let event = status_event();
            let config = state.config_snapshot();
            assert!(feishu_command_current(&state, &config, &event));
            let busy = state.inbound_listeners.feishu_numbered.lock().await;
            // No message ID. Reaching dispatch would require a refusal reply, never a disk claim.
            let mut command = std::pin::pin!(handle_inbound(
                &state,
                "feishu",
                Some("/msg 7 hello"),
                &event
            ));
            assert!(!receipt_ready(command.as_mut()));
            assert_eq!(state.active.load(Ordering::SeqCst), 1);
            state.config.lock().unwrap().channels.feishu.app_secret = "replacement".into();
            assert!(!feishu_command_current(&state, &config, &event));
            drop(busy);
            command.await;
            assert_eq!(state.active.load(Ordering::SeqCst), 0);
            assert!(state.inbound_listeners.feishu_numbered.try_lock().is_ok());
        })
        .await;
        assert!(messages.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_pages_stay_together_across_listener_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        seed_pending_inputs(&state, 19);
        for i in 1..=21 {
            state
                .agents
                .upsert_working(AgentKind::Claude, &format!("session-{i}"), None, None);
        }
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let event = status_event();
            let query = || handle_inbound(&state, "feishu", Some("/status"), &event);
            let listeners = &state.inbound_listeners;
            let old = listeners.claim("feishu").unwrap();
            let mut first = Box::pin(query());
            // Stop polling the original request as soon as the first page registers.
            tokio::select! {
                biased;
                _ = state.select.route_refresh.notified() => {},
                _ = &mut first => panic!("list finished before the first page registered"),
            }
            assert_eq!(state.select.pickers.lock().unwrap().len(), 20);
            assert!(listeners.feishu_status_list.try_lock().is_err());
            stop_listener(&state, "feishu");
            let _new = listeners.claim("feishu").unwrap();
            let mut second = Box::pin(query());
            assert!(!receipt_ready(second.as_mut()));
            assert_eq!(state.active.load(Ordering::SeqCst), 2);
            assert!(listeners.feishu_numbered.try_lock().is_ok());
            // Moving the first row to the idle group must affect only the second snapshot.
            assert!(state.agents.apply_event(
                AgentKind::Claude,
                LifecycleEvent::TurnEnd,
                "session-1",
                None,
                None,
                now_secs(),
            ));
            first.await;
            listeners.release("feishu", &old);
            // The second command has already queued for the permit.
            assert!(listeners.feishu_status_list.try_lock().is_err());
            assert_eq!(state.select.pickers.lock().unwrap().len(), 21);
            second.await;
            assert!(listeners.feishu_status_list.try_lock().is_ok());
            assert_eq!(state.active.load(Ordering::SeqCst), 0);
        })
        .await;
        assert_eq!(messages.len(), 4);
        assert_status_buttons(&state, &messages, 3, &state.agents.snapshot());
        let pickers = state.select.pickers.lock().unwrap();
        assert_eq!(pickers.len(), 21);
        assert_eq!(
            pickers
                .iter()
                .filter(|p| p.kind == PickerKind::MsgCompose)
                .count(),
            19
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_pages_release_on_cancellation_and_recheck_waiting_queries() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        let mut messages = Vec::new();
        with_fake_feishu(&state, &mut messages, None, async {
            let event = status_event();
            let query = || handle_inbound(&state, "feishu", Some("/status"), &event);
            let order = &state.inbound_listeners.feishu_status_list;
            let mut first = Box::pin(query());
            assert!(!receipt_ready(first.as_mut()));
            assert!(order.try_lock().is_err());
            let mut waiting = std::pin::pin!(query());
            assert!(!receipt_ready(waiting.as_mut()));
            assert_eq!(state.active.load(Ordering::SeqCst), 2);
            state.config.lock().unwrap().channels.feishu.open_id = "other".into();
            drop(first);
            assert_eq!(state.active.load(Ordering::SeqCst), 1);
            // A queued query must neither use the old recipient nor switch to the new one.
            assert!(receipt_ready(waiting.as_mut()));
            assert_eq!(state.active.load(Ordering::SeqCst), 0);
            assert!(order.try_lock().is_ok());
        })
        .await;
        assert!(messages.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_pages_keep_a_single_page_with_twenty_pending_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        seed_pending_inputs(&state, 20);
        let mut messages = Vec::new();
        let rows = snapshot(1);
        send_to_fake_feishu(&state, &rows, &mut messages, None).await;
        assert_status_buttons(&state, &messages, 1, &rows);
        assert_eq!(state.select.pickers.lock().unwrap().len(), 21);
    }

    #[test]
    fn status_pages_keep_the_ttl_and_other_channels_evict_the_oldest_picker() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.select.pickers.lock().unwrap().clear();
        let mut page = PickerEntry {
            channel: "feishu".into(),
            message_id: "expired".into(),
            kind: PickerKind::Status,
            title: "Status".into(),
            options: vec!["session-1".into()],
            payload: Some("current-response".into()),
            created_at: now_secs() - SELECT_PICKER_TTL_SECS,
            posted_ms: 0,
        };
        register_picker(&state, page.clone());
        page.channel = "telegram".into();
        page.created_at = now_secs();
        page.payload = None;
        for i in 1..=21 {
            page.message_id = format!("telegram-{i}");
            register_picker(&state, page.clone());
        }
        let pickers = state.select.pickers.lock().unwrap();
        assert_eq!(pickers.len(), 20);
        for (i, picker) in pickers.iter().enumerate() {
            assert_eq!(picker.message_id, format!("telegram-{}", i + 2));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_pages_evict_older_queries_but_keep_pending_inputs_and_all_buttons() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        seed_pending_inputs(&state, 19);
        let mut messages = Vec::new();
        let single = snapshot(1);
        send_to_fake_feishu(&state, &single, &mut messages, None).await;
        let rows = snapshot(21);
        send_to_fake_feishu(&state, &rows, &mut messages, None).await;
        assert_eq!(messages.len(), 3);
        assert_status_buttons(&state, &messages, 2, &rows);
        {
            let pickers = state.select.pickers.lock().unwrap();
            assert_eq!(pickers.len(), 21);
            assert!(pickers.iter().all(|p| p.message_id != "message-1"));
        }

        // Another picker may be registered independently while the user views these pages.
        for id in ["watch-1", "watch-2"] {
            register_picker(
                &state,
                PickerEntry {
                    channel: "feishu".into(),
                    message_id: id.into(),
                    kind: PickerKind::Watch,
                    title: "Watch".into(),
                    options: vec!["session-1".into()],
                    payload: None,
                    created_at: now_secs(),
                    posted_ms: now_ms(),
                },
            );
            assert_status_buttons(&state, &messages, 2, &rows);
            let pickers = state.select.pickers.lock().unwrap();
            assert_eq!(pickers.len(), 22);
            assert!(pickers.iter().any(|p| p.message_id == id));
        }

        send_to_fake_feishu(&state, &single, &mut messages, None).await;
        assert_status_buttons(&state, &messages, 4, &single);
        let pickers = state.select.pickers.lock().unwrap();
        assert_eq!(pickers.len(), 20);
        for i in 1..=19 {
            let mid = format!("compose-{i}");
            let picker = pickers.iter().find(|p| p.message_id == mid).unwrap();
            assert_eq!(picker.kind, PickerKind::MsgCompose);
            let payload = crate::msg_card::decode_payload(picker.payload.as_deref()).unwrap();
            assert_eq!(payload.session_id, format!("target-{i}"));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_pages_send_only_the_failed_page_as_text_and_keep_button_owners() {
        assert_second_page_fallback(json!({"code": 230020, "msg": "rate limited"})).await;
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn feishu_status_pages_fall_back_when_a_success_response_lacks_a_usable_message_id() {
        for data in [
            json!({}),
            json!({"message_id": null}),
            json!({"message_id": ""}),
            json!({"message_id": " \t\n "}),
            json!({"message_id": 42}),
        ] {
            assert_second_page_fallback(json!({"code": 0, "data": data})).await;
        }
    }

    #[cfg(target_os = "macos")]
    async fn assert_second_page_fallback(response: Value) {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.select.pickers.lock().unwrap().clear();
        let lang = Lang::Zh;
        let snapshot = snapshot(41);
        let mut messages = Vec::new();
        send_to_fake_feishu(&state, &snapshot, &mut messages, Some((2, &response))).await;

        assert_eq!(
            messages
                .iter()
                .map(|(kind, _)| kind.as_str())
                .collect::<Vec<_>>(),
            ["interactive", "interactive", "text", "interactive"],
            "second page response: {response}"
        );
        // The first page holds the even numbers. Page two holds odd numbers 1 through 39.
        let failed = Value::Array(
            snapshot
                .as_array()
                .unwrap()
                .iter()
                .step_by(2)
                .take(20)
                .cloned()
                .collect(),
        );
        let expected = format!(
            "{} (2/3)\n\n{}",
            title_status(lang),
            crate::autochannel::status_text(&failed, lang)
        );
        assert_eq!(messages[2].1["text"], expected);

        let pickers = state.select.pickers.lock().unwrap();
        assert_eq!(pickers.len(), 2, "second page response: {response}");
        assert_eq!(pickers[0].message_id, "message-1");
        assert_eq!(
            pickers[0].options,
            (1..=20).map(|i| (i * 2).to_string()).collect::<Vec<_>>()
        );
        assert_eq!(pickers[1].message_id, "message-4");
        assert_eq!(pickers[1].options, ["41"]);
        for (i, picker) in [(0, &pickers[0]), (3, &pickers[1])] {
            assert_eq!(picker.channel, "feishu");
            assert_eq!(picker.kind, PickerKind::Status);
            let elements = messages[i].1["body"]["elements"].as_array().unwrap();
            assert_eq!(elements[0]["text"]["content"], picker.title);
            let rows = elements.iter().filter(|el| el["tag"] == "column_set");
            let indices: Vec<_> = rows
                .map(|row| {
                    let event = json!({
                        "context": {"open_message_id": format!("message-{}", i + 1)},
                        "action": row["columns"][1]["elements"][0]["behaviors"][0],
                    });
                    let (mid, index) = crate::feishu::card::parse_select_action(&event).unwrap();
                    assert_eq!(mid, picker.message_id);
                    index
                })
                .collect();
            assert!(indices.into_iter().eq(0..picker.options.len()));
        }
    }
}

#[test]
fn msg_receipts_distinguish_native_terminal_and_hook_delivery() {
    use DeliveryTier::*;
    let delivered = |tier| DeliveryOutcome::Delivered {
        woke: false,
        tier,
        transport: "test",
        started_control: None,
    };
    let queued = |tier| DeliveryOutcome::NativeQueued {
        woke: false,
        tier,
        transport: "test",
    };
    for (lang, terminal, native) in [
        (
            Lang::En,
            "Sent to the agent via terminal.",
            "The message is queued by the agent.",
        ),
        (
            Lang::Zh,
            "已通过终端发送给 Agent。",
            "消息已加入 Agent 的队列。",
        ),
    ] {
        assert_eq!(msg_receipt(delivered(RexTerminal), lang), terminal);
        assert_eq!(msg_receipt(queued(RexTerminal), lang), terminal);
        assert_eq!(msg_receipt(queued(NativeProtocol), lang), native);
        assert_eq!(
            msg_receipt(delivered(NativeProtocol), lang),
            crate::i18n::tr(lang, "autoChannel.msgDeliveredNow")
        );
        for tier in [LosslessHook, HookDeny] {
            let outcome = DeliveryOutcome::HookQueued { tier, pending: 3 };
            assert_eq!(
                msg_receipt(outcome, lang),
                crate::i18n::tr(lang, "autoChannel.msgQueued").replace("{n}", "3")
            );
        }
    }
}

#[cfg(test)]
mod task_input_tests {
    use super::*;

    #[test]
    fn msg_echo_shows_attachment_names_and_skips_notices_and_claims() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.interject.upsert_tagged_notice("s", "inbox", "hidden");
        state.interject.append("s", "claimed", vec![], None);
        state.interject.claim_ids("s", None);
        #[cfg(target_os = "macos")]
        state.interject.append_feishu("s", "numbered", "owner");
        assert_eq!(
            msg_echo_text(&state, "s", QueueScope::Ordinary, None, Lang::En),
            crate::i18n::tr(Lang::En, "autoChannel.msgNone")
        );
        state.interject.append(
            "s",
            "",
            vec![crate::models::FileAttachment {
                name: "sample.txt".into(),
                path: "/tmp/sample.txt".into(),
                size: 1,
                is_image: false,
            }],
            None,
        );
        let header = crate::i18n::tr(Lang::En, "autoChannel.msgEchoHeader").replace("{n}", "1");
        assert_eq!(
            msg_echo_text(&state, "s", QueueScope::Ordinary, None, Lang::En),
            format!("{header}\n- sample.txt")
        );
    }

    #[test]
    fn msg_pick_deliver_preserves_full_receipt_on_working_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "s1", None, None);
        state.interject.append("s1", "first", vec![], None);
        let snapshot = state.agents.snapshot();
        let rec = find_agent_by_session(&snapshot, "s1").expect("working session");
        let seq = rec["seq"].as_u64().unwrap_or(0);

        let label = super::super::select::msg_pick_deliver(
            &state,
            "feishu",
            "s1",
            Some(rec),
            "second",
            Lang::En,
        );
        let queued = crate::i18n::tr(Lang::En, "autoChannel.msgQueued").replace("{n}", "2");
        assert_eq!(
            label,
            crate::i18n::tr(Lang::En, "select.msgSentCard")
                .replace("{id}", &seq.to_string())
                .replace("{note}", &queued)
        );
        assert!(!crate::i18n::tr(Lang::En, "autoChannel.msgDeliveredNow").contains("waiting"));
        assert!(!crate::i18n::tr(Lang::Zh, "autoChannel.msgDeliveredNow").contains("正在等待"));
    }

    fn todo(text: &str) -> crate::todos::TodoEntry {
        crate::todos::TodoEntry {
            id: "todo-1".into(),
            text: text.into(),
            created_at_ms: 1,
            agent_kind: None,
            attachments: Vec::new(),
            ..Default::default()
        }
    }

    fn resolve_task_input(
        todo: Option<&crate::todos::TodoEntry>,
        input: Option<&str>,
    ) -> Result<String, String> {
        resolve_task_body(Lang::En, todo, input, false)
    }

    #[test]
    fn task_input_uses_manual_text_or_todo_link_with_supplement() {
        assert_eq!(
            resolve_task_input(None, Some("  do work  ")).unwrap(),
            "do work"
        );
        assert_eq!(
            resolve_task_input(Some(&todo("fix login")), None).unwrap(),
            "Please work on [fix login](askhuman://todo/todo-1)."
        );
        assert_eq!(
            resolve_task_input(Some(&todo("fix login")), Some("  add regression test  ")).unwrap(),
            "Please work on [fix login](askhuman://todo/todo-1).\n\nadd regression test"
        );
    }

    #[test]
    fn task_input_validates_the_final_combined_task() {
        assert!(resolve_task_input(None, Some("  ")).is_err());
        assert!(resolve_task_input(None, Some("bad\0task")).is_err());
        let long = "x".repeat(2999);
        let task = resolve_task_input(Some(&todo(&long)), Some("more")).unwrap();
        assert!(task.contains("…](askhuman://todo/todo-1).\n\nmore"));
        assert!(resolve_task_input(Some(&todo("work")), Some(&long)).is_err());
    }

    #[test]
    fn task_todo_choices_share_the_whats_next_prefix() {
        let mut entry = todo("fix login");
        assert_eq!(task_todo_label(&entry, Lang::En), "Run todo: fix login");
        assert_eq!(task_todo_label(&entry, Lang::Zh), "执行待办：fix login");
        entry
            .attachments
            .push(crate::todo_attachments::TodoAttachment {
                id: "attachment-1".into(),
                name: "brief.md".into(),
                size: 1,
                is_image: false,
                source_path: "/tmp/brief.md".into(),
                path: "/tmp/brief.md".into(),
                storage: crate::todo_attachments::TodoAttachmentStorage::Reference,
                thumbnail_path: None,
                source_modified_ms: None,
                added_by: None,
            });
        assert_eq!(
            task_todo_label(&entry, Lang::Zh),
            "执行待办：fix login 【1 个附件】"
        );
    }
}

#[cfg(test)]
mod help_transport_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    pub(super) async fn read_request(stream: &mut TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        let header_end = loop {
            let count = stream.read(&mut buffer).await.unwrap();
            assert!(count > 0);
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                break index + 4;
            }
        };
        let headers = String::from_utf8_lossy(&bytes[..header_end]);
        let content_length = headers
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length: ")
                    .or_else(|| line.strip_prefix("Content-Length: "))
            })
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while bytes.len() < header_end + content_length {
            let count = stream.read(&mut buffer).await.unwrap();
            assert!(count > 0);
            bytes.extend_from_slice(&buffer[..count]);
        }
        String::from_utf8(bytes[header_end..header_end + content_length].to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_note_alone_leaves_plain_text_to_inbound_guidance() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = crate::config::TelegramChannelConfig {
            enabled: true,
            bot_token: "test-token".into(),
            chat_id: "123".into(),
            api_base_url: format!("http://{}", listener.local_addr().unwrap()),
        };
        let router = TgRouter::connect(&config).await.unwrap();
        router.pause().await;
        let channel = Arc::new(crate::channels::telegram::TelegramChannel::shared(
            config.clone(),
            router,
        ));
        {
            let mut settings = state.config.lock().unwrap();
            settings.channels.auto_activation = false;
            settings.channels.telegram = config;
        }
        let task: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "For later"},
            "questions": [{"message": "", "predefinedOptions": ["Received"]}],
            "isMarkdown": false, "source": "test", "lang": "en", "async": true
        }))
        .unwrap();
        let (note, _) = state.registry.create(task.clone(), None);
        note.coordinator.register(channel.clone());
        let (ask, _) = state.registry.create(
            TaskRequest {
                r#async: false,
                ..task
            },
            None,
        );
        ask.coordinator.register(channel);
        assert!(has_active_question_on(&state, "telegram"));
        state.registry.remove(&ask.request_id);

        let (tx, mut rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            tx.send(read_request(&mut stream).await).unwrap();
            let body = r#"{"ok":true,"result":{"message_id":1}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        handle_inbound(&state, "telegram", Some("hello"), &serde_json::Value::Null).await;
        let reply: serde_json::Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert!(reply["text"].as_str().unwrap().contains("/status"));
    }

    #[tokio::test]
    async fn telegram_help_retries_plain_text_after_rich_rejection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let server = tokio::spawn(async move {
            for response in [
                r#"{"ok":false,"description":"bad html"}"#,
                r#"{"ok":true,"result":{"message_id":1}}"#,
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_request(&mut stream).await;
                captured.lock().unwrap().push(request);
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                );
                stream.write_all(wire.as_bytes()).await.unwrap();
            }
        });

        let mut config = AppConfig::default();
        config.channels.telegram.bot_token = "test-token".into();
        config.channels.telegram.chat_id = "123".into();
        config.channels.telegram.api_base_url = format!("http://{address}");
        let view = crate::autochannel::help_view(true, false, true, "/", Lang::Zh);
        reply_channel_help("telegram", &config, &view, Lang::Zh)
            .await
            .unwrap();
        server.await.unwrap();

        let bodies = requests.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        let rich: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        assert_eq!(rich["parse_mode"], "HTML");
        assert!(rich["text"].as_str().unwrap().contains("<code>"));
        let plain: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
        assert!(plain.get("parse_mode").is_none());
        assert!(plain["text"].as_str().unwrap().contains("• /status [编号]"));
        assert!(!plain["text"].as_str().unwrap().contains("<code>"));
    }

    #[test]
    fn callback_auth_is_fail_closed_for_all_im_channels() {
        let mut config = AppConfig::default();
        // Empty configured owner ids must reject every callback.
        assert!(!feishu_callback_authorized(
            &serde_json::json!({"operator": {"open_id": "ou_1"}}),
            &config
        ));
        assert!(!dingtalk_callback_authorized(
            &serde_json::json!({"userId": "u1"}),
            &config
        ));
        assert!(!slack_callback_authorized(
            &serde_json::json!({"user": {"id": "U1"}}),
            &config
        ));
        assert!(!telegram_callback_authorized(
            &serde_json::json!({"from": {"id": 123}, "message": {"chat": {"id": 123}}}),
            &config
        ));

        config.channels.feishu.open_id = "ou_owner".into();
        config.channels.dingding.user_id = "dd_owner".into();
        config.channels.slack.user_id = "U_OWNER".into();
        config.channels.telegram.chat_id = "12345".into();

        assert!(feishu_callback_authorized(
            &serde_json::json!({"operator": {"open_id": "ou_owner"}}),
            &config
        ));
        assert!(!feishu_callback_authorized(
            &serde_json::json!({"operator": {"open_id": "ou_other"}}),
            &config
        ));
        assert!(dingtalk_callback_authorized(
            &serde_json::json!({"userId": "dd_owner"}),
            &config
        ));
        assert!(!dingtalk_callback_authorized(
            &serde_json::json!({"userId": "dd_other"}),
            &config
        ));
        assert!(slack_callback_authorized(
            &serde_json::json!({"user": {"id": "U_OWNER"}}),
            &config
        ));
        assert!(!slack_callback_authorized(
            &serde_json::json!({"user": {"id": "U_OTHER"}}),
            &config
        ));
        assert!(telegram_callback_authorized(
            &serde_json::json!({"from": {"id": 12345}, "message": {"chat": {"id": 12345}}}),
            &config
        ));
        assert!(!telegram_callback_authorized(
            &serde_json::json!({"from": {"id": 99999}, "message": {"chat": {"id": 12345}}}),
            &config
        ));
        // Negative group chat id is rejected even if configured.
        config.channels.telegram.chat_id = "-10012345".into();
        assert!(!telegram_callback_authorized(
            &serde_json::json!({"from": {"id": -10012345}, "message": {"chat": {"id": -10012345}}}),
            &config
        ));
    }

    #[test]
    fn inbound_extractors_enforce_dm_scope() {
        // Feishu: only chat_type == "p2p"
        let fs_dm = serde_json::json!({
            "sender": {"sender_id": {"open_id": "ou_1"}},
            "message": {"chat_type": "p2p", "message_type": "text", "content": r#"{"text":"/status"}"#}
        });
        let fs_group = serde_json::json!({
            "sender": {"sender_id": {"open_id": "ou_1"}},
            "message": {"chat_type": "group", "message_type": "text", "content": r#"{"text":"/status"}"#}
        });
        assert!(extract_feishu(&fs_dm).is_some());
        assert!(extract_feishu(&fs_group).is_none());

        // DingTalk: only conversationType == "1"
        let dd_dm = serde_json::json!({"conversationType": "1", "senderStaffId": "u1", "text": {"content": "/status"}});
        let dd_group = serde_json::json!({"conversationType": "2", "senderStaffId": "u1", "text": {"content": "/status"}});
        assert!(extract_dingtalk(&dd_dm).is_some());
        assert!(extract_dingtalk(&dd_group).is_none());

        // Slack: only channel_type == "im"
        let sl_dm = serde_json::json!({"channel_type": "im", "user": "U1", "text": "/status"});
        let sl_ch = serde_json::json!({"channel_type": "channel", "user": "U1", "text": "/status"});
        assert!(extract_slack(&sl_dm).is_some());
        assert!(extract_slack(&sl_ch).is_none());

        // Telegram: chat.id > 0 and from.id == chat.id
        let tg_dm = serde_json::json!({"chat": {"id": 42}, "from": {"id": 42}, "text": "/status"});
        let tg_spoof =
            serde_json::json!({"chat": {"id": 42}, "from": {"id": 99}, "text": "/status"});
        let tg_group =
            serde_json::json!({"chat": {"id": -100}, "from": {"id": 42}, "text": "/status"});
        assert_eq!(extract_telegram(&tg_dm).unwrap().sender, "42");
        assert!(extract_telegram(&tg_spoof).is_none());
        assert!(extract_telegram(&tg_group).is_none());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn numbered_feishu_commands_keep_their_order_across_listener_replacement() {
    for cancel_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.active.store(0, Ordering::SeqCst);
        state.config.lock().unwrap().channels.auto_activation = false;
        let listeners = &state.inbound_listeners;
        let old = listeners.claim("feishu").unwrap();
        // Hold dispatch so both commands can enter. Empty events return silently
        // at authorization, without writing claims or sending network replies.
        let busy = listeners.feishu_numbered.try_lock().unwrap();
        let event = serde_json::Value::Null;
        let mut first = Box::pin(handle_inbound(
            &state,
            "feishu",
            Some("/msg 7 first"),
            &event,
        ));
        assert!(!receipt_ready(first.as_mut()));
        stop_listener(&state, "feishu");
        let _new = listeners.claim("feishu").unwrap();
        let mut second = std::pin::pin!(handle_inbound(
            &state,
            "feishu",
            Some("/msg 7 second"),
            &event,
        ));
        assert!(!receipt_ready(second.as_mut()));
        assert_eq!(state.active.load(Ordering::SeqCst), 2);
        drop(busy);
        // Poll the new listener first. It cannot overtake the older waiter.
        assert!(!receipt_ready(second.as_mut()));
        if !cancel_first {
            assert!(receipt_ready(first.as_mut()));
        }
        drop(first);
        listeners.release("feishu", &old);
        assert_eq!(state.active.load(Ordering::SeqCst), 1);
        assert!(!idle_exit_due(&state, Duration::ZERO));
        assert!(receipt_ready(second.as_mut()));
        assert!(idle_exit_due(&state, Duration::ZERO));
    }
}
