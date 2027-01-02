//! 核心数据模型（与前端 TS 类型一一对应，serde 采用 camelCase）。

use serde::{Deserialize, Serialize};

/// 标题来源名的默认值（环境变量未设置或为空时使用）。
pub const DEFAULT_SOURCE_NAME: &str = "the Loop";
/// Custom caller name used by Popup and ordinary IM Message / Question titles.
pub const SOURCE_NAME_ENV: &str = "ASKHUMAN_ENV_SOURCE_NAME";

/// 读取来源名：「Question from {source_name}」。环境变量为空或缺省时回退默认值。
pub fn source_name() -> String {
    std::env::var(SOURCE_NAME_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SOURCE_NAME.to_string())
}

/// 解析来源名（考虑探测到的调用方 Agent）。
///
/// 优先级：自定义环境变量来源名 > 探测到的 Agent 展示名（Claude Code / Codex / Cursor）
/// > 默认 "the Loop"。供弹窗标题与各渠道消息头共用，使「未定制来源名时显示发起 Agent」。
pub fn source_name_for_agent(agent: Option<crate::agents::AgentKind>) -> String {
    let custom = std::env::var(SOURCE_NAME_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let source = resolve_source(custom.as_deref(), agent);
    if crate::development::session::active()
        .ok()
        .flatten()
        .is_some()
    {
        format!("Dev · {source}")
    } else {
        source
    }
}

/// 来源名解析的纯逻辑（不读 env，便于测试）。`custom` 为已 trim 的非空自定义来源名。
fn resolve_source(custom: Option<&str>, agent: Option<crate::agents::AgentKind>) -> String {
    if let Some(name) = custom.filter(|s| !s.is_empty()) {
        return name.to_string();
    }
    if let Some(kind) = agent {
        return kind.label().to_string();
    }
    DEFAULT_SOURCE_NAME.to_string()
}

/// 结果输出格式（全局，对所有问题生效）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    /// 现有文本区块（字段英文、不本地化）。
    #[default]
    Text,
    /// 结构化 JSON（snake_case、省空字段、美化多行）。
    Json,
}

/// How a reply to a note can reach its original Agent at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplyMode {
    Interject,
    Wake,
    Off,
}

/// 一次提问请求：一个共享 Message（描述 + 附件）+ 一组问题（恒 ≥1）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskRequest {
    /// Process-local persistence handle. Delivery payloads carry only the request's stable ID.
    #[serde(skip)]
    pub recovery: Option<std::sync::Arc<crate::daemon::recovery::RequestContext>>,
    pub id: String,
    /// 是否按 Markdown 渲染（全局，对所有问题生效）。
    pub is_markdown: bool,
    /// 共享 Message：所有问题的描述与展示附件。
    pub message: MessagePrompt,
    /// 问题列表（恒 ≥1，由 CLI 归一化保证：无 `-q` 时由第一个参数提升而来）。
    #[serde(default)]
    pub questions: Vec<Question>,
    /// 严格选择：禁用自由文本 / 回复附件，只能勾选预设项（全局）。
    #[serde(default)]
    pub select_only: bool,
    /// 单选：每题恰好一个选择（默认多选，全局）。
    #[serde(default)]
    pub single: bool,
    /// 结果输出格式（全局）。
    #[serde(default)]
    pub output_format: OutputFormat,
    /// whats-next 提问（spec todo-whats-next D2/D3）：结果渲染为一段纯文本（任务内容 /
    /// 固定结束句），弹窗折叠待办区不重复渲染 chip。普通提问恒 false（序列化省略）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whats_next: bool,
    /// Optional handoff payload for the "Approve & Hand Off" terminal option on a `whats_next`
    /// card. Omitted when no handoff was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whats_next_handoff: Option<WhatsNextHandoff>,
    /// The request is a note the Agent does not wait on; the popup draws it as a card that needs no
    /// reply (`docs/specs/agent-notes.md`). Ordinary requests never carry it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub r#async: bool,
    /// Stable short identifier (`note-<8hex>`) assigned when the note was accepted and returned in
    /// the Agent's receipt. Omitted for ordinary requests and pre-upgrade pending notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    /// The originating Mac snapshots its attention setting when admitting a note.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub note_alert: bool,
    /// The daemon only supplies a reply mode for notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_mode: Option<ReplyMode>,
    /// The note is the report an Agent left when it ended its turn while the user was away, saved by
    /// the daemon (`docs/specs/away-completion-guidance.md` §9). The popup and the phone mark it so it is
    /// not taken for a progress note. Only the daemon sets it; sent only when true, so a peer that predates
    /// the field shows an ordinary note.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away_report: bool,
    /// The question's todo options are the project's live queue, not a snapshot taken when the
    /// request was made (`docs/specs/todo-list-actions.md` D10). What's next questions are live
    /// queues too and say so with `whats_next`; this marks a Stop confirmation that has a project.
    /// The popup and the phone then list the queue themselves, with its complete / delete / add
    /// actions, and identify picks by ID. Sent only when true, so a peer that
    /// predates the field keeps showing the snapshot options.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub todo_queue: bool,
    /// Set by the daemon when the question reached the user although away mode is on (see
    /// `docs/specs/special-replies.md`); the popup and phone say why it came through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalated: Option<EscalationReason>,
    /// Whether the popup and the phone offer their quick-reply menu for this question. Only an
    /// Agent's own questions do; Stop confirmations, failure cards, native Codex questions and
    /// development relays do not (spec N10). Sent only when false, so a sender that predates the
    /// field keeps the menu.
    #[serde(
        default = "default_quick_reply",
        skip_serializing_if = "is_quick_reply"
    )]
    pub quick_reply: bool,
    /// The quick replies the menu offers on this question, in the order they are shown: the user's
    /// own list or the factory one, as it was when the question was created. Empty for what the
    /// menu does not give replies to (What's next, strict-choice questions, anything without the
    /// menu). Omitted when empty, so a sender that predates the field still parses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_replies: Vec<String>,
    /// Whether the popup and the phone let the user select text in this question's message and
    /// write notes on it (spec `message-annotations`). Only the daemon sets it, for an Agent's own
    /// questions that are not strict-choice; Stop confirmations, failure cards, native Codex
    /// questions and development relays do not offer it. Sent only when true, so a sender that
    /// predates the field never offers notes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub annotatable: bool,
    /// Whether this is one of the setup wizard's own test questions (`docs/specs/onboarding.md`
    /// D11). Only the daemon sets it, from the request's native id marker; the popup shows no
    /// setup hint on such a question. Sent only when true, so a sender that predates the field
    /// reads it as an ordinary question.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup_probe: bool,
    /// The question is one an Agent left on a todo's thread, put in front of the person as a card
    /// nobody waits on (`docs/specs/todo-collaboration.md` §5.3): its answer goes onto that thread
    /// instead of to a caller. Only the daemon sets it, from the card's identity; sent only when
    /// set, so a peer that predates the field shows an ordinary question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_question: Option<TodoQuestionRef>,
}

/// Optional payload that enables the "Approve & Hand Off" terminal choice on a `whats_next`
/// card, launching a fresh session in the same Rex tab when approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNextHandoff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
}

impl WhatsNextHandoff {
    /// Trims both fields, converts blank values to `None`, and returns `None` when both are empty.
    pub fn normalized(prompt: Option<String>, cmd: Option<String>) -> Option<Self> {
        let prompt = prompt
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let cmd = cmd.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if prompt.is_none() && cmd.is_none() {
            None
        } else {
            Some(Self { prompt, cmd })
        }
    }

    pub fn is_empty(&self) -> bool {
        self.prompt.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.cmd.as_deref().is_none_or(|s| s.trim().is_empty())
    }
}

/// The thread question a card stands for: the todo it was left on and its item on that thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoQuestionRef {
    pub todo_id: String,
    pub item_id: String,
}

fn default_quick_reply() -> bool {
    true
}

fn is_quick_reply(value: &bool) -> bool {
    *value
}

/// Why a question reached the user although away mode is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EscalationReason {
    /// The Agent passed the escalation flag: it cannot continue or is done.
    Asked,
    /// The anti-lockout rule let a repeated plain ask through.
    Repeated,
    /// The user asked this session to ask them (tray "Ask Me Now").
    Requested,
}

impl AskRequest {
    pub fn new(message: MessagePrompt, questions: Vec<Question>, is_markdown: bool) -> Self {
        Self {
            recovery: None,
            id: uuid::Uuid::new_v4().to_string(),
            is_markdown,
            message,
            questions,
            select_only: false,
            single: false,
            output_format: OutputFormat::Text,
            whats_next: false,
            whats_next_handoff: None,
            r#async: false,
            note_id: None,
            note_alert: false,
            reply_mode: None,
            away_report: false,
            todo_queue: false,
            escalated: None,
            quick_reply: true,
            quick_replies: Vec::new(),
            annotatable: false,
            setup_probe: false,
            todo_question: None,
        }
    }

    /// Whether the todo options of this question are the project's live queue (What's next and
    /// Stop confirmations with a project) rather than a snapshot.
    pub fn lists_todo_queue(&self) -> bool {
        self.whats_next || self.todo_queue
    }
}

/// 共享 Message：所有问题的描述文本与展示附件（不持有选项）。
///
/// `text` 仅在使用了 `-q`（存在独立描述）时非空；无 `-q` 时第一个参数被提升为问题，`text` 为空。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePrompt {
    /// Build-specific verification metadata, independent from the human-authored message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<Box<crate::development::verification::VerificationInfo>>,
    #[serde(default)]
    pub text: String,
    /// 提问附带的文件（AI→人，仅用于弹窗展示，不进入结果输出）。
    #[serde(default)]
    pub files: Vec<FileAttachment>,
}

impl MessagePrompt {
    pub fn new(text: String, files: Vec<FileAttachment>) -> Self {
        Self {
            text,
            files,
            development: None,
        }
    }
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

/// 单个问题（其选项与该问题绑定；是否 Markdown 见 `AskRequest::is_markdown`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub message: String,
    #[serde(default)]
    pub predefined_options: Vec<OptionItem>,
    /// Pending project todos omitted from `predefined_options` due to the IM option limit.
    /// Kept out of `message` so popup, iOS, and history stay clean while IM renders the overflow
    /// note centrally in `channels::conversation`.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub omitted_todos: usize,
}

impl Question {
    pub fn new(message: String, predefined_options: Vec<OptionItem>) -> Self {
        Self {
            message,
            predefined_options,
            omitted_todos: 0,
        }
    }

    pub fn with_omitted_todos(mut self, omitted_todos: usize) -> Self {
        self.omitted_todos = omitted_todos;
        self
    }

    /// A note's single acknowledgement option, also readable by older clients.
    pub(crate) fn note_acknowledgement(lang: crate::i18n::Lang) -> Self {
        let received = match lang {
            crate::i18n::Lang::Zh => "已收到",
            crate::i18n::Lang::En => "Received",
        };
        Self::new(String::new(), vec![OptionItem::new(received, false)])
    }
}

/// 单个预定义选项：文本 + 是否为提问方（AI）的推荐答案。
///
/// 序列化恒为对象形态；反序列化兼容旧格式的纯字符串
/// （旧 history.jsonl / 旧 IPC 负载 → `recommended=false`，零迁移）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionItem {
    pub text: String,
    pub recommended: bool,
    /// Stable link target when a channel returns this todo option by its display text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_id: Option<String>,
    /// Raw task text for the link label; option labels may contain prefixes/count badges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_text: Option<String>,
    /// Attachment snapshot captured when the todo option was rendered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todo_attachments: Vec<crate::todo_attachments::TodoAttachmentSnapshot>,
    /// Built-in "Approve & Hand Off" terminal choice on a `whats_next` card.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub handoff: bool,
}

impl OptionItem {
    pub fn new(text: impl Into<String>, recommended: bool) -> Self {
        Self {
            text: text.into(),
            recommended,
            todo_id: None,
            todo_text: None,
            todo_attachments: Vec::new(),
            handoff: false,
        }
    }

    /// Built-in "Approve & Hand Off" terminal choice on a `whats_next` card.
    pub fn handoff(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            recommended: false,
            todo_id: None,
            todo_text: None,
            todo_attachments: Vec::new(),
            handoff: true,
        }
    }

    /// 携带待办条目 id 的选项（whats-next / Stop 卡的待办 chip）。
    pub fn with_todo(text: impl Into<String>, todo_id: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            recommended: false,
            todo_id: Some(todo_id.into()),
            todo_text: None,
            todo_attachments: Vec::new(),
            handoff: false,
        }
    }

    pub fn with_todo_entry(text: impl Into<String>, entry: &crate::todos::TodoEntry) -> Self {
        Self {
            text: text.into(),
            recommended: false,
            todo_id: Some(entry.id.clone()),
            todo_text: Some(entry.text.clone()),
            todo_attachments: entry.attachments.iter().map(|a| a.snapshot()).collect(),
            handoff: false,
        }
    }
}

impl<'de> Deserialize<'de> for OptionItem {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 兼容两种输入：纯字符串（旧格式）与对象（recommended 缺省 false）。
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Text(String),
            Object {
                text: String,
                #[serde(default)]
                recommended: bool,
                #[serde(default, rename = "todoId")]
                todo_id: Option<String>,
                #[serde(default, rename = "todoText")]
                todo_text: Option<String>,
                #[serde(default, rename = "todoAttachments")]
                todo_attachments: Vec<crate::todo_attachments::TodoAttachmentSnapshot>,
                #[serde(default)]
                handoff: bool,
            },
        }
        Ok(match Raw::deserialize(deserializer)? {
            Raw::Text(text) => OptionItem {
                text,
                recommended: false,
                todo_id: None,
                todo_text: None,
                todo_attachments: Vec::new(),
                handoff: false,
            },
            Raw::Object {
                text,
                recommended,
                todo_id,
                todo_text,
                todo_attachments,
                handoff,
            } => OptionItem {
                text,
                recommended,
                todo_id,
                todo_text,
                todo_attachments,
                handoff,
            },
        })
    }
}

/// 提问附带的文件附件（展示用）。`path` 为绝对路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAttachment {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub is_image: bool,
}

/// 图片附件。`data` 为 base64，可带 `data:...;base64,` 前缀（落盘时清理）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageAttachment {
    pub data: String,
    pub media_type: String,
    #[serde(default)]
    pub filename: Option<String>,
}

/// Channel 的终态动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChannelAction {
    Send,
    Cancel,
}

/// 对单个问题的回答。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    #[serde(default)]
    pub selected_options: Vec<String>,
    #[serde(default)]
    pub user_input: Option<String>,
    #[serde(default)]
    pub images: Vec<ImageAttachment>,
    /// 用户随回复附带的本地文件绝对路径（非图片，直接透传不复制）。
    #[serde(default)]
    pub files: Vec<String>,
    /// Selected todo IDs for remote submissions and the Stop hook. Local answers carry links in user_input.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todo_ids: Vec<String>,
}

impl QuestionAnswer {
    /// 是否为空回答：没选项、没（去空白后的）输入、没图片、没回复文件。
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.selected_options.is_empty()
            && self
                .user_input
                .as_deref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            && self.images.is_empty()
            && self.files.is_empty()
    }
}

/// 某个 Channel 给出的最终回答（按问题顺序，每题一项）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelResult {
    pub action: ChannelAction,
    #[serde(default)]
    pub answers: Vec<QuestionAnswer>,
    pub source_channel_id: String,
    /// Notes the user wrote on passages of the message, sent with the answer (spec
    /// `message-annotations`). `Coordinator::try_submit` cleans them once for every source.
    /// Omitted when empty, so a peer that predates the field never sees it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<crate::annotations::UserAnnotation>,
    /// Notes and visual marks on attachments, linked files, or reply images (spec
    /// `attachment-annotations`). Cleaned once by `Coordinator::try_submit` and materialized
    /// (baked) during rendering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interjections: Vec<Interjection>,
}

/// Prefix of canonical Agent note identifiers (`note-<8hex>`).
pub const NOTE_ID_PREFIX: &str = "note-";

/// Derive a deterministic canonical note identifier (`note-<8hex>`) from a durable submission ID.
/// Standard UUIDs contribute their leading 8 hex digits; non-UUID synthetic IDs hash via SHA-256.
pub fn note_id_from_submission(submission_id: &str) -> String {
    let hex: String = submission_id
        .chars()
        .filter(|ch| ch.is_ascii_hexdigit())
        .take(8)
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if hex.len() == 8 {
        return format!("{NOTE_ID_PREFIX}{hex}");
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(submission_id.as_bytes());
    let mut out = String::from(NOTE_ID_PREFIX);
    for byte in &digest[..4] {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Normalize a user/Agent-supplied note ID token and verify it matches `note-<8hex>`.
pub fn normalize_note_id(raw: &str) -> Option<String> {
    let normalized = raw.trim().to_ascii_lowercase();
    let suffix = normalized.strip_prefix(NOTE_ID_PREFIX)?;
    (suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_hexdigit())).then_some(normalized)
}

/// One queued message, optionally replying to an Agent's note.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interjection {
    /// Non-human messages carry their own attribution and must not get a user wrapper.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub non_human: bool,
    /// Canonical short note ID (`note-<8hex>`) when replying to a note that carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    /// Legacy 200-char note excerpt used only for pre-upgrade notes without a `note_id`.
    pub in_reply_to: Option<String>,
    pub message: String,
    pub annotations: Vec<crate::annotations::UserAnnotation>,
    pub attachments: Vec<FileAttachment>,
}

// MARK: - Structured confirmations

/// Stable semantic kind for a confirmation context field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmFieldKind {
    Text,
    Path,
    Timestamp,
}

/// A required, independently rendered piece of confirmation context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmField {
    pub id: String,
    pub label: String,
    pub value: String,
    pub kind: ConfirmFieldKind,
}

/// Human-readable confirmation detail. `summary` is always preserved while `body_md` may be
/// budgeted by individual channel renderers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmDetail {
    pub summary: String,
    #[serde(default)]
    pub body_md: String,
}

/// One stable action exposed by a structured confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmChoice {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    pub role: crate::confirm::ActionRole,
    /// Prefix-tier variant metadata (D51). Choices sharing a `group` are one logical
    /// action at different generalization levels: the popup collapses them into a
    /// single row with a shared level selector, every other surface renders only the
    /// `recommended` variant. `None` for plain choices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<ChoiceVariant>,
}

/// See [`ConfirmChoice::variant`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceVariant {
    /// Logical action key shared by all levels (e.g. "shell-prefix-session").
    pub group: String,
    /// Ladder position; the same level index selects together across groups.
    pub level: usize,
    /// Short selector label for this level (the truncated prefix text).
    pub level_label: String,
    /// Exact token chunk introduced by this level. Popup clients render these chunks as
    /// one cumulative prefix track; one chunk may contain multiple tokens when unsafe
    /// intermediate prefix lengths were filtered out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub segment_label: String,
    /// The auto-recommended level (smart 2-token, D51): the only variant that
    /// non-popup surfaces show.
    pub recommended: bool,
}

/// Optional input attached to a structured choice form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmInput {
    pub id: String,
    pub visible_when_action_id: String,
    /// Additional action IDs (beyond `visible_when_action_id`) that also reveal this input.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_when_action_ids: Vec<String>,
    /// Keep the input visible for every action while still using
    /// `visible_when_action_id` as the action that requires text.
    #[serde(default)]
    pub always_visible: bool,
    /// Require non-empty input when `visible_when_action_id` is selected.
    #[serde(default)]
    pub required: bool,
    /// Fixed task-prefix length for actions that append this input after existing text.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub prefix_chars_by_action_id: std::collections::BTreeMap<String, usize>,
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    pub max_chars: usize,
}

impl ConfirmInput {
    /// Whether this optional input is shown and accepted for `action_id`.
    pub fn is_visible_for(&self, action_id: &str) -> bool {
        self.always_visible
            || self.visible_when_action_id == action_id
            || self
                .visible_when_action_ids
                .iter()
                .any(|id| id == action_id)
    }

    /// Preserve the original long task-input contract for older serialized requests while
    /// allowing an explicitly always-visible input to be optional for non-manual actions.
    pub fn requires_value(&self) -> bool {
        self.required || (!self.always_visible && self.max_chars > 1000)
    }

    pub fn max_value_chars_for(&self, action_id: &str) -> usize {
        let prefix = self
            .prefix_chars_by_action_id
            .get(action_id)
            .copied()
            .unwrap_or(0);
        if prefix == 0 {
            self.max_chars
        } else {
            self.max_chars.saturating_sub(prefix.saturating_add(2))
        }
    }
}

/// Presentation contract for the first structured confirmation surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ConfirmPresentation {
    SingleSelectSubmit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<ConfirmInput>,
        submit_label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_action_id: Option<String>,
    },
}

impl ConfirmPresentation {
    pub fn input(&self) -> Option<&ConfirmInput> {
        match self {
            Self::SingleSelectSubmit { input, .. } => input.as_ref(),
        }
    }

    pub fn submit_label(&self) -> &str {
        match self {
            Self::SingleSelectSubmit { submit_label, .. } => submit_label,
        }
    }

    pub fn default_action_id(&self) -> Option<&str> {
        match self {
            Self::SingleSelectSubmit {
                default_action_id, ..
            } => default_action_id.as_deref(),
        }
    }
}

/// Caller-supplied semantic confirmation. It deliberately contains no request id or deadline;
/// those are assigned by the daemon after validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmSpec {
    pub title: String,
    #[serde(default)]
    pub context: Vec<ConfirmField>,
    pub detail: ConfirmDetail,
    pub choices: Vec<ConfirmChoice>,
    pub presentation: ConfirmPresentation,
    pub dismiss_action_id: String,
}

/// Daemon-owned structured confirmation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmRequest {
    pub id: String,
    pub title: String,
    pub context: Vec<ConfirmField>,
    pub detail: ConfirmDetail,
    pub choices: Vec<ConfirmChoice>,
    pub presentation: ConfirmPresentation,
    pub dismiss_action_id: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Shared envelope for surfaces that can render either a question or a structured confirmation.
/// The two business protocols remain independent; this enum only unifies delivery and display.
// Boxing the large Ask variant would ripple through every construct/match site; envelopes are
// short-lived and few, so the size gap is acceptable.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "request", rename_all = "camelCase")]
pub enum InteractionRequest {
    Ask(AskRequest),
    Confirm(ConfirmRequest),
}

impl InteractionRequest {
    pub fn ask(&self) -> Option<&AskRequest> {
        match self {
            Self::Ask(request) => Some(request),
            Self::Confirm(_) => None,
        }
    }

    pub fn confirm(&self) -> Option<&ConfirmRequest> {
        match self {
            Self::Ask(_) => None,
            Self::Confirm(request) => Some(request),
        }
    }
}

/// A validated terminal choice. `action_id` is resolved from the daemon-owned choice ledger, not
/// accepted from a channel callback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmResult {
    pub action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub source_channel_id: String,
}

/// Stable reasons for returning no human decision to a confirmation caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmFallbackReason {
    NoAvailableChannel,
    Expired,
    InvalidRequest,
    Draining,
    InternalError,
}

/// Channel delivery state for a structured confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmDeliveryState {
    Starting,
    Ready { message_id: String },
    Failed { reason: String },
    Terminal,
}

/// Shared visual choice form used by Ask and Confirm adapters. It contains presentation data only;
/// business results still use the independent Ask/Confirm protocols.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceFormView {
    pub options: Vec<ChoiceFormOption>,
    pub single: bool,
    pub submit_label: String,
    pub default_index: Option<usize>,
    pub input: Option<ChoiceFormInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceFormOption {
    pub wire_index: usize,
    pub label: String,
    pub description: String,
    pub role: crate::confirm::ActionRole,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceFormInput {
    pub id: String,
    pub visibility: ChoiceFormInputVisibility,
    pub label: String,
    pub placeholder: String,
    pub max_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceFormInputVisibility {
    Always,
    WhenIndex(usize),
    WhenIndices(Vec<usize>),
}

impl ChoiceFormView {
    // Planned adapter of a plain ask onto the shared choice form
    // (docs/plans/agent-permission-approval.md); only its test calls it today.
    #[allow(dead_code)]
    pub fn from_ask(request: &AskRequest, submit_label: impl Into<String>) -> Vec<Self> {
        let submit_label = submit_label.into();
        request
            .questions
            .iter()
            .enumerate()
            .map(|(question_index, question)| Self {
                options: question
                    .predefined_options
                    .iter()
                    .enumerate()
                    .map(|(wire_index, option)| ChoiceFormOption {
                        wire_index,
                        label: option.text.clone(),
                        description: String::new(),
                        role: crate::confirm::ActionRole::Default,
                        recommended: option.recommended,
                    })
                    .collect(),
                single: request.single,
                submit_label: submit_label.clone(),
                default_index: None,
                input: (!request.select_only).then(|| ChoiceFormInput {
                    id: format!("ask_input_{question_index}"),
                    visibility: ChoiceFormInputVisibility::Always,
                    label: String::new(),
                    placeholder: String::new(),
                    max_chars: usize::MAX,
                }),
            })
            .collect()
    }
}

impl ConfirmSpec {
    /// Validate the stable contract before a daemon request id or deadline is allocated.
    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("confirm title must not be empty".to_string());
        }
        if self.detail.summary.trim().is_empty() {
            return Err("confirm summary must not be empty".to_string());
        }
        if self.choices.len() < 2 {
            return Err("confirm requires at least two choices".to_string());
        }

        let mut choice_ids = std::collections::HashSet::new();
        for choice in &self.choices {
            if choice.id.trim().is_empty() || choice.label.trim().is_empty() {
                return Err("confirm choice id and label must not be empty".to_string());
            }
            if !choice_ids.insert(choice.id.as_str()) {
                return Err(format!("duplicate confirm choice id: {}", choice.id));
            }
        }
        if !choice_ids.contains(self.dismiss_action_id.as_str()) {
            return Err("dismiss action must reference a confirm choice".to_string());
        }
        if let Some(default_id) = self.presentation.default_action_id() {
            if !choice_ids.contains(default_id) {
                return Err("default action must reference a confirm choice".to_string());
            }
        }
        if let Some(input) = self.presentation.input() {
            if input.id.trim().is_empty() || input.max_chars == 0 {
                return Err("confirm input requires an id and positive max_chars".to_string());
            }
            if !choice_ids.contains(input.visible_when_action_id.as_str()) {
                return Err("confirm input action must reference a confirm choice".to_string());
            }
            for extra_id in &input.visible_when_action_ids {
                if !choice_ids.contains(extra_id.as_str()) {
                    return Err("confirm input action must reference a confirm choice".to_string());
                }
            }
        }

        let mut field_ids = std::collections::HashSet::new();
        for field in &self.context {
            if field.id.trim().is_empty()
                || field.label.trim().is_empty()
                || field.value.trim().is_empty()
            {
                return Err("confirm context fields must be complete".to_string());
            }
            if !field_ids.insert(field.id.as_str()) {
                return Err(format!("duplicate confirm context id: {}", field.id));
            }
        }
        Ok(())
    }

    pub fn into_request(
        self,
        id: String,
        created_at_ms: u64,
        expires_at_ms: u64,
    ) -> Result<ConfirmRequest, String> {
        self.validate()?;
        if id.trim().is_empty() {
            return Err("confirm request id must not be empty".to_string());
        }
        if expires_at_ms <= created_at_ms {
            return Err("confirm expiry must be after creation".to_string());
        }
        Ok(ConfirmRequest {
            id,
            title: self.title,
            context: self.context,
            detail: self.detail,
            choices: self.choices,
            presentation: self.presentation,
            dismiss_action_id: self.dismiss_action_id,
            created_at_ms,
            expires_at_ms,
        })
    }
}

impl ConfirmRequest {
    pub fn choice_form_view(&self) -> ChoiceFormView {
        let default_index = self
            .presentation
            .default_action_id()
            .and_then(|id| self.choices.iter().position(|c| c.id == id));
        let input = self.presentation.input().and_then(|input| {
            self.choices
                .iter()
                .position(|c| c.id == input.visible_when_action_id)
                .map(|visible_when_index| {
                    let visibility = if input.always_visible {
                        ChoiceFormInputVisibility::Always
                    } else if input.visible_when_action_ids.is_empty() {
                        ChoiceFormInputVisibility::WhenIndex(visible_when_index)
                    } else {
                        let mut indices = vec![visible_when_index];
                        for extra_id in &input.visible_when_action_ids {
                            if let Some(idx) = self.choices.iter().position(|c| c.id == *extra_id) {
                                if !indices.contains(&idx) {
                                    indices.push(idx);
                                }
                            }
                        }
                        if indices.len() == 1 {
                            ChoiceFormInputVisibility::WhenIndex(visible_when_index)
                        } else {
                            ChoiceFormInputVisibility::WhenIndices(indices)
                        }
                    };
                    ChoiceFormInput {
                        id: input.id.clone(),
                        visibility,
                        label: input.label.clone(),
                        placeholder: input.placeholder.clone(),
                        max_chars: input.max_chars,
                    }
                })
        });
        ChoiceFormView {
            options: self
                .choices
                .iter()
                .enumerate()
                .map(|(wire_index, choice)| ChoiceFormOption {
                    wire_index,
                    label: choice.label.clone(),
                    description: choice.description.clone(),
                    role: choice.role,
                    recommended: false,
                })
                .collect(),
            single: true,
            submit_label: self.presentation.submit_label().to_string(),
            default_index,
            input,
        }
    }

    /// Resolve a channel wire index into a stable action id and enforce conditional input rules.
    pub fn resolve_submission(
        &self,
        choice_index: usize,
        comment: Option<String>,
        source_channel_id: impl Into<String>,
    ) -> Result<ConfirmResult, String> {
        let choice = self
            .choices
            .get(choice_index)
            .ok_or_else(|| "confirm choice index out of range".to_string())?;
        let comment = match self.presentation.input() {
            Some(input) if input.is_visible_for(&choice.id) => {
                let value = comment.unwrap_or_default().trim().to_string();
                let prefix_chars = input
                    .prefix_chars_by_action_id
                    .get(&choice.id)
                    .copied()
                    .unwrap_or(0);
                let combined_chars = prefix_chars.saturating_add(if value.is_empty() {
                    0
                } else {
                    2usize.saturating_add(value.chars().count())
                });
                if combined_chars > input.max_chars {
                    return Err(format!(
                        "confirm input exceeds {} characters",
                        input.max_chars
                    ));
                }
                if input.requires_value()
                    && input.visible_when_action_id == choice.id
                    && value.is_empty()
                {
                    return Err("confirm input is required".to_string());
                }
                (!value.is_empty()).then_some(value)
            }
            _ => None,
        };
        let source_channel_id = source_channel_id.into();
        if source_channel_id.trim().is_empty() {
            return Err("confirm result requires a source channel".to_string());
        }
        Ok(ConfirmResult {
            action_id: choice.id.clone(),
            comment,
            source_channel_id,
        })
    }

    pub fn dismiss_index(&self) -> usize {
        self.choices
            .iter()
            .position(|choice| choice.id == self.dismiss_action_id)
            .expect("validated confirm request must contain dismiss action")
    }

    pub fn input_max_chars_for_choice(&self, choice_index: usize) -> Option<usize> {
        let choice = self.choices.get(choice_index)?;
        self.presentation
            .input()
            .map(|input| input.max_value_chars_for(&choice.id))
    }
}

impl ChannelResult {
    pub fn cancel(source_channel_id: impl Into<String>) -> Self {
        Self {
            action: ChannelAction::Cancel,
            answers: Vec::new(),
            source_channel_id: source_channel_id.into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;

    #[test]
    fn async_ask_uses_the_popup_wire_key_only_when_true() {
        let mut ask = AskRequest::new(MessagePrompt::default(), Vec::new(), false);
        let ordinary = serde_json::to_value(&ask).unwrap();
        assert!(ordinary.get("async").is_none());
        assert!(
            !serde_json::from_value::<AskRequest>(ordinary)
                .unwrap()
                .r#async
        );
        ask.r#async = true;
        let note = serde_json::to_value(&ask).unwrap();
        assert_eq!(note["async"], true);
        assert!(serde_json::from_value::<AskRequest>(note).unwrap().r#async);
    }

    #[test]
    fn away_report_uses_the_wire_key_only_when_true() {
        let mut ask = AskRequest::new(MessagePrompt::default(), Vec::new(), false);
        let ordinary = serde_json::to_value(&ask).unwrap();
        assert!(ordinary.get("awayReport").is_none());
        assert!(
            !serde_json::from_value::<AskRequest>(ordinary)
                .unwrap()
                .away_report
        );
        ask.away_report = true;
        let report = serde_json::to_value(&ask).unwrap();
        assert_eq!(report["awayReport"], true);
        assert!(
            serde_json::from_value::<AskRequest>(report)
                .unwrap()
                .away_report
        );
    }

    #[test]
    fn result_with_no_interjections_keeps_its_legacy_bytes() {
        let legacy = r#"{"action":"cancel","answers":[],"sourceChannelId":"popup"}"#;
        let result: ChannelResult = serde_json::from_str(legacy).unwrap();
        assert!(result.interjections.is_empty());
        assert_eq!(serde_json::to_string(&result).unwrap(), legacy);
    }

    #[test]
    fn quick_reply_is_sent_only_when_off_and_defaults_to_on() {
        let mut request = AskRequest::new(MessagePrompt::default(), Vec::new(), false);
        let value = serde_json::to_value(&request).unwrap();
        assert!(value.get("quickReply").is_none());

        request.quick_reply = false;
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["quickReply"], false);
        let back: AskRequest = serde_json::from_value(value).unwrap();
        assert!(!back.quick_reply);

        // A sender that predates the field keeps the menu.
        let mut legacy =
            serde_json::to_value(AskRequest::new(MessagePrompt::default(), Vec::new(), false))
                .unwrap();
        legacy.as_object_mut().unwrap().remove("quickReply");
        let parsed: AskRequest = serde_json::from_value(legacy).unwrap();
        assert!(parsed.quick_reply);
    }

    #[test]
    fn annotatable_is_sent_only_when_true_and_defaults_to_false() {
        let mut request = AskRequest::new(MessagePrompt::default(), Vec::new(), false);
        let value = serde_json::to_value(&request).unwrap();
        assert!(value.get("annotatable").is_none());

        request.annotatable = true;
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["annotatable"], true);
        let back: AskRequest = serde_json::from_value(value).unwrap();
        assert!(back.annotatable);

        // A sender that predates the field never offers notes.
        let mut legacy =
            serde_json::to_value(AskRequest::new(MessagePrompt::default(), Vec::new(), false))
                .unwrap();
        legacy.as_object_mut().unwrap().remove("annotatable");
        let parsed: AskRequest = serde_json::from_value(legacy).unwrap();
        assert!(!parsed.annotatable);
    }

    #[test]
    fn setup_probe_is_sent_only_when_true_and_defaults_to_false() {
        let mut request = AskRequest::new(MessagePrompt::default(), Vec::new(), false);
        let value = serde_json::to_value(&request).unwrap();
        assert!(value.get("setupProbe").is_none());

        request.setup_probe = true;
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["setupProbe"], true);
        let back: AskRequest = serde_json::from_value(value).unwrap();
        assert!(back.setup_probe);

        // A sender that predates the field is an ordinary question.
        let mut legacy =
            serde_json::to_value(AskRequest::new(MessagePrompt::default(), Vec::new(), false))
                .unwrap();
        legacy.as_object_mut().unwrap().remove("setupProbe");
        let parsed: AskRequest = serde_json::from_value(legacy).unwrap();
        assert!(!parsed.setup_probe);
    }

    #[test]
    fn channel_result_annotations_are_optional_on_the_wire() {
        let legacy = r#"{"action":"send","answers":[],"sourceChannelId":"popup"}"#;
        let parsed: ChannelResult = serde_json::from_str(legacy).unwrap();
        assert!(parsed.annotations.is_empty());

        let none = ChannelResult::cancel("popup");
        assert!(serde_json::to_value(&none)
            .unwrap()
            .get("annotations")
            .is_none());

        let mut some = ChannelResult::cancel("popup");
        some.action = ChannelAction::Send;
        some.annotations = vec![crate::annotations::UserAnnotation {
            quote: "passage".into(),
            note: "why?".into(),
        }];
        let value = serde_json::to_value(&some).unwrap();
        assert_eq!(
            value["annotations"],
            serde_json::json!([{"quote": "passage", "note": "why?"}])
        );
        let back: ChannelResult = serde_json::from_value(value).unwrap();
        assert_eq!(back.annotations, some.annotations);
    }

    #[test]
    fn escalation_reason_round_trips_and_is_omitted_when_absent() {
        let mut request = AskRequest::new(MessagePrompt::default(), Vec::new(), false);
        assert!(serde_json::to_value(&request)
            .unwrap()
            .get("escalated")
            .is_none());
        for (reason, wire) in [
            (EscalationReason::Asked, "asked"),
            (EscalationReason::Repeated, "repeated"),
            (EscalationReason::Requested, "requested"),
        ] {
            request.escalated = Some(reason);
            let value = serde_json::to_value(&request).unwrap();
            assert_eq!(value["escalated"], wire);
            let back: AskRequest = serde_json::from_value(value).unwrap();
            assert_eq!(back.escalated, Some(reason));
        }
    }

    #[test]
    fn resolve_source_prefers_custom_over_agent() {
        assert_eq!(
            resolve_source(Some("MyAgent"), Some(AgentKind::Cursor)),
            "MyAgent"
        );
    }

    #[test]
    fn resolve_source_falls_back_to_agent_label() {
        assert_eq!(resolve_source(None, Some(AgentKind::Cursor)), "Cursor");
        assert_eq!(resolve_source(None, Some(AgentKind::Codex)), "Codex");
        assert_eq!(resolve_source(None, Some(AgentKind::Claude)), "Claude Code");
    }

    #[test]
    fn resolve_source_defaults_to_the_loop() {
        assert_eq!(resolve_source(None, None), DEFAULT_SOURCE_NAME);
        // 空自定义名视同未设置，回退 Agent / 默认。
        assert_eq!(resolve_source(Some(""), Some(AgentKind::Cursor)), "Cursor");
    }

    #[test]
    fn option_item_deserializes_legacy_string() {
        let o: OptionItem = serde_json::from_str("\"继续\"").unwrap();
        assert_eq!(o, OptionItem::new("继续", false));
    }

    #[test]
    fn option_item_deserializes_object_with_default_recommended() {
        let o: OptionItem = serde_json::from_str(r#"{"text":"A"}"#).unwrap();
        assert_eq!(o, OptionItem::new("A", false));
        let o: OptionItem = serde_json::from_str(r#"{"text":"A","recommended":true}"#).unwrap();
        assert_eq!(o, OptionItem::new("A", true));
    }

    #[test]
    fn option_item_serializes_as_object() {
        let s = serde_json::to_string(&OptionItem::new("A", true)).unwrap();
        assert_eq!(s, r#"{"text":"A","recommended":true}"#);
    }

    #[test]
    fn question_deserializes_mixed_legacy_and_object_options() {
        // 旧字符串数组、对象数组与混合数组均可读出。
        let q: Question = serde_json::from_str(
            r#"{"message":"Q","predefinedOptions":["A",{"text":"B","recommended":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            q.predefined_options,
            vec![OptionItem::new("A", false), OptionItem::new("B", true)]
        );
    }

    fn confirm_spec() -> ConfirmSpec {
        ConfirmSpec {
            title: "Permission request".into(),
            context: vec![ConfirmField {
                id: "agent".into(),
                label: "Agent".into(),
                value: "Claude Code".into(),
                kind: ConfirmFieldKind::Text,
            }],
            detail: ConfirmDetail {
                summary: "Run a command".into(),
                body_md: "```sh\ngit status\n```".into(),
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
                    id: "deny".into(),
                    label: "Deny".into(),
                    description: String::new(),
                    role: crate::confirm::ActionRole::Destructive,
                    variant: None,
                },
            ],
            presentation: ConfirmPresentation::SingleSelectSubmit {
                input: Some(ConfirmInput {
                    id: "reason".into(),
                    visible_when_action_id: "deny".into(),
                    visible_when_action_ids: Vec::new(),
                    always_visible: false,
                    required: false,
                    prefix_chars_by_action_id: Default::default(),
                    label: "Reason".into(),
                    placeholder: String::new(),
                    max_chars: 1000,
                }),
                submit_label: "Submit".into(),
                default_action_id: None,
            },
            dismiss_action_id: "deny".into(),
        }
    }

    #[test]
    fn confirm_spec_validates_stable_ids() {
        assert!(confirm_spec().validate().is_ok());

        let mut duplicate = confirm_spec();
        duplicate.choices[1].id = "approve_once".into();
        assert!(duplicate.validate().unwrap_err().contains("duplicate"));

        let mut bad_input = confirm_spec();
        match &mut bad_input.presentation {
            ConfirmPresentation::SingleSelectSubmit { input, .. } => {
                input.as_mut().unwrap().visible_when_action_id = "missing".into();
            }
        }
        assert!(bad_input.validate().unwrap_err().contains("input action"));
    }

    #[test]
    fn daemon_owned_confirm_fields_are_added_after_validation() {
        let request = confirm_spec()
            .into_request("req-1".into(), 1_000, 2_000)
            .unwrap();
        assert_eq!(request.id, "req-1");
        assert_eq!(request.created_at_ms, 1_000);
        assert_eq!(request.expires_at_ms, 2_000);
        assert_eq!(request.dismiss_index(), 1);
        assert_eq!(request.choice_form_view().default_index, None);
        assert_eq!(
            request.choice_form_view().input.unwrap().visibility,
            ChoiceFormInputVisibility::WhenIndex(1)
        );
    }

    #[test]
    fn ask_adapts_to_choice_form_without_changing_public_models() {
        let mut request = AskRequest::new(
            MessagePrompt::default(),
            vec![Question::new(
                "Pick one".into(),
                vec![OptionItem::new("A", true), OptionItem::new("B", false)],
            )],
            false,
        );
        request.single = true;
        let forms = ChoiceFormView::from_ask(&request, "Submit");
        assert_eq!(forms.len(), 1);
        assert!(forms[0].single);
        assert!(forms[0].options[0].recommended);
        assert_eq!(
            forms[0].input.as_ref().unwrap().visibility,
            ChoiceFormInputVisibility::Always
        );
        assert_eq!(forms[0].options[1].wire_index, 1);
    }

    #[test]
    fn confirm_submission_maps_wire_index_and_limits_comment() {
        let request = confirm_spec()
            .into_request("req-1".into(), 1_000, 2_000)
            .unwrap();

        let approve = request
            .resolve_submission(0, Some("must be discarded".into()), "popup")
            .unwrap();
        assert_eq!(approve.action_id, "approve_once");
        assert_eq!(approve.comment, None);

        let deny = request
            .resolve_submission(1, Some("  unsafe  ".into()), "feishu")
            .unwrap();
        assert_eq!(deny.action_id, "deny");
        assert_eq!(deny.comment.as_deref(), Some("unsafe"));

        assert!(request
            .resolve_submission(2, None, "popup")
            .unwrap_err()
            .contains("out of range"));
        assert!(request
            .resolve_submission(1, Some("x".repeat(1001)), "popup")
            .unwrap_err()
            .contains("exceeds"));
    }

    #[test]
    fn long_task_input_is_required() {
        let mut spec = confirm_spec();
        match &mut spec.presentation {
            ConfirmPresentation::SingleSelectSubmit {
                input,
                default_action_id,
                ..
            } => {
                let input = input.as_mut().unwrap();
                input.visible_when_action_id = "approve_once".into();
                input.max_chars = 3000;
                input.required = true;
                *default_action_id = Some("approve_once".into());
            }
        }
        let request = spec.into_request("task-1".into(), 1, 2).unwrap();
        assert!(request
            .resolve_submission(0, None, "slack")
            .unwrap_err()
            .contains("required"));
        assert_eq!(
            request
                .resolve_submission(0, Some("Do work".into()), "slack")
                .unwrap()
                .comment
                .as_deref(),
            Some("Do work")
        );
    }

    #[test]
    fn always_visible_input_is_only_required_for_its_manual_action() {
        let mut spec = confirm_spec();
        spec.choices.insert(
            1,
            ConfirmChoice {
                id: "todo:1".into(),
                label: "Project TODO".into(),
                description: String::new(),
                role: crate::confirm::ActionRole::Default,
                variant: None,
            },
        );
        match &mut spec.presentation {
            ConfirmPresentation::SingleSelectSubmit {
                input,
                default_action_id,
                ..
            } => {
                let input = input.as_mut().unwrap();
                input.visible_when_action_id = "approve_once".into();
                input.always_visible = true;
                input.required = true;
                input.max_chars = 3000;
                input
                    .prefix_chars_by_action_id
                    .insert("todo:1".into(), 2980);
                *default_action_id = Some("approve_once".into());
            }
        }
        let request = spec.into_request("task-2".into(), 1, 2).unwrap();
        assert_eq!(
            request.choice_form_view().input.unwrap().visibility,
            ChoiceFormInputVisibility::Always
        );
        assert!(request.resolve_submission(0, None, "slack").is_err());
        let todo = request
            .resolve_submission(1, Some("  extra context  ".into()), "slack")
            .unwrap();
        assert_eq!(todo.action_id, "todo:1");
        assert_eq!(todo.comment.as_deref(), Some("extra context"));
        assert!(request.resolve_submission(1, None, "slack").is_ok());
        assert_eq!(request.input_max_chars_for_choice(1), Some(18));
        assert!(request
            .resolve_submission(1, Some("x".repeat(19)), "slack")
            .is_err());
    }

    #[test]
    fn confirm_wire_roundtrip_uses_camel_case() {
        let request = confirm_spec()
            .into_request("req-1".into(), 1_000, 2_000)
            .unwrap();
        let json = serde_json::to_string(&request).unwrap();
        assert!(json.contains(r#""createdAtMs":1000"#));
        assert!(json.contains(r#""visibleWhenActionId":"deny""#));
        assert!(json.contains(r#""type":"singleSelectSubmit""#));
        let back: ConfirmRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, request);
    }

    #[test]
    fn legacy_long_confirm_input_remains_required() {
        let input: ConfirmInput = serde_json::from_str(
            r#"{"id":"task","visibleWhenActionId":"start","label":"Task","maxChars":3000}"#,
        )
        .unwrap();
        assert!(!input.always_visible);
        assert!(!input.required);
        assert!(input.requires_value());
    }

    #[test]
    fn confirm_input_supports_multiple_visible_action_ids() {
        let mut spec = confirm_spec();
        spec.choices.push(ConfirmChoice {
            id: "deny_pair".into(),
            label: "Always deny".into(),
            description: String::new(),
            role: crate::confirm::ActionRole::Destructive,
            variant: None,
        });
        match &mut spec.presentation {
            ConfirmPresentation::SingleSelectSubmit { input, .. } => {
                input.as_mut().unwrap().visible_when_action_ids = vec!["deny_pair".into()];
            }
        }
        let req = spec.into_request("req-multi".into(), 1, 2).unwrap();
        assert_eq!(
            req.choice_form_view().input.unwrap().visibility,
            ChoiceFormInputVisibility::WhenIndices(vec![1, 2])
        );
        // Comment is accepted on both deny (1) and deny_pair (2), ignored on allow (0).
        assert_eq!(
            req.resolve_submission(0, Some("ignored".into()), "popup")
                .unwrap()
                .comment,
            None
        );
        assert_eq!(
            req.resolve_submission(1, Some("  not needed  ".into()), "popup")
                .unwrap()
                .comment
                .as_deref(),
            Some("not needed")
        );
        assert_eq!(
            req.resolve_submission(2, Some("always handle locally".into()), "popup")
                .unwrap()
                .comment
                .as_deref(),
            Some("always handle locally")
        );

        let mut invalid = confirm_spec();
        match &mut invalid.presentation {
            ConfirmPresentation::SingleSelectSubmit { input, .. } => {
                input.as_mut().unwrap().visible_when_action_ids = vec!["missing".into()];
            }
        }
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn question_omitted_todos_omits_zero_and_defaults_on_legacy_json() {
        let plain = Question::new("What next?".into(), vec![]);
        let plain_json = serde_json::to_string(&plain).unwrap();
        assert!(!plain_json.contains("omittedTodos"), "{plain_json}");

        let parsed: Question =
            serde_json::from_str(r#"{"message":"What next?","predefinedOptions":[]}"#).unwrap();
        assert_eq!(parsed.omitted_todos, 0);

        let truncated = plain.with_omitted_todos(5);
        let truncated_json = serde_json::to_string(&truncated).unwrap();
        assert!(
            truncated_json.contains(r#""omittedTodos":5"#),
            "{truncated_json}"
        );
        let back: Question = serde_json::from_str(&truncated_json).unwrap();
        assert_eq!(back.omitted_todos, 5);
    }

    #[test]
    fn a_thread_question_card_says_so_and_an_ordinary_question_does_not() {
        let mut request = AskRequest::new(MessagePrompt::default(), vec![], false);
        let plain = serde_json::to_value(&request).unwrap();
        assert!(plain.get("todoQuestion").is_none(), "{plain}");

        request.todo_question = Some(TodoQuestionRef {
            todo_id: "todo-1".into(),
            item_id: "item-1".into(),
        });
        let card = serde_json::to_value(&request).unwrap();
        assert_eq!(card["todoQuestion"]["todoId"], "todo-1");
        assert_eq!(card["todoQuestion"]["itemId"], "item-1");
        let back: AskRequest = serde_json::from_value(card).unwrap();
        assert_eq!(back.todo_question, request.todo_question);

        // A request from a peer that predates the field is an ordinary question.
        let old: AskRequest = serde_json::from_value(plain).unwrap();
        assert!(old.todo_question.is_none());
    }

    #[test]
    fn note_id_derivation_and_normalization_enforce_canonical_format() {
        assert_eq!(
            note_id_from_submission("8632F77C-47f7-42aa-b264-abc0e868bc83"),
            "note-8632f77c"
        );
        // Deterministic SHA-256 fallback for synthetic non-UUID IDs.
        let fallback = note_id_from_submission("synthetic-id");
        assert_eq!(fallback, note_id_from_submission("synthetic-id"));
        assert_eq!(normalize_note_id(&fallback), Some(fallback));

        assert_eq!(
            normalize_note_id("  NOTE-8632F77C "),
            Some("note-8632f77c".into())
        );
        assert_eq!(normalize_note_id("note-1234567"), None);
        assert_eq!(normalize_note_id("note-123456789"), None);
        assert_eq!(normalize_note_id("note-1234567g"), None);
        assert_eq!(normalize_note_id("8632f77c"), None);

        let mut request = AskRequest::new(MessagePrompt::default(), vec![], false);
        assert!(serde_json::to_value(&request)
            .unwrap()
            .get("noteId")
            .is_none());
        request.note_id = Some("note-8632f77c".into());
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire["noteId"], "note-8632f77c");
        let back: AskRequest = serde_json::from_value(wire).unwrap();
        assert_eq!(back.note_id.as_deref(), Some("note-8632f77c"));

        let interjection = Interjection {
            note_id: Some("note-8632f77c".into()),
            message: "reply".into(),
            ..Default::default()
        };
        let wire = serde_json::to_value(&interjection).unwrap();
        assert_eq!(wire["note_id"], "note-8632f77c");
        let old: Interjection = serde_json::from_value(serde_json::json!({
            "in_reply_to": "legacy excerpt",
            "message": "reply",
            "annotations": [],
            "attachments": []
        }))
        .unwrap();
        assert_eq!(old.note_id, None);
        assert_eq!(old.in_reply_to.as_deref(), Some("legacy excerpt"));
    }
}
