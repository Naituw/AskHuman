//! 进程间通信（IPC）：CLI / GUI Helper ↔ 常驻 Daemon。
//!
//! 传输：NDJSON（一行一个 JSON 消息）over Unix domain socket（mac/Linux）/ Windows named pipe。
//! 本文件定义协议消息类型；编解码见 `codec`，传输（socket 路径/连接/监听）见 `transport`。
//!
//! Phase 0 仅含握手与 daemon 控制（status/stop）；任务提交（submit/show/...）在后续 Phase 引入。

pub mod codec;
pub mod transport;

pub use codec::{error_summary, read_msg, write_msg, MessageReader};

use crate::daemon::lifecycle::Fingerprint;
use crate::models::{
    ChannelAction, ConfirmFallbackReason, ConfirmResult, ConfirmSpec, FileAttachment,
    InteractionRequest, MessagePrompt, OutputFormat, Question, QuestionAnswer,
};
use serde::{Deserialize, Serialize};

/// IPC 协议版本：不兼容变更时 +1，握手不一致即触发换新。
///
/// 改本文件的消息类型前先读 `docs/overview.md` 的「IPC 协议号」：什么改动要 +1、什么不要，
/// 以及 +1 时要同步更新的文档。
mod multiplex;
pub use multiplex::*;

pub const PROTOCOL_VERSION: u32 = 7;

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// CLI/GUI 连接时的握手信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientHello {
    pub protocol_version: u32,
    pub client_version: String,
    pub binary_path: String,
    pub fingerprint: Fingerprint,
    pub pid: u32,
}

/// 握手结果状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelloStatus {
    /// 正常，可继续。
    Ok,
    /// Daemon 已过时（二进制指纹/协议变化），将自行退出；客户端应等其下线后用新二进制拉起。
    Restarting,
    /// Daemon 正在排空（graceful drain）：在途请求完结后退出；排空期拒绝新提问。
    /// 客户端应等其下线后用新二进制拉起再提交。
    Draining,
}

/// 对 `ClientHello` 的回应。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloAck {
    pub protocol_version: u32,
    pub daemon_version: String,
    pub status: HelloStatus,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub agent_lifecycle_version: u32,
    /// The daemon accepts collaboration and Desktop session close requests.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_collab_close: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `daemon status` 返回的运行信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusInfo {
    /// Private fixture identity, absent on ordinary and older peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_fixture: Option<crate::development::routing::Fixture>,
    /// Stable request-recovery bootstrap. Clients inspect Status before sending Recover.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub recovery_version: u32,
    /// A verification client must reject a peer that would ignore its isolation metadata.
    #[serde(default)]
    pub development_verification_version: u32,
    /// Deliverable remote surfaces, bypassing the daily active-slot selection.
    #[serde(default)]
    pub development_remote_outlets: Vec<String>,
    pub pid: u32,
    pub version: String,
    pub protocol_version: u32,
    pub uptime_secs: u64,
    pub socket: String,
    pub active_requests: usize,
    /// 当前常热的 IM 长连接（"dingtalk" / "feishu" / "telegram" / "slack"），按已建连且存活计入。
    #[serde(default)]
    pub im_connections: Vec<String>,
    /// 是否处于排空状态（旧 Daemon 回包缺字段 → false）。
    #[serde(default)]
    pub draining: bool,
    /// 各渠道最近一次未恢复的故障（R7 渠道故障可见化；旧 Daemon 回包缺字段 → 空）。
    #[serde(default)]
    pub channel_issues: Vec<ChannelIssueInfo>,
    /// Executable this daemon runs, captured at startup (older daemons omit it → empty).
    #[serde(default)]
    pub exe_path: String,
    /// Content fingerprint of that executable at startup (older daemons omit it → `None`).
    #[serde(default)]
    pub fingerprint: Option<Fingerprint>,
    /// Set while the daemon refuses to give way to clients running a different binary
    /// (`docs/specs/daemon-graceful-drain.md` §6; older daemons omit it → `None`).
    #[serde(default)]
    pub binary_conflict: Option<BinaryConflictInfo>,
    /// True when the active Popup Host was kept across a live update (older binary).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub popup_host_adopted: bool,
    /// True when the active Popup Host supports lossless draft-preserving reload.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub popup_host_reloadable: bool,
    /// Unique identifier generated once per running daemon process image (omitted by older daemons).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

/// Two differently built AskHuman binaries keep replacing each other's daemon, so the daemon now
/// serves both instead. Shown by `daemon status` and `doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryConflictInfo {
    /// Unix milliseconds: when the hold began and when a differing client was last served.
    pub since_ms: u64,
    pub last_ms: u64,
    /// Hellos from differing clients answered since the hold began.
    pub shared: u64,
    /// The latest differing client, as its handshake described it.
    pub client_version: String,
    pub client_protocol_version: u32,
    pub client_path: String,
    pub client_pid: u32,
}

impl BinaryConflictInfo {
    /// "v0.14.5 (pid 4242) /old/AskHuman": the client a human has to go and find.
    pub fn client_summary(&self) -> String {
        format!(
            "v{} (pid {}) {}",
            self.client_version, self.client_pid, self.client_path
        )
    }
}

/// 一条渠道故障摘要（R7）：渠道 id + 错误文案 + 首次出现时间。该渠道下一次成功操作即从
/// daemon 的健康表清除，故出现在快照里即表示「仍未恢复」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelIssueInfo {
    /// 渠道 id："telegram" / "dingding" / "feishu" / "slack"。
    pub channel: String,
    /// 错误文案（源语言英文，与 daemon.log 一致）。
    pub message: String,
    /// 首次出现的 Unix 毫秒时间戳。
    pub at_ms: u64,
}

/// CLI 提交的一次提问任务（A11：`-f` 已在 CLI 解析为绝对路径；硬性上送 source name 与解析好的 lang；
/// `request_id` 由 Daemon 分配，故此处不含 id）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRequest {
    /// Actual invocation directory, distinct from the session's stable project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_cwd: Option<String>,
    /// Native request identity prevents replaying a previous, equal-looking question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_request_id: Option<String>,
    /// 共享 Message：描述文本与展示附件（绝对路径）。
    pub message: MessagePrompt,
    /// 问题列表（CLI 已归一化，恒 ≥1）。
    pub questions: Vec<Question>,
    /// 是否按 Markdown 渲染（全局）。
    pub is_markdown: bool,
    /// Per-request caller source (custom environment name, detected Agent label, or `the Loop`).
    pub source: String,
    /// CLI 解析好的界面语言（"en" / "zh"），使 `auto` 跟随调用方而非 Daemon。
    pub lang: String,
    /// 当前项目 key（CLI 计算：向上找 .git 根、回退 cwd），用于回复历史归类。
    /// 旧 CLI 不带此字段 → 默认空串（归入「未知项目」）。
    #[serde(default)]
    pub project: String,
    /// 严格选择：禁用自由文本 / 回复附件，只能勾选预设项（全局）。
    #[serde(default)]
    pub select_only: bool,
    /// 单选：每题恰好一个选择（默认多选，全局）。
    #[serde(default)]
    pub single: bool,
    /// 结果输出格式（全局）。
    #[serde(default)]
    pub output_format: OutputFormat,
    /// Whether to record this request in ordinary reply history.
    /// Missing fields from older clients default to true for compatibility.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub record_history: bool,
    /// Stop confirmation identity is independent of reply-history recording.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop_confirmation: bool,
    /// Whether this Stop hook understands structured `{"action":"interject"}` continuations.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop_interject: bool,
    /// 调用方 Agent 家族（"claude"/"codex"/"cursor"）——CLI 经 env 探测后顺带上送（生命周期追踪，spec D21）。
    /// 旧 CLI 不带 → None；daemon 据此刷新对应 session 的「最近活动 + TTL」，仅刷新已追踪 session。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// 调用方 Agent 会话 ID（从 env 取，见 spec D21）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    /// Conversation id an Antigravity process claims through its environment. It is only a
    /// candidate: an inherited environment can name any conversation, so the daemon adopts it as
    /// `agent_session_id` only when a lifecycle hook has already registered that conversation as
    /// live. An older daemon ignores the field and keeps binding by family alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_candidate: Option<String>,
    /// AskHuman MCP server 进程级随机实例 ID。仅作为拿不到真实 Agent session 时的弱隔离键；
    /// 普通 CLI 与旧 MCP server 不带 → None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_instance_id: Option<String>,
    /// 调用方 Agent 进程 pid（可空）。方案5(b) 起 CLI 不再同步 walk → 恒 None；改由 daemon accept 后
    /// 从 `caller_pid` 异步 walk 得到，再经 `AgentResolved` 后推弹窗（旧字段保留以兼容旧 CLI）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid: Option<u32>,
    /// 调用方（CLI 自身）进程 pid。方案5(b)：daemon 据此**异步**向上 walk 进程树定位 agent 进程，
    /// 把 ps 游走开销移出 CLI 关键路径（CLI 请求存续期保持连接，进程树仍在）。旧 CLI 不带 → 0（daemon 跳过 walk）。
    #[serde(default)]
    pub caller_pid: u32,
    /// 该 ask 是否经 MCP 模式发起（`AskHuman mcp` spawn 的子进程，由 env `ASKHUMAN_FROM_MCP` 置位）。
    /// 只有每次调用取得可信绑定时才会附带 `agent_session_id`；daemon 仍对 MCP 请求只刷新
    /// 已追踪 session、不因一次工具调用新建 lifecycle session。
    /// 旧 CLI 不带 → 默认 false（行为不变）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_mcp: bool,
    /// 性能埋点关联 id（`ASKHUMAN_PERF` 开启时 CLI 生成；空=不埋点）。daemon/helper/前端共用此 id
    /// 把同一次调用的各阶段时间线串起来。旧 CLI 不带 → 空串（埋点关闭）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub perf_id: String,
    /// 性能测试专用：弹窗画完首帧后自动取消（仅 harness 用，避免人工点按）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub perf_autodismiss: bool,
    /// whats-next 提问（spec todo-whats-next D2）：daemon 侧透传到 `AskRequest.whats_next`，
    /// 结果渲染为一段纯文本。旧 CLI 不带 → false（普通提问，行为不变）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whats_next: bool,
    /// Optional handoff payload enabling "Approve & Hand Off" on a `whats_next` request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whats_next_handoff: Option<crate::models::WhatsNextHandoff>,
    /// Caller's `REX_BLOCK` captured by the CLI for same-tab handoff placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rex_block: Option<String>,
    /// Caller's `REX_SERVER` captured by the CLI for same-tab handoff placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rex_server: Option<String>,
    /// A note: the daemon keeps it and releases the caller at once; nobody waits for a reply
    /// (`docs/specs/agent-notes.md`). Older CLIs never send it → false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub r#async: bool,
    /// Canonical short note ID (`note-<8hex>`) assigned on note acceptance and persisted on the
    /// daemon-owned card so replies reference the ID without quoting the note body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    /// The Claude AskUserQuestion hook receives a picker decision.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask_user_question: bool,
    /// Legacy request to escalate without a reason. The daemon returns migration guidance.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub escalate: bool,
    /// The Agent's reason for escalation. New callers leave the legacy flag false so an older
    /// daemon cannot mistake an unchecked reason for its unconditional escalation flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalation_reason: Option<String>,
}

impl TaskRequest {
    pub fn popup_kind(&self) -> PopupRequestKind {
        // Older Stop-hook clients identify their requests only by disabling history.
        if self.stop_confirmation || (!self.record_history && self.message.development.is_none()) {
            PopupRequestKind::Stop
        } else {
            PopupRequestKind::Ask
        }
    }
}

/// Hidden PermissionRequest hook → daemon confirmation task. The daemon owns request ids and
/// deadlines, so this wire payload carries only the validated semantic spec and caller context.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmTask {
    /// Explicit development delivery, absent for ordinary permission requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<Box<crate::development::verification::VerificationInfo>>,
    /// Actual invocation directory, distinct from the session's stable project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_cwd: Option<String>,
    pub spec: ConfirmSpec,
    /// Structured native edit intent used only by the local permission popup. It is forwarded in
    /// `ShowPayload`, never copied into the daemon-owned `ConfirmRequest` used by IM/history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popup_edit: Option<Box<crate::permission_diff::PermissionEditIntent>>,
    /// Caller source label used by popup/IM headers.
    pub source: String,
    /// Resolved UI language ("en" / "zh").
    pub lang: String,
    /// Workspace path/key shown to the human and used for agent association.
    pub project: String,
    /// Permission hooks are supported for claude/codex only.
    pub agent_kind: String,
    /// Native agent session id from the hook input.
    pub agent_session_id: String,
    /// Hook process pid; daemon may asynchronously resolve the owning agent process.
    #[serde(default)]
    pub caller_pid: u32,
    /// Codex permission memory metadata (spec codex-permission-remember): auto-allow query and
    /// per-action save operations. The daemon owns matching and persistence (D26).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<crate::permission_rules::PermissionMemory>,
}

/// 权限授权管理面板操作（设置进程 → Daemon，spec codex-permission-remember §6.3）。
/// Daemon 是 rule store 的唯一写入方：面板读写都经这里，设置进程不直接碰存储文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PermissionRulesOp {
    /// 对话摘要列表 + 跨会话（D41）授权计数。
    Summaries,
    /// 单个对话的完整规则列表（展开时按需加载）。
    SessionDetail { session_id: String },
    /// 跨会话授权的完整规则列表。
    GlobalDetail,
    /// 重置某对话的全部 AskHuman session rules（不触碰 Codex 原生配置）。
    ResetSession { session_id: String },
    /// 重置全部跨会话授权。
    ResetGlobal,
    /// 只关闭某对话的 YOLO 模式（D53），其余授权保留。
    DisableYolo { session_id: String },
}

/// 管理面板的一条对话分组：store 摘要 + agent registry 的标题/项目名增强（可为空）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionSessionGroup {
    pub summary: crate::permission_rules::SessionRuleSummary,
    /// 对话标题（registry 已解析时给出；空 = 前端回退显示缩短的 session id）。
    #[serde(default)]
    pub title: String,
    /// 项目显示名（registry cwd basename；空 = 未知）。
    #[serde(default)]
    pub project_name: String,
}

/// 管理面板的一条规则展示行（D48：原样键文本，不脱敏）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRuleInfo {
    /// 规则类型标签："fileExact" / "fileProject" / "fileDisk" / "mcpTool" /
    /// "networkHost" / "shellExact" / "shellPrefix"。
    pub kind: String,
    /// 原样键文本（fileDisk 为空串）。
    pub display: String,
    pub created_at_ms: u64,
    pub last_used_at_ms: u64,
    /// 预计清理时间（最后命中 + 30 天滚动窗口，D15）。
    pub expires_at_ms: u64,
}

/// `PermissionRulesOp` 的回帧负载。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PermissionRulesResult {
    Summaries {
        sessions: Vec<PermissionSessionGroup>,
        global_count: usize,
    },
    Rules {
        rules: Vec<PermissionRuleInfo>,
    },
    Reset {
        removed: usize,
    },
}

/// iOS channel operations (settings process / CLI → Daemon). The daemon owns the gateway, its
/// pairings and the broker connection; callers never touch `~/.askhuman/ios` directly.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum IosOp {
    MacInvite,
    MacInviteCancel {
        ticket_id: String,
    },
    MacJoin {
        code: String,
    },
    MacJoinCancel {
        ticket_id: String,
    },
    MacDecision {
        ticket_id: String,
        claim_id: String,
        allow: bool,
    },
    MacSetReceivePaused {
        host_id: String,
        paused: bool,
    },
    MacRename {
        host_id: String,
        alias: String,
    },
    MacSetIcon {
        host_id: String,
        icon: String,
    },
    MacRevoke {
        host_id: String,
    },
    /// Gateway state: broker connection, paired phones, pairing in progress.
    State,
    /// Starts a pairing ticket (replaces one in progress) and returns the pairing code.
    PairStart,
    PairCancel,
    /// The user compared the check codes on the Mac and decided.
    PairDecision {
        ticket_id: String,
        allow: bool,
    },
    Revoke {
        phone_id: String,
    },
    Rename {
        phone_id: String,
        name: String,
    },
    SetPhoneIcon {
        phone_id: String,
        icon: String,
    },
}

impl IosOp {
    pub fn mac_management(&self) -> bool {
        !matches!(
            self,
            Self::State
                | Self::PairStart
                | Self::PairCancel
                | Self::PairDecision { .. }
                | Self::Revoke { .. }
                | Self::Rename { .. }
                | Self::SetPhoneIcon { .. }
        )
    }
}

/// `IosOp` reply.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum IosResult {
    MacInvitation {
        ticket_id: String,
        code: String,
        expires_at_ms: i64,
    },
    MacJoinState {
        join: crate::ios::multiplex::store::JoinRecord,
    },
    /// `None` while the gateway is not running (channel disabled or not configured).
    State {
        state: Option<Box<crate::ios::gateway::GatewayState>>,
    },
    Pairing {
        ticket_id: String,
        code: String,
        expires_at_ms: i64,
    },
    /// The operation was applied (or there was nothing to do).
    Done {
        #[serde(default = "default_true")]
        found: bool,
    },
}

/// 自动识别 userId/open_id 请求（设置进程 → Daemon，Q6）：用表单当前凭据，
/// 等用户私聊机器人发送识别码后返回其 id。Daemon 若已有同 `app_key` 的活动长连接则**观察现有连接**
/// （零冲突），否则自行临时开一条连接完成识别。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectRequest {
    /// 渠道类型："dingtalk" | "feishu" | "slack"。
    pub kind: String,
    /// 钉钉 client_id / 飞书 app_id / Slack App Token（也是「是否复用现有连接」的匹配键）。
    pub app_key: String,
    /// 钉钉 client_secret / 飞书 app_secret / Slack Bot Token。
    pub app_secret: String,
    /// 飞书自定义 base_url（钉钉/Slack 忽略，可传空）。
    pub base_url: String,
    /// 用户需私聊发送的识别码。
    pub code: String,
    /// 设置进程解析好的界面语言（"en" / "zh"），供 Daemon 本地化超时/断连等提示。
    pub lang: String,
}

/// One in-flight request as the menu bar lists it (daemon to host, for the tray's pending submenu): `id` locates
/// the request (a click sends `FocusRequest` back), and `preview` is its preview line
/// (`daemon::request::preview_of`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingRequestInfo {
    pub id: String,
    pub preview: String,
    /// The question reached the user although away mode was on (an Agent escalation), so the
    /// desktop capsule can take the user straight to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub escalated: bool,
    /// Family of the Agent that asked (`claude` / `codex` / …) once it is known. The setup
    /// wizard's "try it in an Agent" check reads it; absent for confirmations, for questions
    /// whose Agent is not resolved yet, and from a daemon that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// The question is an Agent's own (`AskRequest::quick_reply`): not a Stop card, a failure
    /// card, a native Codex question, a development relay or one of the wizard's own checks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_ask: bool,
    /// Origin Mac host id when this pending request is mirrored from a paired Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// Origin Mac display name when mirrored from a paired Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
}

/// Summary of one paired remote Mac peer shown in the tray menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayMacPeerInfo {
    pub host_id: String,
    pub name: String,
    pub online: bool,
    pub receive_paused: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute_all: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away: bool,
    /// Unix milliseconds that Mac's global away switch went on, as last heard (`away` only; absent
    /// from a daemon that predates the field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away_since_ms: Option<u64>,
}

/// 一条活动 agent 的菜单栏摘要（D→宿主，托盘「Agent 状态」子菜单用，spec agent-interject D7）。
/// 仅含活动会话（工作中在前）；ended 不下发。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayAgentInfo {
    pub session_id: String,
    /// `/status` 同源的稳定编号（条目文案 `[n]` 前缀，可直接用于 IM `/msg <n>`）。
    #[serde(default)]
    pub seq: u64,
    /// 家族小写标识（claude/codex/cursor/grok）。
    pub kind: String,
    /// 会话标题（transcript 解析；空=未解析出）。
    #[serde(default)]
    pub title: String,
    /// Direct parent sequence for an AskHuman fork, used to disambiguate inherited titles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_seq: Option<u64>,
    /// 项目显示名（cwd basename；空=未知）。
    #[serde(default)]
    pub project_name: String,
    /// 原始工作目录（插话窗口头部展示透传用）。
    #[serde(default)]
    pub cwd: Option<String>,
    /// working / idle。
    pub state: String,
    /// Whether the unified AgentMessenger can deliver a message right now. `None` from older
    /// daemons falls back to `state == "working"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send: Option<bool>,
    /// 有待送达的插话消息。
    #[serde(default)]
    pub pending_interject: bool,
    /// 「聚焦终端」可用（macOS 有 pid；Windows 有已登记的 launch UUID）。
    #[serde(default)]
    pub focusable: bool,
    #[serde(default)]
    pub forkable: bool,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<String>,
    /// This session's own away-mode setting (`away` / `mute` / `normal`); `None` = it follows the
    /// global switch. Drives the two toggles in the Agent's submenu (special-replies D24).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PopupRequestKind {
    #[default]
    Ask,
    Permission,
    Stop,
}

/// Daemon → GUI Helper 的题目下发（show 是 submit 的子集 + Daemon 分配的 request_id + 上下文）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PopupOrigin>,
    /// Actual invocation directory, distinct from the session's stable project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_cwd: Option<String>,
    pub request_id: String,
    #[serde(default)]
    pub sequence: u64,
    #[serde(default)]
    pub kind: PopupRequestKind,
    /// Complete daemon-owned interaction, discriminated for popup rendering.
    pub interaction: InteractionRequest,
    /// Local-popup-only native edit intent. Snapshot contents are never carried through daemon IPC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popup_edit: Option<Box<crate::permission_diff::PermissionEditIntent>>,
    /// 调用方来源名（弹窗标题「Question from {source}」）。
    pub source: String,
    /// 界面语言（"en" / "zh"）。
    pub lang: String,
    /// 当前项目 key（供历史窗口默认过滤当前项目）。
    #[serde(default)]
    pub project: String,
    /// 发起本次提问的 agent 家族（claude/codex/cursor/grok），探测不到为 None。弹窗据此显示来源 agent badge。
    #[serde(default)]
    pub agent_kind: Option<String>,
    /// Native Agent conversation/session id used by reply-history filtering. Unlike
    /// `agent_console_session_id`, this does not require an active AgentRegistry record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    /// Best-effort task title for the exact native session, filled without delaying the form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_title: Option<String>,
    /// MCP process fallback used by reply-history filtering when no native session is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_instance_id: Option<String>,
    /// 发起本次提问的 agent 进程 pid（进程树 walk 得到），探测不到为 None。弹窗据此判断 / 执行「聚焦终端」。
    #[serde(default)]
    pub agent_pid: Option<u32>,
    /// Agent 状态窗口可寻址的精确会话。仅当调用方的 `(kind, session_id)` 已命中 daemon
    /// `AgentRegistry` 中的活动记录时下发；未追踪或绑定不可信时为 None，弹窗据此隐藏快捷入口。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_console_session_id: Option<String>,
    /// 性能埋点关联 id（方案6 热路径用）：冷 helper 经 env 拿到，热 helper 没有 env，故由 Show 透传，
    /// 领用时写入 perf 运行时上下文，使热进程的 `fe.painted`/`gui.win_show` 与 CLI 的 `cli.start` 同 id 关联。
    #[serde(default)]
    pub perf_id: String,
    /// 性能测试：画完首帧后自动取消弹窗（仅 harness 用）。热 helper 同样经 Show 透传（无 env）。
    #[serde(default)]
    pub perf_autodismiss: bool,
    /// 提问创建时刻（daemon 建请求时的 epoch 毫秒）。弹窗据此显示「几秒/分钟/小时前」的相对时间。
    /// 预热弹窗领用时得到的即为提问真正到达时刻（而非热进程 spawn 时刻）。
    #[serde(default)]
    pub created_at_ms: u64,
    /// Names this ask for the draft kept from an abandoned one (spec `popup-draft-on-cancel` D6):
    /// the asking session plus the coalescing fingerprint. Only an identifier, never content; absent
    /// for confirmations, which have no free input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_key: Option<crate::history::DraftKey>,
}

/// Daemon-authorized first presentation for a popup helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum PopupPresentation {
    /// The current owner may activate the application and take keyboard focus.
    Foreground,
    /// A waiting popup is shown without activation, cascaded behind its predecessor.
    BackgroundCascade {
        cascade_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        behind_window_number: Option<i64>,
    },
}

/// 客户端（CLI / GUI Helper）→ Daemon 的消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientMsg {
    DesktopV7(Box<DesktopOp>),
    PopupHostHelloV7 {
        token: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "effectivePersistent"
        )]
        effective_persistent: Option<bool>,
    },
    DesktopHello {
        protocol_version: u32,
    },
    /// Versioned recovery bootstrap, sent only after Status advertises this capability.
    Recover {
        version: u32,
        operation: serde_json::Value,
    },
    CodexDesktop {
        operation: crate::codex_desktop::Operation,
    },
    CursorDesktop {
        operation: crate::cursor_desktop::Operation,
    },
    /// Settings and the command line manage the sidecars AskHuman keeps for the Antigravity App
    /// (docs/specs/antigravity-deep-integration.md §12.3); the daemon answers with
    /// `ServerMsg::AntigravityDesktop`.
    AntigravityDesktop {
        operation: crate::antigravity_desktop::Operation,
    },
    /// A sidecar process the Antigravity App runs for the daemon: the first frame checks in, and
    /// the connection then carries the results of the commands the daemon sends back. The
    /// connection does not keep the daemon running. It sends no `Hello`, so a sidecar of an
    /// older build never makes the daemon give way.
    AntigravitySidecar {
        frame: crate::antigravity_desktop::Up,
    },
    /// The resident AskHuman child of a DeepSeek Harness host (`AskHuman __dsh-host`): the first
    /// frame checks in, and the connection then carries the daemon's commands and their results
    /// (docs/specs/deepseek-harness-integration.md §6.8). Like a sidecar it sends no `Hello`, so a
    /// bridge of an older build never makes the daemon give way, and the connection does not keep
    /// the daemon running.
    DshHost {
        frame: crate::dsh_host::Up,
    },
    /// The Pi extension bridge checks in without Hello and never keeps the daemon alive.
    PiHost {
        frame: crate::pi_host::Up,
    },
    /// The resident Rex child-session dock pane (`AskHuman __rex-child-dock`) checks in without
    /// Hello and never keeps the daemon alive.
    RexDock {
        frame: crate::integrations::rex_dock::Up,
    },
    /// The New Task window, which is not the process the DeepSeek Harness hosts are connected to,
    /// asks the daemon to create a task on a host or to list what a host offers
    /// (docs/specs/deepseek-harness-integration.md §6.8); answered with `ServerMsg::DshOperation`.
    DshOperation {
        operation: crate::dsh_host::Operation,
    },
    /// Mac 控制台给一个不在工作中的会话发消息（目前只有 Cursor Desktop 聊天）：Daemon 直接送进原聊天，
    /// 并回 `ServerMsg::AgentMessage`。同一 `id` 的重试得到同一个结果。
    AgentMessage {
        message: crate::agents::control::ConsoleMessage,
    },
    /// A window changes the mark or the title of one of the user's sessions
    /// (docs/specs/session-marks.md); answered with `ServerMsg::SessionEdit`.
    SessionEdit {
        op: crate::agents::session_edit::Op,
    },
    /// CLI / 控制连接握手。
    Hello(ClientHello),
    /// `daemon status`。
    Status,
    /// `daemon stop`：默认 graceful（有在途请求时排空后退出）；`force` 立即退出。
    /// 旧 Daemon 解析时忽略多余字段，旧 CLI 不带 `force` → 默认 false，双向兼容。
    Stop {
        #[serde(default)]
        force: bool,
    },
    /// CLI 提交一次提问任务（握手后发送）。
    Submit(TaskRequest),
    /// Hidden PermissionRequest hook submits a structured confirmation.
    /// Boxed: the task (with optional permission memory) dwarfs the other variants.
    SubmitConfirm(Box<ConfirmTask>),
    /// GUI Helper 握手：出示 Daemon 下发的一次性 token。
    GuiHello {
        token: String,
    },
    /// One authenticated connection carries all popup requests for this daemon instance.
    PopupHostHello {
        token: String,
    },
    /// Folded inbox rows from the connected popup. Only sent to a daemon that advertised
    /// support in PopupHostAccepted. Each row ends with the member displayed on its face.
    PopupRows {
        rows: Vec<Vec<String>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        settings_open: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        inbox_pinned: bool,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "effectivePersistent"
        )]
        effective_persistent: Option<bool>,
    },
    /// The host has no visible requests; retirement is authorized against the current ledger.
    PopupHostIdle {
        generation: u64,
    },
    /// 预热 GUI Helper 握手（方案6）：由 daemon 以 `--popup --warm` 拉起的进程在建好隐藏窗 + 挂载前端后
    /// 发送，表示「已就绪、入热池待命」。daemon 据此把该连接登记进热池，来请求时直接发 `Show` 领用，
    /// 无需现 spawn 新进程。无 token（领用时才关联具体请求）。
    GuiWarmReady,
    /// Popup content and its hidden native window are ready; daemon decides how it may appear.
    PopupReady {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_number: Option<i64>,
    },
    /// A visible waiting popup gained native focus through an explicit user action.
    PopupFocused {
        request_id: String,
    },
    /// The native popup window has been destroyed and no longer blocks focus handoff.
    PopupDismissed {
        request_id: String,
    },
    /// 设置进程请求「自动识别 userId/open_id」（Q6）。握手后发送，阻塞等单个结果。
    Detect(DetectRequest),
    /// GUI Helper 回传用户作答（`action` 区分发送/取消）。
    Answer {
        request_id: String,
        action: ChannelAction,
        #[serde(default)]
        answers: Vec<QuestionAnswer>,
        /// A one-shot instruction sent along with the answer (quick-reply menu: away mode, stop
        /// using AskHuman). The daemon applies it only when this answer is the one accepted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        directive: Option<crate::daemon::away::Directive>,
        /// Notes written on passages of the message (spec `message-annotations`); the daemon
        /// cleans them when the answer is accepted. Omitted when empty, so an older peer on the
        /// same protocol number neither sends nor is sent anything new.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        annotations: Vec<crate::annotations::UserAnnotation>,
        /// Notes and visual marks on attachments, linked local files, or reply images (spec
        /// `attachment-annotations`). Omitted when empty so PROTOCOL_VERSION remains compatible.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
        /// The user confirmed starting another Agent turn to deliver a note reply.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        wake: bool,
    },
    /// GUI Helper submits a structured confirmation choice. `choice_index` is mapped through the
    /// daemon-owned request ledger; GUI-provided action ids are never accepted.
    ConfirmAnswer {
        request_id: String,
        choice_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
    },
    /// GUI reports readiness only after the confirmation view has completed its first paint.
    ConfirmReady {
        request_id: String,
    },
    /// Agent 生命周期事件上报（`AskHuman __agent-hook <agent> <event>` → daemon，spec D20）。
    /// 即发即走、不等回包；daemon 据此更新注册表。
    AgentEvent {
        /// 家族 "claude"/"codex"/"cursor"。
        agent: String,
        /// 归一化事件 "session-start"/"turn-start"/"turn-end"/"session-end"。
        event: String,
        /// 会话 ID（身份键）。
        #[serde(default)]
        session_id: String,
        /// Agent 进程 pid（已解析的 agent PID；旧 hook 由 walk 得到，新 hook 发 None）。
        #[serde(default)]
        pid: Option<u32>,
        /// hook 进程的 parent PID（ppid），供 daemon 从其向上 walk 解析 agent PID 并缓存。
        /// 旧 daemon 忽略此字段（`default`）；旧 hook 不带 → None。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint_pid: Option<u32>,
        /// 工作目录（可空）。
        #[serde(default)]
        cwd: Option<String>,
        /// Optional transcript path supplied by a runtime adapter. Pi paths are validated against
        /// their v3 session header before the daemon retains or reads them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript_path: Option<String>,
        /// Optional inherited id for an IM-created terminal launch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_id: Option<String>,
        /// SHA-256 of the initial user prompt. Raw prompt text never crosses lifecycle IPC.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_sha256: Option<String>,
        /// 事件时间（unix 秒，0 表示由 daemon 取当前时间）。
        #[serde(default)]
        ts: u64,
        /// 工具实时信息（仅 activity 事件、且能从 hook stdin 解析出工具时携带）。
        /// 旧 daemon 忽略此字段（`default`）；旧 report 不带 → `None`。用于 `/status <编号>` 实时「当前工具」。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<ToolReport>,
        /// Request one immediate decision from the hook queue.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        interject_poll: bool,
        /// At a natural Stop only messages that may continue the turn are eligible.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stop_drain: bool,
        /// A `turn-end` that ended in an error (API failure, aborted by a crash) rather than a
        /// normal finish. Drives the iOS "task failed" notification; nothing else reads it. An
        /// old hook never sets it and an old daemon ignores it, so it needs no protocol bump.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        failed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        observation: Option<Box<crate::agents::result::Observation>>,
        /// An Antigravity `Stop` hook asking whether it may raise the confirmation card now. The
        /// daemon answers with one `InterjectDecision` (`none` = ask now, `skip` = do not ask,
        /// `hold` = a sub-agent is still running: wait for a second `release`) and applies nothing:
        /// the hook reports the end itself once the human has decided. An old daemon ignores the
        /// field and never answers, which the hook reads as "no information".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stop_gate: bool,
        /// Explicit session title set via `AskHuman agents title` (`event == "set-title"`).
        /// Older daemons ignore this optional field and the unknown event name cleanly.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// Clear a previously set explicit session title (`event == "set-title"`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        clear_title: bool,
        /// Antigravity environment conversation candidate for `set-title`; adopted only when
        /// already registered as an active Antigravity session in the daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_candidate: Option<String>,
        /// This MCP instance accepts Desktop results via set_session_title. Older servers
        /// silently drop codexResult, so an absent flag selects the installed CLI.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mcp_codex_result: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        silent: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sub_label: Option<String>,
    },
    /// Register one long-lived AskHuman MCP server process for the best-effort session binding of
    /// the agents that cannot rewrite MCP tool input (Grok, DeepSeek Harness).
    McpInstanceRegister {
        mcp_instance_id: String,
        project: String,
        server_pid: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_pid_hint: Option<u32>,
    },
    /// PreToolUse side channel of Grok and DeepSeek Harness (the qualified tool name tells which).
    /// It carries only a versioned canonical-arguments hash.
    GrokBindingPending {
        agent_session_id: String,
        qualified_tool_name: String,
        arguments_sha256: String,
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hook_parent_hint: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
        created_at_ms: i64,
    },
    /// Claim one pending side-channel binding in the current MCP instance partition.
    GrokBindingClaim {
        mcp_instance_id: String,
        project: String,
        tool_name: String,
        arguments_sha256: String,
        server_pid: u32,
    },
    /// 状态窗口订阅 agent 快照（握手后发；之后 daemon 持续推 `AgentsState`，spec D20）。
    AgentsSubscribe,
    /// 控制台焦点会话（在 agents 订阅连接上发送，spec gui-agent-console C8）：daemon 对焦点
    /// 会话复用 watch 引擎按签名推 `AgentDetail` 帧；`None` = 取消焦点。随连接断开自动清理。
    AgentsFocus {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    /// 菜单栏宿主订阅整合状态（**非保活**，spec D10）：连上即收一帧 `TrayState`，之后变化即推。
    /// 该订阅刻意**不计入 daemon 空闲保活**——图标不得把 daemon 续命（续命只由「有窗口」的
    /// 普通连接承担）。daemon 收到后在 `handle_tray_sub` 中抵消其对 `active` 的占用。
    TraySubscribe,
    /// A successful manual update check changed `update.json`. Reload and broadcast the snapshot
    /// without starting or keeping the daemon alive.
    RefreshUpdateState,
    /// 托盘「待答」子菜单点击：请求 daemon 聚焦 / 闪烁对应请求的弹窗（宿主→daemon，即发即走）。
    /// daemon 找到该请求的弹窗连接转发 `FocusPopup`；无弹窗（如弹窗拉起失败）则静默忽略。
    FocusRequest {
        request_id: String,
        /// Open settings in the persistent window. An empty address keeps its current page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings_tab: Option<String>,
    },
    /// 手动把某 agent 置为「空闲」（状态窗口→daemon，即发即走）：用户发现某 agent 因漏 hook
    /// （如 Claude 被打断）卡在「工作中」时，可在状态窗口手动纠正。仅改状态、不结束会话。
    AgentForceIdle {
        session_id: String,
    },
    /// Legacy composer stream. Opening it has no effect on hook delivery.
    InterjectComposer {
        session_id: String,
    },
    /// Replace pending ordinary messages. An empty submission clears them.
    InterjectSubmit {
        session_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
    },
    /// Append a message without replacing existing entries.
    InterjectAppend {
        session_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation_id: Option<String>,
    },
    /// 撤回：清空该 session 的待送达队列（AgentsView 撤回按钮 / IM `/msg-clear`）。即发即走。
    InterjectClear {
        session_id: String,
    },
    /// 查询该 session 的待送达全文（composer 预填 / IM 回显）。回一帧 `InterjectState`。
    InterjectQuery {
        session_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        editable: bool,
    },
    /// 权限授权管理面板操作（设置进程，§6.3）。回一帧 `PermissionRules`。
    PermissionRules {
        op: PermissionRulesOp,
    },
    /// iOS channel management (settings process / CLI). Replies with one `Ios` frame.
    Ios {
        op: IosOp,
    },
    /// Away mode and per-session mute (`docs/specs/special-replies.md`): read or change the state.
    /// Replies with one `Away` frame carrying the state afterwards.
    Away {
        op: crate::daemon::away::AwayOp,
    },
    /// GUI 启动新任务后把活跃槽切到 popup（spec gui-agent-task-launch G11）：人在电脑旁，
    /// 新 Agent 的提问默认弹窗。即发即走，无回包；旧 daemon 解析失败断连无副作用。
    ActivatePopupSlot,
    /// GUI-created native fork waiting for lifecycle correlation. Unlike IM launches it has no
    /// source channel and therefore records lineage without creating a watch subscription.
    RegisterLaunch {
        id: String,
        kind: crate::agents::AgentKind,
        cwd: String,
        task_sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_session_id: Option<String>,
    },
    /// Remove a GUI pending launch when the platform terminal rejected the request.
    CancelLaunch {
        id: String,
    },
}

/// 一次工具调用的实时上报（随 `AgentEvent` 的 activity 事件携带）。跨进程只传**原始工具名**与
/// **已归一化截断的短对象**（文件名 / 命令首段 / 参数前段），绝不传工具输入/结果正文。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolReport {
    /// 原始工具名（渲染侧据此复得类别标签）。
    pub name: String,
    /// 简短对象（可空，如询问类工具无对象）。
    #[serde(default)]
    pub object: Option<String>,
    /// 阶段：pre = 开始（置「当前工具」）；post = 结束（清除）。
    pub phase: ToolPhase,
}

/// 工具调用阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolPhase {
    Pre,
    Post,
}

/// 插话轮询的裁决动作（`InterjectDecision.action`，spec agent-interject D3/D4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InterjectAction {
    /// 无消息、无等待 → hook 立即放行（首帧）。
    None,
    /// One batch for the host-specific hook response.
    Message,
    /// Antigravity is waiting on its sub-agents.
    Hold,
    /// The waiting Stop hook may raise a confirmation card.
    Release,
    /// Answer to a `stop_gate` query only: this Stop must not raise a card (the conversation is a
    /// sub-agent, or the agent only paused for work that is still running). No peer is ever sent
    /// this without asking for it, so it needs no protocol bump.
    Skip,
}

/// Daemon → 客户端（CLI / GUI Helper）的消息。
// 大变体（如 Ask 请求全文）装箱会波及所有构造/匹配点；消息短命且量小，体积差可接受。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerMsg {
    DesktopV7(Box<DesktopEvent>),
    /// Recovery peers alone receive this versioned envelope.
    Recovery {
        version: u32,
        event: serde_json::Value,
    },
    CodexDesktop {
        result: Result<serde_json::Value, String>,
    },
    CursorDesktop {
        result: Result<serde_json::Value, String>,
    },
    AntigravityDesktop {
        result: Result<serde_json::Value, String>,
    },
    /// The daemon's side of a sidecar's connection: the welcome, a refusal, or a command.
    AntigravitySidecar {
        frame: crate::antigravity_desktop::Down,
    },
    /// The daemon's side of a DeepSeek Harness host's connection: the welcome, a refusal, or a
    /// command. Only a bridge that sent `ClientMsg::DshHost` ever receives it.
    DshHost {
        frame: crate::dsh_host::Down,
    },
    /// Only the Pi bridge that checked in receives these commands and replies.
    PiHost {
        frame: crate::pi_host::Down,
    },
    /// Only the Rex child dock pane that checked in receives these updates.
    RexDock {
        frame: crate::integrations::rex_dock::Down,
    },
    /// The answer to `ClientMsg::DshOperation`: the operation's result, or the reason in the
    /// user's language.
    DshOperation {
        result: Result<serde_json::Value, String>,
    },
    /// `ClientMsg::AgentMessage` 的答复：`Ok` 载荷的 `status` 为 `accepted`、`rejected`（没有发出，
    /// 该 `id` 已作废）或 `unknown`（可能已发出），`message` 是给用户看的本地化文案。
    AgentMessage {
        result: Result<serde_json::Value, String>,
    },
    /// The answer to `ClientMsg::SessionEdit`: what the change came to, or the reason in plain
    /// words.
    SessionEdit {
        result: Result<serde_json::Value, String>,
    },
    HelloAck(HelloAck),
    Status(StatusInfo),
    Stopping,
    /// 排空期收到新 Submit 时的拒绝回复（回完即断开），回带剩余在途请求数。
    Draining {
        active: usize,
    },
    Error {
        message: String,
    },
    /// 任务已受理，回带 Daemon 分配的 request_id（D→CLI）。
    Accepted {
        request_id: String,
    },
    /// Structured confirmation accepted by the daemon.
    ConfirmAccepted {
        request_id: String,
    },
    /// 流式警告 / 诊断 → CLI 的 stderr（D→CLI）。
    Warn {
        text: String,
    },
    /// 终态：渲染好的结果文本 + 退出码（D→CLI）。CLI 原样打印 stdout 后按码退出。
    Final {
        stdout: String,
        exit_code: i32,
    },
    /// A human decision won the structured confirmation race.
    ConfirmFinal {
        result: ConfirmResult,
    },
    /// No human decision was produced; caller must return to its native approval flow.
    ConfirmFallback {
        reason: ConfirmFallbackReason,
    },
    /// 自动识别成功，回带识别出的 userId/open_id（D→设置进程，Q6）。失败用 `Error`。
    Detected {
        id: String,
    },
    /// 下发题目（D→GUI）。
    Show(ShowPayload),
    /// Enrich one pending popup request after its native session title becomes available.
    PopupSessionTitle {
        request_id: String,
        title: String,
    },
    PopupHostAccepted {
        #[serde(default)]
        protocol_version: u32,
        #[serde(default)]
        accepts_popup_rows: bool,
        generation: u64,
        recovered: bool,
    },
    PopupHostIdleAck {
        generation: u64,
        keep_warm: bool,
    },
    PopupHostShutdown,
    /// Only this request may leave the form after a daemon acknowledgement. Validation errors
    /// keep its draft available; a losing submission returns the already-established winner.
    PopupSubmissionAck {
        request_id: String,
        winner: Option<String>,
        error: Option<String>,
    },
    /// Authorize the helper's first visible presentation after `PopupReady`.
    PresentPopup {
        request_id: String,
        presentation: PopupPresentation,
    },
    /// 被其它渠道抢答，通知 GUI 收尾关窗（D→GUI）。
    Cancel {
        request_id: String,
        winner: String,
        /// The ask was abandoned (its caller went away, or the daemon is stopping) rather than
        /// answered or cancelled by a person, so the popup host keeps what the user had typed
        /// (spec `popup-draft-on-cancel` D1). Omitted when false: older hosts see the old message
        /// and newer hosts read a missing field as false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_draft: bool,
    },
    /// 配置实时变更，下发新的 `general` 配置给活动 GUI Helper 以即时切主题/语言（D→GUI，A12）。
    ConfigChanged {
        general: serde_json::Value,
    },
    /// 版本自更新状态（D→GUI）：`available` 有新版可更新；`pending` 新二进制已落盘、
    /// 待所有在途弹窗答完后由 graceful-drain 换新生效。弹窗据此显示更新入口 / 待生效横条。
    UpdateState {
        available: bool,
        latest_version: String,
        pending: bool,
    },
    /// 调用方 agent 信息异步解析完成（D→GUI，方案5/b）：daemon 从 `caller_pid` walk 出 agent 家族 / pid 后
    /// 后推弹窗，使顶栏 badge「后到补全 / 升级为可聚焦终端」。家族在 env 探到时随 Show 即给（这里可能与之
    /// 一致或为 MCP 兜底新探到的），`pid` 供「聚焦终端」。
    AgentResolved {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_id: Option<String>,
        /// The latest reply mode for an activated note card.
        #[serde(default, rename = "replyMode", skip_serializing_if = "Option::is_none")]
        reply_mode: Option<crate::models::ReplyMode>,
    },
    /// Agent 注册表全量快照（D→状态窗口订阅者，spec D20）。变化时推 + 周期心跳推。
    /// `agents` 为记录数组，前端按类型分组、按状态排序渲染。
    AgentsState {
        agents: serde_json::Value,
        /// Away mode and per-session mute (console banner, sidebar glyphs, per-session menu).
        /// Absent while nothing is set (and from an older daemon).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        away: Option<crate::daemon::away::AwaySnapshot>,
    },
    /// 控制台焦点会话详情帧（D→agents 订阅者，spec gui-agent-console C8/R5）：tagged JSON
    /// （`type: "watchFrame"` + 会话 id + Watch 帧字段），签名变化才推。未来可扩展新 type。
    AgentDetail {
        detail: serde_json::Value,
    },
    /// 菜单栏宿主整合状态（D→宿主，spec D10）：连上即一帧 + 变化即推。
    /// 字段名 snake_case（与既有结构体变体一致；IPC 两端同二进制）。宿主据连接是否在线与
    /// `active_requests` 切图标三态，菜单文字取最近一帧；`pending` 触发宿主二进制换新。
    TrayState {
        /// daemon 是否在运行（本帧来自运行中的 daemon → 恒为 true；断连由宿主自行判定为「停止」）。
        running: bool,
        version: String,
        uptime_secs: u64,
        active_requests: usize,
        /// 当前常热的 IM 长连接名（"dingtalk"/"feishu"/"telegram"/"slack"）。
        im_connections: Vec<String>,
        /// 是否处于排空（graceful drain）。
        draining: bool,
        /// 「工作中」agent 数（生命周期追踪未开启时为 0）。
        agents_working: usize,
        /// 「空闲」agent 数。
        agents_idle: usize,
        /// 有可用更新（远端正式版高于本地且未被忽略）。
        update_available: bool,
        /// 最新正式版版本号（available 时有意义）。
        update_latest: String,
        /// 新二进制已落盘、待 drain 换新生效（宿主据此换新自身）。
        pending: bool,
        /// 在途请求摘要（托盘「待答」子菜单逐条列出，点击可聚焦对应弹窗）。
        /// 旧端回包缺此字段 → 空 Vec（仍显示数量、无子菜单项）。
        #[serde(default)]
        pending_requests: Vec<PendingRequestInfo>,
        /// 活动 agent 摘要（托盘「Agent 状态」子菜单逐条列出，spec agent-interject D7）。
        /// 旧 daemon 缺此字段 → 空 Vec（父项退回普通「打开状态窗口」条目）。
        #[serde(default)]
        agents: Vec<TrayAgentInfo>,
        /// 各渠道最近未恢复的故障（R7；旧 daemon 缺此字段 → 空 Vec，托盘不显示警示）。
        #[serde(default)]
        channel_issues: Vec<ChannelIssueInfo>,
        /// Away mode and per-session mute as the surfaces show them (tray icon and menu, console,
        /// desktop capsule). Absent while nothing is set (and from an older daemon).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        away: Option<crate::daemon::away::AwaySnapshot>,
        /// Paired remote Mac peers shown in the tray's Macs submenu.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mac_peers: Vec<TrayMacPeerInfo>,
        /// True when the active Popup Host was kept across a live update (older binary).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        popup_host_adopted: bool,
        /// True when the active Popup Host supports lossless draft-preserving reload.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        popup_host_reloadable: bool,
        /// The persistent window is currently visible and floating.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        inbox_pinned: bool,
    },
    /// 聚焦并闪烁某请求的弹窗（daemon→该请求的 GUI Helper）。弹窗进程据此 `set_focus` + 通知前端闪烁。
    FocusPopup {
        request_id: String,
        /// Open settings in the persistent window. An empty address keeps its current page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings_tab: Option<String>,
    },
    /// 插话轮询裁决（D→hook；`AgentEvent.interject_poll=true` 的回帧，spec agent-interject D4）。
    /// 首帧 none/message/hold；hold 后二帧 message/release。`text` 仅 message 时有意义。
    InterjectDecision {
        action: InterjectAction,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        interjections: Vec<crate::models::Interjection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        control: Option<Box<crate::agents::control::ControlReply>>,
    },
    /// Unique side-channel claim (Grok, DeepSeek Harness). None means unavailable or ambiguous.
    /// `agent_kind` names the agent the session belongs to; a reply without it is Grok's.
    GrokBindingClaim {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_kind: Option<String>,
    },
    /// 插话待送达状态（D→composer/查询方；`InterjectQuery` 的回帧）。`text` 为按空行拼接的全文
    /// （composer 预填），`entries` 为条数（IM 回执）。
    InterjectState {
        text: String,
        entries: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    /// 权限授权管理面板回帧（D→设置进程，§6.3）。
    PermissionRules {
        result: PermissionRulesResult,
    },
    /// iOS channel management reply (`ClientMsg::Ios`).
    Ios {
        result: IosResult,
    },
    /// Reply to `ClientMsg::Away`: the away state after the operation.
    Away {
        snapshot: crate::daemon::away::AwaySnapshot,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_ack_collab_close_is_optional_on_v7() {
        use serde_json::{from_value, json, to_value};
        let old = json!({"protocolVersion": 7, "daemonVersion": "1.0.0", "status": "ok"});
        let mut ack: HelloAck = from_value(old.clone()).unwrap();
        assert!(!ack.supports_collab_close);
        assert_eq!(to_value(&ack).unwrap(), old);

        ack.supports_collab_close = true;
        let mut expected = old;
        expected["supportsCollabClose"] = json!(true);
        let encoded = to_value(ack).unwrap();
        assert_eq!(encoded, expected);
        let decoded: HelloAck = from_value(encoded).unwrap();
        assert!(decoded.supports_collab_close);
    }

    #[test]
    fn interject_revision_fields_are_optional_on_v7() {
        use serde_json::{from_value, json, to_value};
        for body in [
            json!({"kind":"query"}),
            json!({"kind":"query","editable":true}),
            json!({"kind":"replace","text":"draft"}),
            json!({"kind":"replace","text":"edit","files":["file"],"expectedRevision":42}),
        ] {
            assert_eq!(
                to_value(from_value::<InterjectOp>(body.clone()).unwrap()).unwrap(),
                body
            );
        }
        for kind in ["interjectSubmit", "interjectAppend"] {
            let body = json!({"type":kind,"session_id":"s","text":"draft"});
            assert_eq!(
                to_value(from_value::<ClientMsg>(body.clone()).unwrap()).unwrap(),
                body
            );
        }
        let old = json!({"type":"interjectState","text":"draft","entries":1});
        assert_eq!(
            to_value(from_value::<ServerMsg>(old.clone()).unwrap()).unwrap(),
            old
        );
    }

    #[test]
    fn task_request_history_flag_defaults_true_and_false_is_transmitted() {
        let legacy = r#"{
          "message":{"text":"done","files":[]},
          "questions":[{"message":"continue?","predefinedOptions":[]}],
          "isMarkdown":true,
          "source":"Codex",
          "lang":"en"
        }"#;
        let legacy: TaskRequest = serde_json::from_str(legacy).unwrap();
        assert!(legacy.record_history);
        assert!(!legacy.stop_confirmation);
        assert!(!legacy.stop_interject);
        assert_eq!(legacy.popup_kind(), PopupRequestKind::Ask);
        assert!(legacy.agent_session_id.is_none());
        assert!(legacy.mcp_instance_id.is_none());
        let serialized = serde_json::to_string(&legacy).unwrap();
        assert!(!serialized.contains("recordHistory"));
        assert!(!serialized.contains("stopConfirmation"));
        assert!(!serialized.contains("stopInterject"));
        assert!(!serialized.contains("agentSessionId"));
        assert!(!serialized.contains("mcpInstanceId"));

        let internal = legacy.clone();
        let mut value = serde_json::to_value(internal).unwrap();
        value["recordHistory"] = serde_json::Value::Bool(false);
        let internal: TaskRequest = serde_json::from_value(value).unwrap();
        assert!(!internal.record_history);
        assert_eq!(internal.popup_kind(), PopupRequestKind::Stop);
        assert!(serde_json::to_string(&internal)
            .unwrap()
            .contains(r#""recordHistory":false"#));

        let mut recorded_stop = legacy;
        recorded_stop.stop_confirmation = true;
        let serialized = serde_json::to_string(&recorded_stop).unwrap();
        assert!(serialized.contains(r#""stopConfirmation":true"#));
        let recorded_stop: TaskRequest = serde_json::from_str(&serialized).unwrap();
        assert!(recorded_stop.record_history);
        assert_eq!(recorded_stop.popup_kind(), PopupRequestKind::Stop);

        let mut value = serde_json::to_value(internal).unwrap();
        value["agentSessionId"] = serde_json::json!("session-1");
        value["mcpInstanceId"] = serde_json::json!("instance-1");
        let bound: TaskRequest = serde_json::from_value(value).unwrap();
        assert_eq!(bound.agent_session_id.as_deref(), Some("session-1"));
        assert_eq!(bound.mcp_instance_id.as_deref(), Some("instance-1"));
        let serialized = serde_json::to_string(&bound).unwrap();
        assert!(serialized.contains(r#""agentSessionId":"session-1""#));
        assert!(serialized.contains(r#""mcpInstanceId":"instance-1""#));
    }

    #[test]
    fn grok_binding_messages_roundtrip_all_partition_fields() {
        let messages = [
            ClientMsg::McpInstanceRegister {
                mcp_instance_id: "instance".into(),
                project: "/p".into(),
                server_pid: 10,
                parent_pid_hint: Some(9),
            },
            ClientMsg::GrokBindingPending {
                agent_session_id: "session".into(),
                qualified_tool_name: "askhuman__ask".into(),
                arguments_sha256: "hash".into(),
                project: "/p".into(),
                hook_parent_hint: Some(11),
                tool_use_id: Some("tool".into()),
                created_at_ms: 12,
            },
            ClientMsg::GrokBindingClaim {
                mcp_instance_id: "instance".into(),
                project: "/p".into(),
                tool_name: "ask".into(),
                arguments_sha256: "hash".into(),
                server_pid: 10,
            },
        ];
        for message in messages {
            let json = serde_json::to_string(&message).unwrap();
            let decoded: ClientMsg = serde_json::from_str(&json).unwrap();
            assert_eq!(
                std::mem::discriminant(&decoded),
                std::mem::discriminant(&message),
                "{json}"
            );
            assert!(json.contains("/p"));
        }
        let reply = ServerMsg::GrokBindingClaim {
            agent_session_id: Some("session".into()),
            agent_kind: Some("dsh".into()),
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert!(matches!(
            serde_json::from_str::<ServerMsg>(&json).unwrap(),
            ServerMsg::GrokBindingClaim {
                agent_session_id: Some(session),
                agent_kind: Some(kind),
            } if session == "session" && kind == "dsh"
        ));
        // A reply from a daemon that predates the kind field still decodes (the kind is Grok's).
        assert!(matches!(
            serde_json::from_str::<ServerMsg>(
                r#"{"type":"grokBindingClaim","agent_session_id":"session"}"#
            )
            .unwrap(),
            ServerMsg::GrokBindingClaim {
                agent_session_id: Some(_),
                agent_kind: None,
            }
        ));
        let empty = serde_json::to_string(&ServerMsg::GrokBindingClaim {
            agent_session_id: None,
            agent_kind: None,
        })
        .unwrap();
        assert!(!empty.contains("agent_session_id"));
        assert!(!empty.contains("agent_kind"));
    }

    fn confirm_task() -> ConfirmTask {
        ConfirmTask {
            development: None,
            caller_cwd: None,
            spec: crate::models::ConfirmSpec {
                title: "Approve?".into(),
                context: vec![],
                detail: crate::models::ConfirmDetail {
                    summary: "Run command".into(),
                    body_md: String::new(),
                },
                choices: vec![
                    crate::models::ConfirmChoice {
                        id: "approve_once".into(),
                        label: "Approve once".into(),
                        description: String::new(),
                        role: crate::confirm::ActionRole::Primary,
                        variant: None,
                    },
                    crate::models::ConfirmChoice {
                        id: "deny".into(),
                        label: "Deny".into(),
                        description: String::new(),
                        role: crate::confirm::ActionRole::Destructive,
                        variant: None,
                    },
                ],
                presentation: crate::models::ConfirmPresentation::SingleSelectSubmit {
                    input: None,
                    submit_label: "Submit".into(),
                    default_action_id: None,
                },
                dismiss_action_id: "deny".into(),
            },
            popup_edit: None,
            source: "Claude Code".into(),
            lang: "en".into(),
            project: "/tmp/project".into(),
            agent_kind: "claude".into(),
            agent_session_id: "session-1".into(),
            caller_pid: 42,
            memory: None,
        }
    }

    /// 旧 CLI 发的 `{"type":"stop"}`（无 force 字段）→ force 默认 false。
    #[test]
    fn stop_without_force_defaults_false() {
        let msg: ClientMsg = serde_json::from_str(r#"{"type":"stop"}"#).unwrap();
        assert!(matches!(msg, ClientMsg::Stop { force: false }));
    }

    #[test]
    fn confirm_messages_roundtrip_without_action_ids_from_gui() {
        let task = ClientMsg::SubmitConfirm(Box::new(confirm_task()));
        let json = serde_json::to_string(&task).unwrap();
        assert!(json.contains(r#""type":"submitConfirm""#));
        assert!(!json.contains("expiresAtMs"));
        assert!(matches!(
            serde_json::from_str::<ClientMsg>(&json).unwrap(),
            ClientMsg::SubmitConfirm(_)
        ));

        let answer = ClientMsg::ConfirmAnswer {
            request_id: "r1".into(),
            choice_index: 1,
            comment: Some("unsafe".into()),
        };
        let json = serde_json::to_string(&answer).unwrap();
        assert!(json.contains(r#""choice_index":1"#));
        assert!(!json.contains("action_id"));

        let final_msg = ServerMsg::ConfirmFinal {
            result: ConfirmResult {
                action_id: "deny".into(),
                comment: Some("unsafe".into()),
                source_channel_id: "popup".into(),
            },
        };
        let json = serde_json::to_string(&final_msg).unwrap();
        assert!(json.contains(r#""type":"confirmFinal""#));
        assert!(matches!(
            serde_json::from_str::<ServerMsg>(&json).unwrap(),
            ServerMsg::ConfirmFinal { .. }
        ));
    }

    /// 新 CLI 发的带 force 字段可正常解析；序列化形态含 force。
    #[test]
    fn stop_with_force_roundtrip() {
        let json = serde_json::to_string(&ClientMsg::Stop { force: true }).unwrap();
        assert!(json.contains(r#""type":"stop""#));
        assert!(json.contains(r#""force":true"#));
        let msg: ClientMsg = serde_json::from_str(&json).unwrap();
        assert!(matches!(msg, ClientMsg::Stop { force: true }));
    }

    /// 内部标签枚举的单元变体应忽略多余字段：旧 Daemon 收到新 CLI 的
    /// `{"type":"status","extra":…}` 类负载不报错（以 Status 验证该 serde 行为）。
    #[test]
    fn unit_variant_ignores_extra_fields() {
        let msg: ClientMsg = serde_json::from_str(r#"{"type":"status","force":true}"#).unwrap();
        assert!(matches!(msg, ClientMsg::Status));
    }

    /// 旧 Daemon 的 StatusInfo 回包缺 draining 字段 → 默认 false。
    #[test]
    fn status_info_missing_draining_defaults_false() {
        let json = r#"{"pid":1,"version":"0.1.0","protocolVersion":1,"uptimeSecs":2,
            "socket":"/tmp/s","activeRequests":3}"#;
        let info: StatusInfo = serde_json::from_str(json).unwrap();
        assert!(!info.draining);
        assert_eq!(info.development_verification_version, 0);
        assert_eq!(info.active_requests, 3);
        assert!(info.im_connections.is_empty());
        // The binary facts were added later: an older daemon reports none of them.
        assert!(info.exe_path.is_empty());
        assert!(info.fingerprint.is_none());
        assert!(info.binary_conflict.is_none());
        assert!(info.instance_id.is_none());
    }

    /// The binary facts survive a round trip, and a payload from a newer daemon with fields this
    /// build does not know still decodes.
    #[test]
    fn status_info_binary_facts_round_trip() {
        let info = StatusInfo {
            system_fixture: None,
            recovery_version: 0,
            development_verification_version: 1,
            development_remote_outlets: vec![],
            pid: 7,
            version: "0.15.0".into(),
            protocol_version: PROTOCOL_VERSION,
            uptime_secs: 1,
            socket: "/tmp/s".into(),
            active_requests: 0,
            im_connections: Vec::new(),
            draining: false,
            channel_issues: Vec::new(),
            exe_path: "/bin/AskHuman".into(),
            fingerprint: Some(Fingerprint { size: 5, hash: 9 }),
            binary_conflict: Some(BinaryConflictInfo {
                since_ms: 1,
                last_ms: 2,
                shared: 3,
                client_version: "0.14.5".into(),
                client_protocol_version: 3,
                client_path: "/old/AskHuman".into(),
                client_pid: 11,
            }),
            popup_host_adopted: false,
            popup_host_reloadable: false,
            instance_id: Some("inst-1".into()),
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains(r#""exePath":"/bin/AskHuman""#));
        assert!(json.contains(r#""binaryConflict":{"sinceMs":1"#));
        assert!(json.contains(r#""instanceId":"inst-1""#));
        let back: StatusInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back.fingerprint, Some(Fingerprint { size: 5, hash: 9 }));
        assert_eq!(back.binary_conflict.unwrap().client_pid, 11);
        assert_eq!(back.instance_id.as_deref(), Some("inst-1"));

        let newer = json.replacen('{', r#"{"somethingNew":true,"#, 1);
        assert!(serde_json::from_str::<StatusInfo>(&newer).is_ok());
    }

    /// 新增枚举值序列化往返。
    #[test]
    fn draining_variants_roundtrip() {
        let s = serde_json::to_string(&HelloStatus::Draining).unwrap();
        assert_eq!(s, r#""draining""#);
        let back: HelloStatus = serde_json::from_str(&s).unwrap();
        assert_eq!(back, HelloStatus::Draining);

        let json = serde_json::to_string(&ServerMsg::Draining { active: 2 }).unwrap();
        let back: ServerMsg = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, ServerMsg::Draining { active: 2 }));
    }

    /// UpdateState 序列化往返（含 camelCase 字段）。
    #[test]
    fn update_state_roundtrip() {
        let msg = ServerMsg::UpdateState {
            available: true,
            latest_version: "0.6.0".to_string(),
            pending: false,
        };
        let json = serde_json::to_string(&msg).unwrap();
        // 变体名走 enum 级 camelCase；结构体变体的字段名保持 snake_case
        // （与既有 `Final { exit_code }` 一致；IPC 两端同二进制，无需 camelCase）。
        assert!(json.contains(r#""type":"updateState""#));
        assert!(json.contains(r#""latest_version":"0.6.0""#));
        let back: ServerMsg = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            back,
            ServerMsg::UpdateState {
                available: true,
                pending: false,
                ..
            }
        ));
    }

    #[test]
    fn popup_presentation_handshake_roundtrip() {
        let ready = ClientMsg::PopupReady {
            request_id: "r1".into(),
            window_number: Some(42),
        };
        let json = serde_json::to_string(&ready).unwrap();
        assert!(json.contains(r#""type":"popupReady""#));
        assert!(json.contains(r#""window_number":42"#));
        assert!(matches!(
            serde_json::from_str::<ClientMsg>(&json).unwrap(),
            ClientMsg::PopupReady {
                window_number: Some(42),
                ..
            }
        ));

        let present = ServerMsg::PresentPopup {
            request_id: "r2".into(),
            presentation: PopupPresentation::BackgroundCascade {
                cascade_index: 2,
                behind_window_number: Some(42),
            },
        };
        let json = serde_json::to_string(&present).unwrap();
        assert!(json.contains(r#""type":"presentPopup""#));
        assert!(json.contains(r#""mode":"backgroundCascade""#));
        assert!(matches!(
            serde_json::from_str::<ServerMsg>(&json).unwrap(),
            ServerMsg::PresentPopup {
                presentation: PopupPresentation::BackgroundCascade {
                    cascade_index: 2,
                    behind_window_number: Some(42),
                },
                ..
            }
        ));
    }

    /// TraySubscribe 是单元变体：旧端收到带多余字段的负载不报错（兼容性）。
    #[test]
    fn tray_subscribe_unit_variant() {
        let msg: ClientMsg = serde_json::from_str(r#"{"type":"traySubscribe"}"#).unwrap();
        assert!(matches!(msg, ClientMsg::TraySubscribe));
    }

    /// The Antigravity sidecar link rides in the ordinary envelope: the sidecar's frames inside
    /// `ClientMsg::AntigravitySidecar`, the daemon's inside `ServerMsg::AntigravitySidecar`, and
    /// the Settings operations inside `AntigravityDesktop`.
    #[test]
    fn antigravity_messages_have_a_stable_wire_form() {
        use crate::antigravity_desktop::{Down, Operation, Up};
        let check_in = r#"{"type":"antigravitySidecar","frame":{"type":"checkIn","id":"askhuman-ws-1","linkVersion":1}}"#;
        assert!(matches!(
            serde_json::from_str::<ClientMsg>(check_in).unwrap(),
            ClientMsg::AntigravitySidecar {
                frame: Up::CheckIn(_)
            }
        ));
        let welcome = serde_json::to_string(&ServerMsg::AntigravitySidecar {
            frame: Down::Welcome,
        })
        .unwrap();
        assert_eq!(
            welcome,
            r#"{"type":"antigravitySidecar","frame":{"type":"welcome"}}"#
        );
        let request: ClientMsg =
            serde_json::from_str(r#"{"type":"antigravityDesktop","operation":{"op":"sidecars"}}"#)
                .unwrap();
        assert!(matches!(
            request,
            ClientMsg::AntigravityDesktop {
                operation: Operation::Sidecars
            }
        ));
        let answer = serde_json::to_string(&ServerMsg::AntigravityDesktop {
            result: Ok(serde_json::json!({"status": "done"})),
        })
        .unwrap();
        assert_eq!(
            answer,
            r#"{"type":"antigravityDesktop","result":{"Ok":{"status":"done"}}}"#
        );
    }

    #[test]
    fn pi_host_messages_have_a_stable_wire_form() {
        use crate::pi_host::{Down, Up};
        let check_in = r#"{"type":"piHost","frame":{"type":"checkIn","id":"host-1","linkVersion":1,"version":"1.0.0","pid":7,"bridgePid":8,"sessionId":"s","generation":"g","idle":true}}"#;
        let msg = serde_json::from_str::<ClientMsg>(check_in).unwrap();
        assert!(matches!(
            msg,
            ClientMsg::PiHost {
                frame: Up::CheckIn(_)
            }
        ));
        assert_eq!(serde_json::to_string(&msg).unwrap(), check_in);
        let event = ClientMsg::PiHost {
            frame: Up::Event {
                session_id: "s".into(),
                operation_id: "op".into(),
                status: "delivered".into(),
            },
        };
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"type":"piHost","frame":{"type":"event","sessionId":"s","operationId":"op","status":"delivered"}}"#
        );
        let welcome = ServerMsg::PiHost {
            frame: Down::Welcome,
        };
        assert_eq!(
            serde_json::to_string(&welcome).unwrap(),
            r#"{"type":"piHost","frame":{"type":"welcome"}}"#
        );
        let run = r#"{"type":"piHost","frame":{"type":"run","commandId":"c","command":{"kind":"send","sessionId":"s","operationId":"op","text":"hello","files":[],"mode":"steer"}}}"#;
        let msg = serde_json::from_str::<ServerMsg>(run).unwrap();
        assert!(matches!(
            msg,
            ServerMsg::PiHost {
                frame: Down::Run { .. }
            }
        ));
        assert_eq!(serde_json::to_string(&msg).unwrap(), run);
    }

    /// A DeepSeek Harness host's link rides in the ordinary envelope too: the bridge's frames
    /// inside `ClientMsg::DshHost`, the daemon's inside `ServerMsg::DshHost`. Neither is ever sent
    /// to a peer that did not start the conversation (the bridge sends no `Hello` and the daemon
    /// answers only the connection that checked in), so `PROTOCOL_VERSION` stays as it is.
    #[test]
    fn dsh_host_messages_have_a_stable_wire_form() {
        use crate::dsh_host::{Command, Down, Outcome, Up};
        let check_in =
            r#"{"type":"dshHost","frame":{"type":"checkIn","id":"host-1","linkVersion":1}}"#;
        assert!(matches!(
            serde_json::from_str::<ClientMsg>(check_in).unwrap(),
            ClientMsg::DshHost {
                frame: Up::CheckIn(_)
            }
        ));
        let done = serde_json::to_string(&ClientMsg::DshHost {
            frame: Up::Done {
                command_id: "c1".into(),
                outcome: Outcome::success(serde_json::Value::Null),
            },
        })
        .unwrap();
        assert_eq!(
            done,
            r#"{"type":"dshHost","frame":{"type":"done","commandId":"c1","outcome":{"ok":true}}}"#
        );
        let welcome = serde_json::to_string(&ServerMsg::DshHost {
            frame: Down::Welcome,
        })
        .unwrap();
        assert_eq!(welcome, r#"{"type":"dshHost","frame":{"type":"welcome"}}"#);
        let run = serde_json::to_string(&ServerMsg::DshHost {
            frame: Down::Run {
                command_id: "c2".into(),
                command: Command::Catalog,
            },
        })
        .unwrap();
        assert_eq!(
            run,
            r#"{"type":"dshHost","frame":{"type":"run","commandId":"c2","command":{"kind":"catalog"}}}"#
        );
        // What another process asks the daemon to do with the hosts, and the answer.
        let ask = serde_json::to_string(&ClientMsg::DshOperation {
            operation: crate::dsh_host::Operation::Catalog { timeout_ms: None },
        })
        .unwrap();
        assert_eq!(
            ask,
            r#"{"type":"dshOperation","operation":{"op":"catalog"}}"#
        );
        let answer = serde_json::to_string(&ServerMsg::DshOperation {
            result: Ok(serde_json::json!({"sessionId": "s"})),
        })
        .unwrap();
        assert_eq!(
            answer,
            r#"{"type":"dshOperation","result":{"Ok":{"sessionId":"s"}}}"#
        );
    }

    #[test]
    fn refresh_update_state_roundtrip() {
        let json = serde_json::to_string(&ClientMsg::RefreshUpdateState).unwrap();
        assert_eq!(json, r#"{"type":"refreshUpdateState"}"#);
        let back: ClientMsg = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, ClientMsg::RefreshUpdateState));
    }

    #[test]
    fn tray_agent_send_capability_is_optional_on_the_wire() {
        let mut payload = serde_json::json!({"sessionId":"s","kind":"claude","state":"idle"});
        let legacy: TrayAgentInfo = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(legacy.can_send, None);
        assert!(serde_json::to_value(legacy)
            .unwrap()
            .get("canSend")
            .is_none());
        for can in [true, false] {
            payload["canSend"] = can.into();
            let info: TrayAgentInfo = serde_json::from_value(payload.clone()).unwrap();
            assert_eq!(info.can_send, Some(can));
            assert_eq!(serde_json::to_value(info).unwrap()["canSend"], can);
        }
    }

    /// TrayState 序列化往返（变体名 camelCase、字段 snake_case）。
    #[test]
    fn tray_state_roundtrip() {
        let msg = ServerMsg::TrayState {
            running: true,
            version: "0.7.0".to_string(),
            uptime_secs: 42,
            active_requests: 1,
            im_connections: vec!["feishu".to_string()],
            draining: false,
            agents_working: 2,
            agents_idle: 3,
            update_available: true,
            update_latest: "0.8.0".to_string(),
            pending: false,
            pending_requests: vec![PendingRequestInfo {
                id: "r1".to_string(),
                preview: "deploy?".to_string(),
                escalated: false,
                agent_kind: Some("claude".to_string()),
                agent_ask: true,
                host_id: None,
                host_name: None,
            }],
            agents: vec![TrayAgentInfo {
                session_id: "s1".to_string(),
                seq: 3,
                kind: "claude".to_string(),
                title: "修复登录".to_string(),
                forked_from_seq: Some(2),
                project_name: "proj".to_string(),
                cwd: Some("/w/proj".to_string()),
                state: "working".to_string(),
                can_send: None,
                pending_interject: true,
                focusable: true,
                forkable: false,
                pid: Some(7),
                launch_id: Some("123e4567-e89b-12d3-a456-426614174000".to_string()),
                mode: Some("mute".to_string()),
            }],
            channel_issues: vec![ChannelIssueInfo {
                channel: "slack".to_string(),
                message: "invalid_auth".to_string(),
                at_ms: 1_700_000_000_000,
            }],
            away: Some(crate::daemon::away::AwaySnapshot {
                global: Some(crate::daemon::away::GlobalView {
                    mute_all: false,
                    since_ms: 1_700_000_000_000,
                    note: None,
                    replies: 2,
                    replies_by_session: Default::default(),
                }),
                sessions: Vec::new(),
                escalated_waiting: 1,
            }),
            mac_peers: Vec::new(),
            popup_host_adopted: false,
            popup_host_reloadable: false,
            inbox_pinned: true,
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains(r#""type":"trayState""#));
        assert!(json.contains(r#""active_requests":1"#));
        assert!(json.contains(r#""agents_working":2"#));
        assert!(json.contains(r#""preview":"deploy?""#));
        assert!(json.contains(r#""pendingInterject":true"#));
        assert!(json.contains("\"forkedFromSeq\":2"));
        assert!(json.contains(r#""mode":"mute""#));
        assert!(json.contains(r#""away":{"global":{"sinceMs":1700000000000"#));
        let back: ServerMsg = serde_json::from_str(&json).unwrap();
        match back {
            ServerMsg::TrayState {
                running,
                active_requests,
                agents_idle,
                update_available,
                agents,
                channel_issues,
                away,
                ..
            } => {
                assert!(running);
                assert_eq!(active_requests, 1);
                assert_eq!(agents_idle, 3);
                assert!(update_available);
                assert_eq!(agents.len(), 1);
                assert!(agents[0].focusable);
                assert_eq!(agents[0].mode.as_deref(), Some("mute"));
                assert_eq!(channel_issues.len(), 1);
                assert_eq!(channel_issues[0].channel, "slack");
                let away = away.expect("the away picture travels with the tray state");
                assert!(away.is_away());
                assert_eq!(away.escalated_waiting, 1);
            }
            other => panic!("unexpected: {:?}", other),
        }
        // 旧 daemon 回包缺 agents / channel_issues / away 字段 → 空 Vec / None（宿主退回普通条目 / 不显示离开状态）。
        let old = r#"{"type":"trayState","running":true,"version":"0.6","uptime_secs":1,
            "active_requests":0,"im_connections":[],"draining":false,"agents_working":0,
            "agents_idle":0,"update_available":false,"update_latest":"","pending":false}"#;
        match serde_json::from_str::<ServerMsg>(old).unwrap() {
            ServerMsg::TrayState {
                agents,
                channel_issues,
                away,
                ..
            } => {
                assert!(agents.is_empty());
                assert!(channel_issues.is_empty());
                assert!(away.is_none());
            }
            other => panic!("unexpected: {:?}", other),
        }
    }

    /// The Agent fields of a pending request are sent only when set, and a peer that predates
    /// them reads a request as no Agent's question (no protocol bump).
    #[test]
    fn pending_request_agent_fields_are_optional_on_the_wire() {
        let plain = PendingRequestInfo {
            id: "r1".to_string(),
            preview: "deploy?".to_string(),
            escalated: false,
            agent_kind: None,
            agent_ask: false,
            host_id: None,
            host_name: None,
        };
        let value = serde_json::to_value(&plain).unwrap();
        assert!(value.get("agent_kind").is_none());
        assert!(value.get("agent_ask").is_none());

        let asked = PendingRequestInfo {
            agent_kind: Some("codex".to_string()),
            agent_ask: true,
            ..plain
        };
        let back: PendingRequestInfo =
            serde_json::from_value(serde_json::to_value(&asked).unwrap()).unwrap();
        assert_eq!(back.agent_kind.as_deref(), Some("codex"));
        assert!(back.agent_ask);

        let legacy: PendingRequestInfo =
            serde_json::from_str(r#"{"id":"r1","preview":"deploy?"}"#).unwrap();
        assert!(legacy.agent_kind.is_none());
        assert!(!legacy.agent_ask);
        assert!(!legacy.escalated);
    }

    /// 旧端忽略未知变体：当前二进制收到未来新增的 `{"type":"somethingNew"}` 应报错而非 panic；
    /// 实际兼容策略为「读取方遇未知变体时跳过该消息」（各订阅循环用 `Ok(Some(_)) => {}` 兜底）。
    #[test]
    fn unknown_server_variant_is_error_not_panic() {
        let r: Result<ServerMsg, _> = serde_json::from_str(r#"{"type":"somethingNew","x":1}"#);
        assert!(r.is_err());
    }

    /// 旧 report 发的 AgentEvent（无 interject_poll 字段）→ 默认 false（即发即走语义不变）；
    /// false 时序列化省略该字段（旧 daemon 收到的负载与从前逐字一致）。
    #[test]
    fn agent_event_interject_poll_defaults_false_and_omitted() {
        let json = r#"{"type":"agentEvent","agent":"claude","event":"activity","session_id":"s1"}"#;
        let msg: ClientMsg = serde_json::from_str(json).unwrap();
        match msg {
            ClientMsg::AgentEvent {
                interject_poll,
                silent: false,
                parent_session_id: None,
                sub_label: None,
                ..
            } => assert!(!interject_poll),
            other => panic!("unexpected: {:?}", other),
        }
        let out = serde_json::to_string(&ClientMsg::AgentEvent {
            agent: "claude".into(),
            event: "activity".into(),
            session_id: "s1".into(),
            pid: None,
            hint_pid: None,
            cwd: None,
            transcript_path: None,
            launch_id: None,
            prompt_sha256: None,
            ts: 0,
            tool: None,
            interject_poll: false,
            failed: false,
            observation: None,
            stop_drain: false,
            stop_gate: false,
            title: None,
            clear_title: false,
            session_candidate: None,
            mcp_codex_result: false,
            silent: false,
            parent_session_id: None,
            sub_label: None,
        })
        .unwrap();
        assert!(!out.contains("interject_poll"));
        assert!(!out.contains("stop_drain"));
        assert!(!out.contains("failed"));
        assert!(!out.contains("clear_title"));
        assert!(!out.contains("session_candidate"));
        // true 时带字段。
        let out = serde_json::to_string(&ClientMsg::AgentEvent {
            agent: "claude".into(),
            event: "activity".into(),
            session_id: "s1".into(),
            pid: None,
            hint_pid: None,
            cwd: None,
            transcript_path: None,
            launch_id: None,
            prompt_sha256: None,
            ts: 0,
            tool: None,
            interject_poll: true,
            failed: false,
            observation: None,
            stop_drain: false,
            stop_gate: false,
            title: None,
            clear_title: false,
            session_candidate: None,
            mcp_codex_result: false,
            silent: false,
            parent_session_id: None,
            sub_label: None,
        })
        .unwrap();
        assert!(out.contains(r#""interject_poll":true"#));
    }

    /// `failed` is optional both ways: a report without it means "not failed", and an event that
    /// did not fail serializes exactly as before.
    #[test]
    fn agent_event_failed_defaults_false_and_is_sent_only_when_set() {
        let old = r#"{"type":"agentEvent","agent":"claude","event":"turn-end","session_id":"s1"}"#;
        match serde_json::from_str::<ClientMsg>(old).unwrap() {
            ClientMsg::AgentEvent { failed, .. } => assert!(!failed),
            other => panic!("unexpected: {:?}", other),
        }
        let new = r#"{"type":"agentEvent","agent":"claude","event":"turn-end","session_id":"s1","failed":true}"#;
        match serde_json::from_str::<ClientMsg>(new).unwrap() {
            ClientMsg::AgentEvent { failed, .. } => assert!(failed),
            other => panic!("unexpected: {:?}", other),
        }
        let out = serde_json::to_string(&ClientMsg::AgentEvent {
            agent: "claude".into(),
            event: "turn-end".into(),
            session_id: "s1".into(),
            pid: None,
            hint_pid: None,
            cwd: None,
            transcript_path: None,
            launch_id: None,
            prompt_sha256: None,
            ts: 0,
            tool: None,
            interject_poll: false,
            failed: true,
            observation: None,
            stop_drain: false,
            stop_gate: false,
            title: None,
            clear_title: false,
            session_candidate: None,
            mcp_codex_result: false,
            silent: false,
            parent_session_id: None,
            sub_label: None,
        })
        .unwrap();
        assert!(out.contains(r#""failed":true"#));
    }

    #[test]
    fn agent_event_set_title_fields_are_optional_and_roundtrip() {
        let old = r#"{"type":"agentEvent","agent":"codex","event":"set-title","session_id":"s1"}"#;
        match serde_json::from_str::<ClientMsg>(old).unwrap() {
            ClientMsg::AgentEvent {
                title,
                clear_title,
                session_candidate,
                ..
            } => {
                assert_eq!(title, None);
                assert!(!clear_title);
                assert_eq!(session_candidate, None);
            }
            other => panic!("unexpected: {:?}", other),
        }
        let msg = ClientMsg::AgentEvent {
            agent: "antigravity".into(),
            event: "set-title".into(),
            session_id: String::new(),
            pid: None,
            hint_pid: Some(42),
            cwd: None,
            transcript_path: None,
            launch_id: None,
            prompt_sha256: None,
            ts: 0,
            tool: None,
            interject_poll: false,
            failed: false,
            observation: None,
            stop_drain: false,
            stop_gate: false,
            title: Some("Refactor IPC".into()),
            clear_title: false,
            session_candidate: Some("cand-1".into()),
            mcp_codex_result: false,
            silent: false,
            parent_session_id: None,
            sub_label: None,
        };
        let wire = serde_json::to_string(&msg).unwrap();
        assert!(wire.contains(r#""title":"Refactor IPC""#));
        assert!(wire.contains(r#""session_candidate":"cand-1""#));
        assert!(!wire.contains("clear_title"));
        assert!(!wire.contains("mcp_codex_result"));
        assert!(!wire.contains("silent"));
        assert!(!wire.contains("parent_session_id"));
        assert!(!wire.contains("sub_label"));
    }

    /// 插话裁决帧序列化往返（action 小写；text 缺省为空串）。
    #[test]
    fn interject_decision_roundtrip() {
        let json = serde_json::to_string(&ServerMsg::InterjectDecision {
            control: None,
            action: InterjectAction::Hold,
            text: String::new(),
            attachments: Vec::new(),
            interjections: Vec::new(),
        })
        .unwrap();
        assert!(json.contains(r#""action":"hold""#));
        assert!(!json.contains("interjections"));
        // hook 侧解析（text 缺省）。
        let back: ServerMsg =
            serde_json::from_str(r#"{"type":"interjectDecision","action":"message","text":"停"}"#)
                .unwrap();
        match back {
            ServerMsg::InterjectDecision {
                action,
                text,
                interjections,
                ..
            } => {
                assert_eq!(action, InterjectAction::Message);
                assert_eq!(text, "停");
                assert!(interjections.is_empty());
            }
            other => panic!("unexpected: {:?}", other),
        }
        let none: ServerMsg =
            serde_json::from_str(r#"{"type":"interjectDecision","action":"none"}"#).unwrap();
        assert!(matches!(
            none,
            ServerMsg::InterjectDecision {
                action: InterjectAction::None,
                ..
            }
        ));
    }

    #[test]
    fn structured_interjection_frame_is_readable_by_an_old_hook() {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "camelCase")]
        enum OldFrame {
            InterjectDecision {
                action: InterjectAction,
                text: String,
                #[serde(default)]
                attachments: Vec<FileAttachment>,
            },
        }

        let entry = crate::models::Interjection {
            in_reply_to: Some("old note".into()),
            message: "new reply".into(),
            ..Default::default()
        };
        let frame = serde_json::to_string(&ServerMsg::InterjectDecision {
            control: None,
            action: InterjectAction::Message,
            text: entry.message.clone(),
            attachments: Vec::new(),
            interjections: vec![entry.clone()],
        })
        .unwrap();
        let OldFrame::InterjectDecision {
            action,
            text,
            attachments,
        } = serde_json::from_str(&frame).unwrap();
        assert_eq!(action, InterjectAction::Message);
        assert_eq!(text, entry.message);
        assert!(attachments.is_empty());
        let ServerMsg::InterjectDecision { interjections, .. } =
            serde_json::from_str(&frame).unwrap()
        else {
            panic!("expected an interjection decision");
        };
        assert_eq!(interjections, vec![entry]);
    }

    /// 插话客户端消息序列化往返（composer 登记 / 提交 / 撤回 / 查询）。
    #[test]
    fn interject_client_msgs_roundtrip() {
        let msgs = [
            ClientMsg::InterjectComposer {
                session_id: "s1".into(),
            },
            ClientMsg::InterjectSubmit {
                operation_id: None,
                expected_revision: None,

                session_id: "s1".into(),
                text: "调整方向".into(),
                attachments: Vec::new(),
            },
            ClientMsg::InterjectAppend {
                operation_id: None,

                session_id: "s1".into(),
                text: "马上提问".into(),
                attachments: Vec::new(),
            },
            ClientMsg::InterjectClear {
                session_id: "s1".into(),
            },
            ClientMsg::InterjectQuery {
                editable: false,
                session_id: "s1".into(),
            },
        ];
        for m in msgs {
            let json = serde_json::to_string(&m).unwrap();
            let back: ClientMsg = serde_json::from_str(&json).unwrap();
            assert_eq!(
                std::mem::discriminant(&back),
                std::mem::discriminant(&m),
                "roundtrip variant mismatch: {json}"
            );
        }
    }

    #[test]
    fn agent_message_wire_shape_is_stable_and_files_are_optional() {
        // What the console sends today: no `files` key at all must still be a valid message.
        let json = r#"{"type":"agentMessage","message":{"id":"m1","kind":"cursor","sessionId":"s1","text":"hi"}}"#;
        let ClientMsg::AgentMessage { message } = serde_json::from_str(json).unwrap() else {
            panic!("not an agentMessage");
        };
        assert_eq!(message.id, "m1");
        assert_eq!(message.kind, crate::agents::AgentKind::Cursor);
        assert_eq!(message.session_id, "s1");
        assert!(message.files.is_empty());
        let answer = ServerMsg::AgentMessage {
            result: Ok(serde_json::json!({"status": "accepted"})),
        };
        assert_eq!(
            serde_json::to_value(&answer).unwrap(),
            serde_json::json!({"type": "agentMessage", "result": {"Ok": {"status": "accepted"}}})
        );
    }

    /// The escalation flag is sent only when set, and a task from an older client still parses.
    #[test]
    fn task_request_escalate_flag_is_optional_on_the_wire() {
        let legacy = r#"{
          "message":{"text":"done","files":[]},
          "questions":[{"message":"continue?","predefinedOptions":[]}],
          "isMarkdown":true,
          "source":"Codex",
          "lang":"en"
        }"#;
        let mut task: TaskRequest = serde_json::from_str(legacy).unwrap();
        assert!(!task.escalate);
        assert!(!serde_json::to_string(&task).unwrap().contains("escalate"));
        task.escalate = true;
        let serialized = serde_json::to_string(&task).unwrap();
        assert!(serialized.contains(r#""escalate":true"#));
        let back: TaskRequest = serde_json::from_str(&serialized).unwrap();
        assert!(back.escalate);
        assert!(back.escalation_reason.is_none());
        task.escalate = false;
        task.escalation_reason = Some("The task is complete".into());
        let value = serde_json::to_value(&task).unwrap();
        assert!(value.get("escalate").is_none());
        assert_eq!(value["escalationReason"], "The task is complete");
        let back: TaskRequest = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(back.escalation_reason, task.escalation_reason);
        // An older daemon ignores the additive reason and does not see an unchecked true flag.
        #[derive(serde::Deserialize)]
        struct OldEscalation {
            #[serde(default)]
            escalate: bool,
        }
        assert!(
            !serde_json::from_value::<OldEscalation>(value)
                .unwrap()
                .escalate
        );
    }

    /// An answer from a popup without the quick-reply menu carries no directive; one with it
    /// round-trips, and the optional field never shows up when unset.
    #[test]
    fn answer_directive_is_optional_and_round_trips() {
        let legacy = r#"{"type":"answer","request_id":"r1","action":"send","answers":[]}"#;
        let ClientMsg::Answer { directive, .. } = serde_json::from_str(legacy).unwrap() else {
            panic!("not an answer");
        };
        assert!(directive.is_none());

        let msg = ClientMsg::Answer {
            request_id: "r1".into(),
            action: ChannelAction::Send,
            answers: Vec::new(),
            directive: None,
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        };
        assert!(!serde_json::to_string(&msg).unwrap().contains("directive"));

        let msg = ClientMsg::Answer {
            request_id: "r1".into(),
            action: ChannelAction::Send,
            answers: Vec::new(),
            directive: Some(crate::daemon::away::Directive {
                kind: crate::daemon::away::DirectiveKind::Away,
                scope: crate::daemon::away::Scope::Session,
                note: Some("back at 3".into()),
            }),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(
            json.contains(r#""directive":{"kind":"away","scope":"session","note":"back at 3"}"#)
        );
        let ClientMsg::Answer { directive, .. } = serde_json::from_str(&json).unwrap() else {
            panic!("not an answer");
        };
        assert_eq!(directive.unwrap().note.as_deref(), Some("back at 3"));
    }

    /// Notes on the message ride along with the answer as an optional field: an answer without
    /// them parses and serializes exactly as before, so the protocol number does not change.
    #[test]
    fn answer_annotations_are_optional_and_round_trip() {
        let legacy = r#"{"type":"answer","request_id":"r1","action":"send","answers":[]}"#;
        let ClientMsg::Answer { annotations, .. } = serde_json::from_str(legacy).unwrap() else {
            panic!("not an answer");
        };
        assert!(annotations.is_empty());

        let none = ClientMsg::Answer {
            request_id: "r1".into(),
            action: ChannelAction::Send,
            answers: Vec::new(),
            directive: None,
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        };
        assert!(!serde_json::to_string(&none)
            .unwrap()
            .contains("annotations"));

        let some = ClientMsg::Answer {
            request_id: "r1".into(),
            action: ChannelAction::Send,
            answers: Vec::new(),
            directive: None,
            annotations: vec![crate::annotations::UserAnnotation {
                quote: "the passage".into(),
                note: "why?".into(),
            }],
            attachment_annotations: Vec::new(),
            wake: false,
        };
        let json = serde_json::to_string(&some).unwrap();
        assert!(json.contains(r#""annotations":[{"quote":"the passage","note":"why?"}]"#));
        let ClientMsg::Answer { annotations, .. } = serde_json::from_str(&json).unwrap() else {
            panic!("not an answer");
        };
        assert_eq!(annotations[0].note, "why?");
    }

    #[test]
    fn answer_wake_preserves_legacy_bytes_and_round_trips_opt_in() {
        let legacy = r#"{"type":"answer","request_id":"r1","action":"send","answers":[]}"#;
        let answer: ClientMsg = serde_json::from_str(legacy).unwrap();
        assert!(matches!(answer, ClientMsg::Answer { wake: false, .. }));
        assert_eq!(serde_json::to_string(&answer).unwrap(), legacy);
        let explicit = legacy.replace("\"answers\":[]", "\"answers\":[],\"wake\":true");
        let answer: ClientMsg = serde_json::from_str(&explicit).unwrap();
        assert!(matches!(answer, ClientMsg::Answer { wake: true, .. }));
        assert_eq!(serde_json::to_string(&answer).unwrap(), explicit);
    }

    #[test]
    fn agent_resolved_reply_mode_is_additive_and_lowercase() {
        let legacy = r#"{"type":"agentResolved","request_id":"r1","kind":"claude","pid":42}"#;
        let resolved: ServerMsg = serde_json::from_str(legacy).unwrap();
        assert!(matches!(
            resolved,
            ServerMsg::AgentResolved {
                reply_mode: None,
                ..
            }
        ));
        assert_eq!(serde_json::to_string(&resolved).unwrap(), legacy);
        let frame = ServerMsg::AgentResolved {
            request_id: Some("r1".into()),
            kind: None,
            pid: None,
            launch_id: None,
            reply_mode: Some(crate::models::ReplyMode::Wake),
        };
        assert_eq!(serde_json::to_value(frame).unwrap()["replyMode"], "wake");
    }

    /// The away operation and its reply keep a stable wire shape (tray, CLI and phone share it).
    #[test]
    fn away_messages_round_trip() {
        use crate::daemon::away::{AwayOp, AwaySnapshot, SessionSetting};

        let ops = [
            AwayOp::State,
            AwayOp::Start { note: None },
            AwayOp::Start {
                note: Some("lunch".into()),
            },
            AwayOp::End,
            AwayOp::Session {
                session_key: "sid:abc".into(),
                setting: SessionSetting::Mute,
                note: None,
            },
        ];
        for op in ops {
            let json = serde_json::to_string(&ClientMsg::Away { op: op.clone() }).unwrap();
            let ClientMsg::Away { op: back } = serde_json::from_str(&json).unwrap() else {
                panic!("not an away op: {json}");
            };
            assert_eq!(back, op, "{json}");
        }
        assert_eq!(
            serde_json::to_value(ClientMsg::Away { op: AwayOp::End }).unwrap(),
            serde_json::json!({"type": "away", "op": {"op": "end"}})
        );

        let reply = ServerMsg::Away {
            snapshot: AwaySnapshot::default(),
        };
        let json = serde_json::to_string(&reply).unwrap();
        let ServerMsg::Away { snapshot } = serde_json::from_str(&json).unwrap() else {
            panic!("not an away reply: {json}");
        };
        assert!(!snapshot.is_away());
    }

    fn extract_enum_variants(source: &str, enum_name: &str) -> Vec<String> {
        let marker = format!("pub enum {enum_name}");
        let start = source
            .find(&marker)
            .unwrap_or_else(|| panic!("missing `{marker}` in ipc/mod.rs"));
        let rest = &source[start..];
        let open = rest.find('{').expect("enum opening brace");
        let body = &rest[open + 1..];
        let mut variants = Vec::new();
        let mut depth: i32 = 0;
        for line in body.lines() {
            let trimmed = line.trim();
            if depth == 0 && trimmed.starts_with('}') {
                break;
            }
            if trimmed.starts_with("//") || trimmed.starts_with("#[") {
                continue;
            }
            if depth == 0 {
                let ident: String = trimmed
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if ident.starts_with(|c: char| c.is_ascii_uppercase()) {
                    variants.push(ident);
                }
            }
            for ch in trimmed.chars() {
                if ch == '{' {
                    depth += 1;
                } else if ch == '}' {
                    depth -= 1;
                }
            }
        }
        variants
    }

    #[test]
    fn plain_focus_stays_compatible_and_settings_targets_round_trip() {
        let plain = serde_json::json!({"type":"focusRequest","request_id":"one"});
        let request: ClientMsg = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), plain);
        let plain = serde_json::json!({"type":"focusPopup","request_id":""});
        let message: ServerMsg = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(serde_json::to_value(message).unwrap(), plain);
        for target in ["", "remote/ios#channel-ios#open"] {
            let request = ClientMsg::FocusRequest {
                request_id: String::new(),
                settings_tab: Some(target.into()),
            };
            let wire = serde_json::to_value(request).unwrap();
            assert!(matches!(serde_json::from_value::<ClientMsg>(wire).unwrap(),
                ClientMsg::FocusRequest { settings_tab: Some(address), .. } if address == target));
        }
    }

    /// Enforce PROTOCOL_VERSION wire compatibility automatically:
    /// - Additive optional fields with `#[serde(default)]` keep PROTOCOL_VERSION unchanged.
    /// - Adding a new ClientMsg/ServerMsg variant that older peers can receive, or breaking
    ///   existing minimal v7 payloads, must bump PROTOCOL_VERSION and update this contract test.
    #[test]
    fn protocol_v7_wire_contract_is_frozen() {
        assert_eq!(
            PROTOCOL_VERSION, 7,
            "PROTOCOL_VERSION changed; update the golden variant list and wire payload fixtures below"
        );
        let prod = include_str!("mod.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("ipc/mod.rs has production source");

        let expected_client = vec![
            "DesktopV7",
            "PopupHostHelloV7",
            "DesktopHello",
            "Recover",
            "CodexDesktop",
            "CursorDesktop",
            "AntigravityDesktop",
            "AntigravitySidecar",
            "DshHost",
            "PiHost",
            "RexDock",
            "DshOperation",
            "AgentMessage",
            "SessionEdit",
            "Hello",
            "Status",
            "Stop",
            "Submit",
            "SubmitConfirm",
            "GuiHello",
            "PopupHostHello",
            "PopupRows",
            "PopupHostIdle",
            "GuiWarmReady",
            "PopupReady",
            "PopupFocused",
            "PopupDismissed",
            "Detect",
            "Answer",
            "ConfirmAnswer",
            "ConfirmReady",
            "AgentEvent",
            "McpInstanceRegister",
            "GrokBindingPending",
            "GrokBindingClaim",
            "AgentsSubscribe",
            "AgentsFocus",
            "TraySubscribe",
            "RefreshUpdateState",
            "FocusRequest",
            "AgentForceIdle",
            "InterjectComposer",
            "InterjectSubmit",
            "InterjectAppend",
            "InterjectClear",
            "InterjectQuery",
            "PermissionRules",
            "Ios",
            "Away",
            "ActivatePopupSlot",
            "RegisterLaunch",
            "CancelLaunch",
        ];
        assert_eq!(
            extract_enum_variants(prod, "ClientMsg"),
            expected_client,
            "ClientMsg variants changed: prove older peers never receive the change or bump PROTOCOL_VERSION"
        );

        let expected_server = vec![
            "DesktopV7",
            "Recovery",
            "CodexDesktop",
            "CursorDesktop",
            "AntigravityDesktop",
            "AntigravitySidecar",
            "DshHost",
            "PiHost",
            "RexDock",
            "DshOperation",
            "AgentMessage",
            "SessionEdit",
            "HelloAck",
            "Status",
            "Stopping",
            "Draining",
            "Error",
            "Accepted",
            "ConfirmAccepted",
            "Warn",
            "Final",
            "ConfirmFinal",
            "ConfirmFallback",
            "Detected",
            "Show",
            "PopupSessionTitle",
            "PopupHostAccepted",
            "PopupHostIdleAck",
            "PopupHostShutdown",
            "PopupSubmissionAck",
            "PresentPopup",
            "Cancel",
            "ConfigChanged",
            "UpdateState",
            "AgentResolved",
            "AgentsState",
            "AgentDetail",
            "TrayState",
            "FocusPopup",
            "InterjectDecision",
            "GrokBindingClaim",
            "InterjectState",
            "PermissionRules",
            "Ios",
            "Away",
        ];
        assert_eq!(
            extract_enum_variants(prod, "ServerMsg"),
            expected_server,
            "ServerMsg variants changed: prove older peers never receive the change or bump PROTOCOL_VERSION"
        );

        // Minimal v7 peer payloads must continue to deserialize without optional fields.
        let minimal_client_frames = [
            r#"{"type":"status"}"#,
            r#"{"type":"stop"}"#,
            r#"{"type":"away","op":{"op":"state"}}"#,
            r#"{"type":"away","op":{"op":"start"}}"#,
            r#"{"type":"away","op":{"op":"end"}}"#,
            r#"{"type":"away","op":{"op":"session","sessionKey":"sid:1","setting":"away"}}"#,
            r#"{"type":"answer","request_id":"r1","action":"send","answers":[]}"#,
        ];
        for raw in minimal_client_frames {
            let _: ClientMsg = serde_json::from_str(raw)
                .unwrap_or_else(|e| panic!("minimal v7 ClientMsg broke ({raw}): {e}"));
        }

        let minimal_server_frames = [
            r#"{"type":"helloAck","protocolVersion":7,"daemonVersion":"0.19.1","status":"ok"}"#,
            r#"{"type":"popupHostAccepted","generation":1,"recovered":false}"#,
            r#"{"type":"away","snapshot":{"global":null,"sessions":[]}}"#,
            r#"{"type":"agentResolved","request_id":"r1"}"#,
        ];
        for raw in minimal_server_frames {
            let _: ServerMsg = serde_json::from_str(raw)
                .unwrap_or_else(|e| panic!("minimal v7 ServerMsg broke ({raw}): {e}"));
        }
    }
}
