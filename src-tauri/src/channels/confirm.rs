//! Structured confirmation sessions for interactive IM surfaces.

use crate::app::confirm_coordinator::ConfirmTerminalKind;
use crate::confirm::choice_cards::{self, CardAction};
use crate::daemon::request::ConfirmEntry;
use crate::i18n::{self, Lang};
use crate::models::ConfirmFallbackReason;
use std::sync::Arc;
use std::time::Duration;

const DELIVERY_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_DINGTALK_PERMISSION_TEMPLATE_ID: &str = "3a5ce2de-99b8-4a79-a4ea-622897526645.schema";

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Progress {
    target: String,
    route: String,
    message_id: Option<String>,
    auxiliary_message_id: Option<i64>,
    selected: Option<usize>,
    comment: String,
    pending: Option<usize>,
    processed_events: Vec<String>,
}

impl Progress {
    fn load(
        entry: &ConfirmEntry,
        channel: &str,
        target: &str,
        route: &str,
    ) -> anyhow::Result<Self> {
        let saved = entry
            .coordinator
            .recovery()
            .map(|context| context.load::<Self>(&format!("confirm/{channel}")))
            .transpose()?
            .flatten();
        match saved {
            Some(saved) if saved.target != target || saved.route != route => {
                anyhow::bail!("confirmation target changed while the card was pending")
            }
            Some(saved) => Ok(saved),
            None => Ok(Self {
                target: target.to_string(),
                route: route.to_string(),
                selected: entry.request.choice_form_view().default_index,
                ..Self::default()
            }),
        }
    }

    async fn save(&self, entry: &ConfirmEntry, channel: &str) {
        if let Some(context) = entry.coordinator.recovery() {
            while let Err(error) = context.save(&format!("confirm/{channel}"), self) {
                eprintln!("askhuman: waiting to save a confirmation card: {error}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }

    async fn submit(
        &mut self,
        entry: &ConfirmEntry,
        channel: &str,
        index: usize,
        comment: Option<String>,
    ) -> Result<bool, String> {
        entry
            .request
            .resolve_submission(index, comment.clone(), channel)?;
        self.selected = Some(index);
        self.comment = comment.clone().unwrap_or_default();
        self.pending = Some(index);
        self.save(entry, channel).await;
        Self::submit_saved(entry, channel, index, comment).await
    }

    async fn restore_submission(&self, entry: &ConfirmEntry, channel: &str) {
        if let Some(index) = self.pending {
            let _ = Self::submit_saved(entry, channel, index, Some(self.comment.clone())).await;
        }
    }

    async fn submit_saved(
        entry: &ConfirmEntry,
        channel: &str,
        index: usize,
        comment: Option<String>,
    ) -> Result<bool, String> {
        entry
            .request
            .resolve_submission(index, comment.clone(), channel)?;
        loop {
            match entry
                .coordinator
                .submit_wire(index, comment.clone(), channel)
            {
                Ok(accepted) => return Ok(accepted),
                Err(error) if paused(entry) => return Err(error),
                Err(error) => eprintln!("askhuman: waiting to retain the IM confirmation: {error}"),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    fn seen(&self, id: &str) -> bool {
        self.processed_events.iter().any(|saved| saved == id)
    }

    fn remember(&mut self, id: String) {
        self.processed_events.push(id);
        if self.processed_events.len() > 512 {
            self.processed_events.remove(0);
        }
    }
}

fn route_identity(value: &str) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(value.as_bytes()))
}

fn paused(entry: &ConfirmEntry) -> bool {
    entry
        .coordinator
        .recovery()
        .is_some_and(|context| context.is_suspended())
}

fn fail(entry: &ConfirmEntry, channel: &str, reason: impl Into<String>) {
    if entry.mark_failed(channel, reason) {
        if entry
            .coordinator
            .recovery()
            .is_some_and(|context| context.is_recovering() || context.is_suspended())
        {
            return;
        }
        entry
            .coordinator
            .fallback(ConfirmFallbackReason::NoAvailableChannel);
        entry.cancel.notify_waiters();
    }
}

fn source_name(channel: &str, lang: Lang) -> String {
    match channel {
        "popup" => i18n::tr(lang, "channel.sourcePopup"),
        "feishu" => i18n::tr(lang, "channel.sourceFeishu"),
        "dingding" => i18n::tr(lang, "channel.sourceDingTalk"),
        "telegram" => i18n::tr(lang, "channel.sourceTelegram"),
        "slack" => i18n::tr(lang, "channel.sourceSlack"),
        "ios" => i18n::tr(lang, "channel.sourceIos"),
        other => other,
    }
    .to_string()
}

fn input_limit_warning(request: &crate::models::ConfirmRequest, lang: Lang) -> String {
    let max = request
        .presentation
        .input()
        .map(|input| input.max_chars)
        .unwrap_or(1000);
    if lang == Lang::Zh {
        format!("输入最多 {max} 字；本条回复未保存。")
    } else {
        format!("Input is limited to {max} characters; this reply was not saved.")
    }
}

fn final_status(entry: &ConfirmEntry, lang: Lang) -> String {
    match entry.coordinator.terminal_kind() {
        Some(ConfirmTerminalKind::Decision(result)) => {
            // Denied = the dismiss action or an explicit collaboration deny-pair action,
            // not every Destructive-styled choice: broad grants (full disk, relaxed mode)
            // reuse Destructive purely for danger styling and must not read as a denial.
            let denied = result.action_id == entry.request.dismiss_action_id
                || result.action_id == "deny_pair";
            let source = source_name(&result.source_channel_id, lang);
            let task_input = entry
                .request
                .presentation
                .input()
                .is_some_and(|input| input.max_chars > 1000);
            let mut status = match (task_input, lang, denied) {
                (true, Lang::Zh, true) => format!("已通过 {source} 取消"),
                (true, Lang::Zh, false) => format!("已通过 {source} 提交"),
                (true, Lang::En, true) => format!("Cancelled via {source}"),
                (true, Lang::En, false) => format!("Submitted via {source}"),
                (false, Lang::Zh, true) => format!("已通过 {source} 提交拒绝决定"),
                (false, Lang::Zh, false) => format!("已通过 {source} 允许"),
                (false, Lang::En, true) => format!("Denial decision submitted via {source}"),
                (false, Lang::En, false) => format!("Allowed via {source}"),
            };
            // Remember choice degraded to allow-once because persisting failed (D25).
            if entry
                .memory_save_failed
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                status.push_str(match lang {
                    Lang::Zh => "（本次已允许，但未能保存授权）",
                    Lang::En => " (allowed this time, but saving the grant failed)",
                });
            } else if result.action_id == "remember_yolo" {
                // YOLO enabled from an IM card (D53): the session stops popping up, so the
                // finalized card is the last surface — attach the off hint here.
                status.push_str(match lang {
                    Lang::Zh => "（YOLO 已开启，发送 /yolo 可随时关闭）",
                    Lang::En => " (YOLO on; send /yolo to turn it off anytime)",
                });
            }
            status
        }
        Some(ConfirmTerminalKind::Fallback(ConfirmFallbackReason::Expired)) => match lang {
            Lang::Zh => "请求已过期".to_string(),
            Lang::En => "Request expired".to_string(),
        },
        Some(ConfirmTerminalKind::Fallback(_)) => match lang {
            Lang::Zh => "请求已失效".to_string(),
            Lang::En => "Request is no longer available".to_string(),
        },
        Some(ConfirmTerminalKind::Cancelled | ConfirmTerminalKind::DaemonStopped) => match lang {
            Lang::Zh => "请求已取消".to_string(),
            Lang::En => "Request cancelled".to_string(),
        },
        None => match lang {
            Lang::Zh => "渠道已失效".to_string(),
            Lang::En => "Channel unavailable".to_string(),
        },
    }
}

async fn keep_feishu_tombstone(
    mut events: crate::feishu::router::RoutedFs,
    client: crate::feishu::client::FeishuClient,
    message_id: String,
    target: String,
    final_card: serde_json::Value,
    deadline: tokio::time::Instant,
) {
    events.clear_loose(&target);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            inbound = events.recv() => match inbound {
                Some(crate::feishu::router::FsInbound::Card { data, ack }) => {
                    let actor = data.get("operator").and_then(|v| v.get("open_id")).and_then(serde_json::Value::as_str);
                    let mid = data.get("context").and_then(|v| v.get("open_message_id")).and_then(serde_json::Value::as_str);
                    if actor == Some(target.as_str()) && mid == Some(message_id.as_str()) {
                        let _ = ack.send(Some(crate::feishu::card::callback_update_card(final_card.clone())));
                        let _ = client.patch_card(&message_id, &final_card).await;
                    } else {
                        let _ = ack.send(None);
                    }
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    events.clear_active(Some(&message_id), &target);
}

#[allow(clippy::too_many_arguments)] // one-shot task spawner; args mirror the tombstone card fields
async fn keep_slack_tombstone(
    mut events: crate::slack::router::RoutedSl,
    client: crate::slack::client::SlackClient,
    dm: String,
    message_id: String,
    target: String,
    title: String,
    final_blocks: serde_json::Value,
    deadline: tokio::time::Instant,
) {
    events.clear_loose(&target);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            inbound = events.recv() => match inbound {
                Some(crate::slack::router::SlInbound::Interactive(payload)) => {
                    let actor = payload.get("user").and_then(|v| v.get("id")).and_then(serde_json::Value::as_str);
                    let mid = payload.get("container").and_then(|v| v.get("message_ts")).and_then(serde_json::Value::as_str)
                        .or_else(|| payload.get("message").and_then(|v| v.get("ts")).and_then(serde_json::Value::as_str));
                    if actor == Some(target.as_str()) && mid == Some(message_id.as_str()) {
                        let _ = client.update_message(&dm, &message_id, Some(&final_blocks), &title).await;
                    }
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    events.clear_active(Some(&message_id), &target);
}

async fn keep_telegram_tombstone(
    mut events: crate::telegram::router::RoutedTg,
    client: crate::telegram::TelegramClient,
    message_id: i64,
    final_html: String,
    deadline: tokio::time::Instant,
) {
    events.clear_loose();
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            inbound = events.recv() => match inbound {
                Some(crate::telegram::router::TgInbound::Callback(callback)) => {
                    if let Some(id) = callback.get("id").and_then(serde_json::Value::as_str) {
                        client.answer_callback_query(id).await;
                    }
                    let _ = client.edit_message_text(message_id, &final_html, Some("HTML"), None).await;
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    events.clear_active(message_id);
}

async fn keep_dingtalk_tombstone(
    mut events: crate::dingtalk::router::RoutedDd,
    client: crate::dingtalk::client::DingTalkClient,
    out_track_id: String,
    target: String,
    status: String,
    deadline: tokio::time::Instant,
) {
    events.clear_loose(&target);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            inbound = events.recv() => match inbound {
                Some(crate::dingtalk::router::DdInbound::Card { data, ack }) => {
                    let submit = crate::dingtalk::card::parse_card_submit(&data);
                    if submit.as_ref().is_some_and(|submit| submit.user_id == target && submit.out_track_id == out_track_id) {
                        let _ = ack.send(crate::dingtalk::card::submit_ack_success());
                        let _ = client.update_card_private(
                            &out_track_id,
                            serde_json::json!({ "submit_status": status }),
                            serde_json::json!({ "submitted": "true" }),
                        ).await;
                    } else {
                        let _ = ack.send(serde_json::json!({}));
                    }
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    events.clear_active(Some(&out_track_id), &target);
}

fn dingtalk_param_map(request: &crate::models::ConfirmRequest, lang: Lang) -> serde_json::Value {
    let task_input = choice_cards::is_task_input_form(request);
    // Card option ids are positions in this visible list; dingtalk_wire_index translates
    // them back to wire indices on submit (D51: hidden variants are skipped).
    let task_choice_indices = choice_cards::task_choice_indices(request);
    let options: Vec<crate::models::OptionItem> = if task_input {
        task_choice_indices
            .iter()
            .map(|index| {
                let choice = &request.choices[*index];
                if choice.id.starts_with("todo:") {
                    crate::models::OptionItem::with_todo(choice.label.clone(), choice.id.clone())
                } else {
                    crate::models::OptionItem::new(choice.label.clone(), *index == 0)
                }
            })
            .collect()
    } else {
        task_choice_indices
            .iter()
            .map(|index| {
                let choice = &request.choices[*index];
                let text = if choice.description.trim().is_empty() {
                    choice.label.clone()
                } else {
                    format!("{}\n{}", choice.label, choice.description)
                };
                crate::models::OptionItem::new(text, false)
            })
            .collect()
    };
    let markdown = if task_input {
        let mut value = choice_cards::flatten_im_refs(&request.detail.summary).into_owned();
        if !request.detail.body_md.trim().is_empty() {
            value.push_str("\n\n");
            value.push_str(&choice_cards::flatten_im_refs(&request.detail.body_md));
        }
        value
            .lines()
            .enumerate()
            .map(|(index, line)| {
                if line.is_empty() {
                    String::new()
                } else if index == 0 {
                    format!("<font sizeToken=common_body_text_style__font_size>{line}</font>")
                } else if let Some(item) = line.strip_prefix("- ") {
                    format!("- <font sizeToken=common_footnote_text_style__font_size>{item}</font>")
                } else {
                    format!("<font sizeToken=common_footnote_text_style__font_size>{line}</font>")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        choice_cards::compact_tool_markdown(request, 12_000, lang)
    };
    let mut public = crate::dingtalk::card::build_card_param_map_with_todo(
        &request.title,
        &markdown,
        &options,
        true,
        false,
        if lang == Lang::Zh {
            "【👍推荐】"
        } else {
            "[Recommended]"
        },
        crate::i18n::tr(lang, "whatsNext.todoPrefix"),
        crate::i18n::tr(lang, "channel.dingtalkTodo"),
    );
    if let Some(map) = public.as_object_mut() {
        if !task_input {
            map.remove("single");
            map.remove("allow_input");
        }
    }
    // The template compares selected option ids (positions in the visible list) against
    // deny_index, so translate the dismiss wire index to its visible position. Task
    // cards exclude the dismiss action from options; keep the wire index there (no
    // position can match, same as before).
    let deny_index = task_choice_indices
        .iter()
        .position(|index| *index == request.dismiss_index())
        .unwrap_or_else(|| request.dismiss_index());
    public["deny_index"] = serde_json::Value::String(deny_index.to_string());
    let input = request.presentation.input();
    public["reason_label"] = serde_json::Value::String(
        input
            .map(|v| v.label.trim())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                if lang == Lang::Zh {
                    "拒绝原因（可选）"
                } else {
                    "Denial reason (optional)"
                }
            })
            .to_string(),
    );
    public["reason_placeholder"] = serde_json::Value::String(
        input
            .map(|v| v.placeholder.trim())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                if lang == Lang::Zh {
                    "告诉 Agent 应该怎么做"
                } else {
                    "Tell the Agent what it should do"
                }
            })
            .to_string(),
    );
    public["submit_label"] =
        serde_json::Value::String(request.presentation.submit_label().to_string());
    public
}

pub fn start_dingtalk(
    entry: Arc<ConfirmEntry>,
    config: crate::config::DingTalkChannelConfig,
    router: Arc<crate::dingtalk::router::DdRouter>,
) {
    tokio::spawn(async move {
        let recovery = entry.coordinator.recovery();
        let _operation = match &recovery {
            Some(context) => match context.operation() {
                Some(operation) => Some(operation),
                None => return,
            },
            None => None,
        };
        let channel = "dingding";
        let lang = Lang::resolve(&entry.lang);
        let client = match crate::dingtalk::client::DingTalkClient::new(&config) {
            Ok(client) => client,
            Err(error) => {
                fail(&entry, channel, error.to_string());
                return;
            }
        };
        let target = client.user_id().to_string();
        let mut progress = match Progress::load(&entry, channel, &target, &config.client_id) {
            Ok(progress) => progress,
            Err(error) => {
                fail(&entry, channel, error.to_string());
                return;
            }
        };
        progress.restore_submission(&entry, channel).await;
        let task_input = choice_cards::is_task_input_form(&entry.request);
        let template = if task_input {
            crate::channels::dingding::effective_template_id(&config)
        } else {
            config.permission_confirm_card_template_id.trim()
        };
        let template = if template.is_empty() {
            DEFAULT_DINGTALK_PERMISSION_TEMPLATE_ID
        } else {
            template
        };
        let public = dingtalk_param_map(&entry.request, lang);
        let private = crate::dingtalk::card::build_card_private_map();
        let out_track_id = progress
            .message_id
            .clone()
            .unwrap_or_else(|| format!("permission-{}", uuid::Uuid::new_v4()));
        let mut events = router.register();
        if progress.message_id.is_none() {
            match tokio::time::timeout(
                DELIVERY_TIMEOUT,
                client.create_and_deliver_card(&out_track_id, template, public, private),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    fail(&entry, channel, error.to_string());
                    return;
                }
                Err(_) => {
                    fail(&entry, channel, "DingTalk delivery timed out");
                    return;
                }
            }
            progress.message_id = Some(out_track_id.clone());
            progress.save(&entry, channel).await;
        }
        events.set_active(Some(&out_track_id), &target);
        if !entry.mark_ready(channel, out_track_id.clone()) {
            let status = final_status(&entry, lang);
            let _ = client
                .update_card_private(
                    &out_track_id,
                    serde_json::json!({ "submit_status": status }),
                    serde_json::json!({ "submitted": "true" }),
                )
                .await;
            let deadline = entry.deadline;
            drop(_operation);
            drop(entry);
            keep_dingtalk_tombstone(events, client, out_track_id, target, status, deadline).await;
            return;
        }
        let mut disconnected = false;
        loop {
            tokio::select! {
                _ = entry.cancel.notified() => break,
                _ = entry.pause.notified() => continue,
                inbound = async { if paused(&entry) { events.try_recv() } else { events.recv().await } } => match inbound {
                    Some(crate::dingtalk::router::DdInbound::Card { data, ack }) => {
                        let Some(submit) = crate::dingtalk::card::parse_card_submit(&data) else {
                            let _ = ack.send(serde_json::json!({}));
                            continue;
                        };
                        if submit.user_id != target || submit.out_track_id != out_track_id || submit.selected_indices.len() > 1 {
                            let _ = ack.send(serde_json::json!({}));
                            continue;
                        }
                        // Card option ids are positions in the visible list sent by
                        // dingtalk_param_map; translate back to wire indices (D51).
                        let visible = choice_cards::task_choice_indices(&entry.request);
                        let index = submit.selected_indices.first()
                            .and_then(|position| visible.get(*position).copied())
                            .or_else(|| entry.request.choice_form_view().default_index);
                        let Some(index) = index else {
                            let _ = ack.send(serde_json::json!({}));
                            continue;
                        };
                        if progress.submit(&entry, channel, index, submit.user_input).await.is_ok() {
                            let _ = ack.send(crate::dingtalk::card::submit_ack_success());
                            break;
                        }
                        let _ = ack.send(serde_json::json!({}));
                    }
                    Some(_) => {}
                    None => { if paused(&entry) { return; } disconnected = true; break; }
                }
            }
        }
        if disconnected {
            fail(&entry, channel, "DingTalk router disconnected");
        }
        let status = final_status(&entry, lang);
        let _ = client
            .update_card_private(
                &out_track_id,
                serde_json::json!({ "submit_status": status }),
                serde_json::json!({ "submitted": "true" }),
            )
            .await;
        let deadline = entry.deadline;
        drop(_operation);
        drop(entry);
        keep_dingtalk_tombstone(events, client, out_track_id, target, status, deadline).await;
    });
}

pub fn start_feishu(
    entry: Arc<ConfirmEntry>,
    config: crate::config::FeishuChannelConfig,
    router: Arc<crate::feishu::router::FsRouter>,
) {
    tokio::spawn(async move {
        let recovery = entry.coordinator.recovery();
        let _operation = match &recovery {
            Some(context) => match context.operation() {
                Some(operation) => Some(operation),
                None => return,
            },
            None => None,
        };
        let channel = "feishu";
        let lang = Lang::resolve(&entry.lang);
        let client = match crate::feishu::client::FeishuClient::new(&config) {
            Ok(client) if !client.open_id().is_empty() => client,
            Ok(_) => {
                fail(&entry, channel, "missing target open_id");
                return;
            }
            Err(error) => {
                fail(&entry, channel, error.to_string());
                return;
            }
        };
        let target = client.open_id().to_string();
        let mut events = router.register();
        let mut progress = match Progress::load(
            &entry,
            channel,
            &target,
            &format!("{}|{}", config.base_url, config.app_id),
        ) {
            Ok(progress) => progress,
            Err(error) => {
                fail(&entry, channel, error.to_string());
                return;
            }
        };
        progress.restore_submission(&entry, channel).await;
        let mut selected = progress.selected;
        let mut comment = progress.comment.clone();
        let initial = choice_cards::feishu_card(&entry.request, selected, &comment, lang);
        let message_id = if let Some(message_id) = progress.message_id.clone() {
            message_id
        } else {
            let message_id =
                match tokio::time::timeout(DELIVERY_TIMEOUT, client.send_card(&initial)).await {
                    Ok(Ok(message_id)) if !message_id.is_empty() => message_id,
                    Ok(Ok(_)) => {
                        fail(&entry, channel, "empty Feishu message id");
                        return;
                    }
                    Ok(Err(error)) => {
                        fail(&entry, channel, error.to_string());
                        return;
                    }
                    Err(_) => {
                        fail(&entry, channel, "Feishu delivery timed out");
                        return;
                    }
                };
            progress.message_id = Some(message_id.clone());
            progress.save(&entry, channel).await;
            message_id
        };
        events.set_active(Some(&message_id), &target);
        if !entry.mark_ready(channel, message_id.clone()) {
            let final_card =
                choice_cards::feishu_final_card(&entry.request, &final_status(&entry, lang), lang);
            let _ = client.patch_card(&message_id, &final_card).await;
            let deadline = entry.deadline;
            drop(_operation);
            drop(entry);
            keep_feishu_tombstone(events, client, message_id, target, final_card, deadline).await;
            return;
        }

        let mut disconnected = false;
        loop {
            tokio::select! {
                _ = entry.cancel.notified() => break,
                _ = entry.pause.notified() => continue,
                inbound = async { if paused(&entry) { events.try_recv() } else { events.recv().await } } => match inbound {
                    Some(crate::feishu::router::FsInbound::Card { data, ack }) => {
                        let input_id = entry.request.presentation.input().map(|input| input.id.as_str());
                        match choice_cards::parse_feishu_action(&data, input_id) {
                            Some(CardAction::Select { actor, message_id: mid, index, comment: draft })
                                if actor == target && mid == message_id && index < entry.request.choices.len() =>
                            {
                                if let Some(draft) = draft { comment = draft; }
                                selected = Some(index);
                                progress.selected = selected;
                                progress.comment = comment.clone();
                                progress.save(&entry, channel).await;
                                let card = choice_cards::feishu_card(&entry.request, selected, &comment, lang);
                                let _ = ack.send(Some(crate::feishu::card::callback_update_card(card)));
                            }
                            Some(CardAction::Submit { actor, message_id: mid, index: _, comment: submitted })
                                if actor == target && mid == message_id =>
                            {
                                let Some(index) = selected else {
                                    let _ = ack.send(None);
                                    continue;
                                };
                                if let Some(value) = submitted {
                                    comment = value;
                                }
                                match progress.submit(&entry, channel, index, Some(comment.clone())).await {
                                    Ok(_) => {
                                        let final_card = choice_cards::feishu_final_card(&entry.request, &final_status(&entry, lang), lang);
                                        let _ = ack.send(Some(crate::feishu::card::callback_update_card(final_card)));
                                        break;
                                    }
                                    Err(_) => {
                                        progress.selected = selected;
                                progress.comment = comment.clone();
                                progress.save(&entry, channel).await;
                                let card = choice_cards::feishu_card(&entry.request, selected, &comment, lang);
                                        let _ = ack.send(Some(crate::feishu::card::callback_update_card(card)));
                                    }
                                }
                            }
                            _ => { let _ = ack.send(None); }
                        }
                    }
                    Some(_) => {}
                    None => { if paused(&entry) { return; } disconnected = true; break; }
                }
            }
        }
        if disconnected {
            fail(&entry, channel, "Feishu router disconnected");
        }
        let final_card =
            choice_cards::feishu_final_card(&entry.request, &final_status(&entry, lang), lang);
        let _ = client.patch_card(&message_id, &final_card).await;
        let deadline = entry.deadline;
        drop(_operation);
        drop(entry);
        keep_feishu_tombstone(events, client, message_id, target, final_card, deadline).await;
    });
}

pub fn start_slack(
    entry: Arc<ConfirmEntry>,
    config: crate::config::SlackChannelConfig,
    router: Arc<crate::slack::router::SlRouter>,
) {
    tokio::spawn(async move {
        let recovery = entry.coordinator.recovery();
        let _operation = match &recovery {
            Some(context) => match context.operation() {
                Some(operation) => Some(operation),
                None => return,
            },
            None => None,
        };
        let channel = "slack";
        let lang = Lang::resolve(&entry.lang);
        let client = match crate::slack::client::SlackClient::new(&config) {
            Ok(client) if !client.user_id().is_empty() => client,
            Ok(_) => {
                fail(&entry, channel, "missing target Slack user");
                return;
            }
            Err(error) => {
                fail(&entry, channel, error.to_string());
                return;
            }
        };
        let target = client.user_id().to_string();
        let dm = match tokio::time::timeout(DELIVERY_TIMEOUT, client.open_dm()).await {
            Ok(Ok(dm)) => dm,
            Ok(Err(error)) => {
                fail(&entry, channel, error.to_string());
                return;
            }
            Err(_) => {
                fail(&entry, channel, "Slack DM lookup timed out");
                return;
            }
        };
        let mut progress = match Progress::load(&entry, channel, &target, &dm) {
            Ok(progress) => progress,
            Err(error) => {
                fail(&entry, channel, error.to_string());
                return;
            }
        };
        progress.restore_submission(&entry, channel).await;
        let mut selected = progress.selected;
        let mut comment = progress.comment.clone();
        let mut events = router.register();
        let initial = choice_cards::slack_blocks(&entry.request, selected, &comment, lang);
        let message_id = if let Some(message_id) = progress.message_id.clone() {
            message_id
        } else {
            let message_id = match tokio::time::timeout(
                DELIVERY_TIMEOUT,
                client.post_message(&dm, Some(&initial), &entry.request.title),
            )
            .await
            {
                Ok(Ok(message_id)) if !message_id.is_empty() => message_id,
                Ok(Ok(_)) => {
                    fail(&entry, channel, "empty Slack message ts");
                    return;
                }
                Ok(Err(error)) => {
                    fail(&entry, channel, error.to_string());
                    return;
                }
                Err(_) => {
                    fail(&entry, channel, "Slack delivery timed out");
                    return;
                }
            };
            progress.message_id = Some(message_id.clone());
            progress.save(&entry, channel).await;
            message_id
        };
        events.set_active(Some(&message_id), &target);
        if !entry.mark_ready(channel, message_id.clone()) {
            let blocks =
                choice_cards::slack_final_blocks(&entry.request, &final_status(&entry, lang), lang);
            let _ = client
                .update_message(&dm, &message_id, Some(&blocks), &entry.request.title)
                .await;
            let deadline = entry.deadline;
            let title = entry.request.title.clone();
            drop(_operation);
            drop(entry);
            keep_slack_tombstone(
                events, client, dm, message_id, target, title, blocks, deadline,
            )
            .await;
            return;
        }

        let mut disconnected = false;
        loop {
            tokio::select! {
                _ = entry.cancel.notified() => break,
                _ = entry.pause.notified() => continue,
                inbound = async { if paused(&entry) { events.try_recv() } else { events.recv().await } } => match inbound {
                    Some(crate::slack::router::SlInbound::Interactive(payload)) => {
                        let input_id = entry.request.presentation.input().map(|input| input.id.as_str());
                        match choice_cards::parse_slack_action(&payload, input_id) {
                            Some(CardAction::Select { actor, message_id: mid, index, comment: draft })
                                if actor == target && mid == message_id && index < entry.request.choices.len() =>
                            {
                                if let Some(draft) = draft { comment = draft; }
                                selected = Some(index);
                                progress.selected = selected;
                                progress.comment = comment.clone();
                                progress.save(&entry, channel).await;
                                let blocks = choice_cards::slack_blocks(&entry.request, selected, &comment, lang);
                                let _ = client.update_message(&dm, &message_id, Some(&blocks), &entry.request.title).await;
                            }
                            Some(CardAction::Submit { actor, message_id: mid, index: submitted_index, comment: submitted })
                                if actor == target && mid == message_id =>
                            {
                                let Some(index) = submitted_index.or(selected) else { continue; };
                                selected = Some(index);
                                if let Some(value) = submitted { comment = value; }
                                if progress.submit(&entry, channel, index, Some(comment.clone())).await.is_ok() {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    Some(crate::slack::router::SlInbound::Message(event)) => {
                        let actor = event.get("user").and_then(|value| value.as_str()).unwrap_or("");
                        let thread = event.get("thread_ts").and_then(|value| value.as_str()).unwrap_or("");
                        let text = event.get("text").and_then(|value| value.as_str()).unwrap_or("").trim();
                        let event_id = event.get("ts").and_then(|value| value.as_str()).unwrap_or("");
                        if !event_id.is_empty() && progress.seen(event_id) { continue; }
                        if actor == target && thread == message_id && !text.is_empty() {
                            let input_index = entry.request.presentation.input()
                                .filter(|input| input.always_visible)
                                .and(selected)
                                .or_else(|| entry.request.choice_form_view().default_index)
                                .unwrap_or_else(|| entry.request.dismiss_index());
                            let max_chars = entry.request.input_max_chars_for_choice(input_index)
                                .unwrap_or(1000);
                            let extra = usize::from(!comment.is_empty());
                            if comment.chars().count() + extra + text.chars().count() <= max_chars {
                                if !comment.is_empty() { comment.push('\n'); }
                                comment.push_str(text);
                                if !event_id.is_empty() { progress.remember(event_id.to_string()); }
                                selected = Some(input_index);
                                progress.selected = selected;
                                progress.comment = comment.clone();
                                progress.save(&entry, channel).await;
                                let blocks = choice_cards::slack_blocks(&entry.request, selected, &comment, lang);
                                let _ = client.update_message(&dm, &message_id, Some(&blocks), &entry.request.title).await;
                            } else {
                                let warning = input_limit_warning(&entry.request, lang);
                                let _ = client.post_thread_text(&dm, &message_id, &warning).await;
                            }
                        }
                    }
                    None => { if paused(&entry) { return; } disconnected = true; break; }
                }
            }
        }
        if disconnected {
            fail(&entry, channel, "Slack router disconnected");
        }
        let blocks =
            choice_cards::slack_final_blocks(&entry.request, &final_status(&entry, lang), lang);
        let _ = client
            .update_message(&dm, &message_id, Some(&blocks), &entry.request.title)
            .await;
        let deadline = entry.deadline;
        let title = entry.request.title.clone();
        drop(_operation);
        drop(entry);
        keep_slack_tombstone(
            events, client, dm, message_id, target, title, blocks, deadline,
        )
        .await;
    });
}

/// The confirmation seen from the iOS gateway: decisions go to the coordinator, a lost surface
/// fails the delivery so the request can fall back to another channel.
struct IosConfirmSink {
    entry: Arc<ConfirmEntry>,
}

impl crate::ios::gateway::requests::ConfirmSink for IosConfirmSink {
    fn pairing_claim(&self) -> Option<&crate::ios::gateway::MacPairingRequest> {
        self.entry.pairing.as_ref()
    }
    fn operation(&self) -> Result<Option<crate::daemon::recovery::Operation>, ()> {
        self.entry
            .coordinator
            .recovery()
            .map(|context| context.operation().map(Some).ok_or(()))
            .unwrap_or(Ok(None))
    }

    fn decide_identified(
        &self,
        wire_index: usize,
        comment: Option<String>,
        receipt: &crate::daemon::recovery::Receipt,
    ) -> Result<bool, String> {
        self.entry
            .coordinator
            .submit_wire_identified(wire_index, comment, "ios", Some(receipt))
    }
    fn immediate_notification(&self) -> bool {
        self.entry
            .development
            .as_ref()
            .is_some_and(|info| info.relay && !info.local_popup)
    }
    fn decide(&self, wire_index: usize, comment: Option<String>) -> Result<bool, String> {
        self.entry
            .coordinator
            .submit_wire(wire_index, comment, "ios")
    }

    fn winner(&self) -> Option<String> {
        self.entry.coordinator.winner_channel_id()
    }

    fn surface_lost(&self, reason: &str) {
        fail(&self.entry, "ios", reason);
    }
}

/// Delivers a confirmation to the paired iPhones and keeps them informed until it ends. The phone
/// itself shows the final state, so unlike the IM cards there is nothing to update in place.
/// `session` is the Agent session that asks, for the title the phone shows.
pub fn start_ios(
    entry: Arc<ConfirmEntry>,
    gateway: Arc<crate::ios::gateway::IosGateway>,
    session: Option<crate::channels::ios::SessionRef>,
) {
    use crate::ios::gateway::requests::{DeliverRequest, Resolution, Sink};
    tokio::spawn(async move {
        let recovery = entry.coordinator.recovery();
        let _operation = match &recovery {
            Some(context) => match context.operation() {
                Some(operation) => Some(operation),
                None => return,
            },
            None => None,
        };
        let channel = "ios";
        let origin = crate::channels::ConversationOrigin::new(
            &entry.source,
            Some(&entry.agent_kind),
            &entry.project,
        );
        let built = crate::ios::views::confirm_view_with_assets(&entry.request, &origin, entry.seq);
        let mut view = built.view;
        let assets = built.assets;
        if let Some(session) = &session {
            let fallback_workspace = Some(origin.project_key().to_string());
            let (title, session_info) = tokio::join!(
                session.title(crate::channels::ios::TITLE_WAIT),
                session.session_info(crate::channels::ios::TITLE_WAIT, fallback_workspace),
            );
            view.session_title = title;
            view.agent_key = Some(session.agent_key());
            view.session_info = session_info;
        } else {
            view.session_info = crate::ios::views::session_info_view(
                &crate::agents::session_info::SessionInfo::default(),
                Some(origin.project_key()),
            );
        }
        if !entry.mark_ready(channel, entry.request_id.clone()) {
            return;
        }
        let sink = Arc::new(IosConfirmSink {
            entry: entry.clone(),
        });
        gateway.deliver(DeliverRequest {
            view,
            sink: if entry.pairing.is_some() {
                Sink::PairingApproval(sink)
            } else {
                Sink::Confirm(sink)
            },
            ask: None,
            deadline_ms: Some(entry.request.expires_at_ms as i64),
            assets,
        });
        // `notify_waiters` only wakes tasks that are already waiting, so also poll the gate.
        loop {
            tokio::select! {
                _ = entry.cancel.notified() => break,
                _ = entry.pause.notified() => return,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    if entry.coordinator.is_terminal() {
                        break;
                    }
                }
            }
        }
        let lang = Lang::resolve(&entry.lang);
        let resolution = match entry.coordinator.terminal_kind() {
            Some(ConfirmTerminalKind::Decision(result)) if result.source_channel_id == channel => {
                Resolution::Answered
            }
            Some(ConfirmTerminalKind::Decision(result)) => {
                Resolution::AnsweredElsewhere(source_name(&result.source_channel_id, lang))
            }
            Some(ConfirmTerminalKind::Fallback(ConfirmFallbackReason::Expired)) => {
                Resolution::Expired
            }
            Some(ConfirmTerminalKind::Cancelled) => Resolution::Abandoned {
                by: String::new(),
                reason: "caller_disconnected",
            },
            Some(ConfirmTerminalKind::DaemonStopped) => Resolution::Abandoned {
                by: String::new(),
                reason: "daemon_stop",
            },
            Some(ConfirmTerminalKind::Fallback(_)) | None => Resolution::Cancelled(String::new()),
        };
        gateway
            .resolve_and_wait_with_privacy(&entry.request_id, resolution, entry.pairing.is_some())
            .await;
    });
}

pub fn start_telegram(
    entry: Arc<ConfirmEntry>,
    config: crate::config::TelegramChannelConfig,
    router: Arc<crate::telegram::router::TgRouter>,
) {
    tokio::spawn(async move {
        let recovery = entry.coordinator.recovery();
        let _operation = match &recovery {
            Some(context) => match context.operation() {
                Some(operation) => Some(operation),
                None => return,
            },
            None => None,
        };
        let channel = "telegram";
        let lang = Lang::resolve(&entry.lang);
        let route = route_identity(&format!("{}|{}", config.api_base_url, config.bot_token));
        let client = match crate::telegram::TelegramClient::new(
            config.bot_token,
            config.chat_id,
            config.api_base_url,
        ) {
            Ok(client) => client,
            Err(error) => {
                fail(&entry, channel, error.to_string());
                return;
            }
        };
        let mut progress =
            match Progress::load(&entry, channel, &client.chat_id().to_string(), &route) {
                Ok(progress) => progress,
                Err(error) => {
                    fail(&entry, channel, error.to_string());
                    return;
                }
            };
        progress.restore_submission(&entry, channel).await;
        let mut selected = progress.selected;
        let mut comment = progress.comment.clone();
        let mut events = router.register();
        let initial = choice_cards::telegram_html(&entry.request, selected, &comment, None, lang);
        let force_reply = choice_cards::is_task_input_form(&entry.request)
            && entry
                .request
                .presentation
                .input()
                .is_some_and(|input| input.requires_value());
        let direct_task_confirmation = choice_cards::is_direct_task_confirmation(&entry.request);
        let keyboard = if force_reply {
            serde_json::json!({
                "force_reply": true,
                "selective": true,
                "input_field_placeholder": entry.request.presentation.input()
                    .map(|input| input.placeholder.as_str()).unwrap_or("")
            })
        } else {
            choice_cards::telegram_keyboard(&entry.request, selected)
        };
        let message_id = if let Some(message_id) = &progress.message_id {
            match message_id.parse::<i64>() {
                Ok(id) => id,
                Err(_) => {
                    fail(&entry, channel, "invalid saved Telegram message id");
                    return;
                }
            }
        } else {
            let message_id = match tokio::time::timeout(
                DELIVERY_TIMEOUT,
                client.send_message(&initial, Some("HTML"), Some(keyboard)),
            )
            .await
            {
                Ok(Ok(message_id)) if message_id != 0 => message_id,
                Ok(Ok(_)) => {
                    fail(&entry, channel, "empty Telegram message id");
                    return;
                }
                Ok(Err(error)) => {
                    fail(&entry, channel, error.to_string());
                    return;
                }
                Err(_) => {
                    fail(&entry, channel, "Telegram delivery timed out");
                    return;
                }
            };
            progress.message_id = Some(message_id.to_string());
            progress.save(&entry, channel).await;
            message_id
        };
        events.set_active(client.chat_id(), message_id);
        let cancel_message_id = if let Some(id) = progress.auxiliary_message_id {
            events.set_card_route(id);
            Some(id)
        } else if force_reply {
            let dismiss = entry.request.dismiss_index();
            let label = entry
                .request
                .choices
                .get(dismiss)
                .map(|choice| choice.label.as_str())
                .unwrap_or("Cancel");
            let markup = serde_json::json!({ "inline_keyboard": [[{
                "text": label,
                "callback_data": format!("pc:do:{dismiss}")
            }]] });
            match client.send_message(label, None, Some(markup)).await {
                Ok(id) if id != 0 => {
                    progress.auxiliary_message_id = Some(id);
                    progress.save(&entry, channel).await;
                    events.set_card_route(id);
                    Some(id)
                }
                _ => None,
            }
        } else {
            None
        };
        if !entry.mark_ready(channel, message_id.to_string()) {
            let html = choice_cards::telegram_html(
                &entry.request,
                None,
                &comment,
                Some(&final_status(&entry, lang)),
                lang,
            );
            let _ = client
                .edit_message_text(message_id, &html, Some("HTML"), None)
                .await;
            let deadline = entry.deadline;
            drop(_operation);
            drop(entry);
            keep_telegram_tombstone(events, client, message_id, html, deadline).await;
            return;
        }

        let mut disconnected = false;
        loop {
            tokio::select! {
                _ = entry.cancel.notified() => break,
                _ = entry.pause.notified() => continue,
                inbound = async { if paused(&entry) { events.try_recv() } else { events.recv().await } } => match inbound {
                    Some(crate::telegram::router::TgInbound::Callback(callback)) => {
                        let callback_id = callback.get("id").and_then(|value| value.as_str()).unwrap_or("");
                        let event_id = format!("callback:{callback_id}");
                        if progress.seen(&event_id) { if !callback_id.is_empty() { client.answer_callback_query(callback_id).await; } continue; }
                        let data = callback.get("data").and_then(|value| value.as_str()).unwrap_or("");
                        match choice_cards::parse_telegram_callback(data) {
                            // D14: option taps only update the draft; the explicit
                            // submit callback is the sole path into submit_wire.
                            // Exception: the force-reply task form's only inline button
                            // is the dedicated cancel escape hatch, which stays one-tap.
                            Some(choice_cards::TelegramAction::Select(index)) if index < entry.request.choices.len() => {
                                if force_reply || direct_task_confirmation {
                                    selected = Some(index);
                                    if progress.submit(&entry, channel, index, Some(comment.clone())).await.is_ok() { client.answer_callback_query(callback_id).await; break; }
                                } else if selected != Some(index) {
                                    selected = Some(index);
                                    progress.selected = selected;
                                    progress.comment = comment.clone();
                                    progress.remember(event_id.clone());
                                    progress.save(&entry, channel).await;
                                    client.answer_callback_query(callback_id).await;
                                    let keyboard = choice_cards::telegram_keyboard(&entry.request, selected);
                                    let html = choice_cards::telegram_html(&entry.request, selected, &comment, None, lang);
                                    let _ = client.edit_message_text(message_id, &html, Some("HTML"), Some(keyboard)).await;
                                }
                            }
                            Some(choice_cards::TelegramAction::Submit) => match selected {
                                Some(index) if !force_reply => {
                                        if progress.submit(&entry, channel, index, Some(comment.clone())).await.is_ok() { client.answer_callback_query(callback_id).await; break; }
                                }
                                _ => {
                                    let text = if lang == Lang::Zh { "请先选择一个选项。" } else { "Select an option first." };
                                    client.answer_callback_query_alert(callback_id, text).await;
                                }
                            },
                            None => client.answer_callback_query(callback_id).await,
                            _ => client.answer_callback_query(callback_id).await,
                        }
                    }
                    Some(crate::telegram::router::TgInbound::Text { text, reply_to_message_id, message_id: incoming_id, .. }) => {
                        let event_id = format!("text:{incoming_id}");
                        if progress.seen(&event_id) { continue; }
                        if reply_to_message_id == Some(message_id) {
                            let text = text.trim();
                            let input_index = entry.request.presentation.input()
                                .filter(|input| input.always_visible)
                                .and(selected)
                                .or_else(|| entry.request.choice_form_view().default_index)
                                .unwrap_or_else(|| entry.request.dismiss_index());
                            let max_chars = entry.request.input_max_chars_for_choice(input_index)
                                .unwrap_or(1000);
                            let extra = usize::from(!comment.is_empty());
                            if !text.is_empty() && comment.chars().count() + extra + text.chars().count() <= max_chars {
                                if !comment.is_empty() { comment.push('\n'); }
                                comment.push_str(text);
                                selected = Some(input_index);
                                progress.selected = selected;
                                progress.comment = comment.clone();
                                progress.remember(event_id);
                                progress.save(&entry, channel).await;
                                if force_reply {
                                    if progress.submit(&entry, channel, input_index, Some(comment.clone())).await.is_ok() { break; }
                                } else {
                                    let keyboard = choice_cards::telegram_keyboard(&entry.request, selected);
                                    let html = choice_cards::telegram_html(&entry.request, selected, &comment, None, lang);
                                    let _ = client.edit_message_text(message_id, &html, Some("HTML"), Some(keyboard)).await;
                                }
                            } else if !text.is_empty() {
                                let warning = input_limit_warning(&entry.request, lang);
                                let _ = client.send_reply_message(message_id, &warning).await;
                            }
                        }
                    }
                    None => { if paused(&entry) { return; } disconnected = true; break; }
                }
            }
        }
        if disconnected {
            fail(&entry, channel, "Telegram router stopped");
        }
        let html = choice_cards::telegram_html(
            &entry.request,
            selected,
            &comment,
            Some(&final_status(&entry, lang)),
            lang,
        );
        let _ = client
            .edit_message_text(message_id, &html, Some("HTML"), None)
            .await;
        if let Some(cancel_id) = cancel_message_id {
            let _ = client
                .edit_message_text(cancel_id, &final_status(&entry, lang), None, None)
                .await;
            events.clear_card_route(cancel_id);
        }
        let deadline = entry.deadline;
        drop(_operation);
        drop(entry);
        keep_telegram_tombstone(events, client, message_id, html, deadline).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmFieldKind, ConfirmInput,
        ConfirmPresentation, ConfirmSpec,
    };

    #[tokio::test]
    async fn a_restored_im_confirmation_retries_a_temporary_database_write_failure() {
        use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let store = Arc::new(Store::open(&path).unwrap());
        let spec: ConfirmSpec = serde_json::from_value(serde_json::json!({
            "title": "Continue?", "context": [], "detail": {"summary": "Continue", "bodyMd": ""},
            "choices": [
                {"id": "approve_once", "label": "Allow", "description": "", "role": "primary"},
                {"id": "deny", "label": "Deny", "description": "", "role": "destructive"}
            ], "presentation": {"type": "singleSelectSubmit", "submit_label": "Submit"}, "dismissActionId": "deny"
        })).unwrap();
        let task: crate::ipc::ConfirmTask = serde_json::from_value(serde_json::json!({
            "spec": spec, "source": "test", "lang": "en", "project": "", "agentKind": "claude", "agentSessionId": "test"
        })).unwrap();
        let (entry, mut result) = crate::daemon::request::create_internal_confirm(
            task.spec.clone(),
            "telegram",
            "en",
            "",
            "claude",
            Duration::from_secs(60),
        )
        .unwrap();
        let saved = Request {
            id: entry.request_id.clone(),
            task: Task::Confirm(Box::new(task)),
            show: Some(entry.show.clone()),
            created_at_ms: 123,
        };
        store.accept(&saved, &Call::new(), "task").unwrap();
        entry
            .coordinator
            .set_recovery(RequestContext::new(store.clone(), saved.id.clone(), true));
        let blocker = rusqlite::Connection::open(&path).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            blocker.execute_batch("COMMIT").unwrap();
        });
        let progress = Progress {
            pending: Some(0),
            ..Progress::default()
        };
        progress.restore_submission(&entry, "telegram").await;
        release.join().unwrap();
        let accepted = tokio::time::timeout(Duration::from_secs(2), result.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(accepted, crate::app::confirm_coordinator::ConfirmOutcome::Final(answer) if answer.action_id == "approve_once")
        );
        assert!(store
            .request(&saved.id)
            .unwrap()
            .unwrap()
            .decision
            .is_some());
    }

    #[test]
    fn channel_names_are_localized_for_terminal_copy() {
        assert!(!source_name("popup", Lang::En).is_empty());
        assert!(!source_name("feishu", Lang::Zh).is_empty());
    }

    #[test]
    fn dingtalk_permission_payload_matches_dedicated_template_contract() {
        let request = ConfirmSpec {
            title: "Permission".into(),
            context: vec![
                ConfirmField {
                    id: "agent".into(),
                    label: "Agent".into(),
                    value: "Codex".into(),
                    kind: ConfirmFieldKind::Text,
                },
                ConfirmField {
                    id: "tool".into(),
                    label: "Tool".into(),
                    value: "Bash".into(),
                    kind: ConfirmFieldKind::Text,
                },
            ],
            detail: ConfirmDetail {
                summary: "Run command".into(),
                body_md: "`git status`".into(),
            },
            choices: vec![
                ConfirmChoice {
                    id: "approve_once".into(),
                    label: "Approve once".into(),
                    description: String::new(),
                    role: crate::confirm::ActionRole::Primary,
                    variant: None,
                },
                ConfirmChoice {
                    id: "permission_suggestion_0".into(),
                    label: "Update permission".into(),
                    description: "Session".into(),
                    role: crate::confirm::ActionRole::Default,
                    variant: None,
                },
                ConfirmChoice {
                    id: "deny".into(),
                    label: "Deny".into(),
                    description: String::new(),
                    role: crate::confirm::ActionRole::Destructive,
                    variant: None,
                },
            ],
            presentation: ConfirmPresentation::SingleSelectSubmit {
                input: None,
                submit_label: "Submit".into(),
                default_action_id: None,
            },
            dismiss_action_id: "deny".into(),
        }
        .into_request("r".into(), 1, 2)
        .unwrap();
        let payload = dingtalk_param_map(&request, Lang::En);
        assert_eq!(payload["deny_index"], "2");
        assert_eq!(payload["submit_label"], "Submit");
        assert_eq!(
            payload["reason_placeholder"],
            "Tell the Agent what it should do"
        );
        let markdown = payload["markdown"].as_str().unwrap();
        let reason = markdown.find("**Reason:** Run command").unwrap();
        let tool = markdown.find("**Bash**").unwrap();
        let body = markdown.find("`git status`").unwrap();
        assert!(reason < tool && tool < body);
        assert!(!markdown.contains("Codex"));
        assert!(!markdown.contains("**Agent:**"));
        assert!(payload.get("single").is_none());
        assert!(payload.get("allow_input").is_none());
        let options: serde_json::Value =
            serde_json::from_str(payload["options"].as_str().unwrap()).unwrap();
        assert_eq!(options.as_array().unwrap().len(), 3);
        assert!(options.as_array().unwrap().iter().all(|option| option["md"]
            .as_str()
            .is_some_and(|text| !text.contains("Recommended"))));
    }

    #[test]
    fn dingtalk_permission_uses_published_dedicated_template() {
        assert_eq!(
            DEFAULT_DINGTALK_PERMISSION_TEMPLATE_ID,
            "3a5ce2de-99b8-4a79-a4ea-622897526645.schema"
        );
    }

    #[test]
    fn dingtalk_task_payload_enables_question_template_input_without_options() {
        let request = ConfirmSpec {
            title: "Enter task".into(),
            context: vec![],
            detail: ConfirmDetail {
                summary: "**Describe the task**\n\n- **Agent:** Codex\n- **Workspace:** Demo"
                    .into(),
                body_md: String::new(),
            },
            choices: vec![
                ConfirmChoice {
                    id: "start".into(),
                    label: "Start".into(),
                    description: String::new(),
                    role: crate::confirm::ActionRole::Primary,
                    variant: None,
                },
                ConfirmChoice {
                    id: "cancel".into(),
                    label: "Cancel".into(),
                    description: String::new(),
                    role: crate::confirm::ActionRole::Destructive,
                    variant: None,
                },
            ],
            presentation: ConfirmPresentation::SingleSelectSubmit {
                input: Some(ConfirmInput {
                    id: "task".into(),
                    visible_when_action_id: "start".into(),
                    visible_when_action_ids: Vec::new(),
                    always_visible: false,
                    required: true,
                    prefix_chars_by_action_id: Default::default(),
                    label: "Task".into(),
                    placeholder: "Describe".into(),
                    max_chars: 3000,
                }),
                submit_label: "Start task".into(),
                default_action_id: Some("start".into()),
            },
            dismiss_action_id: "cancel".into(),
        }
        .into_request("task".into(), 1, 2)
        .unwrap();
        let payload = dingtalk_param_map(&request, Lang::En);
        assert_eq!(payload["allow_input"], "true");
        assert_eq!(payload["single"], "true");
        assert_eq!(payload["options"], "[]");
        assert!(payload["markdown"]
            .as_str()
            .unwrap()
            .contains("common_footnote_text_style__font_size"));
        let markdown = payload["markdown"].as_str().unwrap();
        assert!(markdown.starts_with(
            "<font sizeToken=common_body_text_style__font_size>**Describe the task**</font>"
        ));
        assert!(markdown.contains(
            "\n- <font sizeToken=common_footnote_text_style__font_size>**Agent:** Codex</font>"
        ));

        let mut todo_request = request.clone();
        todo_request.choices.insert(
            1,
            ConfirmChoice {
                id: "todo:1".into(),
                label: "Run todo: ⚡ Project TODO".into(),
                description: String::new(),
                role: crate::confirm::ActionRole::Default,
                variant: None,
            },
        );
        let input = match &mut todo_request.presentation {
            ConfirmPresentation::SingleSelectSubmit { input, .. } => input.as_mut().unwrap(),
        };
        input.always_visible = true;
        let todo_payload = dingtalk_param_map(&todo_request, Lang::En);
        let options: serde_json::Value =
            serde_json::from_str(todo_payload["options"].as_str().unwrap()).unwrap();
        assert_eq!(options.as_array().unwrap().len(), 2);
        assert!(options[0]["md"].as_str().unwrap().contains("Recommended"));
        assert!(options[1]["md"].as_str().unwrap().contains("Project TODO"));
        assert!(options[1]["md"].as_str().unwrap().contains("【TODO】"));
        assert!(!options[1]["md"].as_str().unwrap().contains("Run todo:"));
        assert!(!todo_payload["options"].as_str().unwrap().contains("Cancel"));
    }

    #[test]
    fn dingtalk_task_input_form_flattens_todo_and_agent_refs() {
        let request = ConfirmSpec {
            title: "Start task".into(),
            context: Vec::new(),
            detail: ConfirmDetail {
                summary: "Follow [Fix login](askhuman://todo/a1b2c3d4)".into(),
                body_md: "- Child [Worker](askhuman://agent/codex:0195a1b2-3c4d-7e8f)".into(),
            },
            choices: vec![
                ConfirmChoice {
                    id: "start".into(),
                    label: "Start".into(),
                    description: String::new(),
                    role: crate::confirm::ActionRole::Primary,
                    variant: None,
                },
                ConfirmChoice {
                    id: "cancel".into(),
                    label: "Cancel".into(),
                    description: String::new(),
                    role: crate::confirm::ActionRole::Destructive,
                    variant: None,
                },
            ],
            presentation: ConfirmPresentation::SingleSelectSubmit {
                input: Some(ConfirmInput {
                    id: "task".into(),
                    visible_when_action_id: "start".into(),
                    visible_when_action_ids: Vec::new(),
                    always_visible: false,
                    required: true,
                    prefix_chars_by_action_id: Default::default(),
                    label: "Task".into(),
                    placeholder: "Describe".into(),
                    max_chars: 3000,
                }),
                submit_label: "Start task".into(),
                default_action_id: Some("start".into()),
            },
            dismiss_action_id: "cancel".into(),
        }
        .into_request("task-ref".into(), 1, 2)
        .unwrap();
        let payload = dingtalk_param_map(&request, Lang::En);
        let markdown = payload["markdown"].as_str().unwrap();
        assert!(!markdown.contains("askhuman://"), "{markdown}");
        assert!(markdown.contains("📌 Fix login (#a1b2c3d4)"), "{markdown}");
        assert!(markdown.contains("[Codex] Worker"), "{markdown}");
    }
}
