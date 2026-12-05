//! Slack Channel：Socket Mode 长连接收（交互回调 block_actions + 用户消息 message.im）
//! + Web API 发（文本 / 图片 / 文件 / Block Kit 互动卡片）。
//!
//! 方案 A（默认）：提问以 **Block Kit 消息内表单**下发——`input` 块放复选框(多选) + 多行输入框(补充文字)
//! 加提交按钮；用户点「提交」产生一次 `block_actions` 回调（`state.values` 汇总取值）完成该题；
//! 作答期间在 DM 里发的图片/文件会被累积进答案（纯文字忽略，请用卡片输入框）。回调走 Socket Mode，零公网。
//!
//! 方案 B（兜底）：当卡片投放失败时，回退「纯文本 + 编号选项」——用户回一条消息即完成该题。
//!
//! 编排逻辑复用 `conversation::run_conversation`，本文件提供传输实现 `SlackSession`
//! （`MessagingChannel`）+ 薄外层 `SlackChannel`。
//!
//! 与飞书差异：终态不能「禁用控件保留外观」，故收尾用 `chat.update` 把卡片替换为**静态终态**
//! （回显已选项 + 补充文字 + 状态行，移除控件）；ack 在 `ws` 层收帧即完成，无需 oneshot 回包。

use super::conversation::{
    run_conversation, AttachmentProgress, InboundReply, MessagingChannel, PendingAttachment,
    QuestionCtx, QuestionOutcome, QuestionProgress,
};
use super::{Channel, ConversationOrigin, Interruption, Preemption, ResultSink};
use crate::config::SlackChannelConfig;
use crate::i18n::{self, Lang};
use crate::models::{ImageAttachment, MessagePrompt, QuestionAnswer};
use crate::slack::blockkit;
use crate::slack::client::SlackClient;
use crate::slack::markdown;
use crate::slack::router::{RoutedSl, SlInbound, SlRouter};
use serde_json::Value;
use sha2::Digest;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 抢答轮询粒度：每隔此时长检查一次抢答信号。
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// 卡片 nonce 自增计数器（进程内唯一，配合毫秒时间戳保证跨进程/重启也不重复）。
static CARD_SEQ: AtomicU64 = AtomicU64::new(0);

/// 生成每张卡片唯一的 nonce：毫秒时间戳 + 进程内自增序号。
fn next_card_nonce() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = CARD_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}{}", ms, seq)
}

/// Message（正文+附件）发完到发第一道题之间的等待时长，保证「先 message 后题目」的视觉顺序。
const MESSAGE_SETTLE_DELAY: Duration = Duration::from_millis(500);

async fn send_inbound_reply(client: &SlackClient, dm: &str, reply: InboundReply, lang: Lang) {
    match reply {
        InboundReply::Text(text) => {
            let _ = client.post_text(dm, &text).await;
        }
        InboundReply::Help(view) => {
            let plain = crate::autochannel::render_help_plain(&view, lang);
            let blocks = blockkit::build_help_blocks(&view, lang);
            if client
                .post_message(dm, Some(&blocks), &plain)
                .await
                .is_err()
            {
                let _ = client.post_text(dm, &plain).await;
            }
        }
    }
}

/// 薄外层：接 Coordinator（并行抢答），把会话委托给 `run_conversation` + `SlackSession`。
pub struct SlackChannel {
    config: SlackChannelConfig,
    preempt: Arc<Preemption>,
    /// Daemon 持有的共享且常热的 Router，不在此处保活。
    router: Arc<SlRouter>,
}

impl SlackChannel {
    /// Daemon 外层：复用共享且常热的 Router（跨请求复用，根治多连接抢消息）。
    pub fn shared(config: SlackChannelConfig, router: Arc<SlRouter>) -> Self {
        Self {
            config,
            preempt: Arc::new(Preemption::new()),
            router,
        }
    }
}

impl Channel for SlackChannel {
    fn id(&self) -> &str {
        "slack"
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
            let events: RoutedSl = router.register();
            let mut session = SlackSession::new(config, events);
            if let Err(e) = session.open().await {
                eprintln!(
                    "{}{}",
                    i18n::warn_prefix(lang),
                    i18n::tr(lang, "channel.slConfigInvalidSkip").replace("{e}", &e)
                );
                sink.surface_lost("slack", &e);
                return;
            }
            run_conversation(&mut session, &request, &origin, preempt, sink).await;
        });
    }

    fn interrupt(&self, reason: &Interruption) {
        self.preempt.interrupt(reason.clone());
    }
}

/// 传输实现：持有 Web API client（发送/更新）、解析出的 DM 频道 id、Router 事件源句柄（接收）。
pub struct SlackSession {
    config: SlackChannelConfig,
    client: Option<SlackClient>,
    /// 与配置 userId 的 DM 频道 id（open() 时经 conversations.open 解析并缓存）。
    dm_channel: Option<String>,
    events: Option<RoutedSl>,
}

impl SlackSession {
    pub fn new(config: SlackChannelConfig, events: RoutedSl) -> Self {
        Self {
            config,
            client: None,
            dm_channel: None,
            events: Some(events),
        }
    }
}

#[async_trait::async_trait]
impl MessagingChannel for SlackSession {
    fn id(&self) -> &str {
        "slack"
    }

    async fn open(&mut self) -> Result<(), String> {
        // 长连接由 Router 独占，这里只需 Web API client（发送/更新）+ 解析 DM 频道。
        let client = SlackClient::new(&self.config).map_err(|e| e.localized(Lang::current()))?;
        if client.user_id().is_empty() {
            return Err(
                i18n::tr(Lang::current(), "err.slEmptyConfig").replace("{field}", "User ID")
            );
        }
        let dm = client.open_dm().await.map_err(|e| e.to_string())?;
        self.dm_channel = Some(dm);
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
        let (Some(client), Some(dm)) = (self.client.as_ref(), self.dm_channel.as_deref()) else {
            return;
        };
        // Slack 专属：消息头用大号 header + ✉️ 信封前缀（与问题标题同款；messageFrom 为多渠道
        // 共用文案，故图标仅在此处加，不影响其它渠道）。正文随后作为 section（mrkdwn / 纯文本）。
        let header = format!("✉️ {}", header);
        let blocks = blockkit::build_message_blocks(&header, &message.text, is_markdown);
        if let Err(e) = client.post_message(dm, Some(&blocks), &header).await {
            eprintln!(
                "{}{}",
                i18n::warn_prefix(lang),
                i18n::tr(lang, "channel.slMessageSendFailed").replace("{e}", &e.to_string())
            );
        }

        // 展示文件：图片/文件统一走新版上传流程（Slack 自动内联渲染图片）。
        for file in &message.files {
            if let Err(e) = client.upload_file(dm, &file.path, &file.name).await {
                eprintln!(
                    "{}{}",
                    i18n::warn_prefix(lang),
                    i18n::tr(lang, "channel.slFileSendFailedLog")
                        .replace("{path}", &file.path)
                        .replace("{e}", &e.to_string())
                );
                let _ = client
                    .post_text(
                        dm,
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
            i18n::tr(ctx.lang, "channel.slTitleFallback")
        } else {
            ctx.header
        };
        let Self {
            client,
            events,
            config,
            dm_channel,
        } = self;
        let (Some(client), Some(dm), Some(events)) =
            (client.as_ref(), dm_channel.as_deref(), events.as_mut())
        else {
            return QuestionOutcome::Lost;
        };
        let user_id = config.user_id.trim().to_string();
        let mut saved = match ctx.saved::<QuestionProgress>("slack") {
            Ok(saved) => saved,
            Err(error) => {
                eprintln!("[slack] cannot restore question: {error}");
                return QuestionOutcome::Lost;
            }
        };
        if saved
            .target_id
            .as_ref()
            .is_some_and(|target| target != &user_id)
            || saved.route_id.as_ref().is_some_and(|route| route != dm)
        {
            return QuestionOutcome::Lost;
        }
        let nonce = saved.nonce.clone().unwrap_or_else(next_card_nonce);
        if !ctx
            .commit(
                "slack",
                &serde_json::json!({"targetId": user_id, "routeId": dm, "nonce": nonce}),
                preempt,
            )
            .await
        {
            return QuestionOutcome::Interrupted;
        }
        let notify = fallback_notify(title, ctx);
        if let Some(answer) = saved.answer.take() {
            if let Some(id) = &saved.message_id {
                let card = finalized_question(
                    ctx,
                    title,
                    Some(&answer),
                    i18n::tr(ctx.lang, "channel.slSubmitted"),
                );
                let _ = client.update_message(dm, id, Some(&card), &notify).await;
            }
            return QuestionOutcome::Answered(answer);
        }
        if saved.text_mode {
            return ask_question_text(client, events, dm, &user_id, ctx, preempt).await;
        }
        if preempt.is_cancelled() && saved.message_id.is_none() {
            return QuestionOutcome::Interrupted;
        }
        let mut selected_single = saved.selected_options.first().and_then(|selected| {
            ctx.options
                .iter()
                .position(|option| &option.text == selected)
        });
        let message_ts = match saved.message_id.clone() {
            Some(id) => id,
            None => {
                let input = (!saved.input.is_empty()).then_some(saved.input.as_str());
                let card = question_card(ctx, title, &nonce, selected_single, input);
                match client.post_message(dm, Some(&card), &notify).await {
                    Ok(id) => {
                        if !ctx
                            .commit("slack", &serde_json::json!({"messageId": id}), preempt)
                            .await
                        {
                            return QuestionOutcome::Interrupted;
                        }
                        id
                    }
                    Err(error) => {
                        eprintln!("[slack] card delivery failed: {error}");
                        let _ = ctx.save("slack", &serde_json::json!({"textMode": true}));
                        return ask_question_text(client, events, dm, &user_id, ctx, preempt).await;
                    }
                }
            }
        };
        register_card(events, ctx, &message_ts, &user_id);
        let attachments = AttachmentProgress::new(ctx, "slack", &saved);
        let mut downloads = attachments
            .pending()
            .into_iter()
            .map(|pending| start_attachment_download(client, pending, &attachments, ctx.lang))
            .collect::<Vec<_>>();
        let mut submission = saved.submission;
        let mut finalized = false;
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
                        events.clear_active(Some(&message_ts), &user_id);
                        return QuestionOutcome::Lost;
                    }
                    Err(_) => continue,
                }
            };
            match event {
                SlInbound::Interactive(payload) => {
                    if let Some(selection) = blockkit::parse_single_select(&payload) {
                        if ctx.single
                            && !ctx.note
                            && selection.index < ctx.options.len()
                            && is_own_card(
                                &selection.message_ts,
                                &selection.channel_id,
                                &selection.user_id,
                                &message_ts,
                                dm,
                                &user_id,
                            )
                        {
                            selected_single = Some(selection.index);
                            let _ = ctx.save(
                                "slack",
                                &serde_json::json!({
                                    "selectedOptions": [ctx.options[selection.index].text],
                                    "input": selection.user_input.as_deref().unwrap_or(""),
                                }),
                            );
                            let card = question_card(
                                ctx,
                                title,
                                &nonce,
                                selected_single,
                                selection.user_input.as_deref(),
                            );
                            let _ = client
                                .update_message(dm, &message_ts, Some(&card), &notify)
                                .await;
                        }
                        continue;
                    }
                    let Some(reply) =
                        blockkit::parse_submit_with_single(&payload, ctx.options, selected_single)
                    else {
                        continue;
                    };
                    if !is_own_card(
                        &reply.message_ts,
                        &reply.channel_id,
                        &reply.user_id,
                        &message_ts,
                        dm,
                        &user_id,
                    ) {
                        continue;
                    }
                    let answer = ctx.submitted_answer(reply.selected_options, reply.user_input);
                    if !ctx
                        .commit_response(
                            "slack",
                            &serde_json::json!({"submission": answer}),
                            preempt,
                        )
                        .await
                    {
                        break;
                    }
                    let card = finalized_question(
                        ctx,
                        title,
                        Some(&answer),
                        i18n::tr(ctx.lang, "channel.slSubmitted"),
                    );
                    finalized = client
                        .update_message(dm, &message_ts, Some(&card), &notify)
                        .await
                        .is_ok();
                    submission = Some(answer);
                }
                SlInbound::Message(event) => {
                    if event_user(&event) != user_id {
                        continue;
                    }
                    if ack_kind(&event).is_some() {
                        let id = event
                            .get("ts")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                format!(
                                    "{:x}",
                                    sha2::Sha256::digest(
                                        serde_json::to_vec(&event).unwrap_or_default()
                                    )
                                )
                            });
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
                    if let Some(reply) = super::conversation::answer_inbound_reply(
                        ack_kind(&event),
                        crate::autochannel::AckMode::Card,
                        event.get("text").and_then(Value::as_str).unwrap_or(""),
                        "slack",
                        ctx.lang,
                    ) {
                        let client = client.clone();
                        let dm = dm.to_string();
                        let lang = ctx.lang;
                        tauri::async_runtime::spawn(async move {
                            send_inbound_reply(&client, &dm, reply, lang).await;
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
                .commit_response("slack", &serde_json::json!({"answer": answer}), preempt)
                .await
            {
                if !finalized {
                    let card = finalized_question(
                        ctx,
                        title,
                        Some(&answer),
                        i18n::tr(ctx.lang, "channel.slSubmitted"),
                    );
                    let _ = client
                        .update_message(dm, &message_ts, Some(&card), &notify)
                        .await;
                }
                events.clear_active(Some(&message_ts), &user_id);
                return QuestionOutcome::Answered(answer);
            }
        } else if preempt.is_handoff() {
            for download in downloads {
                let _ = download.await;
            }
        }
        if preempt.is_handoff() {
            events.clear_active(Some(&message_ts), &user_id);
            return QuestionOutcome::Interrupted;
        }
        let status = match preempt.reason() {
            Some(Interruption::AnsweredBy(winner)) => {
                i18n::tr(ctx.lang, "channel.slAnsweredVia").replace("{source}", &winner)
            }
            Some(Interruption::Cancelled(source)) if !source.is_empty() => {
                i18n::tr(ctx.lang, "channel.slCancelledBy").replace("{source}", &source)
            }
            _ => i18n::tr(ctx.lang, "channel.slCancelled").to_string(),
        };
        let card = finalized_question(ctx, title, None, &status);
        let _ = client
            .update_message(dm, &message_ts, Some(&card), &notify)
            .await;
        events.clear_active(Some(&message_ts), &user_id);
        QuestionOutcome::Interrupted
    }

    async fn close(&mut self) {
        // 丢弃事件源句柄 → 从 Router 注销路由（Daemon 下及时清理，避免陈旧路由堆积）。
        self.events = None;
    }
}

fn question_card(
    ctx: &QuestionCtx<'_>,
    title: &str,
    nonce: &str,
    selected: Option<usize>,
    input: Option<&str>,
) -> Value {
    if let Some(label) = ctx.note_option() {
        return blockkit::build_note_card(i18n::tr(ctx.lang, "channel.noteCaption"), label, false);
    }
    blockkit::build_question_card_with_state(
        title,
        ctx.text,
        ctx.options,
        ctx.is_markdown,
        ctx.single,
        ctx.select_only,
        i18n::tr(ctx.lang, "channel.slOptionsLabel"),
        i18n::tr(ctx.lang, "channel.slInputLabel"),
        i18n::tr(ctx.lang, "channel.slInputPlaceholder"),
        i18n::tr(ctx.lang, "channel.slSubmitButton"),
        i18n::tr(ctx.lang, "channel.slackRecommended"),
        nonce,
        selected,
        input,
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
        return blockkit::build_note_card(i18n::tr(ctx.lang, "channel.noteCaption"), label, true);
    }
    blockkit::build_finalized_card(&blockkit::Finalized {
        title,
        text: ctx.text,
        is_markdown: ctx.is_markdown,
        selected: answer.map_or(&[], |answer| answer.selected_options.as_slice()),
        user_input: answer.and_then(|answer| answer.user_input.as_deref()),
        status,
    })
}

fn start_attachment_download(
    client: &SlackClient,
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
        accumulate_attachments(&client, &pending.event, &images, &files, lang).await;
        let received_images = std::mem::take(&mut *images.lock().unwrap());
        let received_files = std::mem::take(&mut *files.lock().unwrap());
        progress.complete(&pending.id, received_images, received_files);
    })
}

/// 兜底：纯文本 + 编号选项问一题（卡片投放失败时使用）。用户回一条消息即完成该题。
async fn ask_question_text(
    client: &SlackClient,
    events: &mut RoutedSl,
    dm: &str,
    user_id: &str,
    ctx: &QuestionCtx<'_>,
    preempt: &Preemption,
) -> QuestionOutcome {
    if ctx.note {
        return QuestionOutcome::Lost;
    }
    let saved = match ctx.saved::<QuestionProgress>("slack") {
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
        if let Err(e) = client.post_text(dm, &body).await {
            eprintln!(
                "{}{}",
                i18n::warn_prefix(ctx.lang),
                i18n::tr(ctx.lang, "channel.slQuestionSendFailed").replace("{e}", &e.to_string())
            );
            // Neither the card nor the plain-text fallback reached the human: this surface cannot
            // carry the question. Waiting here would only hide the failure from the caller.
            return QuestionOutcome::Lost;
        }
        if !ctx
            .commit(
                "slack",
                &serde_json::json!({"textMode": true, "textSent": true}),
                preempt,
            )
            .await
        {
            return QuestionOutcome::Interrupted;
        }
    }

    // 文本兜底无卡片：认领本 user_id 的聊天消息即可（不登记卡片精确路由）。
    events.set_active(None, user_id);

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
                    events.clear_active(None, user_id);
                    return QuestionOutcome::Lost;
                }
                Err(_) => continue,
            }
        };
        match ev {
            SlInbound::Message(event) => {
                if event_user(&event) != user_id {
                    continue;
                }
                let kind = ack_kind(&event).or(Some(crate::autochannel::AckKind::Text));
                let text = event
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(answer) = message_to_answer(
                    client,
                    &event,
                    &option_texts,
                    ctx.lang,
                    ctx.select_only,
                    ctx.single,
                )
                .await
                {
                    if !ctx
                        .commit_response("slack", &serde_json::json!({"answer": answer}), preempt)
                        .await
                    {
                        break;
                    }
                    // 接受 → 确认（spec R2 文本兜底）。
                    if let Some(reply) = super::conversation::answer_inbound_reply(
                        kind,
                        crate::autochannel::AckMode::Fallback,
                        &text,
                        "slack",
                        ctx.lang,
                    ) {
                        send_inbound_reply(client, dm, reply, ctx.lang).await;
                    }
                    events.clear_active(None, user_id);
                    return QuestionOutcome::Answered(answer);
                } else {
                    // 未接受 → 引导（spec R3）；命令交 handle_inbound，不回引导。
                    if let Some(reply) = super::conversation::answer_inbound_reply(
                        None,
                        crate::autochannel::AckMode::Fallback,
                        &text,
                        "slack",
                        ctx.lang,
                    ) {
                        send_inbound_reply(client, dm, reply, ctx.lang).await;
                    }
                }
            }
            // 文本兜底路径未登记卡片路由，不应收到交互回调；忽略。
            SlInbound::Interactive(_) => {}
        }
    }
    events.clear_active(None, user_id);
    QuestionOutcome::Interrupted
}

/// 累积聊天里收到的图片/文件（卡片作答期间）；纯文字等忽略。
/// 在并发下载任务中调用：下载完成后再锁住共享集合追加（锁期间不 await）。
async fn accumulate_attachments(
    client: &SlackClient,
    event: &Value,
    images: &Mutex<Vec<ImageAttachment>>,
    files: &Mutex<Vec<String>>,
    lang: Lang,
) {
    let Some(arr) = event.get("files").and_then(|f| f.as_array()) else {
        return; // 纯文字/无文件：卡片模式下忽略
    };
    for f in arr {
        match download_one(client, f).await {
            Ok(Attachment::Image(img)) => images.lock().unwrap().push(img),
            Ok(Attachment::File(path)) => files.lock().unwrap().push(path),
            Err(e) => eprintln!(
                "{}{}",
                i18n::warn_prefix(lang),
                i18n::tr(lang, "channel.slFileDownloadFailed").replace("{e}", &e)
            ),
        }
    }
}

/// Slack 聊天消息 → 回执内容种类：带文件（图片优先判定为图片，否则文件）是可累积进答案的附件；
/// 无文件（纯文字）非附件→ None。
fn ack_kind(event: &Value) -> Option<crate::autochannel::AckKind> {
    use crate::autochannel::AckKind;
    let arr = event.get("files").and_then(|f| f.as_array())?;
    if arr.is_empty() {
        return None;
    }
    let any_image = arr.iter().any(|f| {
        f.get("mimetype")
            .and_then(|v| v.as_str())
            .map(|m| m.starts_with("image/"))
            .unwrap_or(false)
    });
    Some(if any_image {
        AckKind::Image
    } else {
        AckKind::File
    })
}

/// 组装提问正文（纯文本兜底）：头部（加粗）+ 正文 + 编号选项 + 作答提示。
fn build_question_text(ctx: &QuestionCtx<'_>) -> String {
    let mut s = String::new();
    if !ctx.header.is_empty() {
        s.push_str(&format!("*{}*", markdown::escape(ctx.header)));
        s.push_str("\n\n");
    }
    if !ctx.text.is_empty() {
        let body = if ctx.is_markdown {
            markdown::to_mrkdwn(ctx.text)
        } else {
            markdown::escape(ctx.text)
        };
        s.push_str(&body);
        s.push_str("\n\n");
    }
    if ctx.options.is_empty() {
        s.push_str(i18n::tr(ctx.lang, "channel.ddHintFree"));
    } else {
        for (i, opt) in ctx.options.iter().enumerate() {
            let display = super::conversation::display_text(opt, ctx.lang);
            s.push_str(&format!("{}. {}\n", i + 1, markdown::escape(&display)));
        }
        s.push('\n');
        s.push_str(i18n::tr(ctx.lang, "channel.ddHintOptions"));
    }
    s.trim_end().to_string()
}

/// 折叠态 / 推送预览用的回退文本（不含卡片时 Slack 展示它）。
fn fallback_notify(title: &str, ctx: &QuestionCtx<'_>) -> String {
    if ctx.note {
        return i18n::tr(ctx.lang, "channel.noteCaption").to_string();
    }
    let base = if !title.trim().is_empty() {
        title
    } else if !ctx.text.trim().is_empty() {
        ctx.text
    } else {
        "AskHuman"
    };
    base.chars().take(150).collect()
}

/// 把一条用户消息转成回答（文本兜底）；无可作答内容返回 None（继续等待）。
/// 严格模式（`select_only`）忽略自由文字与附件，只接受编号选择；单选只取首个编号。
async fn message_to_answer(
    client: &SlackClient,
    event: &Value,
    options: &[String],
    lang: Lang,
    select_only: bool,
    single: bool,
) -> Option<QuestionAnswer> {
    let mut images: Vec<ImageAttachment> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    // 严格模式禁附件：不下载，回复里的图片/文件忽略。
    if !select_only {
        if let Some(arr) = event.get("files").and_then(|f| f.as_array()) {
            for f in arr {
                match download_one(client, f).await {
                    Ok(Attachment::Image(img)) => images.push(img),
                    Ok(Attachment::File(path)) => files.push(path),
                    Err(e) => eprintln!(
                        "{}{}",
                        i18n::warn_prefix(lang),
                        i18n::tr(lang, "channel.slFileDownloadFailed").replace("{e}", &e)
                    ),
                }
            }
        }
    }
    let text = event
        .get("text")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim();
    let (mut selected, user_input) = if text.is_empty() {
        (Vec::new(), None)
    } else {
        parse_reply(text, options)
    };
    // 单选：仅保留首个编号。
    if single {
        selected.truncate(1);
    }
    // 严格模式忽略自由文字（只认编号选择）。
    let user_input = if select_only { None } else { user_input };
    if selected.is_empty() && user_input.is_none() && images.is_empty() && files.is_empty() {
        return None;
    }
    Some(QuestionAnswer {
        selected_options: selected,
        user_input,
        images,
        files,
        todo_ids: Vec::new(),
        todo_selections: Vec::new(),
    })
}

enum Attachment {
    Image(ImageAttachment),
    File(String),
}

/// 下载一个 Slack 文件对象：图片 → base64 内联；其余 → 落盘返回路径。
async fn download_one(client: &SlackClient, f: &Value) -> Result<Attachment, String> {
    use base64::engine::general_purpose::STANDARD as B64;
    use base64::Engine;
    let url = f
        .get("url_private_download")
        .and_then(|v| v.as_str())
        .or_else(|| f.get("url_private").and_then(|v| v.as_str()))
        .ok_or_else(|| "missing file url".to_string())?;
    let mimetype = f.get("mimetype").and_then(|v| v.as_str()).unwrap_or("");
    let filetype = f.get("filetype").and_then(|v| v.as_str()).unwrap_or("");
    let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("file");
    let ext = if !filetype.is_empty() {
        filetype
    } else {
        ext_of(name)
    };
    let path = client
        .download_file_to(url, ext)
        .await
        .map_err(|e| e.to_string())?;
    if mimetype.starts_with("image/") {
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        Ok(Attachment::Image(ImageAttachment {
            data: B64.encode(bytes),
            media_type: mimetype.to_string(),
            filename: Some(name.to_string()),
        }))
    } else {
        Ok(Attachment::File(path))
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

/// 取消息发送者 user id。
fn event_user(event: &Value) -> &str {
    event.get("user").and_then(|v| v.as_str()).unwrap_or("")
}

/// Whether an interactive callback belongs to this question's own card: the card's message, the
/// card's conversation and the configured owner user (fail closed when `user_id` is empty). A
/// payload that carries no channel id gives no evidence against the conversation, which is how the
/// card parsers report a callback Slack did not stamp with one.
fn is_own_card(
    callback_ts: &str,
    callback_channel: &str,
    callback_user: &str,
    message_ts: &str,
    dm: &str,
    user_id: &str,
) -> bool {
    callback_ts == message_ts
        && (callback_channel.is_empty() || callback_channel == dm)
        && !user_id.is_empty()
        && callback_user == user_id
}

/// 取文件扩展名（无则空串）。
fn ext_of(name: &str) -> &str {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
}

pub(super) fn register_card(events: &RoutedSl, ctx: &QuestionCtx<'_>, card: &str, sender: &str) {
    events.set_active(Some(card), ctx.loose_message_sender(sender));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_card_needs_the_same_message_conversation_and_user() {
        assert!(is_own_card("1.1", "D1", "U1", "1.1", "D1", "U1"));
        // Another message in the same conversation is somebody else's card.
        assert!(!is_own_card("2.2", "D1", "U1", "1.1", "D1", "U1"));
        // The same message timestamp in another conversation is not this card either.
        assert!(!is_own_card("1.1", "C9", "U1", "1.1", "D1", "U1"));
        // Another user pressing the button does not answer the question.
        assert!(!is_own_card("1.1", "D1", "U2", "1.1", "D1", "U1"));
    }

    #[test]
    fn own_card_accepts_missing_channel_and_fails_closed_on_empty_user() {
        // Slack did not stamp the callback with a conversation: nothing speaks against it.
        assert!(is_own_card("1.1", "", "U1", "1.1", "D1", "U1"));
        // An empty configured owner id must fail closed rather than accepting arbitrary users.
        assert!(!is_own_card("1.1", "D1", "U2", "1.1", "D1", ""));
    }

    #[test]
    fn slack_ask_baseline() {
        for (text, option, expected) in [
            (
                "Confirm the change?",
                "Continue",
                concat!(
                    r#"[{"text":{"emoji":true,"text":"❓ Question · Codex","type":"plain_text"},"type":"header"},{"te"#,
                    r#"xt":{"emoji":true,"text":"Confirm the change?","type":"plain_text"},"type":"section"},{"acces"#,
                    r#"sory":{"action_id":"single_select_0","text":{"text":"1","type":"plain_text"},"type":"button","#,
                    r#""value":"0"},"text":{"text":"○ Continue","type":"mrkdwn"},"type":"section"},{"block_id":"acti"#,
                    r#"ons","elements":[{"action_id":"submit","style":"primary","text":{"emoji":true,"text":"Submit""#,
                    r#","type":"plain_text"},"type":"button","value":"submit"}],"type":"actions"}]"#,
                ),
            ),
            (
                "",
                "Received",
                concat!(
                    r#"[{"text":{"emoji":true,"text":"❓ Question · Codex","type":"plain_text"},"type":"header"},{"ac"#,
                    r#"cessory":{"action_id":"single_select_0","text":{"text":"1","type":"plain_text"},"type":"butto"#,
                    r#"n","value":"0"},"text":{"text":"○ Received","type":"mrkdwn"},"type":"section"},{"block_id":"a"#,
                    r#"ctions","elements":[{"action_id":"submit","style":"primary","text":{"emoji":true,"text":"Subm"#,
                    r#"it","type":"plain_text"},"type":"button","value":"submit"}],"type":"actions"}]"#,
                ),
            ),
        ] {
            let options = [crate::models::OptionItem::new(option, false)];
            let ctx = crate::channels::conversation::presentation_fixture(text, &options);
            let output = question_card(&ctx, ctx.header, "baseline", None, None);
            assert_eq!(output.to_string(), expected);
        }
    }

    #[test]
    fn a_note_uses_one_button_and_a_static_acknowledgement() {
        for (lang, caption, label) in [
            (Lang::En, "Note · no reply needed", "Received"),
            (Lang::Zh, "留言 · 无需回复", "已收到"),
        ] {
            let options = [crate::models::OptionItem::new(label, false)];
            let mut ctx = crate::channels::conversation::presentation_fixture("", &options);
            ctx.note = true;
            ctx.lang = lang;
            let active = question_card(&ctx, ctx.header, "fixture", None, None);
            assert_eq!(active.as_array().unwrap().len(), 2);
            assert_eq!(active[0]["type"], "context");
            assert_eq!(active[0]["elements"][0]["text"], caption);
            assert_eq!(active[1]["elements"].as_array().unwrap().len(), 1);
            let button = &active[1]["elements"][0];
            assert_eq!(button["text"]["text"], label);
            let reply = blockkit::parse_submit_with_single(
                &serde_json::json!({
                    "user": { "id": "fixture-user" },
                    "container": { "message_ts": "1.1" },
                    "actions": [button],
                }),
                ctx.options,
                None,
            )
            .unwrap();
            let answer = ctx.submitted_answer(reply.selected_options, reply.user_input);
            assert_eq!(answer.selected_options, [label]);
            assert!(answer.user_input.is_none());
            let final_card = finalized_question(&ctx, ctx.header, Some(&answer), "Submitted");
            assert_eq!(final_card.as_array().unwrap().len(), 2);
            assert_eq!(final_card[0], active[0]);
            assert_eq!(final_card[1]["type"], "context");
            assert_eq!(final_card[1]["elements"][0]["text"], label);
            assert_eq!(fallback_notify(ctx.header, &ctx), caption);
        }
    }
}
