//! `ask` 工具：把 MCP 入参翻译成 `AskHuman …` argv，spawn 子进程复用既有 ask 流程，把子进程
//! 的**文本结果区块原样透传**为 `TextContent`，并将人类回复中的图片读回为 `ImageContent` 一并返回。
//!
//! 关键点：
//! - 子进程用 Tokio `Command` 运行 —— stdin 被置空、stdout/stderr 被捕获，因此**不会**污染本
//!   server 的 STDIO MCP 协议流；`kill_on_drop(true)` + 对 rmcp `CancellationToken` 的 `select!`
//!   保证 MCP 调用被客户端取消时子进程随之终止，进而让 daemon 从 CLI socket EOF 取消在途请求。
//! - **输出契约与 CLI 完全一致**（同一份字节）：`[selected_options]` / `[user_input]` / `[files]` /
//!   `[status]` 区块与多题 `# Qn` 分组直达模型，不再声明 output schema、不再返回 structuredContent
//!   （token 成本对比与决策见 spec `docs/specs/mcp.md` D5）。图片路径从 `[files]` 区块解析。
//!
//! ## 取消语义（为何必须 await token，而不能只靠 drop future）
//!
//! rmcp 收到 `notifications/cancelled` 时**只** `cancel()` 该 request 的 `CancellationToken`，
//! **不会** abort / drop 已 spawn 的 tool handler。因此仅设 `kill_on_drop` 而不 `select!` token
//! 时，`ask` 会继续 await 子进程，弹窗与 IM 卡成为孤儿。token 取消路径必须显式 `kill` 子进程。

use base64::Engine;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ProtocolVersion, RequestMetaObject,
    ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{tool, tool_handler, tool_router, ErrorData as McpError, RoleServer, ServerHandler};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

use super::agents::{AgentsParams, AGENTS_DESCRIPTION};
use super::todo::{
    TodoAddParams, TodoCompleteParams, TodoListParams, TodoParams, TodoUpdateParams,
    TODO_DESCRIPTION,
};

const CODEX_TURN_METADATA_KEY: &str = "x-codex-turn-metadata";
const CODEX_THREAD_SOURCE_KEY: &str = "thread_source";
/// Thread origins whose AskHuman calls must be silently rejected. `system` is the label used by
/// ambient/background threads up to ChatGPT.app 26.7xx; `ambient_suggestions` replaced it in
/// 26.721+. Unknown origins are allowed through (fail-open) but leave a "passed" audit line.
/// Shared with the Codex stop-confirmation guard in `crate::agents::stop`.
pub(crate) const CODEX_BLOCKED_THREAD_SOURCES: [&str; 2] = ["system", "ambient_suggestions"];
const CODEX_BLOCKED_THREAD_MESSAGE: &str =
    "AskHuman is disabled for this Codex system-generated background thread.\n\
Do not retry or contact the human; finish the host-requested non-interactive output directly.";

fn codex_thread_source(metadata: &Value) -> Option<&str> {
    metadata.as_object()?.get(CODEX_THREAD_SOURCE_KEY)?.as_str()
}

fn is_blocked_thread_source(source: &str) -> bool {
    CODEX_BLOCKED_THREAD_SOURCES.contains(&source)
}

/// Codex attaches trusted per-turn context under this namespaced `_meta` entry for every MCP call.
/// Older versions may encode the inner value as JSON text, so both representations are accepted.
fn codex_turn_metadata(meta: &RequestMetaObject) -> Option<Value> {
    let turn_metadata = meta.0.get(CODEX_TURN_METADATA_KEY)?;
    match turn_metadata {
        Value::Object(_) => Some(turn_metadata.clone()),
        Value::String(encoded) => serde_json::from_str::<Value>(encoded).ok(),
        _ => None,
    }
}

fn metadata_id<'a>(metadata: &'a Value, snake_case: &str, camel_case: &str) -> Option<&'a str> {
    metadata
        .get(snake_case)
        .or_else(|| metadata.get(camel_case))
        .and_then(Value::as_str)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CodexTurnIdentity {
    session_id: String,
    turn_id: String,
}

fn codex_turn_identity(meta: &RequestMetaObject) -> Option<CodexTurnIdentity> {
    let metadata = codex_turn_metadata(meta)?;
    let session_id = metadata_id(&metadata, "session_id", "sessionId")?
        .trim()
        .to_string();
    let turn_id = metadata_id(&metadata, "turn_id", "turnId")?
        .trim()
        .to_string();
    if session_id.is_empty() || turn_id.is_empty() {
        return None;
    }
    Some(CodexTurnIdentity {
        session_id,
        turn_id,
    })
}

fn codex_turn_aborted_line(line: &[u8], turn_id: &str) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        return false;
    };
    if value.get("type").and_then(Value::as_str) != Some("event_msg") {
        return false;
    }
    let payload = value.get("payload").unwrap_or(&Value::Null);
    payload.get("type").and_then(Value::as_str) == Some("turn_aborted")
        && payload.get("turn_id").and_then(Value::as_str) == Some(turn_id)
}

/// Codex 0.147 can abandon a tools/call locally on Ctrl+C without emitting MCP
/// `notifications/cancelled`. Its rollout still records an exact, durable `turn_aborted` event.
/// Tail that one turn's rollout as a fallback and cancel only this child request. Native MCP
/// cancellation remains the primary protocol path; non-Codex clients never start this monitor.
fn start_codex_turn_abort_monitor(
    meta: &RequestMetaObject,
    cancel: CancellationToken,
) -> Option<AbortOnDropHandle<()>> {
    let identity = codex_turn_identity(meta)?;
    let path = crate::agents::title::transcript_path(
        crate::agents::AgentKind::Codex,
        &identity.session_id,
    )?;
    // Capture the offset synchronously before spawning the blocking AskHuman child. This avoids
    // missing a very fast Ctrl+C between child launch and the monitor's first scheduled poll.
    let offset = std::fs::metadata(&path).ok()?.len();
    Some(AbortOnDropHandle::new(tokio::spawn(async move {
        watch_codex_turn_abort(path, offset, identity.turn_id, cancel).await;
    })))
}

async fn watch_codex_turn_abort(
    path: PathBuf,
    mut offset: u64,
    turn_id: String,
    cancel: CancellationToken,
) {
    let mut pending = Vec::new();
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let Ok(metadata) = tokio::fs::metadata(&path).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if metadata.len() < offset {
            offset = 0;
            pending.clear();
        }
        if metadata.len() == offset {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }

        let Ok(mut file) = tokio::fs::File::open(&path).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if file.seek(std::io::SeekFrom::Start(offset)).await.is_err() {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        let mut appended = Vec::new();
        let Ok(read) = file.read_to_end(&mut appended).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        offset = offset.saturating_add(read as u64);
        pending.extend_from_slice(&appended);

        let mut consumed = 0;
        for (index, byte) in pending.iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            let line = &pending[consumed..index];
            consumed = index + 1;
            if codex_turn_aborted_line(line, &turn_id) {
                crate::daemon::lifecycle::log_runtime_event(
                    "mcp_tool",
                    "codex_turn_abort_detected",
                    None,
                );
                cancel.cancel();
                return;
            }
        }
        if consumed > 0 {
            pending.drain(..consumed);
        }
    }
}

/// Guard decision + audit label for one call: `(action, reason)`. `None` means the call does not
/// carry the Codex `_meta` namespace at all (non-Codex client; nothing to guard or audit).
fn codex_guard_action_reason(meta: &RequestMetaObject) -> Option<(&'static str, &'static str)> {
    meta.0.get(CODEX_TURN_METADATA_KEY)?;
    let Some(metadata) = codex_turn_metadata(meta) else {
        return Some(("passed", "codex_turn_metadata_unreadable"));
    };
    Some(match codex_thread_source(&metadata) {
        Some(source) if is_blocked_thread_source(source) => {
            ("suppressed", "codex_blocked_thread_source")
        }
        Some(_) => ("passed", "codex_thread_source_passed"),
        None => ("passed", "codex_thread_source_missing"),
    })
}

/// Result returned to a delegated (non-interactive) Codex run that calls an AskHuman tool anyway.
/// Phrased for the model: there is no human to wait for, so it must not retry or escalate.
const CODEX_DELEGATED_MESSAGE: &str =
    "AskHuman is not used in this non-interactive Codex run. No human is attending it. \
Do not retry or contact the human; continue the task and return the result directly.";

/// Codex session id of this tool call: the turn metadata carries it; the plain `_meta` keys are
/// the fallback. It is the same id the SessionStart hook sees, so it keys the delegated marker.
fn codex_session_id<'a>(
    meta: &'a RequestMetaObject,
    metadata: Option<&'a Value>,
) -> Option<&'a str> {
    metadata
        .and_then(|metadata| metadata_id(metadata, "session_id", "sessionId"))
        .or_else(|| meta.0.get("sessionId").and_then(Value::as_str))
        .or_else(|| meta.0.get("threadId").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

/// Runtime guard for Codex-originated calls, evaluated before any side effect (popup, IM push,
/// todo write). Blocked thread sources and delegated runs (a marker written by the SessionStart
/// hook, see `crate::agents::delegated`) get an error result plus a "suppressed" audit line; every
/// other Codex call proceeds but leaves a "passed" audit line carrying the observed
/// `thread_source`, so a future host-side label rename shows up in `daemon.log` instead of
/// failing open invisibly.
///
/// `todo_list` does not call this: it only reads, and a delegated run listing todos changes nothing.
pub(super) fn codex_thread_guard(meta: &RequestMetaObject, tool: &str) -> Option<CallToolResult> {
    silent_session_guard(meta, tool)
        .or_else(|| codex_thread_guard_with(meta, tool, &crate::agents::delegated::marker_silenced))
}

fn silent_error(
    agent: Option<&str>,
    sid: Option<&str>,
    tool: &str,
    reason: &str,
) -> CallToolResult {
    crate::agents::silent::log_suppressed("mcp_tool", agent, sid, Some(tool), reason);
    CallToolResult::error(vec![ContentBlock::text(
        crate::agents::silent::SILENT_MESSAGE,
    )])
}

pub(super) fn silent_session_guard(meta: &RequestMetaObject, tool: &str) -> Option<CallToolResult> {
    let metadata = codex_turn_metadata(meta);
    let sid = codex_session_id(meta, metadata.as_ref());
    let reason = crate::agents::silent::env_silent_reason().or_else(|| {
        crate::agents::silent::marker_silenced(crate::agents::AgentKind::Codex, sid?)
    })?;
    Some(silent_error(sid.map(|_| "codex"), sid, tool, reason))
}

pub(super) fn silent_binding_guard(
    binding: Option<&crate::context_binding::AgentBinding>,
    tool: &str,
) -> Option<CallToolResult> {
    let binding = binding?;
    let kind = crate::agents::AgentKind::parse(&binding.agent_kind)?;
    let reason = crate::agents::silent::marker_silenced(kind, &binding.session_id)?;
    Some(silent_error(
        Some(kind.as_str()),
        Some(&binding.session_id),
        tool,
        reason,
    ))
}

fn codex_thread_guard_with(
    meta: &RequestMetaObject,
    tool: &str,
    delegated_marker: &dyn Fn(&str) -> Option<String>,
) -> Option<CallToolResult> {
    let (action, reason) = codex_guard_action_reason(meta)?;
    let metadata = codex_turn_metadata(meta);
    let metadata = metadata.as_ref();
    let session_id = codex_session_id(meta, metadata);
    // The thread-source verdict wins; only calls it lets through are checked for a delegated run.
    let delegated_reason = (action == "passed")
        .then(|| session_id.and_then(delegated_marker))
        .flatten();
    let (action, reason, message) = match delegated_reason {
        Some(reason) => ("suppressed", reason, CODEX_DELEGATED_MESSAGE),
        None => (action, reason.to_string(), CODEX_BLOCKED_THREAD_MESSAGE),
    };
    crate::daemon::lifecycle::log_guard_audit(crate::daemon::lifecycle::GuardAudit {
        component: "mcp_tool",
        action,
        reason: &reason,
        tool: Some(tool),
        agent: Some("codex"),
        thread_source: metadata.and_then(|metadata| codex_thread_source(metadata)),
        session_id,
        thread_id: metadata.and_then(|metadata| metadata_id(metadata, "thread_id", "threadId")),
        turn_id: metadata.and_then(|metadata| metadata_id(metadata, "turn_id", "turnId")),
    });
    (action == "suppressed").then(|| CallToolResult::error(vec![ContentBlock::text(message)]))
}

/// Runtime guard silencing MCP calls from an external host's delegated child sessions across all
/// agents (spec `agent-profiles-and-host-guards`, L3 / P6). Checks both the MCP server's own
/// environment (the host's thread-id variable) and the session-keyed marker written by hooks
/// (for shared MCP processes).
pub(super) fn delegated_child_guard(
    binding: Option<&crate::context_binding::AgentBinding>,
    tool: &str,
) -> Option<CallToolResult> {
    if let Some(blocked) = silent_binding_guard(binding, tool) {
        return Some(blocked);
    }
    let reason = crate::agents::external_host::env_delegated_reason().or_else(|| {
        let binding = binding?;
        let kind = crate::agents::AgentKind::parse(&binding.agent_kind)?;
        crate::agents::external_host::marker_silenced(kind, &binding.session_id)
    })?;
    crate::agents::external_host::log_suppressed(
        "mcp_tool",
        binding.map(|b| b.agent_kind.as_str()),
        binding.map(|b| b.session_id.as_str()),
        Some(tool),
        reason,
    );
    Some(CallToolResult::error(vec![ContentBlock::text(
        crate::agents::external_host::DELEGATED_MESSAGE,
    )]))
}

/// Suppresses `ask` and `whats_next` when Cursor wakes up after a turn already ended
/// (for example due to a post-turn background-shell or subagent completion) without a new user prompt.
fn cursor_post_end_wakeup_guard(
    binding: Option<&crate::context_binding::AgentBinding>,
    tool: &str,
) -> Option<CallToolResult> {
    let suppress = crate::config::AppConfig::load_without_secrets()
        .cursor_desktop
        .suppress_background_completion_follow_up;
    cursor_post_end_wakeup_guard_with(
        binding,
        tool,
        suppress,
        &crate::paths::state_dir(),
        &|sid| crate::agents::title::transcript_path(crate::agents::AgentKind::Cursor, sid),
    )
}

fn cursor_post_end_wakeup_guard_with(
    binding: Option<&crate::context_binding::AgentBinding>,
    tool: &str,
    suppress_enabled: bool,
    state_dir: &Path,
    transcript_lookup: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<CallToolResult> {
    if !suppress_enabled {
        return None;
    }
    let binding = binding?;
    if binding.agent_kind != "cursor" || binding.session_id.trim().is_empty() {
        return None;
    }
    let tp = transcript_lookup(&binding.session_id);
    let decision = crate::cursor_bg::post_end_wakeup_decision_in(
        state_dir,
        &binding.session_id,
        tp.as_deref(),
    );
    crate::cursor_bg::PostEndAudit {
        component: "mcp_tool",
        block_action: "suppressed",
        tool: Some(tool),
        session_id: &binding.session_id,
        thread_id: None,
        turn_id: None,
    }
    .log(&decision);
    if !decision.block {
        return None;
    }
    Some(CallToolResult::success(vec![ContentBlock::text(
        crate::cursor_bg::post_end_askhuman_silent_receipt(),
    )]))
}

// Old clients can still send a bool; expose only strings in the model-facing schema. A legacy
// true is forwarded without a reason so the daemon can guide it and retain anti-lockout counting.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EscalationInput {
    Reason(String),
    Legacy(bool),
}

impl EscalationInput {
    fn argument_value(&self) -> Option<Value> {
        match self {
            Self::Reason(reason) => Some(Value::String(reason.clone())),
            Self::Legacy(true) => Some(Value::Bool(true)),
            Self::Legacy(false) => None,
        }
    }

    fn push_arg(&self, argv: &mut Vec<String>) {
        match self {
            // The equals form also preserves reasons that start with '-' and explicit empties.
            Self::Reason(reason) => argv.push(format!("--escalate={reason}")),
            Self::Legacy(true) => argv.push("--escalate".into()),
            Self::Legacy(false) => {}
        }
    }
}

// `ask` 工具的入参（MCP 入参 schema 由 schemars 从本结构派生）。结构体级注释用 `//` 以免泄漏进对外
// schema 的 description；字段级 `///` 才是给 agent 读的描述，须为英文。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AskParams {
    /// Shared context/description shown above all questions, rendered as Markdown
    /// (GitHub-flavored: headings, lists, code blocks, tables, links, etc.). When no
    /// `questions` are given, this text itself becomes the single question. With
    /// `whats_next` it is your completion report; with `no_reply` it is the note.
    #[serde(default)]
    pub message: Option<String>,
    /// One or more questions to ask the human.
    #[serde(default)]
    pub questions: Option<Vec<AskQuestion>>,
    /// Optional file paths (images, documents, or self-contained .html/.htm previews) to attach to what the human sees.
    #[serde(default)]
    pub files: Option<Vec<String>>,
    /// Why this request must reach the user now. Use only as instructed by an AskHuman away reply.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub escalate: Option<EscalationInput>,
    /// End-of-task handoff. Explicit background-check exceptions in the applicable interaction
    /// protocol do not require this handoff. Use it only after the current task is fully complete,
    /// to request a separate next task; use normal questions for anything within the current task.
    /// The human replies with the next task (start it immediately), or approves ending — only then
    /// may you end it. The question is fixed, so this cannot be combined with `questions` or `no_reply`.
    #[serde(default, rename = "whats_next")]
    pub whats_next: Option<WhatsNextSpec>,
    /// Send `message` (and `files`) as a note while you keep working: returns immediately, no reply
    /// expected.
    // The agent-facing name of the note flag. The wire and stored field is still `async`
    // (`TaskRequest.async`, history entries, the iOS wire), and old sessions still send `async`.
    #[serde(default, rename = "no_reply", alias = "async")]
    pub no_reply: Option<bool>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    session_token: Option<String>,
}

// The `whats_next` parameter of `ask`: the one special question (fixed text, exclusive).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
pub struct WhatsNextSpec {
    /// Optional predefined options the human may pick from; here they are your suggested next
    /// tasks. NEVER include an end, stop, or no-more-work option: AskHuman adds the ending choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<AskOption>>,
    /// Optional prompt for a fresh follow-up session launched in the same Rex tab when the human
    /// chooses "Approve & Hand Off". Supplying `handoff_prompt` or `handoff_cmd` adds the
    /// "Approve & Hand Off" terminal option alongside "End this turn".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_prompt: Option<String>,
    /// Optional command to launch the fresh follow-up session in the same Rex tab when the human
    /// chooses "Approve & Hand Off". When omitted and `handoff_prompt` is set, AskHuman starts a
    /// fresh session of the calling Agent CLI with `handoff_prompt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_cmd: Option<String>,
}

// Input for `set_session_title` (same effect as CLI `AskHuman agents title`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionTitleParams {
    /// Short plain label of the conversation's current task: about 8-24 characters (or 3-7
    /// words), in the human's language, without paths, secrets, quotation marks or trailing
    /// punctuation.
    pub title: String,
    /// When true, remove the title AskHuman holds for this conversation (`title` is then ignored).
    #[serde(default)]
    pub clear: Option<bool>,
    /// Only when AskHuman requests a Codex Desktop rename. Report applied with the returned
    /// title, protected for a manually named thread, or unavailable if the tool is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_result: Option<crate::agents::title_sync::CodexTitleResult>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    session_token: Option<String>,
}

// Input of the legacy `whats_next` tool (spec todo-whats-next D2). The handoff is now the
// `whats_next` parameter of `ask` (docs/specs/ask-call-shapes.md D9); the tool is no longer listed
// but stays callable (D13), so a session that already knows it keeps working. These field docs are
// not shown to anyone any more.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNextParams {
    /// Optional completion report shown to the human above the fixed "What should we do
    /// next?" question, rendered as Markdown.
    #[serde(default)]
    pub message: Option<String>,
    /// Optional concrete next-task suggestions. NEVER include an end, stop, or no-more-work option;
    /// AskHuman adds the ending choice. Omit this field when you have no task to suggest. Options
    /// appear before project todos; the human can select multiple tasks. `recommended` renders
    /// the same emphasis as in `ask`.
    #[serde(default)]
    pub options: Option<Vec<AskOption>>,
    /// Optional file paths (e.g. a report or summary document) to attach to what the human sees.
    #[serde(default)]
    pub files: Option<Vec<String>>,
    /// Why this request must reach the user now. Use only as instructed by an AskHuman away reply.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub escalate: Option<EscalationInput>,
    #[serde(
        default,
        rename = "handoff_prompt",
        skip_serializing_if = "Option::is_none"
    )]
    pub handoff_prompt: Option<String>,
    #[serde(
        default,
        rename = "handoff_cmd",
        skip_serializing_if = "Option::is_none"
    )]
    pub handoff_cmd: Option<String>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    session_token: Option<String>,
}

// Managed hooks may add the private session token after model generation.
// The token is deliberately absent from tools/list.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ShowLastParams {
    /// How many recent completed AskHuman exchanges to recover (1–10). Defaults to 1.
    #[serde(default)]
    pub count: Option<u32>,
    /// Specific note ID to recover (exclusive with `count`).
    #[serde(default)]
    pub note_id: Option<String>,
    /// Return full message text inline without truncation. Defaults to false.
    #[serde(default)]
    pub full: Option<bool>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    session_token: Option<String>,
}

// 单个问题。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
pub struct AskQuestion {
    /// The question text.
    pub question: String,
    /// Optional predefined options the human may pick from.
    #[serde(default)]
    pub options: Option<Vec<AskOption>>,
}

// 单个选项。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
pub struct AskOption {
    /// The option label.
    pub text: String,
    /// Mark this option as recommended (rendered with emphasis).
    #[serde(default)]
    pub recommended: bool,
}

/// MCP server：暴露提问、handoff、session recovery 与 Todo 管理工具。
#[derive(Clone)]
pub struct AskServer {
    tool_router: ToolRouter<Self>,
    /// Delegated Codex run (`codex exec` / `review`): the catalog is empty and the instance is not
    /// registered, so AskHuman looks exactly like an integration that is not installed. Decided
    /// once at process start; Codex fixes a server's tool catalog after the connection is made.
    hidden: bool,
    /// Whether the `ask` tool offers `no_reply` (Agent notes, docs/specs/agent-notes.md D24). Decided
    /// once at process start for the same reason as `hidden`.
    notes: bool,
    mcp_instance_id: String,
    project: String,
    // Resolve once before updates unlink the running image. On Linux, current_exe()
    // would then return a nonexistent " (deleted)" path instead of the new CLI.
    executable: Result<PathBuf, String>,
}

/// Hop budget for the ancestor probe that decides [`AskServer::hidden`]: AskHuman → codex, with a
/// little room for wrappers.
const DELEGATED_PROBE_HOPS: usize = 6;

/// Whether this MCP process belongs to a delegated Codex run whose AskHuman tools must stay
/// hidden. `codex exec` / `review` is recognized by the nearest Agent ancestor's subcommand; app-
/// server based delegated runs cannot be recognized from here (no `CODEX_*` in the environment, no
/// originator in `_meta`) and are handled per call by the marker guard.
fn delegated_run_hides_tools(
    allowed: bool,
    nearest: Option<crate::agents::detect::AgentInvocation>,
) -> bool {
    !allowed && nearest.is_some_and(|invocation| invocation.is_delegated_codex_command())
}

fn this_process_is_silent_env() -> bool {
    if cfg!(test) {
        return false;
    }
    crate::agents::silent::env_is_silent()
}

fn this_process_is_delegated_exec() -> bool {
    // Unit tests run wherever the developer runs them (possibly inside `codex exec` itself), so the
    // real process tree must never decide whether the test server has tools.
    if cfg!(test) {
        return false;
    }
    let allowed = crate::integrations::agent_delegated::allowed(crate::agents::AgentKind::Codex);
    if allowed {
        return false;
    }
    delegated_run_hides_tools(
        allowed,
        crate::agents::detect::nearest_agent_invocation(std::process::id(), DELEGATED_PROBE_HOPS),
    )
}

const SHOW_LAST_NOTE_ID_SENTENCE: &str = " Pass `note_id` to recover a note by ID.";

/// The sentence of the `ask` description that offers `no_reply`; it is the last one.
const ASK_NO_REPLY_SENTENCE: &str = " Set `no_reply: true` to send `message` (and `files`) as a non-blocking note that needs no answer; it returns immediately.";
/// The clause of the `message` description that names `no_reply`. Without notes the sentence ends
/// after `whats_next`.
const MESSAGE_NO_REPLY_CLAUSE: &str = "; with `no_reply` it is the note.";
/// The words of the `whats_next` description that name `no_reply`; without notes they are dropped.
const WHATS_NEXT_NO_REPLY_WORDS: &str = " or `no_reply`";

/// Tools that are still callable but no longer listed: the handoff is a parameter of `ask` now
/// (docs/specs/ask-call-shapes.md D13), and the four `todo_*` tools became actions of `todo`
/// (docs/specs/todo-collaboration.md D2, I3).
const UNLISTED_TOOLS: &[&str] = &[
    "whats_next",
    "todo_add",
    "todo_list",
    "todo_update",
    "todo_complete",
];

/// Whether this MCP process offers `no_reply` on `ask`. Unit tests run wherever the developer runs
/// them, so the real config must never decide what their server offers.
fn this_process_offers_notes() -> bool {
    cfg!(test) || crate::config::AppConfig::agent_notes_enabled()
}

/// What `ask` checks before it starts the CLI child. With notes off `no_reply` is not part of this
/// tool, so it is not judged as a note: the call is checked like one that never mentioned it, and
/// the CLI child then refuses `--no-reply` as the unknown option it is
/// (docs/specs/agent-notes.md D24). `questions`, `whats_next` and `no_reply` each stand for a
/// different kind of call, so at most one of them is set (docs/specs/ask-call-shapes.md D16).
fn check_ask_params(params: &AskParams, notes: bool) -> Result<(), McpError> {
    let has_questions = params
        .questions
        .as_ref()
        .map(|q| !q.is_empty())
        .unwrap_or(false);
    let has_message = params
        .message
        .as_ref()
        .map(|m| !m.trim().is_empty())
        .unwrap_or(false);
    let handoff = params.whats_next.is_some();
    if notes && params.no_reply == Some(true) {
        // A note is not a question. The CLI rejects the same combinations, but saying so here shows the
        // Agent the reason instead of a bare exit code from the child process.
        let has_files = params
            .files
            .as_ref()
            .map(|f| !f.is_empty())
            .unwrap_or(false);
        let has_escalation = params
            .escalate
            .as_ref()
            .and_then(EscalationInput::argument_value)
            .is_some();
        if has_questions || handoff || has_escalation {
            return Err(McpError::invalid_params(
                "`no_reply` sends a note that needs no answer, so it cannot be combined with `questions`, `whats_next` or `escalate`",
                None,
            ));
        }
        if !has_message && !has_files {
            return Err(McpError::invalid_params(
                "`no_reply` requires `message` or `files`",
                None,
            ));
        }
    } else if handoff {
        if has_questions {
            return Err(McpError::invalid_params(
                if notes {
                    "`whats_next` is the end-of-task handoff with a fixed question, so it cannot be combined with `questions` or `no_reply`"
                } else {
                    "`whats_next` is the end-of-task handoff with a fixed question, so it cannot be combined with `questions`"
                },
                None,
            ));
        }
        if let Some(spec) = params.whats_next.as_ref() {
            validate_handoff_fields(spec.handoff_prompt.as_deref(), spec.handoff_cmd.as_deref())?;
        }
    } else if !has_questions && !has_message {
        return Err(McpError::invalid_params(
            "ask requires `message`, at least one entry in `questions`, or `whats_next`",
            None,
        ));
    }
    Ok(())
}

/// Takes `set_session_title` out of the catalog.
fn withdraw_session_title(router: &mut ToolRouter<AskServer>) {
    router.map.remove(SET_SESSION_TITLE_TOOL);
}

const SET_SESSION_TITLE_TOOL: &str = "set_session_title";

/// Hide all note parameters and their documentation when notes are off (D24).
fn withdraw_no_reply(router: &mut ToolRouter<AskServer>) {
    for (tool, property, sentence) in [
        ("ask", "no_reply", ASK_NO_REPLY_SENTENCE),
        ("show_last", "note_id", SHOW_LAST_NOTE_ID_SENTENCE),
    ] {
        let Some(route) = router.map.get_mut(tool) else {
            continue;
        };
        if let Some(rest) = route
            .attr
            .description
            .as_deref()
            .and_then(|text| text.strip_suffix(sentence))
        {
            route.attr.description = Some(rest.to_string().into());
        }
        let schema = std::sync::Arc::make_mut(&mut route.attr.input_schema);
        if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            properties.remove(property);
            if tool == "ask" {
                rewrite_property_description(properties, "message", MESSAGE_NO_REPLY_CLAUSE, ".");
                rewrite_property_description(
                    properties,
                    "whats_next",
                    WHATS_NEXT_NO_REPLY_WORDS,
                    "",
                );
            }
        }
    }
}

/// Replaces `from` with `to` in the description of one schema property, if it has that text.
fn rewrite_property_description(
    properties: &mut serde_json::Map<String, Value>,
    property: &str,
    from: &str,
    to: &str,
) {
    let Some(description) = properties
        .get_mut(property)
        .and_then(|schema| schema.get_mut("description"))
    else {
        return;
    };
    if let Some(text) = description.as_str() {
        *description = Value::String(text.replace(from, to));
    }
}

#[tool_router(router = tool_router)]
impl AskServer {
    pub fn new() -> Self {
        let mut server = Self::with_features(
            this_process_is_silent_env() || this_process_is_delegated_exec(),
            this_process_offers_notes(),
        );
        // Apply both switches to one snapshot. Tests choose their own catalog.
        if !cfg!(test) {
            let config = crate::config::AppConfig::load_without_secrets();
            if !config.session_title.enabled() {
                withdraw_session_title(&mut server.tool_router);
            }
            server.configure_collaboration(config.agent_collaboration.enabled());
        }
        server
    }

    pub(super) fn configure_collaboration(&mut self, enabled: bool) {
        if !enabled {
            self.tool_router.map.remove("agents");
        }
    }

    fn with_features(hidden: bool, notes: bool) -> Self {
        let mut tool_router = if hidden {
            ToolRouter::new()
        } else {
            Self::tool_router()
        };
        if !notes {
            withdraw_no_reply(&mut tool_router);
        }
        Self {
            tool_router,
            hidden,
            notes,
            mcp_instance_id: uuid::Uuid::new_v4().to_string(),
            project: crate::development::session::active()
                .ok()
                .flatten()
                .map(|profile| crate::project::detect_from(&profile.worktree))
                .or_else(|| {
                    std::env::current_dir()
                        .ok()
                        .map(|cwd| crate::project::detect_from(&cwd))
                })
                .unwrap_or_default(),
            executable: crate::executable::launch_path().map_err(|error| error.to_string()),
        }
    }

    /// The tools `tools/list` offers: all the routed ones except [`UNLISTED_TOOLS`].
    fn listed_tools(&self) -> Vec<rmcp::model::Tool> {
        self.tool_router
            .list_all()
            .into_iter()
            .filter(|tool| !UNLISTED_TOOLS.contains(&tool.name.as_ref()))
            .collect()
    }

    pub async fn register_instance(&self) {
        if self.hidden {
            return;
        }
        register_mcp_instance(
            self.mcp_instance_id.clone(),
            self.project.clone(),
            std::process::id(),
        )
        .await;
    }

    /// Ask the human a question (or several) and block until they reply.
    #[tool(
        name = "ask",
        description = "Ask the human operator one or more questions and wait (possibly for a long \
time) until they reply. Use this whenever you need a decision, clarification, review, approval, or \
any input that only the human can provide. Provide `message` for free-form questions (Markdown; \
```` ```html preview ```` draws inline HTML, so run `AskHuman help html` in a shell before writing \
one), or `questions` for structured choices. Each \
`questions` item requires `question`; each nested \
`options` item requires `text` and may set `recommended` to true. Example: \
`{\"questions\":[{\"question\":\"Continue?\",\"options\":[{\"text\":\"Yes\",\"recommended\":true}]}]}`. \
The reply is plain text in labeled blocks: `[selected_options]`, `[user_input]`, `[files]` (paths \
of files the human attached), `[user_annotations]` (the human's notes on passages of your message: \
a quoted passage `> …` followed by the note), and `[status]` (present on cancel or for a replayed \
earlier answer — follow its instructions). Answers to multiple questions come back grouped under `# Q1`, `# Q2`, \
… separated by `---`. Images the human attaches are also returned as image content. Set `whats_next` \
instead of `questions` for the end-of-task handoff (see that field). Set `no_reply: true` to send \
`message` (and `files`) as a non-blocking note that needs no answer; it returns immediately.",
        // Truthful hints that also let Codex-style clients skip per-call approval
        // (their default treats missing destructive/open_world hints as true):
        // asking the operator destroys nothing and reaches no external world.
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn ask(
        &self,
        Parameters(params): Parameters<AskParams>,
        context: RequestContext<RoleServer>,
        // rmcp extracts the per-request token; cancelled when the client sends
        // `notifications/cancelled` (timeout / user stop / host abort). Not human dismiss.
        cancel: CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        if let Some(blocked) = codex_thread_guard(&context.meta, "ask") {
            return Ok(blocked);
        }
        check_ask_params(&params, self.notes)?;
        self.run_cli_call(
            "ask",
            params.session_token.as_deref(),
            ask_arguments_value(&params),
            build_argv(&params),
            &context,
            cancel,
        )
        .await
    }

    /// The end-of-task handoff as its own tool, from before it became the `whats_next` parameter of
    /// `ask`. It is not listed any more ([`UNLISTED_TOOLS`]) but stays callable, with exactly the
    /// behavior of `ask` plus `whats_next`, for sessions that already know it
    /// (docs/specs/ask-call-shapes.md D13).
    #[tool(
        name = "whats_next",
        description = "Legacy form of `ask` with the `whats_next` parameter.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn whats_next(
        &self,
        Parameters(params): Parameters<WhatsNextParams>,
        context: RequestContext<RoleServer>,
        cancel: CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        if let Some(blocked) = codex_thread_guard(&context.meta, "whats_next") {
            return Ok(blocked);
        }
        self.run_cli_call(
            "whats_next",
            params.session_token.as_deref(),
            whats_next_arguments_value(&params),
            build_whats_next_argv(&params),
            &context,
            cancel,
        )
        .await
    }

    /// Runs one call of `ask` (or of the legacy `whats_next` tool) through the CLI: resolve the
    /// binding, let the guards that answer for the call have their say, run the child and turn its
    /// output into the tool result. The two tools only differ in the argv they build.
    async fn run_cli_call(
        &self,
        tool: &str,
        session_token: Option<&str>,
        public_arguments: Value,
        argv: Vec<String>,
        context: &RequestContext<RoleServer>,
        cancel: CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        let binding = self
            .resolve_binding(&context.meta, session_token, tool, &public_arguments)
            .await;
        if let Some(blocked) = delegated_child_guard(binding.as_ref(), tool) {
            return Ok(blocked);
        }
        if let Some(suppressed) = cursor_post_end_wakeup_guard(binding.as_ref(), tool) {
            return Ok(suppressed);
        }
        let command = self.child_command(&argv, binding.as_ref())?;
        let call_cancel = cancel.child_token();
        let turn_abort_monitor = start_codex_turn_abort_monitor(&context.meta, call_cancel.clone());
        let output_result = capture_output(command, call_cancel).await;
        drop(turn_abort_monitor);
        let output = match output_result {
            Ok(o) => o,
            Err(CaptureError::Cancelled) => {
                // Caller abort — not a human cancel. Do not invent answers or action:"cancel".
                return Ok(CallToolResult::error(vec![ContentBlock::text(
                    "AskHuman request was cancelled by the MCP client (not by the human).",
                )]));
            }
            Err(CaptureError::Io(e)) => {
                return Err(McpError::internal_error(
                    format!("failed to spawn AskHuman: {e}"),
                    None,
                ));
            }
        };

        // Text result blocks (answer and cancel alike; a cancel is a `[status]` block) pass
        // through unchanged. Empty output or a non-zero exit code means a system-level error
        // (for example the daemon is unreachable): report it as is_error and pass stderr through,
        // so the model does not mistake it for the human's answer.
        let stdout = String::from_utf8_lossy(&output.stdout);
        let text = stdout.trim();
        if !output.status.success() || text.is_empty() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let msg = ask_failure_message(output.status.code(), &stderr);
            return Ok(CallToolResult::error(vec![ContentBlock::text(msg)]));
        }

        Ok(text_result_with_images(text))
    }

    /// Recover recent completed AskHuman exchange(s) for the current Agent session.
    #[tool(
        name = "show_last",
        description = "Recover recent AskHuman exchanges and the latest User Prompt for this session. \
Call after context summarization/compaction or when prior details are uncertain. Optional `count` \
(1–10, default 1) sets the number of exchanges. Set `full` to true for untruncated inline text. Pass `note_id` to recover a note by ID.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn show_last(
        &self,
        Parameters(params): Parameters<ShowLastParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(blocked) = codex_thread_guard(&context.meta, "show_last") {
            return Ok(blocked);
        }
        let note_id = match show_last_note_id(&params, self.notes) {
            Ok(id) => id,
            Err(error) => return Ok(CallToolResult::error(vec![ContentBlock::text(error)])),
        };
        let count = params.count.unwrap_or(1) as usize;
        if let Err(error) = crate::show_last::validate_count(count) {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                error.to_string(),
            )]));
        }
        let public_arguments = show_last_arguments_value(&params);
        let binding = self
            .resolve_binding(
                &context.meta,
                params.session_token.as_deref(),
                "show_last",
                &public_arguments,
            )
            .await;
        if let Some(blocked) = delegated_child_guard(binding.as_ref(), "show_last") {
            return Ok(blocked);
        }
        let transcript = binding.as_ref().map(|b| crate::show_last::TranscriptHint {
            agent_kind: b.agent_kind.clone(),
            session_id: b.session_id.clone(),
        });
        let scope = show_last_scope(binding, &self.mcp_instance_id, &self.project);
        let full = params.full.unwrap_or(false);
        let result = match note_id {
            Some(id) => crate::show_last::recover_note(&scope, &id, full),
            None => crate::show_last::recover(
                &scope,
                count,
                crate::show_last::Surface::Mcp,
                transcript.as_ref(),
                full,
            ),
        };
        match result {
            Ok(output) => Ok(CallToolResult::success(vec![ContentBlock::text(output)])),
            Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(
                error.to_string(),
            )])),
        }
    }

    #[tool(
        name = "agents",
        description = AGENTS_DESCRIPTION,
        input_schema = AgentsParams::input_schema()
    )]
    async fn agents(
        &self,
        Parameters(params): Parameters<AgentsParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        self.run_agents(params, &context).await
    }

    /// The project's todo queue (same queue as CLI `AskHuman todo`); the `action` picks what to do.
    /// The work is in `mcp/todo.rs`.
    #[tool(
        name = "todo",
        description = TODO_DESCRIPTION,
        // No action destroys anything: `done` moves a todo to the history, where the human can restore it,
        // and an Agent may remove only the attachments an Agent added.
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn todo(
        &self,
        Parameters(params): Parameters<TodoParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let public_arguments = todo_arguments_value(&params);
        self.run_todo("todo", public_arguments, params, &context)
            .await
    }

    // The four tools below are what `todo` replaced. They stay callable under their old names for the
    // sessions that learned them, but are not listed ([`UNLISTED_TOOLS`]); each turns its call into the
    // equivalent `todo` request.

    /// Old `todo_add`: `todo` with `action: add`.
    #[tool(
        name = "todo_add",
        description = "Old form of `todo` with `action: \"add\"`.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn todo_add(
        &self,
        Parameters(params): Parameters<TodoAddParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let public_arguments = todo_arguments_value(&params);
        self.run_todo("todo_add", public_arguments, params.into(), &context)
            .await
    }

    /// Name the current conversation (same command as CLI `AskHuman agents title`).
    #[tool(
        name = "set_session_title",
        description = "Name the current conversation with a short, plain label of its task (about \
8-24 characters, in the human's language, no paths or secrets). Call it when the first concrete \
task becomes clear and again only when the user's overall goal changes, never for follow-ups. It updates the \
title AskHuman shows for this conversation, the terminal tab or multiplexer window around the \
agent, and the agent's own conversation list where that is supported. Best effort: it needs no \
retry, and a result that starts with `skipped` is not an error. Set `clear` to true to remove the \
title AskHuman holds. Follow a Codex Desktop handoff only when requested. If the title is \
protected, stop automatically naming this conversation.",
        // Renaming is idempotent and touches only the human's own windows and records.
        annotations(destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn set_session_title(
        &self,
        Parameters(params): Parameters<SetSessionTitleParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(blocked) = codex_thread_guard(&context.meta, SET_SESSION_TITLE_TOOL) {
            return Ok(blocked);
        }
        if params.clear == Some(true) && params.codex_result.is_some() {
            return Err(McpError::invalid_params(
                "clear and codexResult are mutually exclusive",
                None,
            ));
        }
        let request = if params.clear == Some(true) {
            crate::agents::title_sync::Request::Clear
        } else {
            match crate::agents::title_sync::clean_title(&params.title) {
                Some(title) => crate::agents::title_sync::Request::Set(title),
                None => {
                    return Err(McpError::invalid_params(
                        "set_session_title requires a non-empty `title`",
                        None,
                    ));
                }
            }
        };
        let binding = self
            .resolve_binding(
                &context.meta,
                params.session_token.as_deref(),
                SET_SESSION_TITLE_TOOL,
                &todo_arguments_value(&params),
            )
            .await;
        if let Some(blocked) = delegated_child_guard(binding.as_ref(), SET_SESSION_TITLE_TOOL) {
            return Ok(blocked);
        }
        let text = tokio::task::spawn_blocking(move || {
            apply_session_title(request, binding, params.codex_result)
        })
        .await
        .map_err(|error| {
            McpError::internal_error(format!("set_session_title task failed: {error}"), None)
        })?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    /// Old `todo_list`: `todo` with `action: list`.
    #[tool(
        name = "todo_list",
        description = "Old form of `todo` with `action: \"list\"`.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn todo_list(
        &self,
        Parameters(params): Parameters<TodoListParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let public_arguments = todo_arguments_value(&params);
        self.run_todo("todo_list", public_arguments, params.into(), &context)
            .await
    }

    /// Old `todo_update`: `todo` with `action: update`.
    #[tool(
        name = "todo_update",
        description = "Old form of `todo` with `action: \"update\"`.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn todo_update(
        &self,
        Parameters(params): Parameters<TodoUpdateParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let public_arguments = todo_arguments_value(&params);
        self.run_todo("todo_update", public_arguments, params.into(), &context)
            .await
    }

    /// Old `todo_complete`: `todo` with `action: done`.
    #[tool(
        name = "todo_complete",
        description = "Old form of `todo` with `action: \"done\"`.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn todo_complete(
        &self,
        Parameters(params): Parameters<TodoCompleteParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let public_arguments = todo_arguments_value(&params);
        self.run_todo("todo_complete", public_arguments, params.into(), &context)
            .await
    }

    pub(super) async fn project_for_binding(
        &self,
        binding: Option<crate::context_binding::AgentBinding>,
    ) -> String {
        let fallback = self.project.clone();
        tokio::task::spawn_blocking(move || {
            binding
                .map(|binding| {
                    crate::project::for_session(
                        Some(&binding.agent_kind),
                        Some(&binding.session_id),
                        std::path::Path::new(&fallback),
                    )
                })
                .unwrap_or(fallback)
        })
        .await
        .unwrap_or_else(|_| self.project.clone())
    }

    fn child_command(
        &self,
        argv: &[String],
        binding: Option<&crate::context_binding::AgentBinding>,
    ) -> Result<tokio::process::Command, McpError> {
        let executable = self.executable.as_ref().map_err(|error| {
            McpError::internal_error(format!("cannot locate AskHuman executable: {error}"), None)
        })?;
        crate::development::routing::guard_fixture_program(executable.as_os_str())
            .map_err(|error| McpError::internal_error(error.to_string(), None))?;
        let mut command = tokio::process::Command::new(executable);
        command.args(argv);
        self.configure_child(&mut command, binding);
        Ok(command)
    }

    fn configure_child(
        &self,
        command: &mut tokio::process::Command,
        binding: Option<&crate::context_binding::AgentBinding>,
    ) {
        // Native session env inherited when this long-lived MCP process started may belong to an
        // older conversation. Only explicit per-call binding is authoritative.
        for kind in [
            crate::agents::AgentKind::Claude,
            crate::agents::AgentKind::Codex,
            crate::agents::AgentKind::Cursor,
            crate::agents::AgentKind::Grok,
            crate::agents::AgentKind::Pi,
            crate::agents::AgentKind::Antigravity,
        ] {
            command.env_remove(crate::agents::detect::session_id_env_var(kind));
        }
        command
            .env(crate::cli::FROM_MCP_ENV, "1")
            .env(
                crate::cli::MCP_INSTANCE_ID_ENV,
                self.mcp_instance_id.as_str(),
            )
            .env_remove(crate::cli::MCP_AGENT_KIND_ENV)
            .env_remove(crate::cli::MCP_AGENT_SESSION_ID_ENV);
        if let Some(binding) = binding {
            command
                .env(crate::cli::MCP_AGENT_KIND_ENV, &binding.agent_kind)
                .env(crate::cli::MCP_AGENT_SESSION_ID_ENV, &binding.session_id);
        }
    }

    pub(super) async fn resolve_binding(
        &self,
        meta: &RequestMetaObject,
        token: Option<&str>,
        tool_name: &str,
        public_arguments: &Value,
    ) -> Option<crate::context_binding::AgentBinding> {
        if let Some(binding) = resolve_direct_binding(meta, token, tool_name) {
            return Some(binding);
        }
        let (agent_kind, session_id) = claim_side_channel_binding(
            self.mcp_instance_id.clone(),
            self.project.clone(),
            tool_name.to_string(),
            crate::context_binding::canonical_tool_arguments_sha256(tool_name, public_arguments)?,
            std::process::id(),
        )
        .await?;
        Some(crate::context_binding::AgentBinding {
            agent_kind,
            session_id,
        })
    }
}

/// Canonical public arguments used by the side-channel binding (Grok, DeepSeek Harness).
pub(crate) fn todo_arguments_value(params: &impl Serialize) -> Value {
    let mut value = serde_json::to_value(params).expect("todo arguments are serializable");
    if let Some(object) = value.as_object_mut() {
        object.remove(crate::context_binding::HIDDEN_TOKEN_FIELD);
        object.retain(|_, value| !value.is_null());
    }
    value
}

/// This server may have outlived the conversation its environment names. The terminal it runs in
/// is the same for every conversation it serves, but an Antigravity conversation id is not, so the
/// Antigravity layer is kept only for the conversation the call is bound to.
fn antigravity_for_call(
    env: Option<crate::agents::title_sync::AntigravityEnv>,
    binding: Option<&crate::context_binding::AgentBinding>,
) -> Option<crate::agents::title_sync::AntigravityEnv> {
    env.filter(|env| {
        binding.is_some_and(|binding| {
            binding.agent_kind == "antigravity" && binding.session_id == env.conversation_id
        })
    })
}

/// Run one `set_session_title` call: the local layers of this process and the daemon, for the
/// conversation the call is bound to. Blocking; returns the text the model sees.
fn apply_session_title(
    request: crate::agents::title_sync::Request,
    binding: Option<crate::context_binding::AgentBinding>,
    codex_result: Option<crate::agents::title_sync::CodexTitleResult>,
) -> String {
    use crate::agents::title_sync;
    let cfg = match crate::config::AppConfig::try_load_without_secrets() {
        Ok(app) => app.session_title,
        Err(error) => {
            return format!(
                "✗ config: {}",
                crate::client::diagnostics::error_detail(&error, crate::i18n::Lang::En)
            );
        }
    };
    if !cfg.enabled() {
        return "skipped: disabled".into();
    }
    let mut locals = title_sync::Locals::from_process();
    locals.antigravity = antigravity_for_call(locals.antigravity.take(), binding.as_ref());
    let caller = title_sync::Caller {
        codex_result,
        mcp_codex_result: true,
        agent_kind: binding
            .as_ref()
            .map(|binding| binding.agent_kind.clone())
            .or_else(|| {
                crate::agents::detect::detect_invoking_agent().map(|kind| kind.as_str().to_string())
            }),
        session_id: binding.map(|binding| binding.session_id),
        session_candidate: None,
        hint_pid: crate::agents::detect::parent_pid(std::process::id()),
    };
    // The person chose this session's title in AskHuman: no layer is touched, the Agent is told so.
    if let Some(report) = caller.pinned_report() {
        return report.lines().join("\n");
    }
    let ask = |request: title_sync::Publication<'_>| title_sync::ask_daemon(&caller, request);
    let report = title_sync::apply(
        &request,
        &cfg,
        &locals,
        &title_sync::find_outermost_tty,
        Some(&ask),
        false,
    );
    report.lines().join("\n")
}

fn show_last_note_id(params: &ShowLastParams, notes: bool) -> Result<Option<String>, String> {
    let Some(raw) = params.note_id.as_deref() else {
        return Ok(None);
    };
    if !notes {
        return Err("`note_id` requires Agent notes to be enabled".into());
    }
    if params.count.is_some() {
        return Err("`note_id` cannot be combined with `count`".into());
    }
    crate::show_last::validate_note_id(raw)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn show_last_scope(
    binding: Option<crate::context_binding::AgentBinding>,
    mcp_instance_id: &str,
    project: &str,
) -> crate::show_last::Scope {
    match binding {
        Some(binding) => crate::show_last::Scope::AgentSession {
            agent_kind: binding.agent_kind,
            session_id: binding.session_id,
        },
        None => crate::show_last::Scope::McpInstance {
            mcp_instance_id: mcp_instance_id.to_string(),
            project: project.to_string(),
        },
    }
}

/// Antigravity writes the conversation of every MCP call under these namespaced `_meta` keys; the
/// model cannot influence them.
const ANTIGRAVITY_META_CONVERSATION: &str = "antigravity.google/conversation_id";
const ANTIGRAVITY_META_ROOT_CONVERSATION: &str = "antigravity.google/root_conversation_id";
const ANTIGRAVITY_META_ARTIFACTS_DIR: &str = "antigravity.google/artifacts_dir";

/// The Antigravity session of a tool call. The session is the root conversation: a sub-agent's
/// conversation reports its root, so everything the sub-agents ask belongs to the one session
/// the human started. A call without the keys (an older host) binds nothing.
fn antigravity_binding(meta: &RequestMetaObject) -> Option<crate::context_binding::AgentBinding> {
    let uuid_at = |key: &str| {
        meta.0
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
    };
    let conversation_id = uuid_at(ANTIGRAVITY_META_CONVERSATION);
    let session_id = uuid_at(ANTIGRAVITY_META_ROOT_CONVERSATION).or(conversation_id)?;
    // Register the artifacts directory's transcript path (when present and structurally valid) so
    // `show_last` can locate transcripts in isolated ACP homes even if lifecycle hooks are off.
    if let (Some(conv), Some(artifacts_dir)) = (
        conversation_id,
        meta.0
            .get(ANTIGRAVITY_META_ARTIFACTS_DIR)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty()),
    ) {
        let candidate =
            Path::new(artifacts_dir).join(".system_generated/logs/transcript_full.jsonl");
        let _ = crate::agents::session_paths::register(
            crate::agents::AgentKind::Antigravity,
            &conv.hyphenated().to_string(),
            &candidate.to_string_lossy(),
            None,
        );
    }
    Some(crate::context_binding::AgentBinding {
        agent_kind: "antigravity".into(),
        session_id: session_id.hyphenated().to_string(),
    })
}

fn resolve_direct_binding(
    meta: &RequestMetaObject,
    token: Option<&str>,
    tool_name: &str,
) -> Option<crate::context_binding::AgentBinding> {
    // Codex overwrites this field with the current thread id on every tools/call.
    if let Some(session_id) = meta
        .0
        .get("threadId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| uuid::Uuid::parse_str(value).is_ok())
    {
        return Some(crate::context_binding::AgentBinding {
            agent_kind: "codex".into(),
            session_id: session_id.to_string(),
        });
    }
    if let Some(binding) = antigravity_binding(meta) {
        return Some(binding);
    }
    token.and_then(|token| crate::context_binding::consume_token(token, tool_name))
}

pub(crate) fn ask_arguments_value(params: &AskParams) -> Value {
    let mut object = serde_json::Map::new();
    if let Some(value) = &params.message {
        object.insert("message".into(), Value::String(value.clone()));
    }
    if let Some(value) = &params.questions {
        object.insert(
            "questions".into(),
            serde_json::to_value(value).expect("AskQuestion is serializable"),
        );
    }
    if let Some(value) = &params.files {
        object.insert(
            "files".into(),
            serde_json::to_value(value).expect("file paths are serializable"),
        );
    }
    if let Some(value) = params
        .escalate
        .as_ref()
        .and_then(EscalationInput::argument_value)
    {
        object.insert("escalate".into(), value);
    }
    if let Some(value) = &params.whats_next {
        object.insert(
            "whats_next".into(),
            serde_json::to_value(value).expect("WhatsNextSpec is serializable"),
        );
    }
    // Only a true flag is public: `false` and an omitted flag are the same call.
    if params.no_reply == Some(true) {
        object.insert("no_reply".into(), Value::Bool(true));
    }
    Value::Object(object)
}

/// Keep the default fingerprint stable for both omitted and false `full`.
pub(crate) fn show_last_arguments_value(params: &ShowLastParams) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(count) = params.count {
        map.insert("count".into(), Value::from(count));
    }
    if let Some(id) = &params.note_id {
        map.insert("note_id".into(), Value::String(id.clone()));
    }
    if params.full == Some(true) {
        map.insert("full".into(), Value::Bool(true));
    }
    Value::Object(map)
}

pub(crate) fn whats_next_arguments_value(params: &WhatsNextParams) -> Value {
    let mut object = serde_json::Map::new();
    if let Some(value) = &params.message {
        object.insert("message".into(), Value::String(value.clone()));
    }
    if let Some(value) = &params.options {
        object.insert(
            "options".into(),
            serde_json::to_value(value).expect("AskOption is serializable"),
        );
    }
    if let Some(value) = &params.files {
        object.insert(
            "files".into(),
            serde_json::to_value(value).expect("file paths are serializable"),
        );
    }
    if let Some(value) = params
        .escalate
        .as_ref()
        .and_then(EscalationInput::argument_value)
    {
        object.insert("escalate".into(), value);
    }
    if let Some(value) = &params.handoff_prompt {
        object.insert("handoff_prompt".into(), Value::String(value.clone()));
    }
    if let Some(value) = &params.handoff_cmd {
        object.insert("handoff_cmd".into(), Value::String(value.clone()));
    }
    Value::Object(object)
}

async fn register_mcp_instance(mcp_instance_id: String, project: String, server_pid: u32) {
    let parent_pid_hint = crate::agents::detect::parent_pid(std::process::id());
    crate::client::register_mcp_instance(mcp_instance_id, project, server_pid, parent_pid_hint)
        .await;
}

async fn claim_side_channel_binding(
    mcp_instance_id: String,
    project: String,
    tool_name: String,
    arguments_sha256: String,
    server_pid: u32,
) -> Option<(String, String)> {
    crate::client::claim_side_channel_binding(
        mcp_instance_id,
        project,
        tool_name,
        arguments_sha256,
        server_pid,
    )
    .await
}

/// Errors from [`capture_output`].
#[derive(Debug)]
pub(crate) enum CaptureError {
    /// MCP client cancelled the in-flight `tools/call` (`notifications/cancelled`).
    Cancelled,
    Io(std::io::Error),
}

fn ask_failure_message(code: Option<i32>, stderr: &str) -> String {
    let status = code.map_or_else(
        || "terminated by signal".into(),
        |code| format!("exit code {code}"),
    );
    let stderr = stderr.trim();
    let interrupted = matches!(code, Some(3) | None);
    let mut message = if !stderr.is_empty() {
        format!("AskHuman failed ({status}): {stderr}")
    } else if interrupted {
        format!("AskHuman ended without a daemon reply ({status}).")
    } else {
        format!("AskHuman produced no result ({status})")
    };
    if interrupted && !stderr.contains("show_last") && !stderr.contains("--show-last") {
        message.push_str(
            " The question may already have been delivered. Check show_last before retrying.",
        );
    }
    message
}

/// 捕获子进程输出，并把 **rmcp request CancellationToken** 与 **future drop** 都传播为子进程终止。
///
/// - Token 取消（`notifications/cancelled`）：abort 持有 `Child` 的 task → `kill_on_drop` 杀进程 →
///   CLI socket EOF → daemon `wait_cli_eof` 取消 popup / IM。rmcp **不会** drop handler，故必须
///   在此 `select!` token（不能假设 future 被 drop）。
/// - Future drop（测试 abort / 极端宿主杀任务）：同一 `kill_on_drop(true)` 兜底。
///
/// 子进程放进独立 task，是因为 `wait_with_output` 会 move `Child`，无法在 `select!` 另一臂再 `kill`。
pub(crate) async fn capture_output(
    mut command: tokio::process::Command,
    cancel: CancellationToken,
) -> Result<Output, CaptureError> {
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().map_err(CaptureError::Io)?;
    // AbortOnDropHandle: if this future is dropped without resolving (handler abort), the
    // child task is aborted → Child drop → kill_on_drop. Plain JoinHandle would detach.
    // Wrapped in Option so the cancel arm can take/drop it without fighting select! moves.
    let mut output_task = Some(AbortOnDropHandle::new(tokio::spawn(async move {
        child.wait_with_output().await
    })));

    tokio::select! {
        // Prefer cancel: if the client already abandoned the call, tear down even if the child
        // is about to exit with an orphaned answer nobody will read.
        biased;
        _ = cancel.cancelled() => {
            // Drop aborts the wait task → Child::drop → kill_on_drop → CLI socket EOF.
            drop(output_task.take());
            Err(CaptureError::Cancelled)
        }
        result = output_task.as_mut().unwrap() => {
            // Task finished (or aborted externally); disarm so Drop does not abort again.
            let _ = output_task.take();
            match result {
                Ok(Ok(output)) => Ok(output),
                Ok(Err(e)) => Err(CaptureError::Io(e)),
                Err(e) if e.is_cancelled() => Err(CaptureError::Cancelled),
                Err(e) => Err(CaptureError::Io(std::io::Error::other(e.to_string()))),
            }
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for AskServer {
    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        // Keep the established initialize lifecycle while upgrading the SDK's security fixes.
        std::borrow::Cow::Borrowed(ProtocolVersion::known_up_to(&ProtocolVersion::V_2025_11_25))
    }

    // What `#[tool_handler]` would generate, except that the tools in [`UNLISTED_TOOLS`] are left
    // out: they stay callable (`call_tool` still routes to them) but are not offered.
    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, McpError> {
        let supports_cache_hints = context
            .protocol_version()
            .is_some_and(|version| version >= rmcp::model::ProtocolVersion::V_2026_07_28);
        Ok(rmcp::model::ListToolsResult {
            result_type: Some(rmcp::model::ResultType::COMPLETE),
            tools: self.listed_tools(),
            meta: None,
            next_cursor: None,
            ttl_ms: supports_cache_hints.then_some(0),
            cache_scope: supports_cache_hints.then_some(rmcp::model::CacheScope::Public),
        })
    }

    fn get_info(&self) -> ServerConfig {
        // No experimental capabilities on purpose: Codex's own tool-catalog cache (in-process, one
        // entry per server identity) is left on. A delegated `codex exec` is a fresh process, so
        // its empty catalog is never shadowed by a catalog cached for an interactive thread.
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_protocol_version(ProtocolVersion::V_2025_11_25);
        // A hidden server advertises no tools, so it must not tell the model to call any.
        if !self.hidden {
            info = info.with_instructions(
            "AskHuman bridges the agent and a human operator. Call the `ask` tool whenever you \
need the human to decide, clarify, review, or approve something; it blocks until they reply. \
Call the `ask` tool with the `whats_next` parameter after completing the current task and before \
ending your turn to ask the human what to do next. Call `show_last` after context summarization \
when exact prior AskHuman details may be missing. Call the `todo` tool (`action: \"add\"`) when the \
human asks to record a deferred project todo.",
            );
        }
        // `from_build_env()` 的名字/版本来自 rmcp crate 自身，改成本应用的品牌名与版本。
        let mut implementation = Implementation::from_build_env();
        implementation.name = "AskHuman".to_string();
        implementation.version = env!("CARGO_PKG_VERSION").to_string();
        info.server_info = implementation;
        info
    }
}

/// 把 [`AskParams`] 翻译成 `AskHuman` 的 argv（不含程序名）。子进程保持默认**文本输出**，
/// 其结果区块即为对模型透传的最终文本（与 CLI 契约同一份字节）。
///
/// 纯函数，便于单测。注意：`message` 必须作为**首个**位置参数（CLI 只接受一个位置参数，且需在所有
/// `-q` 之前）。
fn build_argv(params: &AskParams) -> Vec<String> {
    let mut argv: Vec<String> = Vec::new();

    if let Some(message) = params.message.as_ref() {
        if !message.trim().is_empty() {
            argv.push(message.clone());
        }
    }

    // Passed on even with notes off, so the CLI refuses it as the unknown option it is then
    // (docs/specs/agent-notes.md D24). The CLI also still takes the old name, `--async`.
    if params.no_reply == Some(true) {
        argv.push("--no-reply".to_string());
    }

    // The handoff's own options are the leading `-o`s of the command line, before any `-q`.
    if let Some(handoff) = params.whats_next.as_ref() {
        argv.push("--whats-next".to_string());
        push_options(&mut argv, handoff.options.as_deref());
        push_handoff_args(
            &mut argv,
            handoff.handoff_prompt.as_deref(),
            handoff.handoff_cmd.as_deref(),
        );
    }

    if let Some(questions) = params.questions.as_ref() {
        for q in questions {
            argv.push("-q".to_string());
            argv.push(q.question.clone());
            push_options(&mut argv, q.options.as_deref());
        }
    }

    if let Some(files) = params.files.as_ref() {
        for f in files {
            argv.push("-f".to_string());
            argv.push(f.clone());
        }
    }

    if let Some(escalate) = &params.escalate {
        escalate.push_arg(&mut argv);
    }

    argv
}

/// Appends one `-o` (`-o!` for the recommended ones) per option.
fn push_options(argv: &mut Vec<String>, options: Option<&[AskOption]>) {
    for option in options.unwrap_or_default() {
        argv.push(if option.recommended { "-o!" } else { "-o" }.to_string());
        argv.push(option.text.clone());
    }
}

fn validate_handoff_fields(
    handoff_prompt: Option<&str>,
    handoff_cmd: Option<&str>,
) -> Result<(), McpError> {
    if let Some(raw) = handoff_prompt {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(McpError::invalid_params(
                "`whats_next.handoff_prompt` must not be empty",
                None,
            ));
        }
        if raw.contains('\0') {
            return Err(McpError::invalid_params(
                "`whats_next.handoff_prompt` must not contain NUL bytes",
                None,
            ));
        }
        if trimmed.chars().count() > crate::integrations::agent_launch::MAX_LAUNCH_PROMPT_CHARS {
            return Err(McpError::invalid_params(
                format!(
                    "`whats_next.handoff_prompt` exceeds {} characters",
                    crate::integrations::agent_launch::MAX_LAUNCH_PROMPT_CHARS
                ),
                None,
            ));
        }
    }
    if let Some(raw) = handoff_cmd {
        if raw.trim().is_empty() {
            return Err(McpError::invalid_params(
                "`whats_next.handoff_cmd` must not be empty",
                None,
            ));
        }
        if raw.contains('\0') {
            return Err(McpError::invalid_params(
                "`whats_next.handoff_cmd` must not contain NUL bytes",
                None,
            ));
        }
    }
    Ok(())
}

fn push_handoff_args(
    argv: &mut Vec<String>,
    handoff_prompt: Option<&str>,
    handoff_cmd: Option<&str>,
) {
    if let Some(prompt) = handoff_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        argv.push("--handoff-prompt".to_string());
        argv.push(prompt.to_string());
    }
    if let Some(cmd) = handoff_cmd.map(str::trim).filter(|s| !s.is_empty()) {
        argv.push("--handoff-cmd".to_string());
        argv.push(cmd.to_string());
    }
}

/// 把 [`WhatsNextParams`] 翻译成 `AskHuman --whats-next` 的 argv（纯函数，便于单测）。
/// 输出保持文本模式（结果本身就是一段纯文本，spec D3），不追加 `--output json`。
fn build_whats_next_argv(params: &WhatsNextParams) -> Vec<String> {
    let mut argv: Vec<String> = Vec::new();
    if let Some(message) = params.message.as_ref() {
        if !message.trim().is_empty() {
            argv.push(message.clone());
        }
    }
    argv.push("--whats-next".to_string());
    push_options(&mut argv, params.options.as_deref());
    push_handoff_args(
        &mut argv,
        params.handoff_prompt.as_deref(),
        params.handoff_cmd.as_deref(),
    );
    if let Some(files) = params.files.as_ref() {
        for f in files {
            argv.push("-f".to_string());
            argv.push(f.clone());
        }
    }
    if let Some(escalate) = &params.escalate {
        escalate.push_arg(&mut argv);
    }
    argv
}

/// 从透传文本的所有 `[files]` 区块解析路径行。区块起于整行 `[files]`，其后每个非空行是一个
/// 路径，遇空行（区块分隔）结束；多题 `# Qn` 分组下同样适用。
///
/// 理论上用户自由输入若恰好含一行 `[files]` 会被误认为区块，但后果仅是把后续行当候选路径
/// ——非图片扩展名被过滤，读不到的文件被跳过，主内容（透传文本）不受任何影响。
fn files_block_paths(text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut in_files = false;
    for line in text.lines() {
        if in_files {
            if line.trim().is_empty() {
                in_files = false;
            } else {
                paths.push(PathBuf::from(line));
            }
            continue;
        }
        if line == crate::cli::output::MARKER_FILES {
            in_files = true;
        }
    }
    paths
}

/// 从透传文本中挑出「可作为 MCP 图片直接返回」的文件，返回 (路径, MIME) 列表。
fn image_files(text: &str) -> Vec<(PathBuf, &'static str)> {
    files_block_paths(text)
        .into_iter()
        .filter_map(|path| image_mime(&path).map(|mime| (path, mime)))
        .collect()
}

/// Build an MCP text result and attach any readable images referenced in `[files]` blocks plus
/// baked annotated image copies strictly under `temp/askhuman/<id>/annotated/` referenced inside
/// `[user_annotations]` headers (deduplicated by canonical path, spec `attachment-annotations` §5.2).
fn text_result_with_images(text: &str) -> CallToolResult {
    let mut tool_result = CallToolResult::success(vec![ContentBlock::text(text.to_string())]);
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut candidates: Vec<(PathBuf, &'static str)> = image_files(text);
    for path in crate::annotations::extract_annotated_image_paths(text) {
        if let Some(mime) = image_mime(&path) {
            candidates.push((path, mime));
        }
    }
    // Non-image files remain as paths in the `[files]` block; images are also inlined as ImageContent.
    for (path, mime) in candidates {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            continue;
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                tool_result
                    .content
                    .push(ContentBlock::image(b64, mime.to_string()));
            }
            // Skip unreadable files; the path stays in `[files]` for the model.
            Err(_) => continue,
        }
    }
    tool_result
}

/// 按扩展名判断图片 MIME；非图片返回 `None`。
pub(super) fn image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::ServiceExt;
    use serde_json::json;
    use std::io::Write as _;
    use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

    use std::time::Duration;

    #[test]
    fn missing_ask_diagnostics_explain_interrupted_waits_only() {
        for code in [Some(3), None] {
            let message = ask_failure_message(code, " \n");
            assert!(message.contains("daemon") && message.contains("show_last"));
            assert!(message.contains("delivered"));
        }
        assert!(ask_failure_message(None, "").contains("signal"));
        assert_eq!(
            ask_failure_message(Some(1), "  startup failed\n"),
            "AskHuman failed (exit code 1): startup failed"
        );
        assert_eq!(
            ask_failure_message(Some(1), ""),
            "AskHuman produced no result (exit code 1)"
        );
    }

    #[test]
    fn attachment_warnings_do_not_mask_a_lost_reply() {
        let warning = "Warning: report.pdf (12 MiB) exceeds the iOS limit of 10 MiB.";
        for code in [Some(3), None] {
            let message = ask_failure_message(code, warning);
            assert!(message.contains(warning));
            assert!(message.ends_with(
                "The question may already have been delivered. Check show_last before retrying."
            ));
            for guidance in ["Check show_last", "Check --show-last"] {
                let existing = ask_failure_message(code, guidance);
                assert!(existing.ends_with(guidance), "{existing}");
            }
        }
    }

    fn contains_ref(value: &Value) -> bool {
        match value {
            Value::Object(object) => {
                object.contains_key("$ref") || object.values().any(contains_ref)
            }
            Value::Array(items) => items.iter().any(contains_ref),
            _ => false,
        }
    }

    fn params(json: Value) -> AskParams {
        serde_json::from_value(json).unwrap()
    }

    fn meta(json: Value) -> RequestMetaObject {
        json.as_object().unwrap().clone().into()
    }

    fn codex_meta(turn_metadata: Value) -> RequestMetaObject {
        meta(json!({ CODEX_TURN_METADATA_KEY: turn_metadata }))
    }

    async fn send_json(writer: &mut (impl AsyncWrite + Unpin), value: Value) {
        writer
            .write_all(value.to_string().as_bytes())
            .await
            .unwrap();
        writer.write_all(b"\n").await.unwrap();
        writer.flush().await.unwrap();
    }

    async fn read_response(reader: &mut (impl AsyncBufRead + Unpin), id: i64) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut line = String::new();
                let bytes = reader.read_line(&mut line).await.unwrap();
                assert!(bytes > 0, "MCP stream closed before response {id}");
                let value: Value = serde_json::from_str(&line).unwrap();
                if value.get("id") == Some(&json!(id)) {
                    break value;
                }
            }
        })
        .await
        .expect("MCP response timeout")
    }

    fn guard_decision(meta: &RequestMetaObject) -> Option<(&'static str, &'static str)> {
        codex_guard_action_reason(meta)
    }

    #[test]
    fn codex_blocked_thread_detection_is_namespaced_exact_and_compatible() {
        for blocked in [
            codex_meta(json!({ "thread_source": "system" })),
            codex_meta(json!(r#"{"thread_source":"system"}"#)),
            codex_meta(json!({ "thread_source": "ambient_suggestions" })),
            codex_meta(json!(r#"{"thread_source":"ambient_suggestions"}"#)),
        ] {
            assert_eq!(
                guard_decision(&blocked),
                Some(("suppressed", "codex_blocked_thread_source")),
                "{blocked:?}"
            );
        }

        for passed in [
            codex_meta(json!({ "thread_source": "user" })),
            codex_meta(json!({ "thread_source": "automation" })),
            codex_meta(json!({ "thread_source": "conversational_onboarding" })),
            codex_meta(json!({ "thread_source": "pull_request_fix_automation" })),
            codex_meta(json!({ "thread_source": "System" })),
        ] {
            assert_eq!(
                guard_decision(&passed),
                Some(("passed", "codex_thread_source_passed")),
                "{passed:?}"
            );
        }

        assert_eq!(
            guard_decision(&codex_meta(json!({}))),
            Some(("passed", "codex_thread_source_missing"))
        );
        assert_eq!(
            guard_decision(&codex_meta(json!("not json"))),
            Some(("passed", "codex_turn_metadata_unreadable"))
        );

        // No Codex namespace at all: not guarded, not audited.
        assert_eq!(
            guard_decision(&meta(json!({ "thread_source": "system" }))),
            None
        );
        assert_eq!(guard_decision(&RequestMetaObject::default()), None);
    }

    #[test]
    fn codex_turn_identity_requires_exact_session_and_turn_ids() {
        assert_eq!(
            codex_turn_identity(&codex_meta(json!({
                "session_id": "session-1",
                "turn_id": "turn-1"
            }))),
            Some(CodexTurnIdentity {
                session_id: "session-1".into(),
                turn_id: "turn-1".into(),
            })
        );
        assert!(codex_turn_identity(&codex_meta(json!({
            "session_id": "session-1"
        })))
        .is_none());
    }

    #[test]
    fn codex_turn_abort_parser_matches_only_the_target_event() {
        let target = json!({
            "type": "event_msg",
            "payload": {
                "type": "turn_aborted",
                "turn_id": "turn-1",
                "reason": "interrupted"
            }
        })
        .to_string();
        assert!(codex_turn_aborted_line(target.as_bytes(), "turn-1"));
        assert!(!codex_turn_aborted_line(target.as_bytes(), "turn-2"));
        assert!(!codex_turn_aborted_line(
            json!({
                "type": "event_msg",
                "payload": { "type": "turn_complete", "turn_id": "turn-1" }
            })
            .to_string()
            .as_bytes(),
            "turn-1"
        ));
    }

    #[tokio::test]
    async fn rollout_monitor_cancels_only_after_matching_turn_abort() {
        let mut rollout = tempfile::NamedTempFile::new().unwrap();
        writeln!(rollout, "{}", json!({ "type": "session_meta" })).unwrap();
        rollout.flush().unwrap();
        let offset = rollout.as_file().metadata().unwrap().len();
        let cancel = CancellationToken::new();
        let task = tokio::spawn(watch_codex_turn_abort(
            rollout.path().to_path_buf(),
            offset,
            "turn-1".into(),
            cancel.clone(),
        ));

        writeln!(
            rollout,
            "{}",
            json!({
                "type": "event_msg",
                "payload": { "type": "turn_aborted", "turn_id": "turn-other" }
            })
        )
        .unwrap();
        rollout.flush().unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!cancel.is_cancelled());

        writeln!(
            rollout,
            "{}",
            json!({
                "type": "event_msg",
                "payload": {
                    "type": "turn_aborted",
                    "turn_id": "turn-1",
                    "reason": "interrupted"
                }
            })
        )
        .unwrap();
        rollout.flush().unwrap();
        tokio::time::timeout(Duration::from_secs(2), cancel.cancelled())
            .await
            .expect("matching turn abort must cancel the call");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn blocked_thread_metadata_blocks_all_tools_through_rmcp_routing() -> anyhow::Result<()> {
        let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            AskServer::new()
                .serve(server_transport)
                .await?
                .waiting()
                .await?;
            anyhow::Ok(())
        });
        let (read, mut write) = tokio::io::split(client_transport);
        let mut reader = BufReader::new(read);

        send_json(
            &mut write,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "askhuman-test", "version": "0" }
                }
            }),
        )
        .await;
        let initialized = read_response(&mut reader, 1).await;
        assert!(initialized.get("result").is_some());
        send_json(
            &mut write,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;

        for (offset, (name, thread_source, arguments)) in [
            ("ask", "system", json!({ "message": "must not spawn" })),
            ("whats_next", "ambient_suggestions", json!({})),
            ("show_last", "system", json!({})),
            // Whitespace passes schema decoding but fails handler validation. The blocked-thread
            // result proves the guard ran before validating a close or todo write.
            (
                "agents",
                "system",
                json!({ "action": "close", "target": " " }),
            ),
            ("todo_add", "ambient_suggestions", json!({ "text": " " })),
            (
                "todo",
                "ambient_suggestions",
                json!({ "action": "add", "text": " " }),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let id = offset as i64 + 2;
            send_json(
                &mut write,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {
                        "_meta": {
                            CODEX_TURN_METADATA_KEY: { "thread_source": thread_source }
                        },
                        "name": name,
                        "arguments": arguments
                    }
                }),
            )
            .await;
            let response = read_response(&mut reader, id).await;
            assert_eq!(
                response.pointer("/result/isError"),
                Some(&json!(true)),
                "{name}"
            );
            assert_eq!(
                response.pointer("/result/content/0/text"),
                Some(&json!(CODEX_BLOCKED_THREAD_MESSAGE)),
                "{name}"
            );
        }

        for (id, meta) in [
            (
                5,
                Some(json!({
                    CODEX_TURN_METADATA_KEY: { "thread_source": "user" }
                })),
            ),
            (6, None),
        ] {
            let mut params = json!({ "name": "ask", "arguments": {} });
            if let Some(meta) = meta {
                params
                    .as_object_mut()
                    .expect("tools/call params")
                    .insert("_meta".into(), meta);
            }
            send_json(
                &mut write,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": params
                }),
            )
            .await;
            let response = read_response(&mut reader, id).await;
            assert_eq!(response.pointer("/error/code"), Some(&json!(-32602)));
            assert_ne!(
                response.pointer("/error/message"),
                Some(&json!(CODEX_BLOCKED_THREAD_MESSAGE))
            );
        }

        drop(write);
        drop(reader);
        server_task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn invalid_call_shapes_are_rejected_before_spawning() -> anyhow::Result<()> {
        let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            AskServer::new()
                .serve(server_transport)
                .await?
                .waiting()
                .await?;
            anyhow::Ok(())
        });
        let (read, mut write) = tokio::io::split(client_transport);
        let mut reader = BufReader::new(read);
        send_json(
            &mut write,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": { "name": "askhuman-test", "version": "0" }
                }
            }),
        )
        .await;
        assert!(read_response(&mut reader, 1).await.get("result").is_some());
        send_json(
            &mut write,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;

        // Each of these fails in the handler's validation, so no AskHuman child process is started.
        // A call is one of: questions, the `whats_next` handoff, a `no_reply` note (D16).
        for (offset, (arguments, reason)) in [
            (
                json!({ "no_reply": true, "message": "FYI", "questions": [{ "question": "Q?" }] }),
                "cannot be combined",
            ),
            (
                json!({ "no_reply": true, "message": "FYI", "whats_next": {} }),
                "cannot be combined",
            ),
            (
                json!({ "no_reply": true, "message": "FYI", "escalate": "why" }),
                "cannot be combined",
            ),
            (json!({ "no_reply": true }), "requires `message` or `files`"),
            (
                json!({ "no_reply": true, "message": "  ", "files": [] }),
                "requires `message` or `files`",
            ),
            // The old name of the flag is the same note.
            (
                json!({ "async": true, "message": "FYI", "questions": [{ "question": "Q?" }] }),
                "cannot be combined",
            ),
            (json!({ "async": true }), "requires `message` or `files`"),
            (
                json!({ "whats_next": {}, "questions": [{ "question": "Q?" }] }),
                "cannot be combined with `questions` or `no_reply`",
            ),
            (json!({ "message": "  " }), "or `whats_next`"),
        ]
        .into_iter()
        .enumerate()
        {
            let id = offset as i64 + 2;
            send_json(
                &mut write,
                json!({
                    "jsonrpc": "2.0", "id": id, "method": "tools/call",
                    "params": { "name": "ask", "arguments": arguments }
                }),
            )
            .await;
            let response = read_response(&mut reader, id).await;
            assert_eq!(
                response.pointer("/error/code"),
                Some(&json!(-32602)),
                "{arguments}"
            );
            let message = response
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(message.contains(reason), "{message}");
        }

        drop(write);
        drop(reader);
        server_task.await??;
        Ok(())
    }

    /// Run `initialize` + `tools/list` against a server and return both results.
    async fn initialize_and_list_tools(server: AskServer) -> anyhow::Result<(Value, Value)> {
        let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            server.serve(server_transport).await?.waiting().await?;
            anyhow::Ok(())
        });
        let (read, mut write) = tokio::io::split(client_transport);
        let mut reader = BufReader::new(read);
        send_json(
            &mut write,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": { "name": "codex-mcp-client", "version": "0" }
                }
            }),
        )
        .await;
        let initialized = read_response(&mut reader, 1).await;
        send_json(
            &mut write,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;
        send_json(
            &mut write,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .await;
        let listed = read_response(&mut reader, 2).await;
        drop(write);
        drop(reader);
        server_task.await??;
        Ok((initialized, listed))
    }

    #[tokio::test]
    async fn delegated_exec_server_advertises_no_tools_and_no_instructions() -> anyhow::Result<()> {
        let (initialized, listed) =
            initialize_and_list_tools(AskServer::with_features(true, true)).await?;
        assert_eq!(
            listed.pointer("/result/tools"),
            Some(&json!([])),
            "{listed}"
        );
        // Nothing may tell the model to call a tool it cannot see.
        assert_eq!(
            initialized.pointer("/result/instructions"),
            None,
            "{initialized}"
        );
        assert_eq!(
            initialized.pointer("/result/capabilities/experimental"),
            None,
            "the server must not opt out of Codex's tool-catalog cache: {initialized}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn interactive_server_keeps_every_tool_and_its_instructions() -> anyhow::Result<()> {
        let (initialized, listed) =
            initialize_and_list_tools(AskServer::with_features(false, true)).await?;
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        for expected in ["ask", "show_last", "todo", "set_session_title", "agents"] {
            assert!(
                names.contains(&expected),
                "{expected} missing from {names:?}"
            );
        }
        // The handoff is a parameter of `ask` now and the four `todo_*` tools are actions of `todo`: the
        // old tools are not offered any more (docs/specs/ask-call-shapes.md D13,
        // docs/specs/todo-collaboration.md I3) but are still routed (see the call tests below).
        for old in UNLISTED_TOOLS {
            assert!(!names.contains(old), "{old} listed in {names:?}");
        }
        assert!(initialized
            .pointer("/result/instructions")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("`ask` tool with the `whats_next` parameter")));
        assert_eq!(
            initialized.pointer("/result/capabilities/experimental"),
            None,
            "{initialized}"
        );
        Ok(())
    }

    #[test]
    fn tools_are_hidden_only_for_a_delegated_codex_command_that_is_not_allowed() {
        use crate::agents::detect::AgentInvocation;
        use crate::agents::AgentKind;
        let codex = |subcommand: Option<&str>| {
            Some(AgentInvocation {
                kind: AgentKind::Codex,
                pid: 7,
                codex_subcommand: subcommand.map(str::to_string),
            })
        };
        for sub in ["exec", "e", "review"] {
            assert!(delegated_run_hides_tools(false, codex(Some(sub))), "{sub}");
            assert!(
                !delegated_run_hides_tools(true, codex(Some(sub))),
                "the allow preference restores the tools: {sub}"
            );
        }
        for not_delegated in [
            codex(None),
            codex(Some("app-server")),
            codex(Some("resume")),
            Some(AgentInvocation {
                kind: AgentKind::Claude,
                pid: 7,
                codex_subcommand: Some("exec".into()),
            }),
            None,
        ] {
            assert!(
                !delegated_run_hides_tools(false, not_delegated.clone()),
                "{not_delegated:?}"
            );
        }
    }

    fn marker_for(session: &'static str) -> impl Fn(&str) -> Option<String> {
        move |id| (id == session).then(|| "codex_delegated_marker:exec_process".to_string())
    }

    fn result_text(result: &CallToolResult) -> String {
        serde_json::to_value(result).unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn delegated_marker_blocks_calls_that_the_thread_source_lets_through() {
        let delegated = codex_meta(json!({ "thread_source": "user", "session_id": "sess-1" }));
        let blocked = codex_thread_guard_with(&delegated, "ask", &marker_for("sess-1"))
            .expect("a delegated run is blocked");
        assert_eq!(blocked.is_error, Some(true));
        assert_eq!(result_text(&blocked), CODEX_DELEGATED_MESSAGE);
        assert!(CODEX_DELEGATED_MESSAGE.contains("non-interactive"));

        // A different session, a session without a marker, and a missing `thread_source` pass.
        for passed in [
            codex_meta(json!({ "thread_source": "user", "session_id": "sess-2" })),
            codex_meta(json!({ "session_id": "sess-2" })),
            codex_meta(json!({ "thread_source": "user" })),
        ] {
            assert!(
                codex_thread_guard_with(&passed, "ask", &marker_for("sess-1")).is_none(),
                "{passed:?}"
            );
        }
    }

    #[test]
    fn delegated_marker_uses_the_plain_meta_ids_when_turn_metadata_lacks_a_session() {
        let mut fallback = codex_meta(json!({ "thread_source": "user" }));
        fallback.0.insert("sessionId".into(), json!("sess-1"));
        assert!(codex_thread_guard_with(&fallback, "whats_next", &marker_for("sess-1")).is_some());
        let mut thread_only = codex_meta(json!({ "thread_source": "user" }));
        thread_only.0.insert("threadId".into(), json!("sess-1"));
        assert!(
            codex_thread_guard_with(&thread_only, "show_last", &marker_for("sess-1")).is_some()
        );
    }

    #[test]
    fn blocked_thread_source_keeps_its_own_message_even_with_a_marker() {
        let both = codex_meta(json!({ "thread_source": "system", "session_id": "sess-1" }));
        let blocked = codex_thread_guard_with(&both, "ask", &marker_for("sess-1")).unwrap();
        assert_eq!(result_text(&blocked), CODEX_BLOCKED_THREAD_MESSAGE);
    }

    #[test]
    fn non_codex_clients_are_never_checked_for_a_delegated_run() {
        let consulted = std::cell::Cell::new(false);
        let probe = |_: &str| {
            consulted.set(true);
            Some("codex_delegated_marker:exec_process".to_string())
        };
        // No Codex `_meta` namespace at all.
        let other_client = meta(json!({ "sessionId": "sess-1" }));
        assert!(codex_thread_guard_with(&other_client, "ask", &probe).is_none());
        assert!(!consulted.get());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn same_mcp_connection_uses_replaced_cli_for_ask_and_the_unlisted_whats_next_tool(
    ) -> anyhow::Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir()?;
        let executable = dir.path().join("AskHuman");
        let mut server = AskServer::new();
        server.executable = Ok(executable.clone());
        let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            server.serve(server_transport).await?.waiting().await?;
            anyhow::Ok(())
        });
        let (read, mut write) = tokio::io::split(client_transport);
        let mut reader = BufReader::new(read);
        send_json(
            &mut write,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": { "name": "install-test", "version": "0" }
                }
            }),
        )
        .await;
        assert!(read_response(&mut reader, 1).await.get("result").is_some());
        send_json(
            &mut write,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;

        let thread_id = uuid::Uuid::new_v4().to_string();
        let mut id = 2;
        for build in ["before-install", "after-install"] {
            let staged = dir.path().join("AskHuman.new");
            std::fs::write(
                &staged,
                format!("#!/bin/sh\nprintf '[user_input]\\n{build}\\n'\n"),
            )?;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&staged, &executable)?;
            // `whats_next` is not listed any more, yet a session that knows it can still call it.
            for (tool, arguments) in [
                ("ask", json!({ "message": "test" })),
                ("ask", json!({ "message": "test", "whats_next": {} })),
                ("whats_next", json!({ "message": "test" })),
            ] {
                send_json(
                    &mut write,
                    json!({
                        "jsonrpc": "2.0", "id": id, "method": "tools/call",
                        "params": {
                            "_meta": { "threadId": thread_id },
                            "name": tool, "arguments": arguments
                        }
                    }),
                )
                .await;
                let response = read_response(&mut reader, id).await;
                assert_eq!(
                    response.pointer("/result/content/0/text"),
                    Some(&json!(format!("[user_input]\n{build}"))),
                    "{tool}: {response}"
                );
                assert_ne!(response.pointer("/result/isError"), Some(&json!(true)));
                id += 1;
            }
        }

        drop(write);
        drop(reader);
        server_task.await??;
        Ok(())
    }

    #[cfg(unix)]
    async fn wait_for_pid_file(pid_file: &std::path::Path) -> i32 {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(text) = std::fs::read_to_string(pid_file) {
                    if let Ok(pid) = text.trim().parse::<i32>() {
                        break pid;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("child should publish its pid")
    }

    #[cfg(unix)]
    async fn wait_until_dead(pid: i32) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                // kill(pid, 0) == -1 with ESRCH means the child no longer exists.
                let alive = unsafe { libc::kill(pid, 0) } == 0;
                if !alive {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("child process must exit")
    }

    /// rmcp 真实取消路径：cancel token（对应 `notifications/cancelled`）→ 杀子进程。
    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_token_kills_child() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let script = format!("echo $$ > '{}'; exec sleep 60", pid_file.display());
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", &script]);

        let cancel = CancellationToken::new();
        let task = tokio::spawn(capture_output(command, cancel.clone()));
        let pid = wait_for_pid_file(&pid_file).await;

        cancel.cancel();
        let result = task.await.expect("capture_output task");
        assert!(
            matches!(result, Err(CaptureError::Cancelled)),
            "token cancel must yield CaptureError::Cancelled, got {result:?}"
        );

        wait_until_dead(pid).await;
    }

    /// 兜底：abort/drop future 时 kill_on_drop 仍杀子进程（宿主强杀任务等）。
    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_output_future_kills_child() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let script = format!("echo $$ > '{}'; exec sleep 60", pid_file.display());
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", &script]);

        let task = tokio::spawn(capture_output(command, CancellationToken::new()));
        let pid = wait_for_pid_file(&pid_file).await;

        task.abort();
        let _ = task.await;

        wait_until_dead(pid).await;
    }

    #[test]
    fn argv_message_only_becomes_question() {
        // 子进程保持默认文本输出（结果区块原样透传），不再追加 --output json。
        let p = params(json!({ "message": "Continue?" }));
        assert_eq!(build_argv(&p), vec!["Continue?"]);
    }

    #[test]
    fn argv_full_with_recommended_and_files() {
        let p = params(json!({
            "message": "Pick an env",
            "questions": [{
                "question": "Which environment?",
                "options": [
                    { "text": "production", "recommended": true },
                    { "text": "staging" }
                ]
            }],
            "files": ["/tmp/a.png"]
        }));
        assert_eq!(
            build_argv(&p),
            vec![
                "Pick an env",
                "-q",
                "Which environment?",
                "-o!",
                "production",
                "-o",
                "staging",
                "-f",
                "/tmp/a.png",
            ]
        );
    }

    #[test]
    fn argv_note_is_the_message_with_the_flag_and_its_files() {
        let note = params(json!({
            "message": "The cache key was stale; fixing it next.",
            "no_reply": true,
            "files": ["/tmp/a.png"]
        }));
        let argv = build_argv(&note);
        assert_eq!(
            argv,
            vec![
                "The cache key was stale; fixing it next.",
                "--no-reply",
                "-f",
                "/tmp/a.png"
            ]
        );
        // The CLI reads the same argv back as a note that has no question of its own.
        let parsed = crate::cli::args::parse_ask(&argv, crate::i18n::Lang::En, None, true).unwrap();
        assert!(parsed.is_async);
        assert_eq!(parsed.message_files, vec!["/tmp/a.png"]);
        assert_eq!(
            parsed.message_text,
            "The cache key was stale; fixing it next."
        );

        // Files alone are a note too, and `false` is the same call as an omitted flag.
        let files_only = params(json!({ "no_reply": true, "files": ["/tmp/a.png"] }));
        assert_eq!(
            build_argv(&files_only),
            vec!["--no-reply", "-f", "/tmp/a.png"]
        );
        let ordinary = params(json!({ "message": "Continue?", "no_reply": false }));
        assert_eq!(build_argv(&ordinary), vec!["Continue?"]);
    }

    #[test]
    fn the_old_async_name_is_the_same_note() {
        // docs/specs/ask-call-shapes.md D13: sessions that learned `async` keep working, and what
        // reaches the CLI is the new name.
        let old = params(json!({ "message": "FYI", "async": true, "files": ["/tmp/a.png"] }));
        let new = params(json!({ "message": "FYI", "no_reply": true, "files": ["/tmp/a.png"] }));
        assert_eq!(build_argv(&old), build_argv(&new));
        assert_eq!(ask_arguments_value(&old), ask_arguments_value(&new));
        assert_eq!(old.no_reply, Some(true));
    }

    #[test]
    fn no_reply_is_public_in_the_hook_fingerprint_only_when_true() {
        let note = params(json!({ "message": "FYI", "no_reply": true }));
        assert_eq!(
            ask_arguments_value(&note),
            json!({ "message": "FYI", "no_reply": true })
        );
        for ordinary in [
            json!({ "message": "FYI" }),
            json!({ "message": "FYI", "no_reply": false }),
            json!({ "message": "FYI", "async": false }),
        ] {
            assert_eq!(
                ask_arguments_value(&params(ordinary)),
                json!({ "message": "FYI" })
            );
        }
        // A hook that sees the raw tool input hashes the same shape the MCP handler does, whichever
        // name of the flag the session used.
        for raw in [
            json!({ "message": "FYI", "no_reply": true }),
            json!({ "message": "FYI", "async": true }),
        ] {
            assert_eq!(
                crate::context_binding::canonical_tool_arguments_sha256("ask", &raw),
                Some(crate::context_binding::canonical_arguments_sha256(
                    &ask_arguments_value(&note)
                ))
            );
            assert_ne!(
                crate::context_binding::canonical_tool_arguments_sha256("ask", &raw),
                crate::context_binding::canonical_tool_arguments_sha256(
                    "ask",
                    &json!({ "message": "FYI" })
                )
            );
        }
    }

    #[test]
    fn argv_handoff_is_the_report_with_the_flag_options_and_files() {
        let handoff = params(json!({
            "message": "All tests pass.",
            "whats_next": { "options": [
                { "text": "Write docs" },
                { "text": "Add tests", "recommended": true }
            ] },
            "files": ["/tmp/report.md"]
        }));
        let argv = build_argv(&handoff);
        assert_eq!(
            argv,
            vec![
                "All tests pass.",
                "--whats-next",
                "-o",
                "Write docs",
                "-o!",
                "Add tests",
                "-f",
                "/tmp/report.md",
            ]
        );
        // The CLI reads the same argv back as the handoff, with the options as its suggestions.
        let parsed = crate::cli::args::parse_ask(&argv, crate::i18n::Lang::En, None, true).unwrap();
        assert!(parsed.whats_next);
        assert!(parsed.questions.is_empty());
        assert_eq!(parsed.message_text, "All tests pass.");
        assert_eq!(parsed.message_files, vec!["/tmp/report.md"]);
        assert_eq!(
            parsed
                .whats_next_options
                .iter()
                .map(|option| (option.text.as_str(), option.recommended))
                .collect::<Vec<_>>(),
            vec![("Write docs", false), ("Add tests", true)]
        );

        // Nothing but the handoff: no report, no suggestions.
        assert_eq!(
            build_argv(&params(json!({ "whats_next": {} }))),
            vec!["--whats-next"]
        );
        // It is the same call as the legacy tool makes.
        let legacy: WhatsNextParams = serde_json::from_value(json!({
            "message": "All tests pass.",
            "options": [{ "text": "Write docs" }, { "text": "Add tests", "recommended": true }],
            "files": ["/tmp/report.md"]
        }))
        .unwrap();
        assert_eq!(build_argv(&handoff), build_whats_next_argv(&legacy));
    }

    #[test]
    fn the_handoff_is_public_in_the_hook_fingerprint_with_its_options() {
        let bare = params(json!({ "whats_next": {} }));
        assert_eq!(ask_arguments_value(&bare), json!({ "whats_next": {} }));
        let with_options = params(json!({
            "message": "done",
            "whats_next": { "options": [{ "text": "Next" }] }
        }));
        assert_eq!(
            ask_arguments_value(&with_options),
            json!({
                "message": "done",
                "whats_next": { "options": [{ "text": "Next", "recommended": false }] }
            })
        );
        // `null` is an omitted parameter.
        assert_eq!(
            ask_arguments_value(&params(json!({ "message": "Q", "whats_next": null }))),
            json!({ "message": "Q" })
        );
    }

    #[test]
    fn whats_next_argv_message_stays_message() {
        // Message 是完成报告，不追加 --output json（结果为纯文本，spec D3）。
        let p: WhatsNextParams =
            serde_json::from_value(json!({ "message": "All tests pass." })).unwrap();
        assert_eq!(
            build_whats_next_argv(&p),
            vec!["All tests pass.", "--whats-next"]
        );
    }

    #[test]
    fn whats_next_argv_includes_suggested_options() {
        let p: WhatsNextParams = serde_json::from_value(json!({
            "message": "All tests pass.",
            "options": [
                { "text": "Write docs" },
                { "text": "Add tests", "recommended": true }
            ]
        }))
        .unwrap();
        assert_eq!(
            build_whats_next_argv(&p),
            vec![
                "All tests pass.",
                "--whats-next",
                "-o",
                "Write docs",
                "-o!",
                "Add tests",
            ]
        );
    }

    #[test]
    fn whats_next_argv_bare_and_with_files() {
        let p: WhatsNextParams = serde_json::from_value(json!({})).unwrap();
        assert_eq!(build_whats_next_argv(&p), vec!["--whats-next"]);
        let p: WhatsNextParams =
            serde_json::from_value(json!({ "files": ["/tmp/report.md"] })).unwrap();
        assert_eq!(
            build_whats_next_argv(&p),
            vec!["--whats-next", "-f", "/tmp/report.md"]
        );
    }

    #[test]
    fn replaced_tools_are_routed_but_not_listed() {
        // docs/specs/ask-call-shapes.md D13 and docs/specs/todo-collaboration.md I3: an old tool keeps
        // working for sessions that know it, but `tools/list` no longer offers it.
        let server = AskServer::new();
        let listed: Vec<String> = server
            .listed_tools()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(
            UNLISTED_TOOLS,
            [
                "whats_next",
                "todo_add",
                "todo_list",
                "todo_update",
                "todo_complete"
            ]
        );
        for name in UNLISTED_TOOLS {
            assert!(server.tool_router.get(name).is_some(), "{name} not routed");
            assert!(!listed.iter().any(|listed| listed == name), "{listed:?}");
        }
        for name in ["ask", "show_last", "todo"] {
            assert!(listed.iter().any(|listed| listed == name), "{name}");
        }
    }

    /// What `tools/list` costs every session that connects over MCP, in bytes of JSON.
    fn listed_tools_size(server: &AskServer) -> usize {
        server
            .listed_tools()
            .iter()
            .map(|tool| serde_json::to_string(tool).unwrap().len())
            .sum()
    }

    #[test]
    fn the_listed_tools_stay_within_their_context_budget() {
        // Every listed tool is read into the context of every session that uses AskHuman over MCP, so
        // adding a tool, or growing one, is a decision: raise this number on purpose. Folding the four
        // `todo_*` tools into `todo` (docs/specs/todo-collaboration.md D2) is what keeps the catalog
        // from growing with every new todo action: the catalog was 9208 bytes before `todo` replaced
        // them and measured 8542 with `claim`, `release`, `note` and `ask_later` in it (D3, D4, D20),
        // which was still below where the four tools left it. `set_session_title` (a separate line of
        // work) is 1851 bytes of the 10529 the catalog measures with it; the budget leaves about 2% of
        // room.
        const BUDGET: usize = 10750;
        let mut server = AskServer::with_features(false, true);
        server.configure_collaboration(true);
        let enabled = listed_tools_size(&server);
        let tool = server.tool_router.get("agents").unwrap();
        let schema = serde_json::to_value(&tool.input_schema).unwrap();
        assert_eq!(schema["required"], json!(["action"]));
        assert!(schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("close")));
        assert_eq!(schema["properties"]["force"]["type"], "boolean");
        assert!(!schema
            .to_string()
            .contains(crate::context_binding::HIDDEN_TOKEN_FIELD));
        server.configure_collaboration(false);
        assert!(!server
            .listed_tools()
            .iter()
            .any(|tool| tool.name == "agents"));
        let size = listed_tools_size(&server);
        let overhead = enabled - size;
        assert!(overhead < 1250, "agents adds {overhead} bytes");
        assert!(
            size <= BUDGET,
            "tools/list is {size} bytes, budget {BUDGET}"
        );
    }

    #[test]
    fn show_last_is_registered_with_optional_count_and_full() {
        let server = AskServer::new();
        let tool = server.tool_router.get("show_last").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        assert!(schema
            .pointer("/properties/__askhuman_session_token_v1")
            .is_none());
        assert!(schema.pointer("/properties/count").is_some());
        assert!(schema
            .pointer("/properties/full/type")
            .unwrap()
            .to_string()
            .contains("boolean"));
        assert!(schema.get("required").is_none_or(|v| v == &json!([])));
        let description = tool.description.as_deref().unwrap();
        assert!(description.contains("context summarization/compaction"));
        assert!(description.contains("`full`"));
    }

    #[test]
    fn show_last_note_id_is_exclusive_and_requires_notes() {
        let args = json!({"note_id":"NOTE-8632F77C","full":true});
        let mut params: ShowLastParams = serde_json::from_value(args.clone()).unwrap();
        assert_eq!(show_last_arguments_value(&params), args);
        assert_eq!(
            show_last_note_id(&params, true).unwrap().as_deref(),
            Some("note-8632f77c")
        );
        assert_eq!(
            show_last_note_id(&params, false).unwrap_err(),
            "`note_id` requires Agent notes to be enabled"
        );
        params.count = Some(1);
        assert_eq!(
            show_last_note_id(&params, true).unwrap_err(),
            "`note_id` cannot be combined with `count`"
        );
        params.count = None;
        params.note_id = Some("invalid".into());
        assert!(show_last_note_id(&params, true).is_err());
    }

    #[test]
    fn show_last_arguments_include_full_only_when_true() {
        for (input, expected) in [
            (json!({}), json!({})),
            (json!({"full": false}), json!({})),
            (json!({"full": true}), json!({"full": true})),
            (json!({"count": 3}), json!({"count": 3})),
            (json!({"count": 3, "full": false}), json!({"count": 3})),
            (
                json!({"count": 3, "full": true}),
                json!({"count": 3, "full": true}),
            ),
        ] {
            let params: ShowLastParams = serde_json::from_value(input).unwrap();
            assert_eq!(show_last_arguments_value(&params), expected);
        }
    }

    #[test]
    fn server_instances_and_show_last_scopes_are_strictly_partitioned() {
        let first = AskServer::new();
        let second = AskServer::new();
        assert!(uuid::Uuid::parse_str(&first.mcp_instance_id).is_ok());
        assert!(uuid::Uuid::parse_str(&second.mcp_instance_id).is_ok());
        assert_ne!(first.mcp_instance_id, second.mcp_instance_id);

        assert!(matches!(
            show_last_scope(None, &first.mcp_instance_id, "/p"),
            crate::show_last::Scope::McpInstance { mcp_instance_id, project }
                if mcp_instance_id == first.mcp_instance_id && project == "/p"
        ));
        assert!(matches!(
            show_last_scope(
                Some(crate::context_binding::AgentBinding {
                    agent_kind: "cursor".into(),
                    session_id: "conversation".into(),
                }),
                &first.mcp_instance_id,
                "/p",
            ),
            crate::show_last::Scope::AgentSession { agent_kind, session_id }
                if agent_kind == "cursor" && session_id == "conversation"
        ));
    }

    #[test]
    fn public_argument_hash_omits_hidden_token_and_preserves_absence() {
        let server = AskServer::new();
        for tool_name in ["ask", "whats_next", "show_last"] {
            let tool = server.tool_router.get(tool_name).unwrap();
            let schema = Value::Object((*tool.input_schema).clone());
            assert!(schema
                .pointer("/properties/__askhuman_session_token_v1")
                .is_none());
        }
        let params: AskParams = serde_json::from_value(json!({
            "message": "hello",
            "__askhuman_session_token_v1": "secret"
        }))
        .unwrap();
        assert_eq!(ask_arguments_value(&params), json!({"message": "hello"}));
        let params: WhatsNextParams = serde_json::from_value(json!({
            "message": "done",
            "__askhuman_session_token_v1": "secret"
        }))
        .unwrap();
        assert_eq!(
            whats_next_arguments_value(&params),
            json!({"message": "done"})
        );
        assert_eq!(params.session_token.as_deref(), Some("secret"));
        let params: ShowLastParams = serde_json::from_value(json!({
            "__askhuman_session_token_v1": "secret"
        }))
        .unwrap();
        assert_eq!(params.session_token.as_deref(), Some("secret"));
    }

    #[test]
    fn codex_binding_accepts_only_uuid_thread_ids() {
        let valid = "5c2bfe55-f587-4f0f-9671-f02d5259f2e1";
        assert_eq!(
            resolve_direct_binding(&meta(json!({"threadId": valid})), None, "show_last"),
            Some(crate::context_binding::AgentBinding {
                agent_kind: "codex".into(),
                session_id: valid.into(),
            })
        );
        assert!(resolve_direct_binding(
            &meta(json!({"threadId": "not-a-codex-thread"})),
            None,
            "show_last"
        )
        .is_none());
        assert_eq!(
            resolve_direct_binding(
                &meta(json!({"threadId": format!("  {valid}  ")})),
                Some("invalid-token"),
                "ask"
            ),
            Some(crate::context_binding::AgentBinding {
                agent_kind: "codex".into(),
                session_id: valid.into(),
            })
        );
    }

    #[test]
    fn antigravity_binding_is_the_root_conversation_the_host_injects() {
        const ROOT: &str = "3f1c2a9e-8d4b-4a7e-9c1d-5b6e7f8a9b0c";
        const CHILD: &str = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";
        let bound = |session: &str| {
            Some(crate::context_binding::AgentBinding {
                agent_kind: "antigravity".into(),
                session_id: session.into(),
            })
        };

        // A root conversation reports itself as its own root.
        let root = meta(json!({
            "antigravity.google/conversation_id": ROOT,
            "antigravity.google/root_conversation_id": ROOT,
        }));
        assert_eq!(resolve_direct_binding(&root, None, "ask"), bound(ROOT));

        // A sub-agent's call belongs to the session the human started.
        let child = meta(json!({
            "antigravity.google/conversation_id": CHILD,
            "antigravity.google/root_conversation_id": ROOT,
            "antigravity.google/parent_conversation_id": ROOT,
        }));
        assert_eq!(resolve_direct_binding(&child, None, "ask"), bound(ROOT));

        // A host that only names the conversation still identifies it.
        let only_conversation = meta(json!({ "antigravity.google/conversation_id": ROOT }));
        assert_eq!(
            resolve_direct_binding(&only_conversation, None, "ask"),
            bound(ROOT)
        );

        // Surrounding whitespace is tolerated; anything that is not a conversation id is not.
        let padded = meta(json!({ "antigravity.google/conversation_id": format!(" {ROOT} ") }));
        assert_eq!(resolve_direct_binding(&padded, None, "ask"), bound(ROOT));
        for junk in [json!("not-a-uuid"), json!(7), json!(null), json!("")] {
            let meta = meta(json!({ "antigravity.google/conversation_id": junk }));
            assert!(resolve_direct_binding(&meta, None, "ask").is_none());
        }
        // An unusable root does not hide a usable conversation, and a usable root wins over it.
        let bad_root = meta(json!({
            "antigravity.google/conversation_id": ROOT,
            "antigravity.google/root_conversation_id": "garbage",
        }));
        assert_eq!(resolve_direct_binding(&bad_root, None, "ask"), bound(ROOT));
        assert!(resolve_direct_binding(&meta(json!({})), None, "ask").is_none());

        // Only the host's namespaced keys are read; a bare key is not the host speaking.
        assert!(antigravity_binding(&meta(json!({ "conversation_id": ROOT }))).is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_environment_removes_stale_native_sessions_and_sets_only_binding() {
        async fn configured_env(
            server: &AskServer,
            binding: Option<&crate::context_binding::AgentBinding>,
        ) -> String {
            let mut command = tokio::process::Command::new("sh");
            command.args(["-c", "env"]);
            for kind in [
                crate::agents::AgentKind::Claude,
                crate::agents::AgentKind::Codex,
                crate::agents::AgentKind::Cursor,
                crate::agents::AgentKind::Grok,
                crate::agents::AgentKind::Pi,
                crate::agents::AgentKind::Antigravity,
            ] {
                command.env(crate::agents::detect::session_id_env_var(kind), "stale");
            }
            command
                .env(crate::cli::MCP_AGENT_KIND_ENV, "stale-kind")
                .env(crate::cli::MCP_AGENT_SESSION_ID_ENV, "stale-session");
            server.configure_child(&mut command, binding);
            String::from_utf8(command.output().await.unwrap().stdout).unwrap()
        }

        let server = AskServer::new();
        let binding = crate::context_binding::AgentBinding {
            agent_kind: "claude".into(),
            session_id: "current-session".into(),
        };
        let bound = configured_env(&server, Some(&binding)).await;
        assert!(bound.contains(&format!("{}=1\n", crate::cli::FROM_MCP_ENV)));
        assert!(bound.contains(&format!(
            "{}={}\n",
            crate::cli::MCP_INSTANCE_ID_ENV,
            server.mcp_instance_id
        )));
        assert!(bound.contains(&format!("{}=claude\n", crate::cli::MCP_AGENT_KIND_ENV)));
        assert!(bound.contains(&format!(
            "{}=current-session\n",
            crate::cli::MCP_AGENT_SESSION_ID_ENV
        )));
        for kind in [
            crate::agents::AgentKind::Claude,
            crate::agents::AgentKind::Codex,
            crate::agents::AgentKind::Cursor,
            crate::agents::AgentKind::Grok,
            crate::agents::AgentKind::Pi,
            crate::agents::AgentKind::Antigravity,
        ] {
            assert!(!bound.contains(&format!(
                "{}=stale",
                crate::agents::detect::session_id_env_var(kind)
            )));
        }

        let unbound = configured_env(&server, None).await;
        assert!(!unbound.contains(&format!("{}=", crate::cli::MCP_AGENT_KIND_ENV)));
        assert!(!unbound.contains(&format!("{}=", crate::cli::MCP_AGENT_SESSION_ID_ENV)));
    }

    #[test]
    fn the_todo_tool_is_one_flat_tool_with_an_action() {
        let server = AskServer::new();
        let tool = server.tool_router.get("todo").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        assert_eq!(schema.pointer("/required"), Some(&json!(["action"])));
        assert_eq!(
            schema.pointer("/properties/action/enum"),
            Some(&json!([
                "list",
                "get",
                "add",
                "update",
                "claim",
                "release",
                "note",
                "ask_later",
                "done",
                "help"
            ]))
        );
        for property in [
            "text",
            "files",
            "todoId",
            "options",
            "removeAttachmentIds",
            "topic",
        ] {
            assert!(
                schema.pointer(&format!("/properties/{property}")).is_some(),
                "{property}"
            );
        }
        // The hidden session token is injected by the hook and never part of the public schema.
        assert!(!schema.to_string().contains("__askhuman"));
        // The auto-run (lightning) flag was retired and is not advertised ...
        assert!(schema.pointer("/properties/auto").is_none());
        // ... but a caller that still sends it (old prompt, cached schema) must not be rejected, on
        // the old tool or the new one.
        let legacy: TodoAddParams =
            serde_json::from_value(json!({ "text": "t", "auto": true })).unwrap();
        assert_eq!(legacy.text, "t");
        let current: TodoParams =
            serde_json::from_value(json!({ "action": "add", "text": "t", "auto": true })).unwrap();
        assert_eq!(current.text.as_deref(), Some("t"));
        assert!(tool.output_schema.is_none());
    }

    #[test]
    fn set_session_title_tool_has_a_small_public_schema() {
        let server = AskServer::new();
        let tool = server.tool_router.get("set_session_title").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        assert_eq!(
            schema.pointer("/properties/title/type"),
            Some(&json!("string"))
        );
        assert!(schema.pointer("/properties/clear").is_some());
        assert!(schema.pointer("/properties/codexResult").is_some());
        for result in ["applied", "protected", "unavailable"] {
            let input = json!({"title":"Title", "codexResult":result});
            let parsed: SetSessionTitleParams = serde_json::from_value(input).unwrap();
            assert_eq!(serde_json::to_value(parsed.codex_result).unwrap(), result);
        }
        assert_eq!(schema.pointer("/required"), Some(&json!(["title"])));
        // The hidden binding token is never part of what the model sees.
        let public = schema["properties"].as_object().unwrap();
        assert!(
            public.keys().all(|key| !key.starts_with("__askhuman")),
            "{public:?}"
        );
        assert!(tool
            .description
            .as_deref()
            .unwrap_or("")
            .contains("never for follow-ups"));
    }

    #[test]
    fn set_session_title_is_withdrawn_with_its_switch_and_absent_when_hidden() {
        let mut router = AskServer::tool_router();
        assert!(router.get(SET_SESSION_TITLE_TOOL).is_some());
        withdraw_session_title(&mut router);
        assert!(router.get(SET_SESSION_TITLE_TOOL).is_none());
        assert!(router.get("ask").is_some(), "only the title tool leaves");
        assert!(AskServer::with_features(true, true)
            .tool_router
            .get(SET_SESSION_TITLE_TOOL)
            .is_none());
    }

    #[test]
    fn antigravity_naming_needs_the_call_bound_to_the_environments_conversation() {
        use crate::agents::title_sync::AntigravityEnv;
        let env = || {
            Some(AntigravityEnv {
                address: "127.0.0.1:4000".into(),
                csrf_token: "token".into(),
                conversation_id: "conv-a".into(),
            })
        };
        let bound = |kind: &str, session: &str| crate::context_binding::AgentBinding {
            agent_kind: kind.into(),
            session_id: session.into(),
        };
        assert!(antigravity_for_call(env(), Some(&bound("antigravity", "conv-a"))).is_some());
        // Another conversation served by the same long-lived server, another agent, or no
        // binding at all: the conversation id in the environment must not be written.
        assert!(antigravity_for_call(env(), Some(&bound("antigravity", "conv-b"))).is_none());
        assert!(antigravity_for_call(env(), Some(&bound("claude", "conv-a"))).is_none());
        assert!(antigravity_for_call(env(), None).is_none());
        assert!(antigravity_for_call(None, Some(&bound("antigravity", "conv-a"))).is_none());
    }

    #[test]
    fn the_todo_tool_binds_an_agent_by_the_rules_of_the_old_tools() {
        let server = AskServer::new();
        let tool = server.tool_router.get("todo").unwrap();
        // No action destroys anything, so the host need not ask before it runs (docs D21).
        let annotations = tool.annotations.as_ref().unwrap();
        assert_eq!(annotations.destructive_hint, Some(false));
        assert_eq!(annotations.open_world_hint, Some(false));
        assert_ne!(annotations.read_only_hint, Some(true));
        let description = tool.description.as_deref().unwrap_or("");
        assert!(description.contains("never use todos for your own work plan"));
        assert!(description.contains("`done` it once you finished the work"));
        assert!(description.contains("never claim or complete a reminder meant for the human"));
        // The server instructions announce adding a todo, and nothing else of the tool.
        let instructions = server.get_info().instructions.unwrap_or_default();
        assert!(instructions.contains("`todo` tool"));
        for old in ["todo_add", "todo_list", "todo_update", "todo_complete"] {
            assert!(!instructions.contains(old), "{old}");
        }
        assert!(!instructions.contains("attachments"));
    }

    #[test]
    fn the_old_todo_tools_keep_their_stable_id_contracts() {
        let server = AskServer::new();
        let list = server.tool_router.get("todo_list").unwrap();
        assert_eq!(
            list.annotations.as_ref().and_then(|a| a.read_only_hint),
            Some(true)
        );
        let update = server.tool_router.get("todo_update").unwrap();
        let schema = Value::Object((*update.input_schema).clone());
        assert_eq!(
            schema.pointer("/properties/todoId/type"),
            Some(&json!("string"))
        );
        assert!(schema.pointer("/properties/addFiles").is_some());
        assert!(schema.pointer("/properties/removeAttachmentIds").is_some());
        let complete = server.tool_router.get("todo_complete").unwrap();
        let schema = Value::Object((*complete.input_schema).clone());
        assert_eq!(schema.pointer("/required"), Some(&json!(["todoId"])));
        assert!(!schema.to_string().contains("__askhuman"));
        assert!(complete.output_schema.is_none());
    }

    /// The description text of one property of `ask`, whitespace collapsed (doc comments keep
    /// their line breaks).
    fn ask_property_text(schema: &Value, pointer: &str) -> String {
        schema
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("no {pointer} in {schema}"))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn ask_schema_offers_the_handoff_as_an_object_parameter_with_its_own_options() {
        // docs/specs/ask-call-shapes.md D16: `whats_next` is an object next to `questions`, with the
        // handoff's own `options` inside; there is no top-level `options` to mean two things.
        let server = AskServer::with_features(false, true);
        let tool = server.tool_router.get("ask").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        assert!(schema.pointer("/properties/options").is_none());
        assert!(
            !contains_ref(&schema),
            "ask input schema must not expose $ref"
        );
        let property = schema.pointer("/properties/whats_next").unwrap();
        assert!(
            property["type"].to_string().contains("object"),
            "{property}"
        );
        assert!(schema
            .get("required")
            .is_none_or(|required| !required.to_string().contains("whats_next")));
        assert_eq!(
            ask_property_text(&schema, "/properties/whats_next/description"),
            "End-of-task handoff. Explicit background-check exceptions in the applicable interaction \
protocol do not require this handoff. Use it only after the current task is fully complete, to \
request a separate next task; use normal questions for anything within the current task. The human \
replies with the next task (start it immediately), or approves ending — only then may you end it. \
The question is fixed, so this cannot be combined with `questions` or `no_reply`."
        );

        // The options are the options of any question: same item shape, same first sentence.
        let options = "/properties/whats_next/properties/options";
        assert_eq!(
            ask_property_text(&schema, &format!("{options}/description")),
            "Optional predefined options the human may pick from; here they are your suggested next \
tasks. NEVER include an end, stop, or no-more-work option: AskHuman adds the ending choice."
        );
        assert_eq!(
            schema.pointer(&format!("{options}/items")),
            schema.pointer("/properties/questions/items/properties/options/items"),
        );
        assert_eq!(
            schema.pointer(&format!("{options}/items/properties/text/type")),
            Some(&json!("string"))
        );
        assert_eq!(
            schema.pointer(&format!("{options}/items/properties/recommended/type")),
            Some(&json!("boolean"))
        );

        // The tool description points at the field instead of repeating it.
        let description = tool.description.clone().unwrap_or_default();
        assert!(description.contains(
            "Set `whats_next` instead of `questions` for the end-of-task handoff (see that field)."
        ));
    }

    #[test]
    fn the_handoff_is_described_with_the_same_facts_as_the_cli_help() {
        // docs/specs/ask-call-shapes.md D18: two sentences only the MCP text had are gone from it, and
        // the CLI help does not have them either. If the replies are what trips an agent, the replies
        // change, not these texts.
        let server = AskServer::with_features(false, true);
        let tool = server.tool_router.get("ask").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        let field = ask_property_text(&schema, "/properties/whats_next/description");
        let description = tool.description.clone().unwrap_or_default().to_string();
        for text in [&field, &description] {
            assert!(!text.contains("does not approve ending"), "{text}");
            assert!(!text.contains("cursor_away_report_saved"), "{text}");
        }
        let options = ask_property_text(
            &schema,
            "/properties/whats_next/properties/options/description",
        );
        let help = crate::cli::help::agent_help_text(crate::i18n::Lang::En, true, false)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for shared in [
            "Explicit background-check exceptions in the applicable interaction protocol do not require this handoff",
            "only after the current task is fully complete",
            "(start it immediately)",
            "only then may you end it",
        ] {
            assert!(field.contains(shared), "MCP: {shared}");
            assert!(help.contains(shared), "CLI: {shared}");
        }
        assert!(options.contains("NEVER include an end, stop, or no-more-work option"));
        assert!(help.contains("never add an end/stop option because ending is built in"));
        assert!(field.contains("cannot be combined with `questions`"));
        assert!(help.contains("Takes no -q (the question is fixed)"));
    }

    #[test]
    fn escalation_schema_offers_strings_and_legacy_arguments_still_reach_the_daemon() {
        let server = AskServer::new();
        for name in ["ask", "whats_next"] {
            let tool = server.tool_router.get(name).unwrap();
            let schema = Value::Object((*tool.input_schema).clone());
            let property = schema.pointer("/properties/escalate").unwrap();
            assert!(property.to_string().contains("string"));
            assert!(!property.to_string().contains("boolean"));
            assert!(property["description"].as_str().unwrap().len() < 140);
        }
        for (value, reason, legacy) in [
            (
                json!(" -why \"now\"\n第二行 "),
                Some("-why \"now\"\n第二行"),
                false,
            ),
            (json!(""), Some(""), false),
            (json!(true), None, true),
            (json!(false), None, false),
            (Value::Null, None, false),
        ] {
            let ask: AskParams = serde_json::from_value(json!({
                "message": "Q", "escalate": value.clone()
            }))
            .unwrap();
            let next: WhatsNextParams = serde_json::from_value(json!({
                "message": "done", "escalate": value
            }))
            .unwrap();
            for argv in [build_argv(&ask), build_whats_next_argv(&next)] {
                let parsed =
                    crate::cli::args::parse_ask(&argv, crate::i18n::Lang::En, None, true).unwrap();
                assert_eq!(parsed.escalation_reason.as_deref(), reason);
                assert_eq!(parsed.escalate, legacy);
            }
        }
    }

    #[test]
    fn ask_tool_schema_inlines_question_and_option_fields() {
        let server = AskServer::new();
        let tool = server.tool_router.get("ask").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());

        assert!(
            !contains_ref(&schema),
            "ask input schema must not expose $ref"
        );
        assert!(schema.get("$defs").is_none());
        assert_eq!(
            schema.pointer("/properties/questions/items/type"),
            Some(&json!("object"))
        );
        assert_eq!(
            schema.pointer("/properties/questions/items/properties/question/type"),
            Some(&json!("string"))
        );
        assert_eq!(
            schema.pointer("/properties/questions/items/required"),
            Some(&json!(["question"]))
        );
        assert_eq!(
            schema.pointer("/properties/questions/items/properties/options/items/type"),
            Some(&json!("object"))
        );
        assert_eq!(
            schema.pointer(
                "/properties/questions/items/properties/options/items/properties/text/type"
            ),
            Some(&json!("string"))
        );
        assert_eq!(
            schema.pointer("/properties/questions/items/properties/options/items/required"),
            Some(&json!(["text"]))
        );
    }

    #[test]
    fn ask_and_todo_declare_no_output_schema() {
        // 方案 A（spec mcp.md D5）：不声明 output schema，结果为 CLI 同款文本区块。
        let server = AskServer::new();
        for name in ["ask", "todo"] {
            let tool = server.tool_router.get(name).unwrap();
            assert!(tool.output_schema.is_none(), "{name}");
        }
    }

    #[test]
    fn ask_description_documents_text_block_markers() {
        let server = AskServer::new();
        let description = server
            .tool_router
            .get("ask")
            .unwrap()
            .description
            .clone()
            .unwrap_or_default();
        for marker in [
            crate::cli::output::MARKER_SELECTED_OPTIONS,
            crate::cli::output::MARKER_USER_INPUT,
            crate::cli::output::MARKER_FILES,
            crate::cli::output::MARKER_USER_ANNOTATIONS,
            crate::cli::output::MARKER_STATUS,
        ] {
            assert!(description.contains(marker), "{marker}");
        }
        assert!(description.contains("# Q1"));
    }

    #[test]
    fn ask_description_points_at_the_cli_guide_for_html_previews() {
        // docs/specs/html-annotations.md H14: how to write an HTML preview is read on demand, through
        // the CLI, so the always-on text keeps the trigger word and the command and nothing else. The
        // tool has no parameter for it: reading a guide asks nobody, and `ask` is only the call shapes
        // of docs/specs/ask-call-shapes.md D4.
        let server = AskServer::with_features(false, true);
        let tool = server.tool_router.get("ask").unwrap();
        let description = tool.description.clone().unwrap_or_default();
        assert!(description.contains("```html preview"), "{description}");
        assert!(
            description.contains("`AskHuman help html`"),
            "{description}"
        );
        assert!(!description.contains("stays code"), "{description}");
        assert!(!description.contains("offline sandbox"), "{description}");
        let schema = Value::Object((*tool.input_schema).clone());
        assert!(schema.pointer("/properties/help").is_none(), "{schema}");
    }

    #[test]
    fn ask_offers_no_reply_as_a_non_blocking_note() {
        // docs/specs/agent-notes.md §4.4 with the name of docs/specs/ask-call-shapes.md D5: the property
        // is `no_reply`; the tool description says a note needs no answer and returns immediately, and
        // the property description says what it is for. The old name is understood but not offered.
        let server = AskServer::new();
        let tool = server.tool_router.get("ask").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        assert!(schema
            .pointer("/properties/no_reply/type")
            .unwrap()
            .to_string()
            .contains("boolean"));
        assert!(schema.pointer("/properties/async").is_none());
        assert!(!schema.to_string().contains("async"), "{schema}");
        assert_eq!(
            ask_property_text(&schema, "/properties/no_reply/description"),
            "Send `message` (and `files`) as a note while you keep working: returns immediately, no reply expected."
        );
        assert!(schema
            .get("required")
            .is_none_or(|required| !required.to_string().contains("no_reply")));
        assert_eq!(
            ask_property_text(&schema, "/properties/message/description"),
            "Shared context/description shown above all questions, rendered as Markdown (GitHub-flavored: \
headings, lists, code blocks, tables, links, etc.). When no `questions` are given, this text itself \
becomes the single question. With `whats_next` it is your completion report; with `no_reply` it is the note."
        );

        let description = tool.description.clone().unwrap_or_default();
        assert!(description.contains(
            "Set `no_reply: true` to send `message` (and `files`) as a non-blocking note that needs no answer; it returns immediately."
        ));
        assert!(!description.contains("async"), "{description}");
        // The sentence the switch withdraws is the last one, exactly as `ASK_NO_REPLY_SENTENCE` has it.
        assert!(
            description.ends_with(ASK_NO_REPLY_SENTENCE),
            "{description}"
        );
    }

    #[test]
    fn with_notes_off_ask_is_the_tool_from_before_notes_existed() {
        // docs/specs/agent-notes.md D24: no `no_reply` property and nothing that names it; the rest of the
        // tool is as it is with notes on.
        let on = AskServer::with_features(false, true);
        let off = AskServer::with_features(false, false);
        assert!(!off.notes && on.notes);

        let on_tool = on.tool_router.get("ask").unwrap();
        let off_tool = off.tool_router.get("ask").unwrap();
        let on_description = on_tool.description.clone().unwrap_or_default();
        let off_description = off_tool.description.clone().unwrap_or_default();
        assert_eq!(
            off_description,
            on_description.strip_suffix(ASK_NO_REPLY_SENTENCE).unwrap()
        );
        assert!(!off_description.contains("no_reply"), "{off_description}");
        assert!(!off_description.contains("async"), "{off_description}");
        assert!(off_description.ends_with("for the end-of-task handoff (see that field)."));

        let on_schema = Value::Object((*on_tool.input_schema).clone());
        let off_schema = Value::Object((*off_tool.input_schema).clone());
        assert!(on_schema.pointer("/properties/no_reply").is_some());
        assert!(off_schema.pointer("/properties/no_reply").is_none());
        // The two descriptions that named the flag end where they did before it was added.
        assert_eq!(
            ask_property_text(&off_schema, "/properties/message/description"),
            "Shared context/description shown above all questions, rendered as Markdown (GitHub-flavored: \
headings, lists, code blocks, tables, links, etc.). When no `questions` are given, this text itself \
becomes the single question. With `whats_next` it is your completion report."
        );
        assert!(
            ask_property_text(&off_schema, "/properties/whats_next/description")
                .ends_with("so this cannot be combined with `questions`.")
        );
        // Every other property is what it was, so the only differences are the ones the switch owns.
        let mut expected = on_schema.clone();
        expected["properties"]
            .as_object_mut()
            .unwrap()
            .remove("no_reply");
        for property in ["message", "whats_next"] {
            expected["properties"][property]["description"] =
                off_schema["properties"][property]["description"].clone();
        }
        assert_eq!(off_schema, expected);
        assert!(!off_schema.to_string().contains("no_reply"), "{off_schema}");
        assert!(!off_schema.to_string().contains("async"), "{off_schema}");

        let on_last = on.tool_router.get("show_last").unwrap();
        let off_last = off.tool_router.get("show_last").unwrap();
        assert_eq!(
            off_last.description.as_deref().unwrap(),
            on_last
                .description
                .as_deref()
                .unwrap()
                .strip_suffix(SHOW_LAST_NOTE_ID_SENTENCE)
                .unwrap()
        );
        let mut expected = Value::Object((*on_last.input_schema).clone());
        assert!(expected["properties"]
            .as_object_mut()
            .unwrap()
            .remove("note_id")
            .is_some());
        assert_eq!(Value::Object((*off_last.input_schema).clone()), expected);

        // The other tools are untouched, including the hidden catalog of a delegated run.
        for name in [
            "whats_next",
            "todo",
            "todo_add",
            "todo_list",
            "todo_update",
            "todo_complete",
        ] {
            assert_eq!(
                serde_json::to_value(on.tool_router.get(name).unwrap()).unwrap(),
                serde_json::to_value(off.tool_router.get(name).unwrap()).unwrap(),
                "{name}"
            );
        }
        assert!(AskServer::with_features(true, false)
            .tool_router
            .list_all()
            .is_empty());
    }

    #[test]
    fn with_notes_off_no_reply_is_not_checked_as_a_note() {
        // A call that names `no_reply` (or its old name) is not turned into a note's own error
        // ("cannot be combined with `questions`" and the like): it is judged like a call that never
        // mentioned it, and the CLI child then refuses the flag as an unknown option.
        for flag in ["no_reply", "async"] {
            let with_questions = params(json!({ flag: true, "questions": [{ "question": "Q?" }] }));
            let with_message = params(json!({ flag: true, "message": "FYI" }));
            let files_only = params(json!({ flag: true, "files": ["/tmp/a.png"] }));
            assert!(check_ask_params(&with_questions, false).is_ok());
            assert!(check_ask_params(&with_message, false).is_ok());
            // Nothing to ask without the flag: the ordinary rule, not the note's.
            let error = check_ask_params(&files_only, false).unwrap_err();
            assert!(
                error.message.contains("ask requires `message`"),
                "{error:?}"
            );

            // With notes on the same calls are judged as notes.
            let error = check_ask_params(&with_questions, true).unwrap_err();
            assert!(error.message.contains("cannot be combined"), "{error:?}");
            assert!(check_ask_params(&with_message, true).is_ok());
            assert!(check_ask_params(&files_only, true).is_ok());
        }
    }

    #[test]
    fn the_handoff_is_exclusive_and_its_error_names_no_reply_only_while_notes_are_on() {
        let with_questions =
            params(json!({ "whats_next": {}, "questions": [{ "question": "Q?" }] }));
        let on = check_ask_params(&with_questions, true).unwrap_err();
        assert!(on.message.contains("`questions` or `no_reply`"), "{on:?}");
        let off = check_ask_params(&with_questions, false).unwrap_err();
        assert!(off.message.contains("combined with `questions`"), "{off:?}");
        assert!(!off.message.contains("no_reply"), "{off:?}");

        // Alone, with a report, with suggestions, with files: all fine; so is nothing else needed.
        for ok in [
            json!({ "whats_next": {} }),
            json!({ "message": "done", "whats_next": {} }),
            json!({ "whats_next": { "options": [{ "text": "Next" }] } }),
            json!({ "message": "done", "whats_next": {}, "files": ["/tmp/r.md"] }),
        ] {
            for notes in [true, false] {
                assert!(check_ask_params(&params(ok.clone()), notes).is_ok(), "{ok}");
            }
        }
        // Without any of the three shapes there is nothing to send.
        let nothing = check_ask_params(&params(json!({})), true).unwrap_err();
        assert!(nothing.message.contains("or `whats_next`"), "{nothing:?}");
    }

    #[test]
    fn files_block_paths_parses_single_and_multi_question_output() {
        let single = "[selected_options]\nA\n\n[user_input]\nhi\n\n[files]\n/tmp/a.png\n/tmp/b.md";
        assert_eq!(
            files_block_paths(single),
            vec![PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b.md")]
        );

        let multi =
            "# Q1\n[files]\n/tmp/a.png\n\n---\n\n# Q2\n[user_input]\nok\n\n[files]\n/tmp/c.jpeg";
        assert_eq!(
            files_block_paths(multi),
            vec![PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/c.jpeg")]
        );

        // 无 [files] 区块（含取消路径）→ 无路径；user_input 里的普通文本行不会被误收。
        assert!(files_block_paths("[status]\nThe user canceled.").is_empty());
        assert!(files_block_paths("[user_input]\nsee files: /tmp/x.png").is_empty());
    }

    #[test]
    fn files_block_paths_does_not_read_the_notes_block_as_paths() {
        // The notes block follows after a blank line, so the files block has ended by then.
        let text = "[user_input]\nhi\n\n[files]\n/tmp/a.png\n\n[user_annotations]\n> /tmp/quoted.png\nlook at this";
        assert_eq!(files_block_paths(text), vec![PathBuf::from("/tmp/a.png")]);
        // What's next with only notes: files first, notes last.
        let notes_only = "[files]\n/tmp/b.png\n\n[user_annotations]\n> a passage\nwhy?";
        assert_eq!(
            files_block_paths(notes_only),
            vec![PathBuf::from("/tmp/b.png")]
        );
        // Several questions: the notes sit behind a rule, after the last answer.
        let multi = "# Q1\n[files]\n/tmp/c.png\n\n---\n\n[user_annotations]\n> p\nn";
        assert_eq!(files_block_paths(multi), vec![PathBuf::from("/tmp/c.png")]);
    }

    #[test]
    fn image_files_filters_by_extension() {
        let text = "[files]\n/tmp/a.PNG\n/tmp/notes.md\n/tmp/b.jpeg";
        let imgs = image_files(text);
        assert_eq!(imgs.len(), 2);
        assert_eq!(imgs[0].1, "image/png");
        assert_eq!(imgs[1].1, "image/jpeg");
    }

    #[test]
    fn text_result_with_images_inlines_baked_annotations_and_deduplicates_files() {
        let req_id = format!("mcp-inline-test-{}", uuid::Uuid::new_v4());
        let ann_dir = crate::paths::request_temp_dir(&req_id).join("annotated");
        std::fs::create_dir_all(&ann_dir).unwrap();
        let reply_ann = ann_dir.join("reply-1-annotated.png");
        let att_ann = ann_dir.join("mockup-2-annotated.png");
        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 100, 50, 255]));
        img.save(&reply_ann).unwrap();
        img.save(&att_ann).unwrap();

        let text = format!(
            "[files]\n{}\n\n[user_annotations]\n# {} (16×16; unmarked original: /tmp/orig.png)\n[1] pin (x=8, y=8)\n\n# {} (16×16; annotated copy of /tmp/mockup.png)\n[1] pin (x=4, y=4)\n\n# /etc/passwd (16×16; fake)",
            reply_ann.display(),
            reply_ann.display(),
            att_ann.display()
        );
        let result = text_result_with_images(&text);
        // 1 text block + 2 unique images (reply_ann deduplicated, att_ann inlined, /etc/passwd ignored).
        assert_eq!(result.content.len(), 3);
        let _ = std::fs::remove_dir_all(crate::paths::request_temp_dir(&req_id));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_handoff_inlines_attached_images_like_ask() -> anyhow::Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir()?;
        let image_path = dir.path().join("shot.png");
        let image_bytes = b"\x89PNG\r\n\x1a\nfake";
        std::fs::write(&image_path, image_bytes)?;
        let note_path = dir.path().join("notes.txt");
        std::fs::write(&note_path, "plain")?;

        let executable = dir.path().join("AskHuman");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\nprintf '[files]\\n{}\\n{}\\n'\n",
                image_path.display(),
                note_path.display()
            ),
        )?;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))?;

        let mut server = AskServer::new();
        server.executable = Ok(executable);
        let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            server.serve(server_transport).await?.waiting().await?;
            anyhow::Ok(())
        });
        let (read, mut write) = tokio::io::split(client_transport);
        let mut reader = BufReader::new(read);
        send_json(
            &mut write,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": { "name": "whats-next-img-test", "version": "0" }
                }
            }),
        )
        .await;
        assert!(read_response(&mut reader, 1).await.get("result").is_some());
        send_json(
            &mut write,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;

        // The handoff as a parameter of `ask`, and as the old tool that is no longer listed.
        for (id, (tool, arguments)) in [
            ("ask", json!({ "message": "done", "whats_next": {} })),
            ("whats_next", json!({ "message": "done" })),
        ]
        .into_iter()
        .enumerate()
        {
            let id = id as i64 + 2;
            send_json(
                &mut write,
                json!({
                    "jsonrpc": "2.0", "id": id, "method": "tools/call",
                    "params": { "name": tool, "arguments": arguments }
                }),
            )
            .await;
            let response = read_response(&mut reader, id).await;
            assert_ne!(response.pointer("/result/isError"), Some(&json!(true)));
            let content = response
                .pointer("/result/content")
                .and_then(Value::as_array)
                .expect("content array");
            assert_eq!(
                content.len(),
                2,
                "{tool}: expected text + one inlined image: {response}"
            );
            assert_eq!(
                content[0].get("text"),
                Some(&json!(format!(
                    "[files]\n{}\n{}",
                    image_path.display(),
                    note_path.display()
                )))
            );
            assert_eq!(content[1].get("type"), Some(&json!("image")));
            assert_eq!(content[1].get("mimeType"), Some(&json!("image/png")));
            assert_eq!(
                content[1].get("data"),
                Some(&json!(
                    base64::engine::general_purpose::STANDARD.encode(image_bytes)
                ))
            );
        }

        drop(write);
        drop(reader);
        server_task.await??;
        Ok(())
    }

    #[test]
    fn cursor_post_end_wakeup_guard_suppresses_only_cursor_after_turn_end() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path();
        let transcript = dir.path().join("cursor-session.jsonl");
        std::fs::write(
            &transcript,
            "{\"role\":\"user\",\"content\":\"hello\"}\n{\"role\":\"assistant\",\"content\":\"done\"}\n",
        )
        .unwrap();

        let cursor_binding = crate::context_binding::AgentBinding {
            agent_kind: "cursor".into(),
            session_id: "cursor-s1".into(),
        };
        let claude_binding = crate::context_binding::AgentBinding {
            agent_kind: "claude".into(),
            session_id: "cursor-s1".into(),
        };
        let lookup = |_: &str| Some(transcript.clone());

        // Not ended yet -> passes through.
        assert!(cursor_post_end_wakeup_guard_with(
            Some(&cursor_binding),
            "whats_next",
            true,
            state_dir,
            &lookup,
        )
        .is_none());

        // Mark session ended with current transcript length.
        crate::cursor_bg::mark_session_ended_with_transcript_in(
            state_dir,
            "cursor-s1",
            Some("turn-1"),
            Some(&transcript),
        );

        // Guard disabled -> passes through.
        assert!(cursor_post_end_wakeup_guard_with(
            Some(&cursor_binding),
            "whats_next",
            false,
            state_dir,
            &lookup,
        )
        .is_none());

        // Non-cursor binding -> passes through.
        assert!(cursor_post_end_wakeup_guard_with(
            Some(&claude_binding),
            "ask",
            true,
            state_dir,
            &lookup,
        )
        .is_none());

        // Cursor post-end wakeup -> returns silent receipt without error.
        let suppressed = cursor_post_end_wakeup_guard_with(
            Some(&cursor_binding),
            "whats_next",
            true,
            state_dir,
            &lookup,
        )
        .expect("should suppress post-end wakeup");
        assert_ne!(suppressed.is_error, Some(true));
        let receipt = crate::cursor_bg::post_end_askhuman_silent_receipt();
        assert_eq!(suppressed.content.len(), 1);
        let val = serde_json::to_value(&suppressed).unwrap();
        let text = val
            .pointer("/content/0/text")
            .and_then(Value::as_str)
            .expect("text content");
        assert_eq!(text, receipt);
        assert!(text.starts_with("[cursor_away_report_saved]"));

        // A real human prompt appended afterwards clears the marker and allows the call.
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript)
            .unwrap();
        writeln!(
            f,
            "{}",
            serde_json::json!({"role": "user", "content": "<user_query>Next real task</user_query>"})
        )
        .unwrap();
        assert!(cursor_post_end_wakeup_guard_with(
            Some(&cursor_binding),
            "ask",
            true,
            state_dir,
            &lookup,
        )
        .is_none());
    }

    #[test]
    fn whats_next_handoff_schema_validation_and_argv_mapping() {
        let server = AskServer::new();
        let tool = server.tool_router.get("ask").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        for field in ["handoff_prompt", "handoff_cmd"] {
            let prop = schema
                .pointer(&format!("/properties/whats_next/properties/{field}"))
                .unwrap_or_else(|| panic!("missing schema property for {field}"));
            assert!(prop["type"].to_string().contains("string"), "{prop}");
        }

        let params: AskParams = serde_json::from_value(json!({
            "message": "Phase 1 complete",
            "whats_next": {
                "options": [{"text": "Tune tests", "recommended": true}],
                "handoff_prompt": "Start Phase 2 from summary.md",
                "handoff_cmd": "claude -p next"
            }
        }))
        .unwrap();
        check_ask_params(&params, true).unwrap();
        assert_eq!(
            build_argv(&params),
            vec![
                "Phase 1 complete",
                "--whats-next",
                "-o!",
                "Tune tests",
                "--handoff-prompt",
                "Start Phase 2 from summary.md",
                "--handoff-cmd",
                "claude -p next",
            ]
        );

        let blank_prompt: AskParams = serde_json::from_value(json!({
            "whats_next": { "handoff_prompt": "   " }
        }))
        .unwrap();
        assert!(check_ask_params(&blank_prompt, true).is_err());

        let blank_cmd: AskParams = serde_json::from_value(json!({
            "whats_next": { "handoff_cmd": "" }
        }))
        .unwrap();
        assert!(check_ask_params(&blank_cmd, true).is_err());

        let legacy: WhatsNextParams = serde_json::from_value(json!({
            "message": "Done",
            "handoff_prompt": "Next",
            "handoff_cmd": "codex"
        }))
        .unwrap();
        assert_eq!(
            build_whats_next_argv(&legacy),
            vec![
                "Done",
                "--whats-next",
                "--handoff-prompt",
                "Next",
                "--handoff-cmd",
                "codex",
            ]
        );
    }
}
