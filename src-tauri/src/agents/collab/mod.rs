//! Agent Collaboration API shared types, policy engine, activity timeline, and audit log
//! (docs/specs/agent-collaboration-api.md D1-D13).

use serde::{Deserialize, Serialize};

use super::AgentKind;
use crate::models::FileAttachment;

/// Hints collected by the CLI or MCP process about the calling process tree.
/// The daemon NEVER trusts these blindly to forge another Agent or Human identity (D2);
/// it verifies process ancestors, env markers, and MCP bindings fail-closed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabCaller {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Antigravity conversation UUID candidates observed in the caller process environment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antigravity_candidates: Vec<String>,
    /// True when invoked through AskHuman's MCP server process (which resolves session binding
    /// outside the Agent's shell sandbox).
    #[serde(default)]
    pub mcp_bound: bool,
    /// True only when the CLI process found zero Agent env markers and zero Agent ancestors
    /// in its process tree. The daemon cross-checks `pid` before honoring human-script mode.
    #[serde(default)]
    pub human_script_candidate: bool,
}

/// Wire envelope carried inside `session_edit::Op::Collab` over frozen IPC v7.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabRequest {
    pub caller: CollabCaller,
    pub action: CollabAction,
}

/// Permission preset requested by `agents spawn` (D7).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpawnPermission {
    #[default]
    AgentDefault,
    Yolo,
    ReadOnly,
}

impl SpawnPermission {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" | "agent-default" => Some(Self::AgentDefault),
            "yolo" => Some(Self::Yolo),
            "read-only" | "readonly" | "ro" => Some(Self::ReadOnly),
            _ => None,
        }
    }
}

/// Structured answer for one question in a multi-question `agents reply` call (D12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyQuestionAnswer {
    /// 1-based question index.
    pub question: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Collaboration actions routed through `session_edit::Op::Collab` over frozen IPC v7.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum CollabAction {
    #[serde(rename_all = "camelCase")]
    List {
        #[serde(default)]
        all: bool,
        #[serde(default)]
        tree: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    #[serde(rename_all = "camelCase")]
    Read {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_chars: Option<usize>,
        #[serde(default)]
        full: bool,
    },
    #[serde(rename_all = "camelCase")]
    Wait {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default)]
        any: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Send {
        target: String,
        message: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
        #[serde(default)]
        no_wake: bool,
        #[serde(default)]
        idle_only: bool,
        #[serde(default)]
        dry_run: bool,
    },
    #[serde(rename_all = "camelCase")]
    Spawn {
        agent: AgentKind,
        task: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default)]
        permission: SpawnPermission,
        /// Older v7 clients always sent a concrete preset. Only new clients opt into
        /// resolution by the daemon, with agent-default as the old-daemon fallback.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        permission_omitted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placement: Option<crate::config::RexPlacementMode>,
        #[serde(default)]
        keep_open: bool,
        #[serde(default)]
        detached: bool,
    },
    #[serde(rename_all = "camelCase")]
    Inbox {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default)]
        full: bool,
    },
    #[serde(rename_all = "camelCase")]
    Reply {
        request_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<ReplyQuestionAnswer>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
        #[serde(default)]
        approve_end: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        escalate: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Adopt { target: String },
    #[serde(rename_all = "camelCase")]
    Detach { target: String },
    #[serde(rename_all = "camelCase")]
    Close {
        target: String,
        #[serde(default)]
        force: bool,
    },
    #[serde(rename_all = "camelCase")]
    History {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    /// Reopen and reconcile the Rex child-session dock for the caller's Rex window.
    Dock,
}

/// Use the same visible edges when budgeting a limited list and rendering it.
pub(crate) fn tree_parents(rows: &[serde_json::Value]) -> Vec<Option<usize>> {
    let by_id: std::collections::HashMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| ((row["kind"].as_str(), row["sessionId"].as_str()), i))
        .collect();
    let parents: Vec<_> = rows
        .iter()
        .map(|row| {
            let (kind, id) = if (row["state"] == "ended" && row["spawnedByCollab"] == true)
                || (row["silent"] == true && row["supervisorSessionId"].is_null())
            {
                ("parentKind", "parentSessionId")
            } else {
                ("supervisorKind", "supervisorSessionId")
            };
            let id = row[id].as_str()?;
            match row[kind].as_str() {
                Some(kind) => by_id.get(&(Some(kind), Some(id))).copied(),
                None => rows.iter().position(|r| r["sessionId"] == id),
            }
        })
        .collect();

    // Invalid chains must still produce a visible row.
    parents
        .iter()
        .enumerate()
        .map(|(i, &parent)| {
            let mut cursor = parent;
            for _ in 0..super::registry::AgentRegistry::MAX_GRAPH_DEPTH {
                let Some(j) = cursor else { return parent };
                if j == i {
                    return None;
                }
                cursor = parents[j];
            }
            if cursor.is_none() {
                parent
            } else {
                None
            }
        })
        .collect()
}

/// High-precision quiescence state for `agents list` / `agents read` / `agents wait` (D8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quiescence {
    Working,
    ParkedOnBackground,
    WaitingChildren,
    WaitingSupervisor,
    WaitingHuman,
    Idle,
    Failed,
    Ended,
}

impl Quiescence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::ParkedOnBackground => "parkedOnBackground",
            Self::WaitingChildren => "waitingChildren",
            Self::WaitingSupervisor => "waitingSupervisor",
            Self::WaitingHuman => "waitingHuman",
            Self::Idle => "idle",
            Self::Failed => "failed",
            Self::Ended => "ended",
        }
    }

    pub fn is_terminal_for_wait(self) -> bool {
        matches!(
            self,
            Self::Idle | Self::Failed | Self::Ended | Self::WaitingSupervisor
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    Tool,
    Turn,
    Message,
    Ask,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityStatus {
    Running,
    Ok,
    Error,
}

/// One high-signal step recorded in the daemon's in-memory `ActivityTimeline` ring buffer (D8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub seq: u64,
    pub at: u64,
    pub kind: ActivityKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub status: ActivityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub brief: String,
    #[serde(default = "default_repeat_count", skip_serializing_if = "is_one")]
    pub count: u32,
}

fn default_repeat_count() -> u32 {
    1
}

fn is_one(value: &u32) -> bool {
    *value <= 1
}

/// One persisted peer collaboration audit entry (`state/agent-collab-history.json`, D5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerAuditEntry {
    pub id: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_kind: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_session_id: Option<String>,
    pub from_label: String,
    pub to_kind: AgentKind,
    pub to_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_title: Option<String>,
    pub action: String,
    pub summary: String,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_hook_event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_thread_id: Option<String>,
}

pub mod audit;
pub mod close_coord;
pub mod policy;
pub mod supervision;
pub mod timeline;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn spawn_omission_is_additive_in_both_v7_directions() {
        #[derive(Deserialize)]
        struct LegacySpawn {
            permission: SpawnPermission,
        }
        let mut body = json!({"action":"spawn", "agent":"codex", "task":"review", "permission":"agent-default"});
        for legacy in [
            body.clone(),
            json!({"action":"spawn", "agent":"codex", "task":"review"}),
        ] {
            let action: CollabAction = from_value(legacy).unwrap();
            assert!(matches!(
                action,
                CollabAction::Spawn {
                    permission: SpawnPermission::AgentDefault,
                    permission_omitted: false,
                    ..
                }
            ));
            assert!(to_value(action).unwrap().get("permissionOmitted").is_none());
        }
        body["permissionOmitted"] = json!(true);
        let action: CollabAction = from_value(body).unwrap();
        let wire = to_value(action).unwrap();
        assert_eq!(wire["permissionOmitted"], true);
        assert_eq!(
            from_value::<LegacySpawn>(wire).unwrap().permission,
            SpawnPermission::AgentDefault
        );
    }

    #[test]
    fn close_defaults_to_unforced() {
        let action: CollabAction = from_value(json!({"action":"close","target":"s1"})).unwrap();
        assert_eq!(
            action,
            CollabAction::Close {
                target: "s1".into(),
                force: false,
            }
        );
    }

    #[test]
    fn forced_close_round_trips() {
        let body = json!({"action":"close","target":"s1","force":true});
        let action: CollabAction = from_value(body.clone()).unwrap();
        assert_eq!(to_value(action).unwrap(), body);
    }
}
