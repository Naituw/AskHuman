//! What a person changes about one of their sessions from AskHuman's windows: the mark on its
//! avatar and the title it shows (`docs/specs/session-marks.md`). The GUI sends one [`Op`] to the
//! daemon, which owns both stores, and gets the answer as JSON.

use serde::{Deserialize, Serialize};

use super::session_marks::Mark;
use super::AgentKind;

/// One change to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    /// Put a mark on the session, or take it off (`mark` absent).
    #[serde(rename_all = "camelCase")]
    SetMark {
        agent: AgentKind,
        session_id: String,
        #[serde(default)]
        mark: Option<Mark>,
    },
    /// Give the session the title the person typed. It is pinned: the Agent's own naming stops.
    #[serde(rename_all = "camelCase")]
    SetTitle {
        agent: AgentKind,
        session_id: String,
        title: String,
    },
    /// Name the mark of a task that is still starting. The daemon holds it until the task's Agent
    /// first reports under `launch_id`, then puts it on that session.
    #[serde(rename_all = "camelCase")]
    ArmLaunchMark {
        agent: AgentKind,
        launch_id: String,
        mark: Mark,
    },
    /// The same change on a session of another Mac that this Mac lists (a paired Mac, by `host_id`): that Mac owns the
    /// session, applies the change, and its answer comes back in the same shape. Only a mark or a title can be changed
    /// this way. An older daemon does not know the variant and refuses it.
    #[serde(rename_all = "camelCase")]
    OnMac { host_id: String, edit: Box<Op> },
    /// Agent Collaboration API request (CLI `AskHuman agents ...`, MCP `agents`, and Console controls).
    #[serde(rename_all = "camelCase")]
    Collab {
        request: super::collab::CollabRequest,
    },
    /// Human-initiated close from the local Desktop Console.
    #[serde(rename_all = "camelCase")]
    CloseSession {
        agent: AgentKind,
        session_id: String,
        #[serde(default)]
        force: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_process_gen: Option<u64>,
    },
    /// Human-initiated detach from Desktop Console: clears supervision and promotes any in-flight
    /// supervised request to Human popup/iOS/IM with zero loss (D3).
    #[serde(rename_all = "camelCase")]
    DetachSession {
        agent: AgentKind,
        session_id: String,
    },
    /// Human-initiated dynamic supervision assignment from Desktop Console (D3).
    #[serde(rename_all = "camelCase")]
    AdoptSession {
        target_agent: AgentKind,
        target_session_id: String,
        supervisor_agent: AgentKind,
        supervisor_session_id: String,
    },
    /// Human-initiated override of a supervised pending request: promotes it to Human popup & focuses it.
    #[serde(rename_all = "camelCase")]
    PromoteSupervisedRequest { request_id: String },
    /// Read live SSOT supervised inbox items for a Supervisor session in the Desktop Console.
    #[serde(rename_all = "camelCase")]
    ReadSupervisorInbox {
        agent: AgentKind,
        session_id: String,
    },
    /// Prepare a Rex child session for focusing from the Desktop Console: if it is detached or
    /// minimized inside a managed Rex window, place/swap it into the detail slot (reopening the
    /// dock if needed) before the caller invokes `terminal_focus`.
    #[serde(rename_all = "camelCase")]
    PrepareRexFocus {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_id: Option<String>,
    },
    /// Read-only resolution of inline `agent-ref` keys (`<kind>:<id_or_prefix>`) for local or
    /// paired remote Mac sessions (`docs/specs/agent-refs.md`).
    #[serde(rename_all = "camelCase")]
    ResolveAgentRefs {
        ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
    },
    /// Read-only list of sessions on local or paired remote Mac for Desktop `@` mention menus.
    #[serde(rename_all = "camelCase")]
    AgentMentionList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
    },
}

/// Where a title went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LayerId {
    /// AskHuman's own windows and lists.
    Askhuman,
    /// The terminal, tab or multiplexer window the Agent runs in.
    Terminal,
    /// The Agent's own interface.
    Native,
}

/// How far one layer got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LayerState {
    /// The layer shows the title now.
    Done,
    /// The layer takes it up later (the Agent's next message), or the answer is still pending.
    Queued,
    /// Nothing to write into, or the person turned the layer off.
    Skipped,
    Failed,
}

/// The result of one layer, for the editor's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerReport {
    pub id: LayerId,
    pub state: LayerState,
    /// Why, in English, for the tooltip and the log; the window words the state in the user's language.
    pub detail: String,
    /// Native layer only: when the Agent shows a title written to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<super::native_title::Level>,
}

impl LayerReport {
    pub fn new(id: LayerId, state: LayerState, detail: impl Into<String>) -> Self {
        Self {
            id,
            state,
            detail: detail.into(),
            level: None,
        }
    }
}

/// The answer to [`Op::SetTitle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleReport {
    /// The title as stored (cleaned).
    pub title: String,
    pub layers: Vec<LayerReport>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_op_is_tagged_by_name_and_camel_cased() {
        let op: Op = serde_json::from_str(
            r#"{"op":"setMark","agent":"claude","sessionId":"s1","mark":{"glyph":"F","color":"blue","label":"前端"}}"#,
        )
        .unwrap();
        assert_eq!(
            op,
            Op::SetMark {
                agent: AgentKind::Claude,
                session_id: "s1".into(),
                mark: Some(Mark {
                    glyph: "F".into(),
                    color: "blue".into(),
                    label: "前端".into()
                }),
            }
        );
        let armed: Op = serde_json::from_str(
            r#"{"op":"armLaunchMark","agent":"codex","launchId":"L1","mark":{"glyph":"i:rocket","color":"teal","label":""}}"#,
        )
        .unwrap();
        assert_eq!(
            armed,
            Op::ArmLaunchMark {
                agent: AgentKind::Codex,
                launch_id: "L1".into(),
                mark: Mark {
                    glyph: "i:rocket".into(),
                    color: "teal".into(),
                    label: String::new()
                },
            }
        );
        let clear: Op =
            serde_json::from_str(r#"{"op":"setMark","agent":"codex","sessionId":"s2"}"#).unwrap();
        assert_eq!(
            clear,
            Op::SetMark {
                agent: AgentKind::Codex,
                session_id: "s2".into(),
                mark: None
            }
        );
        let title: Op = serde_json::from_str(
            r#"{"op":"setTitle","agent":"cursor","sessionId":"s3","title":"Plan"}"#,
        )
        .unwrap();
        assert!(matches!(title, Op::SetTitle { .. }));
    }

    #[test]
    fn close_session_round_trips_camel_case_fields() {
        let body = serde_json::json!({
            "op": "closeSession",
            "agent": "codex",
            "sessionId": "s1",
            "force": true,
            "expectedProcessGen": 42
        });
        let op = Op::CloseSession {
            agent: AgentKind::Codex,
            session_id: "s1".into(),
            force: true,
            expected_process_gen: Some(42),
        };
        assert_eq!(serde_json::to_value(&op).unwrap(), body);
        assert_eq!(serde_json::from_value::<Op>(body).unwrap(), op);
    }

    #[test]
    fn close_session_defaults_to_unforced_without_a_process_generation() {
        let mut body = serde_json::json!({"op":"closeSession","agent":"codex","sessionId":"s1"});
        let op: Op = serde_json::from_value(body.clone()).unwrap();
        body["force"] = serde_json::json!(false);
        assert_eq!(serde_json::to_value(op).unwrap(), body);
    }

    #[test]
    fn an_edit_on_another_mac_wraps_the_edit_and_names_the_mac() {
        let wrapped: Op = serde_json::from_str(
            r#"{"op":"onMac","hostId":"host-b","edit":{"op":"setTitle","agent":"claude","sessionId":"s1","title":"Plan"}}"#,
        )
        .unwrap();
        assert_eq!(
            wrapped,
            Op::OnMac {
                host_id: "host-b".into(),
                edit: Box::new(Op::SetTitle {
                    agent: AgentKind::Claude,
                    session_id: "s1".into(),
                    title: "Plan".into(),
                }),
            }
        );
        assert_eq!(
            serde_json::to_value(&wrapped).unwrap(),
            serde_json::json!({
                "op": "onMac",
                "hostId": "host-b",
                "edit": {"op": "setTitle", "agent": "claude", "sessionId": "s1", "title": "Plan"},
            })
        );
    }

    #[test]
    fn a_report_names_its_layer_and_state() {
        let report = TitleReport {
            title: "Plan".into(),
            layers: vec![
                LayerReport::new(LayerId::Askhuman, LayerState::Done, "saved"),
                LayerReport {
                    level: Some(super::super::native_title::Level::Later),
                    ..LayerReport::new(LayerId::Native, LayerState::Queued, "queued")
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::json!({
                "title": "Plan",
                "layers": [
                    {"id": "askhuman", "state": "done", "detail": "saved"},
                    {"id": "native", "state": "queued", "detail": "queued", "level": "later"},
                ],
            })
        );
    }

    #[test]
    fn agent_ref_read_ops_round_trip_camel_case() {
        let resolve = Op::ResolveAgentRefs {
            ids: vec!["codex:0195a1b2-3c4d-7e8f".into()],
            host_id: Some("mac-b".into()),
        };
        let encoded = serde_json::to_value(&resolve).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "op": "resolveAgentRefs",
                "ids": ["codex:0195a1b2-3c4d-7e8f"],
                "hostId": "mac-b"
            })
        );
        assert_eq!(serde_json::from_value::<Op>(encoded).unwrap(), resolve);

        let mention = Op::AgentMentionList { host_id: None };
        let encoded = serde_json::to_value(&mention).unwrap();
        assert_eq!(encoded, serde_json::json!({"op": "agentMentionList"}));
        assert_eq!(serde_json::from_value::<Op>(encoded).unwrap(), mention);
    }
}
