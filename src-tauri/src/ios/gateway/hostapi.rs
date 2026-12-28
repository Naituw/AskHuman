//! Types of the daemon-facing API that Agents, Watch, interjections and new tasks need on top of
//! the question flow (plan §4.4, §4.6, §4.7). The gateway never touches the Agent registry or
//! the terminal itself; it only talks in these shapes.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

use crate::ios::wire::{SkillDeliveryMode, SkillOption, TaskOptions, TodoList, TodoOption};

/// One Watch frame as the daemon computes it.
#[derive(Debug, Clone)]
pub struct FrameData {
    /// Frame fields (`phase`, `title`, `text`, `steps`, …). The gateway adds `failed`.
    pub frame: Value,
    /// Changes whenever the visible content changes; unchanged frames are not sent again.
    pub sig: String,
    /// The Agent session ended with this frame.
    pub ended: bool,
}

/// What the daemon did with an interjection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterjectResult {
    /// `queued`, `delivered` or `rejected`.
    pub status: &'static str,
    /// `notWorking`, `unsupported`, `empty`, `notFound`, … when rejected.
    pub reason: Option<String>,
    /// Interjections still waiting for the Agent (including this one when queued).
    pub pending: u64,
    pub started_control: Option<crate::agents::control::StartedControl>,
}

impl InterjectResult {
    pub fn rejected(reason: &str) -> Self {
        Self {
            status: "rejected",
            reason: Some(reason.to_string()),
            pending: 0,
            started_control: None,
        }
    }
}

/// Explicit queue edits never start a native continuation on an idle agent.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueueEdit {
    Append,
    Replace,
}

/// A file the phone uploaded for an interjection or task, staged on disk by the gateway.
#[derive(Debug, Clone)]
pub struct StagedFile {
    pub name: String,
    // `is_image` is derived from the media type before staging; nothing reads it afterwards.
    #[allow(dead_code)]
    pub mime: String,
    pub path: PathBuf,
    pub size: u64,
    pub is_image: bool,
}

/// What a phone may pick when creating a task, and where each workspace id points.
#[derive(Debug, Clone)]
pub struct TaskChoices {
    pub options: TaskOptions,
    /// Workspace id (hash of the canonical path) → absolute path.
    pub workspaces: HashMap<String, String>,
}

impl TaskChoices {
    /// Creation is not possible (feature off, nothing ready, …).
    pub fn blocked(permission_mode: &str, reason: &str) -> Self {
        Self {
            options: TaskOptions {
                req_id: None,
                attachments_supported: None,
                enabled: false,
                blocked: Some(reason.to_string()),
                permission_mode: permission_mode.to_string(),
                workspaces: Vec::new(),
                agents: Vec::new(),
            },
            workspaces: HashMap::new(),
        }
    }
}

/// The catalog result for a workspace and Agent.
#[derive(Debug, Clone)]
pub struct TaskSkillsReply {
    pub status: String,
    pub delivery_mode: SkillDeliveryMode,
    pub truncated: bool,
    pub skills: Vec<SkillOption>,
}

impl TaskSkillsReply {
    pub fn failed() -> Self {
        Self {
            status: "failed".into(),
            delivery_mode: SkillDeliveryMode::NativeMulti,
            truncated: false,
            skills: Vec::new(),
        }
    }
}

/// A validated `task.create`.
#[derive(Debug, Clone)]
pub struct TaskLaunch {
    pub files: Vec<StagedFile>,
    pub speed: Option<crate::agents::model_catalog::TaskSpeed>,
    /// Cursor only: the phone allowed Max mode for this task.
    pub allow_max: bool,
    pub phone_id: String,
    pub client_msg_id: String,
    pub workspace: String,
    pub agent_kind: String,
    /// `default` or `yolo`.
    pub permission: String,
    pub todo_id: Option<String>,
    pub text: String,
    pub skills: Vec<String>,
    /// A model id the phone picked; `None` leaves it to the Agent. Well-formed, but not yet
    /// matched against the Agent's catalog: the host does that.
    pub model: Option<String>,
    /// A reasoning effort the phone picked; `None` leaves it to the Agent. Same status as `model`.
    pub effort: Option<String>,
    /// The mark the new session wears; the host checks it against the vocabulary and arms it with the launch.
    pub mark: Option<crate::ios::wire::MarkView>,
}

/// Todos offered for a workspace.
#[derive(Debug, Clone, Default)]
pub struct TodoChoices {
    pub todos: Vec<TodoOption>,
    pub overflow: u64,
}

/// A project todo a phone picked while answering (docs/specs/special-replies.md D28/D29): what the
/// gateway needs to put it into the answer the way the popup does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoPick {
    pub id: String,
    /// Localized assignment with a short label and the stable todo link.
    pub assignment: String,
}

/// What the daemon did with a todo write (docs/specs/ios-todos.md §6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoApplied {
    /// `ok`, `notFound` (the project or the todo is gone), `rejected` or `failed`.
    pub status: &'static str,
    /// `unknownProject`, `notFound`, `cloudOnly`, `persist`, `unsupported`, …
    pub reason: Option<String>,
    /// The id `add` created.
    pub todo_id: Option<String>,
    /// The project as it is after the write; `None` when it is unknown.
    pub list: Option<TodoList>,
}

impl TodoApplied {
    pub fn ok(todo_id: Option<String>, list: Option<TodoList>) -> Self {
        Self {
            status: "ok",
            reason: None,
            todo_id,
            list,
        }
    }

    pub fn refused(status: &'static str, reason: &str, list: Option<TodoList>) -> Self {
        Self {
            status,
            reason: Some(reason.to_string()),
            todo_id: None,
            list,
        }
    }

    pub fn rejected(reason: &str) -> Self {
        Self::refused("rejected", reason, None)
    }
}

/// What the Mac's away engine holds, in the phone's terms (docs/specs/special-replies.md D31–D34).
/// The gateway adds the revision and sends it as `away.state`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AwayView {
    pub paused_since_ms: Option<i64>,
    pub global: Option<crate::ios::wire::AwayGlobal>,
    /// Sessions of a known Agent that were set on their own.
    pub sessions: Vec<crate::ios::wire::AwaySession>,
    /// Escalated questions still waiting for an answer.
    pub escalated_waiting: u32,
}

impl AwayView {
    /// The phone's picture of the engine's snapshot: sessions of a known Agent only (a `sid:` key is
    /// the Agent's own session id, the one in the phone's `agentKey`; MCP instance keys name nothing
    /// the phone lists).
    pub fn from_snapshot(snapshot: &crate::daemon::away::AwaySnapshot) -> Self {
        Self {
            paused_since_ms: snapshot
                .global
                .as_ref()
                .filter(|g| g.mute_all)
                .map(|g| g.since_ms as i64),
            global: snapshot
                .global
                .as_ref()
                .filter(|global| !global.mute_all)
                .map(|global| crate::ios::wire::AwayGlobal {
                    since_ms: global.since_ms as i64,
                    note: global.note.clone(),
                    replies: global.replies,
                }),
            sessions: snapshot
                .sessions
                .iter()
                .filter_map(|session| {
                    Some(crate::ios::wire::AwaySession {
                        session_id: session.session_key.strip_prefix("sid:")?.to_string(),
                        mode: session.mode.as_str().to_string(),
                        since_ms: session.since_ms as i64,
                        note: session.note.clone(),
                        replies: session.replies,
                    })
                })
                .collect(),
            escalated_waiting: snapshot.escalated_waiting,
        }
    }
}

/// Lifecycle events the daemon reports about an Agent session (the subset Follow needs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentEventKind {
    TurnStart,
    TurnEnd,
    /// Tool use, prompts and other signs of life.
    Activity,
    SessionEnd,
}

#[derive(Debug, Clone)]
pub struct AgentEventInfo {
    /// `{kind}:{sessionId}`.
    pub agent_key: String,
    pub event: AgentEventKind,
    /// The turn ended because of an error (never for a plain stop).
    pub failed: bool,
    pub result: Option<crate::agents::result::TurnResult>,
    pub started_control: Option<crate::agents::control::StartedControl>,
}

/// Durable identity of the approval card. The host can reconstruct the same card after restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacPairingRequest {
    pub ticket_id: String,
    pub claim_id: String,
    pub mac_id: String,
    pub mac_name: String,
    pub sas: String,
    pub expires_at_ms: i64,
}

/// One correlated response from a remote Mac. The wire type distinguishes operations within
/// a family (for example, task options from task launch status).
#[allow(dead_code)] // Consumed by the daemon bridge.
pub struct RemoteReply<'a> {
    pub origin: &'a str,
    pub message_type: &'a str,
    pub body: &'a serde_json::Value,
}
