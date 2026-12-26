//! Desktop operations negotiated on a protocol 7 connection.
use crate::daemon::away::{AwayOp, AwaySnapshot};
use crate::ios::{multiplex::wire as mx, wire};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopupRef {
    pub ui_key: String,
    pub target_host: String,
    pub origin_request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PopupOrigin {
    Local,
    Remote(Box<RemoteOrigin>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOrigin {
    pub host_id: String,
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_icon: Option<String>,
    pub origin_request_id: String,
    pub origin_project_key: String,
    /// The origin project's repository as todo sync names it (`wire::ProjectRef::repo`), present when the
    /// origin Mac has sync on. It is how this Mac finds its own todo project for the same repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_repo: Option<String>,
    pub display_project: String,
    pub origin_sequence: Option<u64>,
    pub agent_key: Option<String>,
    pub popup_kind: String,
    pub body_state: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_snapshot: bool,
    pub draft_fingerprint: String,
    pub attachments: Vec<wire::AssetRef>,
    pub view: Option<wire::RequestView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum AwayScope {
    Local,
    Host(String),
    AllOnline,
    /// This Mac plus every paired Mac whose global away switch is on, as this Mac last heard of
    /// it: what a one-tap "End away mode" means. A Mac that is away but unreachable answers
    /// `Offline` (its switch stays on until it is ended there); Macs that are not away are not
    /// touched and not listed. Only `AwayOp::End` is accepted.
    AllAway,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskOp {
    Options(wire::TaskOptionsGet),
    Todos { body: wire::TaskTodosGet },
    Skills { body: wire::TaskSkillsGet },
    Create { body: Box<wire::TaskCreate> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InterjectOp {
    Query {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        editable: bool,
    },
    Clear,
    Append {
        text: String,
        files: Vec<String>,
    },
    Replace {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
    },
    Send {
        text: String,
        files: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DesktopOp {
    PopupSeen {
        request: PopupRef,
    },
    PopupBodyGet {
        request: PopupRef,
        generation: u64,
    },
    PopupLoadCancel {
        request: PopupRef,
        generation: u64,
    },
    PopupAssetLinkGet {
        request: PopupRef,
        op_id: String,
        asset_id: String,
        ref_key: String,
        image: bool,
    },
    PopupAssetLinkCancel {
        request: PopupRef,
        op_id: String,
    },
    PopupAssetGet {
        request: PopupRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset_id: Option<String>,
        index: usize,
        generation: u64,
        variant: Option<String>,
    },
    PopupUploadBegin {
        request: PopupRef,
        upload: wire::UploadBegin,
    },
    PopupUploadChunk {
        request: PopupRef,
        upload_id: String,
        index: u64,
        data: String,
    },
    PopupUploadCancel {
        request: PopupRef,
        upload_id: String,
    },
    PopupTodosGet {
        request: PopupRef,
        op_id: String,
    },
    PopupTodoOp {
        request: PopupRef,
        operation: wire::TodoOp,
    },
    PopupSessionHistoryGet {
        request: PopupRef,
        op_id: String,
        before_ms: i64,
        before_id: Option<String>,
        limit: u32,
    },
    PopupSessionHistoryAssetGet {
        request: PopupRef,
        asset_id: String,
        generation: u64,
        variant: Option<String>,
    },
    PopupAnswer {
        request: PopupRef,
        submission: wire::AnswerSubmit,
    },
    PopupConfirm {
        request: PopupRef,
        submission: wire::ConfirmDecide,
    },
    PopupClosed {
        request: PopupRef,
    },
    TargetUploadBegin {
        target_host: String,
        upload: wire::UploadBegin,
    },
    TargetUploadChunk {
        target_host: String,
        upload_id: String,
        index: u64,
        data: String,
    },
    TargetUploadCancel {
        target_host: String,
        upload_id: String,
    },
    ConsoleSubscribeV7,
    ConsoleFocus {
        target_host: String,
        agent_key: Option<String>,
        generation: u64,
    },
    TranscriptGet {
        target_host: String,
        generation: u64,
        #[serde(flatten)]
        get: mx::TranscriptGet,
    },
    ConsoleInterject {
        target_host: String,
        agent_key: String,
        op_id: String,
        operation: InterjectOp,
    },
    TargetTask {
        target_host: String,
        op_id: String,
        generation: u64,
        operation: TaskOp,
    },
    TargetAway {
        scope: AwayScope,
        op_id: String,
        operation: AwayOp,
    },
}
impl super::ShowPayload {
    pub fn remote_ref(&self) -> Option<PopupRef> {
        let PopupOrigin::Remote(o) = self.origin.as_ref()? else {
            return None;
        };
        Some(PopupRef {
            ui_key: self.request_id.clone(),
            target_host: o.host_id.clone(),
            origin_request_id: o.origin_request_id.clone(),
        })
    }
}

impl DesktopOp {
    pub fn submission_id(&self) -> Option<&str> {
        match self {
            Self::PopupAnswer { submission, .. } => Some(&submission.client_msg_id),
            Self::PopupConfirm { submission, .. } => Some(&submission.client_msg_id),
            _ => None,
        }
    }

    pub fn request(&self) -> Option<&PopupRef> {
        match self {
            Self::PopupUploadBegin { request, .. }
            | Self::PopupUploadChunk { request, .. }
            | Self::PopupUploadCancel { request, .. }
            | Self::PopupSeen { request }
            | Self::PopupBodyGet { request, .. }
            | Self::PopupLoadCancel { request, .. }
            | Self::PopupAssetLinkGet { request, .. }
            | Self::PopupAssetLinkCancel { request, .. }
            | Self::PopupAssetGet { request, .. }
            | Self::PopupTodosGet { request, .. }
            | Self::PopupTodoOp { request, .. }
            | Self::PopupSessionHistoryGet { request, .. }
            | Self::PopupSessionHistoryAssetGet { request, .. }
            | Self::PopupAnswer { request, .. }
            | Self::PopupConfirm { request, .. }
            | Self::PopupClosed { request } => Some(request),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleHost {
    pub host_id: String,
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_icon: Option<String>,
    pub online: bool,
    pub receive_paused: bool,
    pub broker_connected: bool,
    pub epoch: Option<String>,
    pub caps: Option<wire::Caps>,
    pub recent_projects: Vec<wire::ProjectRef>,
    pub agents: Value,
    pub away: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BodyStatus {
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", content = "state", rename_all = "camelCase")]
pub enum AwayResult {
    Applied(Value),
    Offline,
    Failed(String),
}
impl From<AwaySnapshot> for AwayResult {
    fn from(snapshot: AwaySnapshot) -> Self {
        Self::Applied(serde_json::json!(snapshot))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DesktopEvent {
    ConsoleState {
        hosts: Vec<ConsoleHost>,
    },
    ConsoleDetail {
        host_id: String,
        agent_key: String,
        epoch: Option<String>,
        generation: u64,
        seq: Option<u64>,
        closed: bool,
        frame: Value,
    },
    TranscriptPage {
        host_id: String,
        generation: u64,
        #[serde(flatten)]
        page: mx::TranscriptPage,
    },
    InterjectResult {
        host_id: String,
        op_id: String,
        body: Value,
    },
    TargetTaskResult {
        host_id: String,
        op_id: String,
        generation: u64,
        body: Value,
    },
    TargetAwayResult {
        op_id: String,
        results_by_host: BTreeMap<String, AwayResult>,
    },
    PopupBodyState {
        request: PopupRef,
        generation: u64,
        status: BodyStatus,
        view: Option<Box<wire::RequestView>>,
        error: Option<String>,
    },
    PopupAssetLinkResult {
        request: PopupRef,
        op_id: String,
        asset: Option<wire::AssetRef>,
        reason: Option<String>,
    },
    PopupAssetResult {
        request: PopupRef,
        index: usize,
        generation: u64,
        data: Option<String>,
        variant: Option<String>,
        error: Option<String>,
    },
    PopupTodoResult {
        request: PopupRef,
        op_id: String,
        body: Value,
    },
    PopupSessionHistoryResult {
        request: PopupRef,
        op_id: String,
        page: Option<wire::SessionHistory>,
        error: Option<String>,
    },
    PopupSessionHistoryAssetResult {
        request: PopupRef,
        asset_id: String,
        generation: u64,
        data: Option<String>,
        variant: Option<String>,
        error: Option<String>,
    },
    PopupSubmissionAck {
        request: PopupRef,
        client_msg_id: String,
        status: String,
        this_desktop_won: bool,
        winner: Option<String>,
        error: Option<String>,
    },
    Cancel {
        request: PopupRef,
        this_desktop_won: bool,
        winner: Option<String>,
        how: String,
        cancel_reason: Option<String>,
        keep_draft: bool,
    },
    OperationError {
        host_id: String,
        op_id: String,
        error: String,
    },
    UploadResult {
        host_id: String,
        body: Value,
    },
}

#[test]
fn options_roundtrip_with_and_without_refresh_body() {
    use serde_json::json;
    #[derive(Serialize, Deserialize)]
    #[serde(tag = "kind", content = "body", rename_all = "camelCase")]
    enum LegacyTaskOp {
        Options,
        Todos(wire::TaskTodosGet),
        Skills(wire::TaskSkillsGet),
        Create(Box<wire::TaskCreate>),
    }

    for (request, expected) in [
        (wire::TaskOptionsGet::default(), json!({"kind":"options"})),
        (
            wire::TaskOptionsGet {
                req_id: Some("r0".into()),
                force_reload: Some(true),
                agent_kind: Some("antigravity".into()),
            },
            json!({"kind":"options","reqId":"r0","forceReload":true,"agentKind":"antigravity"}),
        ),
    ] {
        let encoded = serde_json::to_value(TaskOp::Options(request.clone())).unwrap();
        assert_eq!(encoded, expected);
        assert!(matches!(
            serde_json::from_value(encoded.clone()).unwrap(),
            LegacyTaskOp::Options
        ));
        let TaskOp::Options(decoded) = serde_json::from_value(encoded).unwrap() else {
            panic!("expected options");
        };
        assert_eq!(decoded, request);
    }
    for value in [
        json!({"kind":"todos","body":{"workspaceId":"ws"}}),
        json!({"kind":"skills","body":{"reqId":"r1","workspaceId":"ws","agentKind":"claude"}}),
        json!({"kind":"create","body":{"clientMsgId":"m1","workspaceId":"ws","agentKind":"claude","permission":"default","text":"hello"}}),
    ] {
        let legacy: LegacyTaskOp = serde_json::from_value(value.clone()).unwrap();
        let current: TaskOp = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(legacy).unwrap(), value);
        assert_eq!(serde_json::to_value(current).unwrap(), value);
    }
}
