//! 会话型消息渠道的公共抽象：把「多问题逐条发送 / 单题特例 / 收集答案 / 投递」
//! 这套与传输无关的编排逻辑抽出来，各渠道（Telegram / 钉钉 / 未来飞书等）只需实现
//! `MessagingChannel` 的传输相关原语。

use super::{ConversationOrigin, Preemption, ResultSink};
use crate::i18n::{self, Lang};
use crate::models::{
    AskRequest, ChannelAction, ChannelResult, MessagePrompt, OptionItem, Question, QuestionAnswer,
};
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QuestionProgress {
    pub target_id: Option<String>,
    pub route_id: Option<String>,
    pub nonce: Option<String>,
    pub message_id: Option<String>,
    pub text_mode: bool,
    pub text_sent: bool,
    pub selected_options: Vec<String>,
    pub input: String,
    pub images: Vec<crate::models::ImageAttachment>,
    pub files: Vec<String>,
    pub pending_attachments: Vec<PendingAttachment>,
    pub completed_attachments: Vec<String>,
    pub processed_events: Vec<String>,
    pub submission: Option<QuestionAnswer>,
    pub answer: Option<QuestionAnswer>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct PendingAttachment {
    pub id: String,
    pub event: serde_json::Value,
}

#[derive(Clone)]
pub struct AttachmentProgress {
    pub images: Arc<std::sync::Mutex<Vec<crate::models::ImageAttachment>>>,
    pub files: Arc<std::sync::Mutex<Vec<String>>>,
    pending: Arc<std::sync::Mutex<Vec<PendingAttachment>>>,
    completed: Arc<std::sync::Mutex<Vec<String>>>,
    recovery: Option<Arc<crate::daemon::recovery::RequestContext>>,
    key: String,
}

impl AttachmentProgress {
    pub fn new(ctx: &QuestionCtx<'_>, channel: &str, saved: &QuestionProgress) -> Self {
        // A note cannot collect replies, including attachments saved by an older daemon.
        let empty = QuestionProgress::default();
        let saved = if ctx.note { &empty } else { saved };
        Self {
            images: Arc::new(std::sync::Mutex::new(saved.images.clone())),
            files: Arc::new(std::sync::Mutex::new(saved.files.clone())),
            pending: Arc::new(std::sync::Mutex::new(saved.pending_attachments.clone())),
            completed: Arc::new(std::sync::Mutex::new(saved.completed_attachments.clone())),
            recovery: ctx.recovery.cloned(),
            key: ctx.recovery_key(channel),
        }
    }

    pub fn pending(&self) -> Vec<PendingAttachment> {
        self.pending.lock().unwrap().clone()
    }

    pub fn begin_download(&self) -> Result<Option<crate::daemon::recovery::Operation>, ()> {
        match &self.recovery {
            Some(context) => context.operation().map(Some).ok_or(()),
            None => Ok(None),
        }
    }

    pub async fn queue(&self, id: String, event: serde_json::Value) -> bool {
        {
            let mut pending = self.pending.lock().unwrap();
            if pending.iter().any(|item| item.id == id)
                || self.completed.lock().unwrap().contains(&id)
            {
                return false;
            }
            pending.push(PendingAttachment { id, event });
        }
        loop {
            let result = self.save_queue();
            if result.is_ok() {
                return true;
            }
            eprintln!("askhuman: waiting to save an incoming attachment");
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    fn save_queue(&self) -> anyhow::Result<()> {
        if let Some(context) = &self.recovery {
            let pending = self.pending.lock().unwrap();
            let completed = self.completed.lock().unwrap();
            context.save(
                &self.key,
                &serde_json::json!({
                    "pendingAttachments": *pending, "completedAttachments": *completed,
                }),
            )?;
        }
        Ok(())
    }

    pub fn complete(
        &self,
        id: &str,
        received_images: Vec<crate::models::ImageAttachment>,
        received_files: Vec<String>,
    ) {
        let mut images = self.images.lock().unwrap();
        let mut files = self.files.lock().unwrap();
        let mut pending = self.pending.lock().unwrap();
        let mut completed = self.completed.lock().unwrap();
        if completed.iter().any(|item| item == id) {
            return;
        }
        images.extend(received_images);
        files.extend(received_files);
        pending.retain(|item| item.id != id);
        completed.push(id.to_string());
        if let Some(context) = &self.recovery {
            if let Err(error) = context.save(
                &self.key,
                &serde_json::json!({
                    "images": *images, "files": *files,
                    "pendingAttachments": *pending, "completedAttachments": *completed,
                }),
            ) {
                eprintln!("askhuman: waiting to save a received attachment: {error}");
            }
        }
    }

    pub fn fill(&self, answer: &mut QuestionAnswer) {
        answer.images = self.images.lock().unwrap().clone();
        answer.files = self.files.lock().unwrap().clone();
    }
}

/// 单道题的上下文（传给 `ask_question`）。
pub struct QuestionCtx<'a> {
    pub recovery: Option<&'a Arc<crate::daemon::recovery::RequestContext>>,
    /// Fully assembled title with per-request source / Agent / project context.
    pub header: &'a str,
    pub text: &'a str,
    pub options: &'a [OptionItem],
    pub is_markdown: bool,
    /// 严格选择：禁用自由文本 / 附件，只能勾选预设项。
    pub select_only: bool,
    /// 单选：每题恰好一个选择（默认多选）。
    pub single: bool,
    /// Notes use the sole fallback option as an acknowledgement.
    pub note: bool,
    /// 0-based question index; the header already carries the total question count.
    pub index: usize,
    /// 当前界面语言（渠道据此本地化发给用户的提示/按钮）。
    pub lang: Lang,
}

impl QuestionCtx<'_> {
    /// An empty sender registers only the card's button callbacks on the IM router.
    pub(super) fn loose_message_sender<'a>(&self, sender: &'a str) -> &'a str {
        if self.note {
            ""
        } else {
            sender
        }
    }

    pub(super) fn note_option(&self) -> Option<&str> {
        self.note.then(|| self.options[0].text.as_str())
    }

    pub(super) fn note_answer(&self) -> QuestionAnswer {
        QuestionAnswer {
            selected_options: vec![self.options[0].text.clone()],
            ..QuestionAnswer::default()
        }
    }

    pub(super) fn submitted_answer(
        &self,
        selected_options: Vec<String>,
        user_input: Option<String>,
    ) -> QuestionAnswer {
        if self.note {
            return self.note_answer();
        }
        QuestionAnswer {
            selected_options,
            user_input,
            ..QuestionAnswer::default()
        }
    }
}

/// 选项的【显示文本】：推荐选项加本地化「【👍推荐】 」前缀，普通选项即原文。
/// 仅用于各渠道展示；提交值（`selected_options`）必须用 `opt.text` 原文。
pub fn display_text(opt: &OptionItem, lang: Lang) -> String {
    if opt.recommended {
        format!(
            "{}{}",
            i18n::tr(lang, "channel.recommendedPrefix"),
            opt.text
        )
    } else {
        opt.text.clone()
    }
}

fn question_title(
    origin: &ConversationOrigin,
    lang: Lang,
    index: usize,
    total: usize,
    has_message: bool,
) -> String {
    if total == 1 && !has_message {
        return origin.source_title(lang, "channel.questionFrom");
    }
    let base = if total > 1 {
        i18n::tr(lang, "channel.questionIndexed")
            .replace("{i}", &(index + 1).to_string())
            .replace("{n}", &total.to_string())
    } else {
        i18n::tr(lang, "channel.questionTitle").to_string()
    };
    origin.question_title(base)
}

/// 当前自动激活开关（零钥匙串读配置）。供会话回执文案按开关拼装动态引导。
pub fn auto_activation() -> bool {
    crate::config::AppConfig::load_without_secrets()
        .channels
        .auto_activation()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundReply {
    Text(String),
    Help(crate::autochannel::HelpView),
}

/// 作答期间对一条聊天消息的即时回复文案（spec R2/R3）：
/// - `Some(kind)`：该内容被接受进答案 → 按种类（文字/图片/文件）与模式（卡片/文本兜底）回**确认**；
/// - `None` 且该消息**不是**命令：未被当作答案（卡片模式的纯文字、未接受的兜底消息等）→ 回**动态引导**；
/// - `None` 且该消息**是**命令（`/` 一律、`!` 已知命令，见 `autochannel::classify`）：返回 `None`
///   （**不回**）——命令统一交由观察者 `handle_inbound` 独占响应（已注册回命令输出、未注册回 help），
///   避免作答期收到 `/status` 等命令时出现「引导 + 命令输出」两条重复回复。
///
/// 引导带 `has_active_question=true`（会话进行中），并按当前自动激活开关裁剪命令/提示。
/// `channel_id`：所在渠道（"telegram"/"dingding"/"feishu"/"slack"），决定引导是否列 watch
/// 命令（`watch::channel_supported`）及命令展示前缀（Slack `!`，其余 `/`）。
pub fn answer_inbound_reply(
    kind: Option<crate::autochannel::AckKind>,
    mode: crate::autochannel::AckMode,
    text: &str,
    channel_id: &str,
    lang: Lang,
) -> Option<InboundReply> {
    match kind {
        Some(k) => Some(InboundReply::Text(crate::autochannel::answer_ack_text(
            k, mode, lang,
        ))),
        None => {
            if crate::autochannel::classify(text) != crate::autochannel::Parsed::Text {
                None
            } else if mode == crate::autochannel::AckMode::Card && auto_activation() {
                // Card mode + auto-activation on: plain text is also handled by
                // handle_inbound (channel switch or silent return). Suppress
                // session-side guidance to avoid duplicate messages.
                None
            } else {
                Some(InboundReply::Help(crate::autochannel::help_view(
                    auto_activation(),
                    true,
                    crate::watch::channel_supported(channel_id),
                    crate::autochannel::cmd_prefix(channel_id),
                    lang,
                )))
            }
        }
    }
}

/// How one question ended on a messaging channel.
#[derive(Debug)]
pub enum QuestionOutcome {
    /// The human completed this question here.
    Answered(QuestionAnswer),
    /// Interrupted by the coordinator (another surface answered first, or the whole request was
    /// cancelled). The card was already finalized with the matching wording; no result follows.
    Interrupted,
    /// This channel can no longer carry the request: the question could not be delivered, or the
    /// event source closed for good. Nothing was written on the card — the human never saw a
    /// terminal state they did not cause — and the coordinator drops this surface while the
    /// request keeps waiting on the others.
    Lost,
}

/// 会话型消息渠道的传输原语（与编排逻辑解耦）。
// async_trait adds a redundant must_use attribute to each boxed Future it generates.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait MessagingChannel: Send {
    fn id(&self) -> &str;
    /// 建连 / 校验：成功才进入问答；失败返回中文错误（由调用方警告并跳过）。
    async fn open(&mut self) -> Result<(), String>;
    /// Send the shared Message with its assembled origin title, body, and display attachments.
    async fn send_message_prompt(
        &mut self,
        message: &MessagePrompt,
        is_markdown: bool,
        header: &str,
        lang: Lang,
    );
    /// 发送一道题并等到「用户完成作答」；被抢答（`preempt`）时收尾并返回 `Interrupted`，
    /// 送不出去 / 事件源永久关闭时返回 `Lost`（不改卡片）。
    async fn ask_question(
        &mut self,
        ctx: &QuestionCtx<'_>,
        preempt: &Preemption,
    ) -> QuestionOutcome;
    /// 收尾 / 断连（完成或被抢答后调用）。
    async fn close(&mut self);
}

/// 公共驱动：单/多题统一编排，全部完成后投递结果；被抢答则中止不投递。
///
/// Rules shared by all IM transports:
/// - A single question without a Message uses `Question from {source} · {agent} · {project}`.
/// - Otherwise the shared Message is sent first, then every question carries the same origin.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ConversationProgress {
    message_attempted: bool,
    answers: Vec<QuestionAnswer>,
}

impl QuestionCtx<'_> {
    pub fn recovery_key(&self, channel: &str) -> String {
        format!("question/{channel}/{}", self.index)
    }

    pub fn saved<T: serde::de::DeserializeOwned + Default>(
        &self,
        channel: &str,
    ) -> anyhow::Result<T> {
        match self.recovery {
            Some(context) => Ok(context
                .load(&self.recovery_key(channel))?
                .unwrap_or_default()),
            None => Ok(T::default()),
        }
    }

    pub fn save<T: serde::Serialize>(&self, channel: &str, state: &T) -> anyhow::Result<()> {
        if let Some(context) = self.recovery {
            context.save(&self.recovery_key(channel), state)?;
        }
        Ok(())
    }

    pub async fn commit<T: serde::Serialize>(
        &self,
        channel: &str,
        state: &T,
        preempt: &Preemption,
    ) -> bool {
        loop {
            if self.save(channel, state).is_ok() {
                return true;
            }
            if preempt.is_cancelled() && !preempt.is_handoff() {
                return false;
            }
            eprintln!("askhuman: waiting to save an IM response");
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    pub async fn commit_response<T: serde::Serialize>(
        &self,
        channel: &str,
        state: &T,
        preempt: &Preemption,
    ) -> bool {
        if preempt.is_cancelled() && !preempt.is_handoff() {
            return false;
        }
        self.commit(channel, state, preempt).await
            && (!preempt.is_cancelled() || preempt.is_handoff())
    }
}

fn flatten_im_text<'a>(
    text: &'a str,
    resolve_agent: &mut impl FnMut(&crate::agent_refs::AgentRefTarget) -> Option<String>,
) -> Cow<'a, str> {
    if !crate::todo_refs::may_contain(text) && !crate::agent_refs::may_contain(text) {
        return Cow::Borrowed(text);
    }
    let step1 = crate::todo_refs::flatten(text);
    match crate::agent_refs::flatten_with(&step1, resolve_agent) {
        Cow::Borrowed(_) => step1,
        Cow::Owned(plain) => Cow::Owned(plain),
    }
}

fn question_text_for_im_with<'a>(
    question: &'a Question,
    lang: Lang,
    resolve_agent: &mut impl FnMut(&crate::agent_refs::AgentRefTarget) -> Option<String>,
) -> Cow<'a, str> {
    let text = flatten_im_text(&question.message, resolve_agent);
    let Some(note) = crate::todos::overflow_note_for_omitted(question.omitted_todos, lang) else {
        return text;
    };
    if question.message.is_empty() {
        Cow::Owned(note)
    } else {
        Cow::Owned(format!("{text}\n\n{note}"))
    }
}

/// Format a question's body for IM channels, appending the todo overflow note in one shared place
/// instead of baking it into `Question::message` (which popup, iOS, and history also read). Inline
/// `todo-ref` and `agent-ref` links are written out as plain text: no IM client can open them.
#[cfg(test)]
pub(super) fn question_text_for_im<'a>(question: &'a Question, lang: Lang) -> Cow<'a, str> {
    question_text_for_im_with(question, lang, &mut |_| None)
}

fn message_text_for_im_with<'a>(
    message: &'a MessagePrompt,
    resolve_agent: &mut impl FnMut(&crate::agent_refs::AgentRefTarget) -> Option<String>,
) -> Cow<'a, MessagePrompt> {
    match flatten_im_text(&message.text, resolve_agent) {
        Cow::Borrowed(_) => Cow::Borrowed(message),
        Cow::Owned(text) => Cow::Owned(MessagePrompt {
            text,
            ..message.clone()
        }),
    }
}

/// The message an IM channel sends: its text with every `todo-ref` and `agent-ref` written out.
#[cfg(test)]
fn message_text_for_im(message: &MessagePrompt) -> Cow<'_, MessagePrompt> {
    message_text_for_im_with(message, &mut |_| None)
}

pub async fn run_conversation(
    channel: &mut dyn MessagingChannel,
    request: &AskRequest,
    origin: &ConversationOrigin,
    preempt: Arc<Preemption>,
    sink: ResultSink,
) {
    let _operation = match &request.recovery {
        Some(context) => match context.operation() {
            Some(operation) => Some(operation),
            None => {
                channel.close().await;
                return;
            }
        },
        None => None,
    };
    let key = format!("conversation/{}", channel.id());
    let mut progress = match request
        .recovery
        .as_ref()
        .map(|context| context.load::<ConversationProgress>(&key))
        .transpose()
    {
        Ok(progress) => progress.flatten().unwrap_or_default(),
        Err(error) => {
            eprintln!("askhuman: cannot restore channel progress: {error}");
            surface_lost(channel, &sink).await;
            return;
        }
    };
    let n = request.questions.len();
    if progress.answers.len() > n {
        surface_lost(channel, &sink).await;
        return;
    }
    let has_message = !request.message.text.trim().is_empty() || !request.message.files.is_empty();
    let lang = if request.r#async {
        sink.request_lang()
    } else {
        Lang::current()
    };
    if preempt.is_cancelled() {
        channel.close().await;
        sink.notify_finalized();
        return;
    }
    // Lazily load local session index on the blocking pool only when `askhuman://agent/` appears.
    let needs_agent_index = crate::agent_refs::may_contain(&request.message.text)
        || request
            .questions
            .iter()
            .any(|q| crate::agent_refs::may_contain(&q.message));
    let agent_index = if needs_agent_index {
        tokio::task::spawn_blocking(crate::agent_refs::ResolutionIndex::load_local_from_disk)
            .await
            .ok()
    } else {
        None
    };
    let mut resolve_agent = |target: &crate::agent_refs::AgentRefTarget| {
        agent_index
            .as_ref()
            .and_then(|index| index.live_title(target))
    };
    if (n != 1 || has_message) && !progress.message_attempted {
        let header = origin.source_title(lang, "channel.messageFrom");
        let message = message_text_for_im_with(&request.message, &mut resolve_agent);
        channel
            .send_message_prompt(&message, request.is_markdown, &header, lang)
            .await;
        progress.message_attempted = true;
        save_progress(request, &key, &progress);
    }
    for (index, question) in request
        .questions
        .iter()
        .enumerate()
        .skip(progress.answers.len())
    {
        if preempt.is_cancelled() {
            channel.close().await;
            sink.notify_finalized();
            return;
        }
        let header = if request.r#async {
            origin.source_title(lang, "channel.messageFrom")
        } else {
            question_title(origin, lang, index, n, has_message)
        };
        let text = question_text_for_im_with(question, lang, &mut resolve_agent);
        let ctx = QuestionCtx {
            recovery: request.recovery.as_ref(),
            header: &header,
            text: text.as_ref(),
            options: &question.predefined_options,
            is_markdown: request.is_markdown,
            select_only: request.select_only,
            single: request.single,
            note: request.r#async,
            index,
            lang,
        };
        match channel.ask_question(&ctx, &preempt).await {
            QuestionOutcome::Answered(answer) => {
                let answer = if ctx.note { ctx.note_answer() } else { answer };
                progress.answers.push(answer);
                save_progress(request, &key, &progress);
            }
            QuestionOutcome::Interrupted => {
                channel.close().await;
                sink.notify_finalized();
                return;
            }
            QuestionOutcome::Lost => {
                surface_lost(channel, &sink).await;
                return;
            }
        }
    }
    let source_channel_id = channel.id().to_string();
    channel.close().await;
    let result = ChannelResult {
        action: ChannelAction::Send,
        answers: progress.answers,
        source_channel_id,
        annotations: Vec::new(),
        attachment_annotations: Vec::new(),
        interjections: Vec::new(),
    };
    loop {
        if sink.try_submit(result.clone())
            || request.recovery.is_none()
            || sink.is_finalizing()
            || preempt.is_cancelled()
        {
            break;
        }
        eprintln!("askhuman: waiting to retain the completed IM answer");
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

fn save_progress(request: &AskRequest, key: &str, progress: &ConversationProgress) {
    if let Some(context) = &request.recovery {
        if let Err(error) = context.save(key, progress) {
            eprintln!("askhuman: waiting to save channel progress: {error}");
        }
    }
}

/// The channel dropped out mid-request (undeliverable question / event source closed). Tell the
/// coordinator so the request stops counting on this surface; it is not a cancel.
async fn surface_lost(channel: &mut dyn MessagingChannel, sink: &ResultSink) {
    let id = channel.id().to_string();
    channel.close().await;
    eprintln!("[{id}] channel lost before an answer; request keeps waiting on the other surfaces");
    sink.surface_lost(&id, "question undeliverable or connection closed");
}

#[cfg(test)]
pub(super) fn presentation_fixture<'a>(
    text: &'a str,
    options: &'a [OptionItem],
) -> QuestionCtx<'a> {
    QuestionCtx {
        recovery: None,
        header: "Question · Codex",
        text,
        options,
        is_markdown: false,
        select_only: true,
        single: true,
        note: false,
        index: 0,
        lang: Lang::En,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_note_uses_the_request_language_and_keeps_its_message_attachments() {
        use crate::app::coordinator::{Coordinator, HistoryBinding};
        use crate::models::{FileAttachment, Question};

        #[derive(Default)]
        struct TestChannel {
            message: Option<(MessagePrompt, Lang)>,
        }

        #[async_trait::async_trait]
        impl MessagingChannel for TestChannel {
            fn id(&self) -> &str {
                "test"
            }
            async fn open(&mut self) -> Result<(), String> {
                Ok(())
            }
            async fn send_message_prompt(
                &mut self,
                message: &MessagePrompt,
                _: bool,
                _: &str,
                lang: Lang,
            ) {
                self.message = Some((message.clone(), lang));
            }
            async fn ask_question(
                &mut self,
                ctx: &QuestionCtx<'_>,
                _: &Preemption,
            ) -> QuestionOutcome {
                assert!(self.message.is_some());
                assert!(ctx.note && ctx.select_only && ctx.single);
                assert_eq!(ctx.lang, Lang::Zh);
                assert_eq!(ctx.note_option(), Some("已收到"));
                assert!(ctx.text.is_empty());
                QuestionOutcome::Answered(ctx.note_answer())
            }
            async fn close(&mut self) {}
        }

        let files = vec![FileAttachment {
            path: "/fixture/report.txt".into(),
            name: "report.txt".into(),
            size: 5,
            is_image: false,
        }];
        let mut ask = AskRequest::new(
            MessagePrompt::new("Report".into(), files.clone()),
            vec![Question::new(
                String::new(),
                vec![OptionItem::new("已收到", false)],
            )],
            false,
        );
        ask.r#async = true;
        ask.select_only = true;
        ask.single = true;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = Coordinator::new_ipc(
            ask.clone(),
            Lang::Zh,
            tx,
            String::new(),
            "Codex".into(),
            HistoryBinding::default(),
            false,
        );
        let mut channel = TestChannel::default();
        run_conversation(
            &mut channel,
            &ask,
            &ConversationOrigin::new("Codex", Some("codex"), ""),
            Arc::new(Preemption::new()),
            sink,
        )
        .await;
        let (message, lang) = channel.message.unwrap();
        assert_eq!(lang, Lang::Zh);
        assert_eq!(message.files, files);
        assert_eq!(message.text, "Report");
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.stdout.trim(), "[selected_options]\n已收到");
    }

    #[test]
    fn origin_titles_include_agent_and_project_without_duplicates() {
        let origin = ConversationOrigin::new("Codex", Some("codex"), "/tmp/HumanInLoop");
        assert_eq!(
            origin.source_title(Lang::En, "channel.messageFrom"),
            "Message from Codex · HumanInLoop"
        );
        assert_eq!(
            origin.question_title("Question 1/2".into()),
            "Question 1/2 · Codex · HumanInLoop"
        );
        assert_eq!(
            question_title(&origin, Lang::En, 0, 1, false),
            "Question from Codex · HumanInLoop"
        );
        assert_eq!(
            question_title(&origin, Lang::En, 0, 1, true),
            "Question · Codex · HumanInLoop"
        );
        assert_eq!(
            question_title(&origin, Lang::En, 1, 2, true),
            "Question 2/2 · Codex · HumanInLoop"
        );
    }

    #[test]
    fn custom_source_keeps_distinct_agent_and_missing_fields_degrade_cleanly() {
        let custom = ConversationOrigin::new("MyAgent", Some("claude"), "/tmp/api");
        assert_eq!(
            custom.source_title(Lang::En, "channel.questionFrom"),
            "Question from MyAgent · Claude Code · api"
        );

        let fallback = ConversationOrigin::new("", None, "/tmp/api");
        assert_eq!(
            fallback.source_title(Lang::Zh, "channel.messageFrom"),
            "Message · api"
        );
        assert_eq!(fallback.question_title("提问".into()), "提问 · api");
        assert_eq!(
            question_title(&fallback, Lang::En, 0, 1, false),
            "Question · api"
        );
    }

    #[test]
    fn resolved_mcp_agent_replaces_generic_loop_source() {
        let origin = ConversationOrigin::new("the Loop", Some("cursor"), "/repo/web");
        assert_eq!(
            origin.source_title(Lang::En, "channel.messageFrom"),
            "Message from Cursor · web"
        );
    }

    #[test]
    fn inbound_reply_distinguishes_ack_help_and_command_suppression() {
        let ack = answer_inbound_reply(
            Some(crate::autochannel::AckKind::Text),
            crate::autochannel::AckMode::Fallback,
            "answer",
            "slack",
            Lang::En,
        );
        assert!(matches!(ack, Some(InboundReply::Text(_))));

        let help = answer_inbound_reply(
            None,
            crate::autochannel::AckMode::Fallback,
            "ordinary text",
            "slack",
            Lang::En,
        );
        let Some(InboundReply::Help(view)) = help else {
            panic!("unaccepted text should produce structured help");
        };
        assert!(view.sections[0].commands[0].syntax.starts_with("!status"));

        assert_eq!(
            answer_inbound_reply(
                None,
                crate::autochannel::AckMode::Fallback,
                "!help",
                "slack",
                Lang::En,
            ),
            None
        );
    }

    #[test]
    fn im_question_text_appends_overflow_note_only_when_todos_are_omitted() {
        let plain = Question::new("What should we do next?".into(), vec![]);
        assert_eq!(
            question_text_for_im(&plain, Lang::En),
            "What should we do next?"
        );

        let truncated = plain.with_omitted_todos(3);
        let en = question_text_for_im(&truncated, Lang::En);
        assert!(en.starts_with("What should we do next?\n\n"), "{en}");
        assert!(en.contains("3 more todo(s) not listed"), "{en}");

        let zh_question = Question::new("接下来你想做什么？".into(), vec![]).with_omitted_todos(2);
        let zh = question_text_for_im(&zh_question, Lang::Zh);
        assert!(zh.starts_with("接下来你想做什么？\n\n"), "{zh}");
        assert!(zh.contains("还有 2 条待办未列出"), "{zh}");
    }

    #[test]
    fn im_text_writes_out_references_to_todos() {
        let link = "[Fix login](askhuman://todo/a1b2c3d4-0000-4000-8000-000000000001)";
        let question = Question::new(format!("Continue with {link}?"), vec![]);
        assert_eq!(
            question_text_for_im(&question, Lang::En),
            "Continue with 📌 Fix login (#a1b2c3d4)?"
        );
        let truncated = question.with_omitted_todos(1);
        let text = question_text_for_im(&truncated, Lang::En);
        assert!(
            text.starts_with("Continue with 📌 Fix login (#a1b2c3d4)?\n\n"),
            "{text}"
        );

        let message = MessagePrompt::new(format!("see {link}"), Vec::new());
        assert_eq!(
            message_text_for_im(&message).text,
            "see 📌 Fix login (#a1b2c3d4)"
        );
        // A message without a reference is passed on as it is.
        let plain = MessagePrompt::new("nothing here".into(), Vec::new());
        assert!(matches!(message_text_for_im(&plain), Cow::Borrowed(_)));
    }

    #[test]
    fn im_text_flattens_agent_refs_with_live_titles_and_author_fallbacks() {
        let todo = "[Fix login](askhuman://todo/a1b2c3d4-0000-4000-8000-000000000001)";
        let agent = "[Old label](askhuman://agent/antigravity:a1b2c3d4)";
        let untitled = "[Author fallback](askhuman://agent/codex:0195a1b2-3c4d-7e8f)";
        let message =
            MessagePrompt::new(format!("See {agent}, {untitled}, and {todo}"), Vec::new());
        let flattened = message_text_for_im_with(&message, &mut |target| {
            (target.key() == "antigravity:a1b2c3d4").then(|| "修复 iOS 代理树竖线断口".to_string())
        });
        assert_eq!(
            flattened.text,
            "See [Antigravity] 修复 iOS 代理树竖线断口, [Codex] Author fallback, and 📌 Fix login (#a1b2c3d4)"
        );
        assert!(!flattened.text.contains("askhuman://"));

        let question = Question::new(format!("Proceed on {agent}?"), vec![]);
        let q_text = question_text_for_im_with(&question, Lang::En, &mut |target| {
            (target.key() == "antigravity:a1b2c3d4").then(|| "修复 iOS 代理树竖线断口".to_string())
        });
        assert_eq!(q_text, "Proceed on [Antigravity] 修复 iOS 代理树竖线断口?");
    }

    #[tokio::test]
    async fn run_conversation_delivers_im_overflow_note_without_mutating_request_message() {
        use crate::app::coordinator::{Coordinator, HistoryBinding};

        #[derive(Default)]
        struct CaptureChannel {
            seen_text: Option<String>,
        }

        #[async_trait::async_trait]
        impl MessagingChannel for CaptureChannel {
            fn id(&self) -> &str {
                "capture"
            }
            async fn open(&mut self) -> Result<(), String> {
                Ok(())
            }
            async fn send_message_prompt(&mut self, _: &MessagePrompt, _: bool, _: &str, _: Lang) {}
            async fn ask_question(
                &mut self,
                ctx: &QuestionCtx<'_>,
                _: &Preemption,
            ) -> QuestionOutcome {
                self.seen_text = Some(ctx.text.to_string());
                QuestionOutcome::Answered(ctx.submitted_answer(vec!["End this turn".into()], None))
            }
            async fn close(&mut self) {}
        }

        let question = Question::new(
            "What should we do next?".into(),
            vec![OptionItem::new("End this turn", false)],
        )
        .with_omitted_todos(4);
        let ask = AskRequest::new(MessagePrompt::default(), vec![question], true);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let sink = Coordinator::new_ipc(
            ask.clone(),
            Lang::En,
            tx,
            String::new(),
            "Codex".into(),
            HistoryBinding::default(),
            false,
        );
        let mut channel = CaptureChannel::default();
        run_conversation(
            &mut channel,
            &ask,
            &ConversationOrigin::new("Codex", Some("codex"), ""),
            Arc::new(Preemption::new()),
            sink,
        )
        .await;

        assert_eq!(ask.questions[0].message, "What should we do next?");
        let expected_note = crate::todos::overflow_note_for_omitted(4, Lang::current()).unwrap();
        let seen = channel.seen_text.expect("channel received question");
        assert!(seen.starts_with("What should we do next?\n\n"), "{seen}");
        assert!(seen.ends_with(&expected_note), "{seen}");
    }
}
