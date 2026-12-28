//! 飞书 Channel：长连接(WebSocket)收（卡片回调 card.action.trigger + 用户消息 im.message.receive_v1）
//! + OpenAPI 发（文本 / 图片 / 文件 / 互动卡片）。
//!
//! 方案 A（默认）：提问以**互动卡片**（卡片 JSON 2.0）下发——表单容器内放勾选器(多选)、输入框(补充文字)、
//! 提交按钮；用户点「提交」产生一次 `card.action.trigger` 回调（含 `form_value`）完成该题；
//! 作答期间在聊天里发的图片/文件会被累积进答案（纯文字忽略，请用卡片输入框）。卡片回调走长连接，零公网。
//!
//! 方案 B（兜底）：当卡片投放失败时，回退「纯文本 + 编号选项」——用户回一条消息即完成该题。
//!
//! 编排逻辑复用 `conversation::run_conversation`，本文件提供传输实现 `FeishuSession`
//! （`MessagingChannel`）+ 薄外层 `FeishuChannel`。

use super::conversation::{
    run_conversation, AttachmentProgress, InboundReply, MessagingChannel, PendingAttachment,
    QuestionCtx, QuestionOutcome, QuestionProgress,
};
use super::{Channel, ConversationOrigin, Interruption, Preemption, ResultSink};
use crate::config::FeishuChannelConfig;
use crate::feishu::card;
use crate::feishu::client::FeishuClient;
use crate::feishu::router::{FsInbound, FsRouter, RoutedFs};
use crate::i18n::{self, Lang};
use crate::models::{ImageAttachment, MessagePrompt, QuestionAnswer};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 抢答轮询粒度：每隔此时长检查一次抢答信号。
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Message（正文+附件）发完到发第一道题之间的等待时长，保证「先 message 后题目」的视觉顺序。
const MESSAGE_SETTLE_DELAY: Duration = Duration::from_millis(500);

async fn send_inbound_reply(client: &FeishuClient, reply: InboundReply, lang: Lang) {
    match reply {
        InboundReply::Text(text) => {
            let _ = client.send_text(&text).await;
        }
        InboundReply::Help(view) => {
            let rich = card::build_help_card(&view, lang);
            if client.send_card(&rich).await.is_err() {
                let plain = crate::autochannel::render_help_plain(&view, lang);
                let _ = client.send_text(&plain).await;
            }
        }
    }
}

/// 薄外层：接 Coordinator（并行抢答），把会话委托给 `run_conversation` + `FeishuSession`。
pub struct FeishuChannel {
    config: FeishuChannelConfig,
    preempt: Arc<Preemption>,
    /// Daemon 持有的共享且常热的 Router，不在此处保活。
    router: Arc<FsRouter>,
}

impl FeishuChannel {
    /// Daemon 外层：复用共享且常热的 Router（跨请求复用，根治多连接抢消息）。
    pub fn shared(config: FeishuChannelConfig, router: Arc<FsRouter>) -> Self {
        Self {
            config,
            preempt: Arc::new(Preemption::new()),
            router,
        }
    }
}

impl Channel for FeishuChannel {
    fn id(&self) -> &str {
        "feishu"
    }

    fn start(
        &self,
        request: &crate::models::AskRequest,
        origin: &ConversationOrigin,
        sink: ResultSink,
    ) {
        let config = self.config.clone();
        let preempt = self.preempt.clone();
        let request = request.clone();
        let origin = origin.clone();
        let router = self.router.clone();
        tauri::async_runtime::spawn(async move {
            let lang = Lang::current();
            // 本会话的事件源句柄：向共享 Router 注册，会话结束时随句柄丢弃而注销。
            let events: RoutedFs = router.register();
            let mut session = FeishuSession::new(config, events);
            if let Err(e) = session.open().await {
                eprintln!(
                    "{}{}",
                    i18n::warn_prefix(lang),
                    i18n::tr(lang, "channel.fsConfigInvalidSkip").replace("{e}", &e)
                );
                sink.surface_lost("feishu", &e);
                return;
            }
            run_conversation(&mut session, &request, &origin, preempt, sink).await;
        });
    }

    fn interrupt(&self, reason: &Interruption) {
        self.preempt.interrupt(reason.clone());
    }
}

/// 传输实现：持有 OpenAPI client（发送/置灰）与 Router 事件源句柄（接收，长连接由 Router 独占）。
pub struct FeishuSession {
    config: FeishuChannelConfig,
    client: Option<FeishuClient>,
    events: Option<RoutedFs>,
}

impl FeishuSession {
    pub fn new(config: FeishuChannelConfig, events: RoutedFs) -> Self {
        Self {
            config,
            client: None,
            events: Some(events),
        }
    }
}

#[async_trait::async_trait]
impl MessagingChannel for FeishuSession {
    fn id(&self) -> &str {
        "feishu"
    }

    async fn open(&mut self) -> Result<(), String> {
        // 长连接由 Router 独占，这里只需 OpenAPI client（发送卡片/消息/置灰）。
        let client = FeishuClient::new(&self.config).map_err(|e| e.to_string())?;
        if client.open_id().is_empty() {
            return Err(
                i18n::tr(Lang::current(), "err.fsEmptyConfig").replace("{field}", "Open ID")
            );
        }
        self.client = Some(client);
        Ok(())
    }

    async fn send_message_prompt(
        &mut self,
        message: &MessagePrompt,
        is_markdown: bool,
        header: &str,
        lang: Lang,
    ) {
        let Some(client) = self.client.as_ref() else {
            return;
        };
        // 飞书无 markdown 文本消息：markdown 模式下用卡片（markdown 组件）渲染正文；
        // 非 markdown 或正文为空则发纯文本。
        let result = if is_markdown && !message.text.trim().is_empty() {
            let card = card::build_message_card(header, &message.text);
            client.send_card(&card).await.map(|_| ())
        } else {
            let body = if message.text.trim().is_empty() {
                header.to_string()
            } else {
                format!("{}\n\n{}", header, message.text)
            };
            client.send_text(&body).await.map(|_| ())
        };
        if let Err(e) = result {
            eprintln!(
                "{}{}",
                i18n::warn_prefix(lang),
                i18n::tr(lang, "channel.fsMessageSendFailed").replace("{e}", &e.to_string())
            );
        }

        // 展示文件：图片用 image 消息，其余用 file 消息（原生收发，不做文本转 docx）。
        for file in &message.files {
            if let Err(e) = send_attachment(client, &file.path, &file.name, file.is_image).await {
                eprintln!(
                    "{}{}",
                    i18n::warn_prefix(lang),
                    i18n::tr(lang, "channel.fsFileSendFailedLog")
                        .replace("{path}", &file.path)
                        .replace("{e}", &e.to_string())
                );
                let _ = client
                    .send_text(
                        &i18n::tr(lang, "channel.fileSendFailed").replace("{name}", &file.name),
                    )
                    .await;
            }
        }

        tokio::time::sleep(MESSAGE_SETTLE_DELAY).await;
    }

    async fn ask_question(
        &mut self,
        ctx: &QuestionCtx<'_>,
        preempt: &Preemption,
    ) -> QuestionOutcome {
        let title = if ctx.header.is_empty() {
            i18n::tr(ctx.lang, "channel.fsTitleFallback")
        } else {
            ctx.header
        };
        let Self {
            client,
            events,
            config,
        } = self;
        let (Some(client), Some(events)) = (client.as_ref(), events.as_mut()) else {
            return QuestionOutcome::Lost;
        };
        let open_id = config.open_id.trim().to_string();
        let mut saved = match ctx.saved::<QuestionProgress>("feishu") {
            Ok(saved) => saved,
            Err(error) => {
                eprintln!("[feishu] cannot restore question: {error}");
                return QuestionOutcome::Lost;
            }
        };
        let route_id = format!(
            "{}|{}",
            config.base_url.trim_end_matches('/'),
            config.app_id.trim()
        );
        if saved
            .target_id
            .as_ref()
            .is_some_and(|target| target != &open_id)
            || saved.route_id.as_ref().is_some_and(|bot| bot != &route_id)
        {
            return QuestionOutcome::Lost;
        }
        if !ctx
            .commit(
                "feishu",
                &serde_json::json!({"targetId": open_id, "routeId": route_id}),
                preempt,
            )
            .await
        {
            return QuestionOutcome::Interrupted;
        }
        if let Some(answer) = saved.answer.take() {
            if let Some(id) = &saved.message_id {
                let card = finalized_question(
                    ctx,
                    title,
                    Some(&answer),
                    i18n::tr(ctx.lang, "channel.fsSubmitted"),
                );
                let _ = client.patch_card(id, &card).await;
            }
            return QuestionOutcome::Answered(answer);
        }
        if saved.text_mode {
            return ask_question_text(client, events, &open_id, ctx, preempt).await;
        }
        if preempt.is_cancelled() && saved.message_id.is_none() {
            return QuestionOutcome::Interrupted;
        }
        let mut selected = saved.selected_options.clone();
        let message_id = match saved.message_id.clone() {
            Some(id) => id,
            None => match client
                .send_card(&question_card(ctx, title, &selected))
                .await
            {
                Ok(id) => {
                    if !ctx
                        .commit("feishu", &serde_json::json!({"messageId": id}), preempt)
                        .await
                    {
                        return QuestionOutcome::Interrupted;
                    }
                    id
                }
                Err(error) => {
                    eprintln!("[feishu] card delivery failed: {error}");
                    let _ = ctx.save("feishu", &serde_json::json!({"textMode": true}));
                    return ask_question_text(client, events, &open_id, ctx, preempt).await;
                }
            },
        };
        register_card(events, ctx, &message_id, &open_id);
        let attachments = AttachmentProgress::new(ctx, "feishu", &saved);
        let mut downloads = attachments
            .pending()
            .into_iter()
            .map(|pending| start_attachment_download(client, pending, &attachments, ctx.lang))
            .collect::<Vec<_>>();
        let mut submission = saved.submission;
        let mut finalized_by_callback = false;
        while submission.is_none() {
            let event = if preempt.is_handoff() {
                match events.try_recv() {
                    Some(event) => event,
                    None => break,
                }
            } else {
                if preempt.is_cancelled() {
                    break;
                }
                match tokio::time::timeout(POLL_INTERVAL, events.recv()).await {
                    Ok(Some(event)) => event,
                    Ok(None) => {
                        if preempt.is_cancelled() {
                            break;
                        }
                        events.clear_active(Some(&message_id), &open_id);
                        return QuestionOutcome::Lost;
                    }
                    Err(_) => continue,
                }
            };
            match event {
                FsInbound::Card { data, ack } => {
                    match card::parse_card_submit(&data, ctx.options) {
                        Some(reply)
                            if reply.message_id == message_id && reply.open_id == open_id =>
                        {
                            let answer = ctx.submitted_answer(
                                if ctx.single {
                                    selected.clone()
                                } else {
                                    reply.selected_options
                                },
                                reply.user_input,
                            );
                            if !ctx
                                .commit_response(
                                    "feishu",
                                    &serde_json::json!({"submission": answer}),
                                    preempt,
                                )
                                .await
                            {
                                let _ = ack.send(None);
                                break;
                            }
                            let card = finalized_question(
                                ctx,
                                title,
                                Some(&answer),
                                i18n::tr(ctx.lang, "channel.fsSubmitted"),
                            );
                            finalized_by_callback = ack
                                .send_and_wait(Some(card::callback_update_card(card)))
                                .await
                                .is_ok();
                            submission = Some(answer);
                        }
                        _ => {
                            if ctx.single && !ctx.note {
                                if let Some((actor, id, index)) = card::parse_toggle(&data) {
                                    if id == message_id
                                        && actor == open_id
                                        && index < ctx.options.len()
                                    {
                                        toggle_single(&mut selected, &ctx.options[index].text);
                                        let _ = ctx.save(
                                            "feishu",
                                            &serde_json::json!({"selectedOptions": selected}),
                                        );
                                        let _ = ack.send(Some(card::callback_update_card(
                                            question_card(ctx, title, &selected),
                                        )));
                                        continue;
                                    }
                                }
                            }
                            let _ = ack.send(None);
                        }
                    }
                }
                FsInbound::Message(event) => {
                    if event_open_id(&event) != open_id {
                        continue;
                    }
                    if let Some((kind, id, _)) = parse_message(&event) {
                        if matches!(kind.as_str(), "image" | "file") {
                            if !attachments.queue(id.clone(), event.clone()).await {
                                continue;
                            }
                            downloads.push(start_attachment_download(
                                client,
                                PendingAttachment {
                                    id,
                                    event: event.clone(),
                                },
                                &attachments,
                                ctx.lang,
                            ));
                        }
                    }
                    if let Some(reply) = super::conversation::answer_inbound_reply(
                        ack_kind(&event),
                        crate::autochannel::AckMode::Card,
                        &message_text(&event),
                        "feishu",
                        ctx.lang,
                    ) {
                        let client = client.clone();
                        let lang = ctx.lang;
                        tauri::async_runtime::spawn(async move {
                            send_inbound_reply(&client, reply, lang).await;
                        });
                    }
                }
            }
        }
        if let Some(mut answer) = submission {
            for download in downloads {
                let _ = download.await;
            }
            attachments.fill(&mut answer);
            if ctx
                .commit_response("feishu", &serde_json::json!({"answer": answer}), preempt)
                .await
            {
                if !finalized_by_callback {
                    let card = finalized_question(
                        ctx,
                        title,
                        Some(&answer),
                        i18n::tr(ctx.lang, "channel.fsSubmitted"),
                    );
                    let _ = client.patch_card(&message_id, &card).await;
                }
                events.clear_active(Some(&message_id), &open_id);
                return QuestionOutcome::Answered(answer);
            }
        } else if preempt.is_handoff() {
            for download in downloads {
                let _ = download.await;
            }
        }
        if preempt.is_handoff() {
            events.clear_active(Some(&message_id), &open_id);
            return QuestionOutcome::Interrupted;
        }
        let status = match preempt.reason() {
            Some(Interruption::AnsweredBy(winner)) => {
                i18n::tr(ctx.lang, "channel.fsAnsweredVia").replace("{source}", &winner)
            }
            Some(Interruption::Cancelled(source)) if !source.is_empty() => {
                i18n::tr(ctx.lang, "channel.fsCancelledBy").replace("{source}", &source)
            }
            _ => i18n::tr(ctx.lang, "channel.fsCancelled").to_string(),
        };
        let final_card = finalized_question(ctx, title, None, &status);
        let action = match client.patch_card(&message_id, &final_card).await {
            Ok(()) => "card_finalize_succeeded",
            Err(error) => {
                eprintln!("[feishu] failed to finalize interrupted card: {error}");
                "card_finalize_failed"
            }
        };
        crate::daemon::lifecycle::log_runtime_event("channel_feishu", action, None);
        events.clear_active(Some(&message_id), &open_id);
        QuestionOutcome::Interrupted
    }

    async fn close(&mut self) {
        // 丢弃事件源句柄 → 从 Router 注销路由（Daemon 下及时清理，避免陈旧路由堆积）。
        self.events = None;
    }
}

fn question_card(ctx: &QuestionCtx<'_>, title: &str, selected: &[String]) -> Value {
    if let Some(label) = ctx.note_option() {
        return card::build_note_card(i18n::tr(ctx.lang, "channel.noteCaption"), label, false);
    }
    card::build_question_card_with_todo(
        title,
        ctx.text,
        ctx.options,
        ctx.is_markdown,
        ctx.single,
        ctx.select_only,
        selected,
        i18n::tr(ctx.lang, "channel.fsInputPlaceholder"),
        i18n::tr(ctx.lang, "channel.fsSubmitButton"),
        i18n::tr(ctx.lang, "channel.feishuRecommendedPrefix"),
        i18n::tr(ctx.lang, "whatsNext.todoPrefix"),
        i18n::tr(ctx.lang, "channel.feishuTodoPrefix"),
    )
}

fn finalized_question(
    ctx: &QuestionCtx<'_>,
    title: &str,
    answer: Option<&QuestionAnswer>,
    status: &str,
) -> Value {
    if let Some(label) = ctx.note_option() {
        let label = if answer.is_some() { label } else { status };
        return card::build_note_card(i18n::tr(ctx.lang, "channel.noteCaption"), label, true);
    }
    card::build_finalized_card_with_todo(
        &card::Finalized {
            title,
            text: ctx.text,
            is_markdown: ctx.is_markdown,
            options: ctx.options,
            selected: answer.map_or(&[], |answer| answer.selected_options.as_slice()),
            user_input: answer.and_then(|answer| answer.user_input.as_deref()),
            input_placeholder: i18n::tr(ctx.lang, "channel.fsInputPlaceholder"),
            note_label: i18n::tr(ctx.lang, "channel.fsNoteLabel"),
            button_label: status,
            recommended_prefix: i18n::tr(ctx.lang, "channel.feishuRecommendedPrefix"),
            single: ctx.single,
            select_only: ctx.select_only,
        },
        i18n::tr(ctx.lang, "whatsNext.todoPrefix"),
        i18n::tr(ctx.lang, "channel.feishuTodoPrefix"),
    )
}

fn start_attachment_download(
    client: &FeishuClient,
    pending: PendingAttachment,
    progress: &AttachmentProgress,
    lang: Lang,
) -> tauri::async_runtime::JoinHandle<()> {
    let client = client.clone();
    let progress = progress.clone();
    let operation = progress.begin_download();
    tauri::async_runtime::spawn(async move {
        let Ok(_operation) = operation else {
            return;
        };
        let images = Arc::new(Mutex::new(Vec::new()));
        let files = Arc::new(Mutex::new(Vec::new()));
        accumulate_attachment(&client, &pending.event, &images, &files, lang).await;
        let received_images = std::mem::take(&mut *images.lock().unwrap());
        let received_files = std::mem::take(&mut *files.lock().unwrap());
        progress.complete(&pending.id, received_images, received_files);
    })
}

/// 兜底：纯文本 + 编号选项问一题（卡片投放失败时使用）。用户回一条消息即完成该题。
async fn ask_question_text(
    client: &FeishuClient,
    events: &mut RoutedFs,
    open_id: &str,
    ctx: &QuestionCtx<'_>,
    preempt: &Preemption,
) -> QuestionOutcome {
    if ctx.note {
        return QuestionOutcome::Lost;
    }
    let saved = match ctx.saved::<QuestionProgress>("feishu") {
        Ok(saved) => saved,
        Err(_) => return QuestionOutcome::Lost,
    };
    if let Some(answer) = saved.answer {
        return QuestionOutcome::Answered(answer);
    }
    // 编号回复按原文映射（编号清单展示用显示文本，见 build_question_text）。
    let option_texts: Vec<String> = ctx.options.iter().map(|o| o.text.clone()).collect();
    let body = build_question_text(ctx);
    if !saved.text_sent {
        if let Err(e) = client.send_text(&body).await {
            eprintln!(
                "{}{}",
                i18n::warn_prefix(ctx.lang),
                i18n::tr(ctx.lang, "channel.fsQuestionSendFailed").replace("{e}", &e.to_string())
            );
            // Neither the card nor the plain-text fallback reached the human: this surface cannot
            // carry the question. Waiting here would only hide the failure from the caller.
            return QuestionOutcome::Lost;
        }
        if !ctx
            .commit(
                "feishu",
                &serde_json::json!({"textMode": true, "textSent": true}),
                preempt,
            )
            .await
        {
            return QuestionOutcome::Interrupted;
        }
    }

    // 文本兜底无卡片：认领本 open_id 的聊天消息即可（不登记卡片精确路由）。
    events.set_active(None, open_id);

    loop {
        let ev = if preempt.is_handoff() {
            match events.try_recv() {
                Some(event) => event,
                None => break,
            }
        } else {
            if preempt.is_cancelled() {
                break;
            }
            match tokio::time::timeout(POLL_INTERVAL, events.recv()).await {
                Ok(Some(ev)) => ev,
                Ok(None) => {
                    if preempt.is_cancelled() {
                        break;
                    }
                    events.clear_active(None, open_id);
                    return QuestionOutcome::Lost;
                }
                Err(_) => continue,
            }
        };
        match ev {
            FsInbound::Message(event) => {
                if event_open_id(&event) != open_id {
                    continue;
                }
                let kind = ack_kind(&event).or(Some(crate::autochannel::AckKind::Text));
                let text = message_text(&event);
                if let Some(answer) =
                    message_to_answer(client, &event, &option_texts, ctx.select_only, ctx.single)
                        .await
                {
                    if !ctx
                        .commit_response("feishu", &serde_json::json!({"answer": answer}), preempt)
                        .await
                    {
                        break;
                    }
                    // 接受 → 确认（spec R2 文本兜底）。
                    if let Some(reply) = super::conversation::answer_inbound_reply(
                        kind,
                        crate::autochannel::AckMode::Fallback,
                        &text,
                        "feishu",
                        ctx.lang,
                    ) {
                        send_inbound_reply(client, reply, ctx.lang).await;
                    }
                    events.clear_active(None, open_id);
                    return QuestionOutcome::Answered(answer);
                } else {
                    // 未接受 → 引导（spec R3）；命令交 handle_inbound，不回引导。
                    if let Some(reply) = super::conversation::answer_inbound_reply(
                        None,
                        crate::autochannel::AckMode::Fallback,
                        &text,
                        "feishu",
                        ctx.lang,
                    ) {
                        send_inbound_reply(client, reply, ctx.lang).await;
                    }
                }
            }
            // 文本兜底路径未登记卡片路由，不会收到卡片回调；忽略（回空 ACK 以防万一）。
            FsInbound::Card { ack, .. } => {
                let _ = ack.send(None);
            }
        }
    }
    events.clear_active(None, open_id);
    QuestionOutcome::Interrupted
}

/// 累积聊天里收到的图片/文件（卡片作答期间）；纯文字等忽略。
/// 在并发下载任务中调用：下载完成后再锁住共享集合追加（锁期间不 await）。
async fn accumulate_attachment(
    client: &FeishuClient,
    event: &Value,
    images: &Mutex<Vec<ImageAttachment>>,
    files: &Mutex<Vec<String>>,
    lang: Lang,
) {
    let Some((msg_type, message_id, content)) = parse_message(event) else {
        return;
    };
    match msg_type.as_str() {
        "image" => {
            let Some(key) = content.get("image_key").and_then(|v| v.as_str()) else {
                return;
            };
            match download_image(client, &message_id, key).await {
                Ok(img) => images.lock().unwrap().push(img),
                Err(e) => eprintln!(
                    "{}{}",
                    i18n::warn_prefix(lang),
                    i18n::tr(lang, "channel.fsImageDownloadFailed").replace("{e}", &e)
                ),
            }
        }
        "file" => {
            let Some(key) = content.get("file_key").and_then(|v| v.as_str()) else {
                return;
            };
            let file_name = content
                .get("file_name")
                .and_then(|v| v.as_str())
                .unwrap_or("file");
            let ext = ext_of(file_name);
            match client
                .download_resource_to(&message_id, key, "file", ext)
                .await
            {
                Ok(path) => files.lock().unwrap().push(path),
                Err(e) => eprintln!(
                    "{}{}",
                    i18n::warn_prefix(lang),
                    i18n::tr(lang, "channel.fsFileDownloadFailed").replace("{e}", &e.to_string())
                ),
            }
        }
        _ => {} // 文字 / 富文本 等：卡片模式下忽略（请用卡片输入框）。
    }
}

/// 飞书聊天消息 → 回执内容种类：图片/文件是可累积进答案的附件；其余（文字/富文本等）非附件→ None。
fn ack_kind(event: &Value) -> Option<crate::autochannel::AckKind> {
    use crate::autochannel::AckKind;
    let msg_type = parse_message(event).map(|(t, _, _)| t).unwrap_or_default();
    match msg_type.as_str() {
        "image" => Some(AckKind::Image),
        "file" => Some(AckKind::File),
        _ => None,
    }
}

/// 组装提问正文（纯文本兜底）：头部（加粗）+ 正文 + 编号选项 + 作答提示。
fn build_question_text(ctx: &QuestionCtx<'_>) -> String {
    let mut s = String::new();
    if !ctx.header.is_empty() {
        s.push_str(ctx.header);
        s.push_str("\n\n");
    }
    if !ctx.text.is_empty() {
        s.push_str(ctx.text);
        s.push_str("\n\n");
    }
    if ctx.options.is_empty() {
        s.push_str(i18n::tr(ctx.lang, "channel.ddHintFree"));
    } else {
        for (i, opt) in ctx.options.iter().enumerate() {
            s.push_str(&format!(
                "{}. {}\n",
                i + 1,
                super::conversation::display_text(opt, ctx.lang)
            ));
        }
        s.push('\n');
        s.push_str(i18n::tr(ctx.lang, "channel.ddHintOptions"));
    }
    s.trim_end().to_string()
}

/// 把一条用户消息转成回答；非可作答类型返回 None（继续等待）。
/// 严格模式（`select_only`）忽略自由文字与附件，只接受编号选择；单选只取首个编号。
async fn message_to_answer(
    client: &FeishuClient,
    event: &Value,
    options: &[String],
    select_only: bool,
    single: bool,
) -> Option<QuestionAnswer> {
    let (msg_type, message_id, content) = parse_message(event)?;
    match msg_type.as_str() {
        "text" => {
            let text = content
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim();
            // The IM observer owns commands, including a numbered /msg without a body.
            if text.is_empty()
                || crate::autochannel::classify(text) != crate::autochannel::Parsed::Text
            {
                return None;
            }
            let (mut selected, user_input) = parse_reply(text, options);
            if single {
                selected.truncate(1);
            }
            // 严格模式忽略自由文字（只认编号选择）。
            let user_input = if select_only { None } else { user_input };
            if selected.is_empty() && user_input.is_none() {
                return None;
            }
            Some(QuestionAnswer {
                selected_options: selected,
                user_input,
                images: Vec::new(),
                files: Vec::new(),
                todo_ids: Vec::new(),
            })
        }
        // 严格模式禁附件：图片/文件回复忽略（继续等待编号选择）。
        "image" if select_only => None,
        "file" if select_only => None,
        "image" => {
            let key = content.get("image_key").and_then(|v| v.as_str())?;
            match download_image(client, &message_id, key).await {
                Ok(img) => Some(QuestionAnswer {
                    selected_options: Vec::new(),
                    user_input: None,
                    images: vec![img],
                    files: Vec::new(),
                    todo_ids: Vec::new(),
                }),
                Err(e) => {
                    let lang = Lang::current();
                    eprintln!(
                        "{}{}",
                        i18n::warn_prefix(lang),
                        i18n::tr(lang, "channel.fsImageDownloadFailed").replace("{e}", &e)
                    );
                    None
                }
            }
        }
        "file" => {
            let key = content.get("file_key").and_then(|v| v.as_str())?;
            let file_name = content
                .get("file_name")
                .and_then(|v| v.as_str())
                .unwrap_or("file");
            let ext = ext_of(file_name);
            match client
                .download_resource_to(&message_id, key, "file", ext)
                .await
            {
                Ok(path) => Some(QuestionAnswer {
                    selected_options: Vec::new(),
                    user_input: None,
                    images: Vec::new(),
                    files: vec![path],
                    todo_ids: Vec::new(),
                }),
                Err(e) => {
                    let lang = Lang::current();
                    eprintln!(
                        "{}{}",
                        i18n::warn_prefix(lang),
                        i18n::tr(lang, "channel.fsFileDownloadFailed")
                            .replace("{e}", &e.to_string())
                    );
                    None
                }
            }
        }
        _ => None,
    }
}

/// 单选互斥（原文）：点中已选项则清空；否则清空后只保留该项。
fn toggle_single(selected: &mut Vec<String>, option: &str) {
    if selected.iter().any(|s| s == option) {
        selected.clear();
    } else {
        selected.clear();
        selected.push(option.to_string());
    }
}

/// 解析文字回复：纯编号（含逗号/空格分隔）→ 映射选项；否则整条作为自由文本。
fn parse_reply(text: &str, options: &[String]) -> (Vec<String>, Option<String>) {
    let trimmed = text.trim();
    let selection_only = !options.is_empty()
        && trimmed.chars().all(|c| {
            c.is_ascii_digit()
                || c.is_whitespace()
                || matches!(c, ',' | '，' | '、' | '/' | ';' | '；' | '.' | '。')
        });
    if selection_only {
        let mut selected: Vec<String> = Vec::new();
        for tok in trimmed.split(|c: char| !c.is_ascii_digit()) {
            if tok.is_empty() {
                continue;
            }
            if let Ok(n) = tok.parse::<usize>() {
                if n >= 1 && n <= options.len() {
                    let opt = options[n - 1].clone();
                    if !selected.contains(&opt) {
                        selected.push(opt);
                    }
                }
            }
        }
        if !selected.is_empty() {
            return (selected, None);
        }
    }
    (Vec::new(), Some(trimmed.to_string()))
}

/// 取消息发送者 open_id。
fn event_open_id(event: &Value) -> &str {
    event
        .get("sender")
        .and_then(|s| s.get("sender_id"))
        .and_then(|i| i.get("open_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
}

/// 取聊天消息的纯文本内容（仅 `text` 类型有；其它类型返回空串）。用于判断是否斜线命令。
fn message_text(event: &Value) -> String {
    match parse_message(event) {
        Some((t, _, content)) if t == "text" => content
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

/// 解析 `event.message`：返回 (message_type, message_id, 解析后的 content)。
fn parse_message(event: &Value) -> Option<(String, String, Value)> {
    let message = event.get("message")?;
    let msg_type = message
        .get("message_type")
        .and_then(|v| v.as_str())?
        .to_string();
    let message_id = message
        .get("message_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let content_str = message
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("{}");
    let content: Value = serde_json::from_str(content_str).unwrap_or(Value::Null);
    Some((msg_type, message_id, content))
}

/// 下载图片消息并转为 `ImageAttachment`（raw base64 + media_type）。
async fn download_image(
    client: &FeishuClient,
    message_id: &str,
    image_key: &str,
) -> Result<ImageAttachment, String> {
    use base64::engine::general_purpose::STANDARD as B64;
    use base64::Engine;
    let path = client
        .download_resource_to(message_id, image_key, "image", "png")
        .await
        .map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(ImageAttachment {
        data: B64.encode(bytes),
        media_type: "image/png".to_string(),
        filename: None,
    })
}

/// 上传并发送一个附件（图片/文件）。
async fn send_attachment(
    client: &FeishuClient,
    path: &str,
    name: &str,
    is_image: bool,
) -> Result<(), crate::feishu::FeishuError> {
    if is_image {
        let image_key = client.upload_image(path).await?;
        client.send_image(&image_key).await?;
    } else {
        let file_key = client.upload_file(path, name).await?;
        client.send_file(&file_key).await?;
    }
    Ok(())
}

/// 取文件扩展名（无则空串）。
fn ext_of(name: &str) -> &str {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
}

pub(super) fn register_card(events: &RoutedFs, ctx: &QuestionCtx<'_>, card: &str, sender: &str) {
    events.set_active(Some(card), ctx.loose_message_sender(sender));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn numbered_msg_does_not_answer_the_pending_question() {
        let client = FeishuClient::new(&FeishuChannelConfig {
            enabled: true,
            app_id: "test-app".into(),
            app_secret: "test-secret".into(),
            open_id: "test-user".into(),
            base_url: "http://127.0.0.1".into(),
        })
        .unwrap();
        let message = |text: &str| {
            serde_json::json!({"message": {
                "message_type": "text",
                "content": serde_json::json!({"text": text}).to_string()
            }})
        };
        for command in [
            "/msg 7 continue",
            "/msg 7",
            "!插话 7",
            "/msg-clear 7",
            "/status",
            "插话",
        ] {
            assert!(
                message_to_answer(&client, &message(command), &[], false, false)
                    .await
                    .is_none(),
                "{command}"
            );
        }
        for text in ["go ahead", "!important"] {
            let answer = message_to_answer(&client, &message(text), &[], false, false)
                .await
                .unwrap();
            assert_eq!(answer.user_input.as_deref(), Some(text));
        }
    }

    #[test]
    fn feishu_ask_baseline() {
        for (text, option, expected) in [
            (
                "Confirm the change?",
                "Continue",
                concat!(
                    r#"{"body":{"elements":[{"icon":{"color":"blue","tag":"standard_icon","token":"maybe_filled"},"m"#,
                    r#"argin":"0px 0px 0px 0px","tag":"div","text":{"content":"Question · Codex","tag":"plain_text","#,
                    r#""text_align":"left","text_color":"blue","text_size":"notation"}},{"margin":"0px 0px 0px 0px","#,
                    r#""tag":"hr"},{"tag":"div","text":{"content":"Confirm the change?","tag":"plain_text"}},{"behav"#,
                    r#"iors":[{"type":"callback","value":{"action":"toggle","index":0}}],"checked":false,"name":"opt"#,
                    r#"_0","tag":"checker","text":{"content":"Continue","tag":"lark_md"}},{"elements":[{"behaviors":"#,
                    r#"[{"type":"callback","value":{"action":"submit"}}],"form_action_type":"submit","name":"submit""#,
                    r#","tag":"button","text":{"content":"Submit","tag":"plain_text"},"type":"primary"}],"name":"ans"#,
                    r#"wer_form","tag":"form"}]},"config":{"enable_forward":false,"update_multi":true},"schema":"2.0"}"#,
                ),
            ),
            (
                "",
                "Received",
                concat!(
                    r#"{"body":{"elements":[{"icon":{"color":"blue","tag":"standard_icon","token":"maybe_filled"},"m"#,
                    r#"argin":"0px 0px 0px 0px","tag":"div","text":{"content":"Question · Codex","tag":"plain_text","#,
                    r#""text_align":"left","text_color":"blue","text_size":"notation"}},{"margin":"0px 0px 0px 0px","#,
                    r#""tag":"hr"},{"behaviors":[{"type":"callback","value":{"action":"toggle","index":0}}],"checked"#,
                    r#"":false,"name":"opt_0","tag":"checker","text":{"content":"Received","tag":"lark_md"}},{"eleme"#,
                    r#"nts":[{"behaviors":[{"type":"callback","value":{"action":"submit"}}],"form_action_type":"subm"#,
                    r#"it","name":"submit","tag":"button","text":{"content":"Submit","tag":"plain_text"},"type":"pri"#,
                    r#"mary"}],"name":"answer_form","tag":"form"}]},"config":{"enable_forward":false,"update_multi":true},"schema":"2.0"}"#,
                ),
            ),
        ] {
            let options = [crate::models::OptionItem::new(option, false)];
            let ctx = crate::channels::conversation::presentation_fixture(text, &options);
            let output = question_card(&ctx, ctx.header, &[]);
            assert_eq!(output.to_string(), expected);
        }
    }

    #[test]
    fn a_note_uses_one_button_and_keeps_the_caption_when_received() {
        for (lang, caption, label) in [
            (Lang::En, "Note · no reply needed", "Received"),
            (Lang::Zh, "留言 · 无需回复", "已收到"),
        ] {
            let options = [crate::models::OptionItem::new(label, false)];
            let mut ctx = crate::channels::conversation::presentation_fixture("", &options);
            ctx.note = true;
            ctx.lang = lang;
            let active = question_card(&ctx, ctx.header, &[]);
            let elements = active["body"]["elements"].as_array().unwrap();
            assert_eq!(elements.len(), 2);
            assert_eq!(elements[0]["text"]["content"], caption);
            assert_eq!(elements[1]["elements"].as_array().unwrap().len(), 1);
            let button = &elements[1]["elements"][0];
            assert_eq!(button["text"]["content"], label);
            let reply = card::parse_card_submit(
                &serde_json::json!({
                    "operator": { "open_id": "fixture-user" },
                    "context": { "open_message_id": "fixture-card" },
                    "action": { "value": button["behaviors"][0]["value"] }
                }),
                ctx.options,
            )
            .unwrap();
            let answer = ctx.submitted_answer(reply.selected_options, reply.user_input);
            assert_eq!(answer.selected_options, [label]);
            assert!(answer.user_input.is_none());
            let final_card = finalized_question(&ctx, ctx.header, Some(&answer), "Submitted");
            let elements = final_card["body"]["elements"].as_array().unwrap();
            assert_eq!(elements.len(), 2);
            assert_eq!(elements[0]["text"]["content"], caption);
            assert_eq!(elements[1]["elements"][0]["disabled"], true);
            assert_eq!(elements[1]["elements"][0]["text"]["content"], label);
        }
    }
}
