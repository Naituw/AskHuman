//! The iOS gateway: one long-lived task per daemon that owns the MQTT connection, the pairings
//! and everything the phones can see or ask for (plan §4.3).
//!
//! The task is an actor: transport events, commands from the daemon and a 250 ms tick are
//! handled one at a time, so state needs no locks. The daemon talks to it through the cloneable
//! [`IosGateway`] handle and answers its questions through the [`Host`] trait.

mod agents;
mod asset_links;
mod assets;
mod history;
mod hostapi;
mod html_blocks;
pub(crate) mod local_transfer;
mod mac_pairing;
mod marks;
mod notifications;
mod pairing;
mod peer_client;
mod peer_host;
pub mod requests;
mod support;
mod tasks;
#[cfg(test)]
pub(crate) mod test_multiplex;
#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_agents;
#[cfg(test)]
mod tests_assets;
#[cfg(test)]
mod tests_away;
#[cfg(test)]
mod tests_binary;
#[cfg(test)]
mod tests_counts;
#[cfg(test)]
mod tests_direct;
#[cfg(test)]
mod tests_history;
#[cfg(test)]
mod tests_marks;
#[cfg(test)]
mod tests_multiplex_p1;
#[cfg(test)]
mod tests_multiplex_p2;
#[cfg(test)]
mod tests_preview;
#[cfg(test)]
mod tests_reduction;
#[cfg(test)]
mod tests_refs;
#[cfg(test)]
mod tests_requests;
#[cfg(test)]
mod tests_tasks;
#[cfg(test)]
mod tests_todos;
#[cfg(test)]
mod tests_traffic;
mod todos;
mod traffic;
mod watch;
mod web_preview;
use super::multiplex::{presence::MacReceiver, wire as mx};

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

use super::crypto;
use super::envelope::{self, Format, Opened, Plain, Scope};
use super::multiplex::{invite, store as mesh};
use super::preview;
use super::push::{PushClient, PushOutcome};
use super::store::{AssetPart, PhoneState, Store, Traffic, TrafficBreakdown};
use super::transport::{BrokerTransport, TransportEvent};
use super::wire::{self, t, AgentView, Caps, Msg, Presence, SlotInfo, CLOCK_SKEW_MS, PROTO};
use crate::config::IosChannelConfig;
use crate::daemon::away::{AwayOp, SessionSetting};

use assets::Uploads;
pub use hostapi::{
    AgentEventInfo, AgentEventKind, AwayView, FrameData, InterjectResult, MacPairingRequest,
    QueueEdit, RemoteReply, StagedFile, TaskChoices, TaskLaunch, TaskSkillsReply, TodoApplied,
    TodoChoices, TodoPick,
};
pub use pairing::PairInfo;
use requests::{DeliverRequest, Resolution};
use support::{Dedup, Outbox};

// ---------------------------------------------------------------- host

/// What the gateway needs to know about the daemon around it. Optional capabilities have
/// conservative defaults, so a host only implements what it supports.
// clippy 1.99 reports `double_must_use` on the methods `async_trait` generates; nothing in this
// trait carries `#[must_use]` itself.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Host: Send + Sync + 'static {
    #[cfg(test)]
    fn capture_trace(&self, _message: &str) {}

    async fn edit_remote_interject(
        &self,
        _mode: QueueEdit,
        _operation_id: &str,
        _agent_key: &str,
        _text: &str,
        _files: Vec<StagedFile>,
        _expected_revision: Option<u64>,
    ) -> InterjectResult {
        InterjectResult::rejected("unsupported")
    }

    fn on_mac_pairing_request(&self, _request: &MacPairingRequest) {}
    fn on_mac_pairing_ended(&self, _ticket: &str, _claim: &str) {}

    /// Origin request IDs the host still tracks for terminal outcome reconciliation (active popups,
    /// locally dismissed mirrors, retained refs, and in-flight submissions), independent of whether
    /// `on_remote_upsert` admits the request into the local popup inbox.
    fn remote_held_ids(&self, _origin: &str) -> Vec<String> {
        Vec::new()
    }
    fn on_remote_snapshot(&self, _origin: &str, _snapshot: &wire::InboxSnapshot) {}
    /// Returns `true` when this host admits the request into its local popup inbox and wants
    /// `REQUEST_ACK` / body fetches for it; returning `false` leaves outcome reconciliation intact
    /// for any ID still reported by [`Self::remote_held_ids`].
    fn on_remote_upsert(
        &self,
        _origin: &str,
        _summary: &wire::RequestSummary,
        _from_snapshot: bool,
    ) -> bool {
        true
    }
    fn on_remote_hello(&self, _peer: &mesh::MacPeer, _ack: &wire::HelloAck) {}
    fn on_remote_info(&self, _peer: &mesh::MacPeer) {}
    fn draft_binding(&self, _id: &str) -> Option<crate::history::DraftKey> {
        None
    }
    fn on_remote_draft_binding(&self, _host: &str, _id: &str, _binding: crate::history::DraftKey) {}
    fn on_remote_body_ready(&self, _origin: &str, _view: &wire::RequestView) {}
    fn on_remote_resolved(&self, _origin: &str, _outcome: &wire::ResolvedOutcome) {}
    fn on_remote_submit_ack(&self, _reply: RemoteReply<'_>) {}
    fn on_remote_agents(&self, _origin: &str, _agents: &[AgentView]) {}
    fn on_remote_watch(&self, _reply: RemoteReply<'_>) {}
    fn on_remote_transcript(&self, _origin: &str, _page: &mx::TranscriptPage) {}
    fn on_remote_away(&self, _origin: &str, _state: &wire::AwayState) {}
    /// A Mac this one lists sent the marks on its sessions (`marks.state`), the whole table. `true` when the copy of it
    /// is kept: the table counts as received only then, so one that could not be written is taken again when it is sent
    /// again.
    fn on_remote_marks(&self, _origin: &str, _state: &wire::MarksState) -> bool {
        true
    }
    /// A Mac this one lists answered a `session.edit` it was sent.
    fn on_remote_session_edit(&self, _origin: &str, _result: &wire::SessionEditResult) {}
    fn on_remote_task_result(&self, _reply: RemoteReply<'_>) {}
    fn on_remote_todos(&self, _reply: RemoteReply<'_>) {}
    fn on_remote_asset_link(&self, _host: &str, _link: &wire::AssetLink) {}
    fn on_remote_session_history(&self, _origin: &str, _page: &wire::SessionHistory) {}
    fn on_remote_interject(&self, _reply: RemoteReply<'_>) {}
    fn on_remote_upload(&self, _reply: RemoteReply<'_>) {}
    fn on_remote_asset_ready(
        &self,
        _origin: &str,
        _id: &str,
        _requested_variant: Option<&str>,
        _variant: Option<&str>,
        _bytes: &[u8],
    ) {
    }
    fn on_remote_error(&self, _origin: &str, _operation: &str, _reason: &str) {}
    fn on_remote_connection(&self, _origin: &str, _online: bool) {}
    fn on_remote_unpaired(&self, _origin: &str) {}

    async fn read_transcript_page(&self, get: mx::TranscriptGet) -> mx::TranscriptPage {
        mx::TranscriptPage {
            agent_key: get.agent_key,
            op_id: get.op_id,
            events: Vec::new(),
            next_cursor: None,
            error: Some("unsupported".into()),
        }
    }
    fn update_status(&self) -> Option<String> {
        None
    }
    fn updating(&self) -> bool {
        false
    }

    fn pending_ios_requests(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    fn load_recovery(&self) -> Result<Option<Value>, String> {
        Ok(None)
    }

    fn save_recovery(&self, _value: &Value) -> Result<(), String> {
        Ok(())
    }

    fn submission_receipt(
        &self,
        _id: &str,
        _phone: &str,
        _hash: &str,
    ) -> Result<super::store::JournalLookup, String> {
        Ok(super::store::JournalLookup::New)
    }
    /// Unix milliseconds. Tests substitute a virtual clock.
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
    /// Display name of this Mac on the phone.
    fn mac_name(&self) -> String;
    fn caps(&self) -> Caps;
    /// The current reply mode of a note, independent of its stored content.
    fn note_reply_mode(&self, request_id: &str) -> Option<crate::models::ReplyMode>;
    /// Route the note reply before the gateway commits the decision and its receipt.
    async fn route_note_reply(
        &self,
        request_id: &str,
        result: &crate::models::ChannelResult,
        wake: bool,
    ) -> Result<Option<crate::history::NoteReply>, String>;
    /// Whether iOS is the active channel slot and whether the slot follows `/here` automatically.
    fn slot(&self) -> SlotInfo;

    /// Agent sessions the phones may see, with `followed` left false (the gateway knows which
    /// phone follows what). Called at most about once a second while it matters.
    fn agents(&self) -> Vec<AgentView> {
        Vec::new()
    }
    /// The current Watch frame of an Agent, `None` when the session is unknown.
    fn watch_frame(&self, _agent_key: &str) -> Option<FrameData> {
        None
    }
    /// Hands an interjection to the Agent (queue or direct delivery).
    async fn interject(
        &self,
        _phone_id: &str,
        _client_msg_id: &str,
        _agent_key: &str,
        _text: &str,
        _files: Vec<StagedFile>,
    ) -> InterjectResult {
        InterjectResult::rejected("unsupported")
    }
    /// Drops the interjections still waiting for the Agent; `true` when there were any.
    fn interject_clear(&self, _agent_key: &str) -> bool {
        false
    }
    fn interject_query(
        &self,
        agent_key: &str,
        _editable: bool,
        _take: bool,
    ) -> wire::InterjectState {
        wire::InterjectState {
            agent_key: agent_key.into(),
            ..Default::default()
        }
    }
    /// Atomically take plain editable entries only when they fit `max_bytes` and `commit` succeeds.
    fn interject_take_editable(
        &self,
        agent_key: &str,
        max_bytes: usize,
        commit: &mut dyn FnMut(&wire::InterjectState) -> Result<(), String>,
    ) -> Option<wire::InterjectState> {
        let preview = self.interject_query(agent_key, true, false);
        if preview
            .text
            .as_deref()
            .is_some_and(|text| text.len() > max_bytes)
        {
            return None;
        }
        let recalled = preview.editable.unwrap_or(preview.pending);
        let candidate = wire::InterjectState {
            client_msg_id: None,
            agent_key: preview.agent_key.clone(),
            pending: preview.pending.saturating_sub(recalled),
            text: preview.text.clone(),
            editable: Some(0),
            revision: preview
                .revision
                .map(|r| if recalled > 0 { r + 1 } else { r }),
            recalled: Some(recalled),
        };
        if commit(&candidate).is_err() {
            return None;
        }
        Some(self.interject_query(agent_key, true, true))
    }
    /// Workspaces and Agents a new task can use.
    async fn task_choices(&self, _request: wire::TaskOptionsGet) -> TaskChoices {
        TaskChoices::blocked("agentDefault", "unsupported")
    }
    /// Todos of the project a workspace belongs to.
    async fn task_todos(&self, _workspace: &str) -> TodoChoices {
        TodoChoices::default()
    }
    /// Skills available for the workspace and current launch route.
    async fn task_skills(
        &self,
        _workspace: &str,
        _agent_kind: &str,
        _force_reload: bool,
    ) -> TaskSkillsReply {
        TaskSkillsReply::failed()
    }
    /// Starts the Agent. `Err` carries a short reason for the phone.
    async fn task_create(&self, _launch: TaskLaunch) -> Result<(), String> {
        Err("unsupported".to_string())
    }
    /// Makes iOS the active channel (the phone's "take over questions" button).
    async fn take_slot(&self) {}

    /// The away mode picture phones get (`None` when this host has no away mode). Polled about once
    /// a second while phones are live, like the slot.
    fn away(&self) -> Option<AwayView> {
        None
    }

    /// The marks on the sessions of this Mac that phones and other Macs get, in the order of their keys: those of the
    /// sessions the Agents list shows and those written recently, at most [`wire::MAX_SYNCED_MARKS`]
    /// (docs/specs/session-marks.md D17). Looked at on every tick, so a host hands out the same `Arc` while nothing
    /// changed, and the gateway compares nothing then. `None` when the host cannot tell now (it is going away): the
    /// gateway keeps the table it has and tells nobody anything, since an empty table would read as "no marks".
    fn session_marks(&self) -> Option<Arc<Vec<wire::MarkEntry>>> {
        Some(Arc::new(Vec::new()))
    }
    /// Applies a validated `session.edit` of a device the way the editor of this Mac would, and says what became of it
    /// (docs/specs/session-marks.md). `edit.agent_key` is whatever the device sent: the host checks it.
    async fn session_edit(&self, edit: &wire::SessionEdit) -> wire::SessionEditResult {
        wire::SessionEditResult::refused(edit, "unsupported")
    }
    /// Applies one away operation a phone asked for; `false` when this host has no away mode.
    fn away_apply(&self, _op: &crate::daemon::away::AwayOp) -> bool {
        false
    }

    /// The projects the todo screen lists (docs/specs/ios-todos.md §6.1).
    async fn todo_projects(&self) -> wire::TodoProjects {
        wire::TodoProjects::empty()
    }
    /// The todos of one project, by the id [`Host::todo_projects`] gave it.
    async fn todo_list(&self, project_id: &str) -> wire::TodoList {
        wire::TodoList::missing(project_id, 0)
    }
    /// One todo by its id alone, with its thread: what a link in a message opens.
    async fn todo_detail(&self, todo_id: &str) -> wire::TodoDetail {
        wire::TodoDetail::missing(todo_id, 0)
    }
    /// Applies a validated todo write (text trimmed, shapes checked) and says what became of it.
    async fn todo_apply(&self, _op: &wire::TodoOp) -> TodoApplied {
        TodoApplied::rejected("unsupported")
    }
    /// A cheap signature of the todo store: changes whenever something wrote to it. Polled about
    /// once a second while a phone watches.
    fn todo_rev(&self) -> u64 {
        0
    }
    /// A phone looks at the todos: fetch what other devices changed, if that is due.
    fn todo_refresh(&self) {}
    /// The pending todos of the project `project_key` that carry one of `ids`, in the order of `ids`
    /// (docs/specs/special-replies.md D28). An id no todo carries is left out: the gateway refuses
    /// the answer as "todo gone" and the phone looks at the list again.
    fn todo_picks(&self, _project_key: &str, _ids: &[String]) -> Vec<TodoPick> {
        Vec::new()
    }

    /// The repository of the project `project_key` as todo sync names it (the normalized git remote, e.g.
    /// `github.com/acme/app`), or `None` while todo sync is off or the project has no usable remote. A Mac that
    /// receives a request of this Mac joins it with its own synced todo projects.
    fn project_repo(&self, _project_key: &str) -> Option<String> {
        None
    }

    /// One page of the earlier exchanges of an Agent session, newest first (docs/specs/ios-session-history.md
    /// §6.2). `get.limit` is already within range; the page echoes `get.req_id` and `get.agent_key`. A key
    /// the host cannot read, a session without records and a switched-off history all give an empty page.
    async fn session_history(&self, get: &wire::SessionHistoryGet) -> wire::SessionHistory {
        wire::SessionHistory::empty(&get.req_id, &get.agent_key)
    }

    /// One recorded exchange by its id, with its pictures (docs/specs/ios-history-pictures.md HP9); the answer
    /// echoes `get.req_id` and `get.id`. A record the host does not have and a switched-off history give an
    /// answer without `item`.
    async fn history_exchange(&self, get: &wire::HistoryExchangeGet) -> wire::HistoryExchange {
        wire::HistoryExchange::empty(&get.req_id, &get.id)
    }

    /// The file behind a picture of the history, by the `assetId` the host gave it in an exchange (docs/specs/
    /// ios-history-pictures.md HP7), or `None` when there is no such picture or its file is gone. Asked when
    /// `asset.get` names an asset that no pending request holds.
    async fn history_picture(&self, _asset_id: &str) -> Option<super::views::AssetSource> {
        None
    }

    /// What makes the downscaled preview of a picture file (docs/specs/ios-attachment-traffic.md §6.4). The AVIF maker
    /// of the product is the default; a test host swaps in one it can count, slow down and script.
    fn preview_maker(&self) -> Arc<dyn preview::PreviewMaker> {
        Arc::new(preview::AvifMaker)
    }

    /// Seconds since the last keyboard / mouse input on this Mac; `None` when unknown. A question
    /// the phone has not looked at is pushed only once the Mac has been idle for
    /// [`Host::alert_after_secs`], and at once when this is unknown.
    fn mac_idle_secs(&self) -> Option<u64> {
        None
    }
    /// How long the Mac must have been idle before such a push goes out; `0` = at once. Read on
    /// every use, so a changed setting applies without restarting the gateway.
    fn alert_after_secs(&self) -> u64 {
        0
    }
}

// ---------------------------------------------------------------- views for IPC and settings

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_transport: Option<String>,
    pub phone_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_override: Option<String>,
    /// `pendingConfirm` or `active`.
    pub state: String,
    pub online: bool,
    pub foreground: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    pub created_at: i64,
    pub last_seen_at: i64,
    /// Push registration status (`ok`, `gone`, `error`) or `None` without a handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<String>,
    /// `keychain` or `file` (plaintext fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_backend: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingView {
    pub ticket_id: String,
    pub code: String,
    pub expires_at_ms: i64,
    /// `waiting`, `pending` (phone knocked, needs a decision) or `accepted`.
    pub stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sas: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPeerView {
    #[serde(flatten)]
    pub peer: mesh::MacPeer,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub hello_ready: bool,
}
impl std::ops::Deref for MacPeerView {
    type Target = mesh::MacPeer;
    fn deref(&self) -> &Self::Target {
        &self.peer
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_paired_ticket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_paired_phone_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bonjour: bool,
    pub connected: bool,
    /// Transport in use: `tls`, `wss`, `tcp` or `direct`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failed_subscriptions: BTreeMap<String, String>,
    pub mac_id: String,
    pub mac_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_mac_icon: Option<String>,
    pub phones: Vec<PhoneView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mac_peers: Vec<MacPeerView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mac_invites: Vec<mesh::InviteRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mac_joins: Vec<mesh::JoinRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing: Option<PairingView>,
    pub traffic: Traffic,
    /// Where this month's traffic went, by direction and message type (docs/specs/ios-traffic-reduction.md T6). Local
    /// to this Mac: it is read with `channel ios status --json` and is not part of the wire protocol.
    #[serde(default)]
    pub traffic_breakdown: TrafficBreakdown,
    #[serde(default)]
    pub traffic_records: Vec<super::traffic::TrafficRecord>,
    #[serde(default)]
    pub traffic_storage_issue: bool,
    #[serde(default)]
    pub traffic_synced_at: std::collections::BTreeMap<String, i64>,
    #[serde(default)]
    pub usage_records: Vec<super::traffic::TrafficRecord>,
    pub pending_requests: usize,
    /// Seconds since the last keyboard / mouse input on this Mac (`None` when unknown): shown in
    /// the settings so it is visible whether the idle detection behind the push timing works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_idle_secs: Option<u64>,
}

// ---------------------------------------------------------------- handle

/// Flags the daemon reads without asking the actor.
#[derive(Default)]
pub struct SharedStatus {
    connected: AtomicBool,
    has_active_phone: AtomicBool,
    has_mac_work: AtomicBool,
    pending_outbound: AtomicBool,
    admission: tokio::sync::watch::Sender<u64>,
    has_paired_mac: AtomicBool,
    live_watch: std::sync::atomic::AtomicUsize,
}

pub(crate) enum Cmd {
    Direct(String, String, local_transfer::Event),
    DirectInbound(
        String,
        Vec<u8>,
        oneshot::Sender<Result<local_transfer::Lanes, ()>>,
    ),
    DirectPeerFrame(String, Vec<u8>, oneshot::Sender<()>),
    DirectPeerClosed(String),
    DirectFailed(String),
    PageOutput(
        String,
        wire::PreviewData,
        Vec<u8>,
        oneshot::Sender<web_preview::Delivery>,
    ),
    #[cfg(test)]
    Crash,
    MacInviteStart(mac_pairing::Reply<invite::InviteCode>),
    MacInviteCancel(String, mac_pairing::Reply<()>),
    MacJoin(String, mac_pairing::Reply<mesh::JoinRecord>),
    MacJoinCancel(String, mac_pairing::Reply<()>),
    MacDecide(
        String,
        String,
        bool,
        Option<mac_pairing::CardCommit>,
        mac_pairing::Reply<()>,
    ),
    MacRevoke(String, mac_pairing::Reply<()>),
    MacRename(String, String, mac_pairing::Reply<()>),
    MacSetIcon(String, String, mac_pairing::Reply<()>),
    MacSetReceivePaused(String, bool, mac_pairing::Reply<()>),
    PairStart(oneshot::Sender<Result<PairInfo, String>>),
    PairCancel,
    PairDecision {
        reply: oneshot::Sender<Result<(), String>>,
        ticket_id: String,
        allow: bool,
    },
    Revoke {
        phone_id: String,
        reply: oneshot::Sender<bool>,
    },
    Rename {
        phone_id: String,
        name: String,
    },
    SetPhoneIcon {
        phone_id: String,
        icon: String,
    },
    UpdateMacIdentity {
        name: String,
        icon: String,
    },
    State(oneshot::Sender<GatewayState>),
    Deliver(Box<DeliverRequest>),
    Resolve {
        request_id: String,
        resolution: Resolution,
        approval_phone_only: bool,
        done: Option<oneshot::Sender<()>>,
    },
    PushResult {
        reg_generation: u64,
        phone_id: String,
        probe_nonce: Option<String>,
        outcome: PushOutcome,
    },
    Shutdown(oneshot::Sender<()>),
    Suspend(oneshot::Sender<Result<(), String>>),
    /// Shutdown of a gateway that is being replaced (see [`IosGateway::retire`]).
    Retire(oneshot::Sender<()>),
    /// Work that continues inside the actor once something asynchronous finished (a host call, a
    /// daemon event). Keeps the command set small.
    Run(Box<dyn FnOnce(&mut Actor) + Send>),
}

/// Everything the gateway is built from.
pub struct GatewayDeps {
    pub host: Arc<dyn Host>,
    pub cfg: IosChannelConfig,
    pub store: Store,
    pub transport: Arc<dyn BrokerTransport>,
    pub events: UnboundedReceiver<TransportEvent>,
    pub pusher: Arc<dyn PushClient>,
}

/// Cloneable handle to the gateway task.
#[derive(Clone)]
pub struct IosGateway {
    cmd: UnboundedSender<Cmd>,
    status: Arc<SharedStatus>,
}

impl IosGateway {
    pub async fn suspend(&self) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Suspend(tx))
            .map_err(|_| "Mobile gateway unavailable".to_string())?;
        rx.await
            .map_err(|_| "Mobile gateway stopped before saving its state".to_string())?
    }
    /// Starts the gateway actor. The transport and its event stream are created by the caller
    /// (the real client in the daemon, the loopback broker in tests).
    pub fn start(deps: GatewayDeps) -> Self {
        let (cmd_tx, cmd_rx) = unbounded_channel();
        let status = Arc::new(SharedStatus::default());
        let GatewayDeps {
            host,
            cfg,
            store,
            transport,
            events,
            pusher,
        } = deps;
        let actor = Actor::new(
            host,
            cfg,
            store,
            transport,
            pusher,
            status.clone(),
            cmd_tx.clone(),
        );
        tokio::spawn(actor.run(cmd_rx, events));
        Self {
            cmd: cmd_tx,
            status,
        }
    }

    /// Connected to the broker with at least one active pairing: iOS can carry requests.
    // Production code does not call this; tests wait on the combined readiness.
    #[allow(dead_code)]
    pub fn is_ready(&self) -> bool {
        self.status.connected.load(Ordering::Relaxed) && self.has_content_peer()
    }

    /// At least one phone is paired: requests have somewhere to go (even if the broker is down,
    /// the push path may still work).
    pub fn has_active_phone(&self) -> bool {
        self.status.has_active_phone.load(Ordering::Relaxed)
    }

    pub fn broker_connected(&self) -> bool {
        self.status.connected.load(Ordering::Relaxed)
    }

    pub fn has_content_peer(&self) -> bool {
        self.has_active_phone() || self.status.has_paired_mac.load(Ordering::Relaxed)
    }

    pub fn has_pending_outbound(&self) -> bool {
        self.status.pending_outbound.load(Ordering::Acquire)
    }

    pub fn has_active_peers_or_pending_pairing(&self) -> bool {
        self.status.has_mac_work.load(Ordering::Relaxed)
    }

    /// Whether any phone is watching an Agent live (keeps an idle daemon alive).
    pub fn live_watch_count(&self) -> usize {
        self.status.live_watch.load(Ordering::Relaxed)
    }

    pub async fn state(&self) -> Option<GatewayState> {
        let (tx, rx) = oneshot::channel();
        self.cmd.send(Cmd::State(tx)).ok()?;
        rx.await.ok()
    }

    pub async fn pair_start(&self) -> Result<PairInfo, String> {
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::PairStart(tx))
            .map_err(|_| "gateway stopped".to_string())?;
        rx.await.map_err(|_| "gateway stopped".to_string())?
    }

    pub fn pair_cancel(&self) {
        let _ = self.cmd.send(Cmd::PairCancel);
    }

    pub async fn pair_decision(&self, ticket_id: &str, allow: bool) -> Result<(), String> {
        let (reply, wait) = oneshot::channel();
        self.cmd
            .send(Cmd::PairDecision {
                ticket_id: ticket_id.to_owned(),
                allow,
                reply,
            })
            .map_err(|_| "gateway stopped".to_string())?;
        wait.await.map_err(|_| "gateway stopped".to_string())?
    }

    pub async fn revoke(&self, phone_id: &str) -> bool {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd
            .send(Cmd::Revoke {
                phone_id: phone_id.to_string(),
                reply: tx,
            })
            .is_err()
        {
            return false;
        }
        rx.await.unwrap_or(false)
    }

    pub fn rename(&self, phone_id: &str, name: &str) {
        let _ = self.cmd.send(Cmd::Rename {
            phone_id: phone_id.to_string(),
            name: name.to_string(),
        });
    }

    pub fn set_phone_icon(&self, phone_id: &str, icon: &str) {
        let _ = self.cmd.send(Cmd::SetPhoneIcon {
            phone_id: phone_id.to_string(),
            icon: icon.to_string(),
        });
    }

    /// Update this Mac's configured name/icon without reconnecting and push `mac.info` to live peers.
    pub fn update_mac_identity(&self, name: &str, icon: &str) {
        let _ = self.cmd.send(Cmd::UpdateMacIdentity {
            name: name.to_string(),
            icon: icon.to_string(),
        });
    }

    /// Hands a request to the gateway for delivery to the paired phones.
    pub fn deliver(&self, request: DeliverRequest) {
        if let Err(err) = self.cmd.send(Cmd::Deliver(Box::new(request))) {
            if let Cmd::Deliver(request) = err.0 {
                request.sink.surface_lost("Mobile gateway retired");
            }
        }
    }

    /// An Agent session reported a lifecycle event (drives the Follow notifications).
    pub fn agent_event(&self, info: AgentEventInfo) {
        let _ = self
            .cmd
            .send(Cmd::Run(Box::new(move |actor| actor.on_agent_event(info))));
    }

    /// Re-read the Agent list immediately (e.g. after an explicit session title update)
    /// and push deltas to live phones plus watch updates for any phone watching `agent_key`.
    pub fn refresh_agents_now(&self, agent_key: String) {
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            let now = actor.now();
            let live = actor.live_recipients();
            if !live.is_empty() {
                actor.refresh_agents(now);
                for phone_id in live {
                    actor.send_agents_delta(&phone_id);
                }
            }
            actor.refresh_watches_for(&agent_key, now);
        })));
    }

    pub fn follow_control(&self, key: &str, control: crate::agents::control::StartedControl) {
        let key = key.to_owned();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            actor.activate_control_follow(&key, &control);
        })));
    }

    pub fn hold_failure(&self, key: &str, result_id: &str) {
        let (key, result_id) = (key.to_string(), result_id.to_string());
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            if actor.live.failure_cards.len() < 512 || actor.live.failure_cards.contains_key(&key) {
                actor.live.failure_cards.insert(key, result_id);
            }
        })));
    }

    pub fn consume_failure(&self, key: &str, result_id: &str) {
        let (key, result_id) = (key.to_string(), result_id.to_string());
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            actor.consume_failure(&key, &result_id)
        })));
    }

    pub async fn answer_phone(&self, request_id: &str) -> Option<String> {
        let request_id = request_id.to_string();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.cmd
            .send(Cmd::Run(Box::new(move |actor| {
                let _ = sender.send(actor.requests.answer_phone(&request_id));
            })))
            .ok()?;
        tokio::time::timeout(std::time::Duration::from_secs(2), receiver)
            .await
            .ok()?
            .ok()
            .flatten()
    }

    pub fn release_failure(&self, key: &str, result_id: &str) {
        let (key, result_id) = (key.to_string(), result_id.to_string());
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            actor.release_failure(&key, &result_id)
        })));
    }

    /// A queued interjection that came from `phone_id` was handed to the Agent.
    pub fn interject_consumed(&self, phone_id: &str, agent_key: &str) {
        let (phone_id, agent_key) = (phone_id.to_string(), agent_key.to_string());
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            actor.on_interject_consumed(&phone_id, &agent_key)
        })));
    }

    /// The host has resolved the route it will pass to the launcher.
    pub fn task_launching(
        &self,
        phone_id: &str,
        client_msg_id: &str,
        target: crate::codex_desktop::LaunchTarget,
    ) {
        let (phone_id, id) = (phone_id.to_owned(), client_msg_id.to_owned());
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            if let Some(status) = actor.live.task_inflight.get_mut(&id) {
                status.stage = "launching".into();
                status.launch_target = Some(target);
                let status = status.clone();
                actor.send(&phone_id, &status);
            }
        })));
    }

    /// The Agent session started for a task created from `phone_id` showed up.
    pub fn task_matched(&self, phone_id: &str, client_msg_id: &str, agent_key: &str) {
        let (phone_id, client_msg_id, agent_key) = (
            phone_id.to_string(),
            client_msg_id.to_string(),
            agent_key.to_string(),
        );
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            actor.on_task_matched(&phone_id, &client_msg_id, &agent_key)
        })));
    }

    /// The request reached a terminal state somewhere (answered, cancelled, expired). Fire and
    /// forget; production waits for the phones through [`Self::resolve_and_wait`].
    #[cfg(test)]
    pub fn resolve(&self, request_id: &str, resolution: Resolution) {
        let _ = self.cmd.send(Cmd::Resolve {
            request_id: request_id.to_string(),
            resolution,
            approval_phone_only: false,
            done: None,
        });
    }

    /// Like [`Self::resolve`], returning once the phones have been told.
    pub async fn resolve_and_wait(&self, request_id: &str, resolution: Resolution) {
        self.resolve_and_wait_with_privacy(request_id, resolution, false)
            .await;
    }

    /// Like [`Self::resolve_and_wait`], explicitly marking whether this request is a phone-only
    /// pairing approval so it can never be recorded in Mac-visible outcomes if its pending slot
    /// was already dropped.
    pub async fn resolve_and_wait_with_privacy(
        &self,
        request_id: &str,
        resolution: Resolution,
        approval_phone_only: bool,
    ) {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd
            .send(Cmd::Resolve {
                request_id: request_id.to_string(),
                resolution,
                approval_phone_only,
                done: Some(tx),
            })
            .is_ok()
        {
            let _ = tokio::time::timeout(Duration::from_secs(3), rx).await;
        }
    }

    /// Record a Mac-visible terminal outcome when a request finishes after its iOS channel
    /// surface was lost, retired, or not re-attached in time.
    pub fn record_mac_outcome(&self, request_id: &str, resolution: Resolution) {
        let request_id = request_id.to_string();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |actor| {
            actor.record_orphan_mac_outcome(&request_id, resolution, false);
        })));
    }

    /// Like [`Self::shutdown`] for a gateway that is being replaced: the requests it still
    /// holds are reported as lost surfaces, so the daemon can hand them to the successor.
    pub async fn retire(&self) {
        let (tx, rx) = oneshot::channel();
        if self.cmd.send(Cmd::Retire(tx)).is_ok() {
            let _ = rx.await;
        }
    }

    /// Publishes offline presence, flushes and disconnects.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        if self.cmd.send(Cmd::Shutdown(tx)).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(6), rx).await;
        }
    }
}

// ---------------------------------------------------------------- actor

/// Runtime view of a stored phone.
#[derive(Default)]
pub(crate) struct PhoneRt {
    direct: Option<local_transfer::Direct>,
    page: Option<web_preview::Page>,
    pub mac_receiver: Option<MacReceiver>,
    pub online: bool,
    pub foreground: bool,
    pub presence_ts: i64,
    /// Time of the last accepted `hello` of the current online session. The phone going offline ends it
    /// (`apply_presence`); this Mac's own broker outage does not (`Actor::on_disconnected`).
    pub hello_at: Option<i64>,
    pub bg_mqtt_push: bool,
    pub sync_deferred: bool,
    pub pending_displayed_reconcile: Option<Vec<String>>,
    pending_pushes: HashMap<String, notifications::PendingPush>,
    probe: Option<notifications::Probe>,
    pub traffic_sync: bool,
    /// When this phone was last sent the usage ledger. It outlives the phone's `hello`s: the ledger is not sent at every
    /// session, only when `TRAFFIC_MIN_INTERVAL_MS` has passed (docs/specs/ios-traffic.md). Empty until the first send
    /// since the daemon started.
    pub traffic_sent_at: Option<i64>,
    pub traffic_pending: bool,
    /// The phone said in its last `hello` that it merges lean watch frames (`wire::Hello::lean_watch`).
    pub lean_watch: bool,
    /// The phone said in its last `hello` that it shows a working Agent nobody watches without its live tool, step count
    /// and activity time (`wire::Hello::lean_agents`), and this Mac agreed to leave those changes out
    /// (`Caps::lean_agents`): see `agents::lean_signature`.
    pub lean_agents: bool,
    /// The phone said in its last `hello` that it opens compressed envelopes (`wire::Hello::compression`).
    pub compression: bool,
    /// The phone said in its last `hello` that it opens binary envelopes and blob frames (`wire::Hello::binary`), and
    /// this Mac agreed (`Caps::binary`): from then on, while the phone stays online, everything for it is sealed in the
    /// binary envelope and `asset.chunk` goes as a blob frame (docs/specs/ios-attachment-traffic.md §5.3). Like
    /// `hello_at`, it only counts for the current online session.
    pub binary: bool,
    /// The phone said in its last `hello` that it accepts optional `inlineViews` in `inbox.snapshot`.
    pub inline_snapshot: bool,
    /// The phone/peer said in its last `hello` that it renders `inlineAssets` sidecars.
    pub inline_assets: bool,
    /// The phone said in its last `hello` that it opens the links to todos in a message and renders `refs`
    /// (`wire::Hello::message_refs`), and this Mac agreed (`Caps::message_refs`). Without it the links are written
    /// out as plain words.
    pub message_refs: bool,
    /// The phone or Mac said in its last `hello` that it opens inline agent session links and renders
    /// `kind == "agent"` `refs` (`wire::Hello::agent_refs`), and this Mac agreed (`Caps::agent_refs`).
    pub agent_refs: bool,
    /// The phone or Mac said in its last `hello` that it draws marks on sessions (`wire::Hello::session_marks`), and this
    /// Mac agreed (`Caps::session_marks`): it is sent the `marks` stream and may send `session.edit`.
    pub session_marks: bool,
    pub device_name: String,
    pub dedup: Dedup,
    /// Revision of this phone's `agents` stream (the stream differs per phone: `followed`).
    pub agents_rev: u64,
    /// What this phone's Agents list holds right now, for computing deltas: the version it was last sent of each
    /// Agent, which for a lean phone can be older than the Agent's current activity.
    pub agents_sent: HashMap<String, AgentView>,
    /// The body of the last snapshot of each stream other than `agents` that went to this phone, so that when the
    /// phone becomes live again it is sent only what differs from it (docs/specs/ios-traffic-reduction.md §3.1).
    /// Reset by every `hello`, whose snapshots are the new baseline.
    pub sent_streams: HashMap<&'static str, Value>,
    /// Live Agent views (plan §3.4 `watch.open`). They belong to one session of the phone: a new `hello` forgets
    /// them, and the phone opens the ones it still wants after the snapshot it is sent. They are served only while
    /// the phone is online and in the foreground.
    pub watches: Vec<watch::WatchRt>,
    /// Workspaces offered by the last `task.options`, valid for a while.
    pub workspaces: Option<tasks::WorkspaceMap>,
}

impl PhoneRt {
    fn with_presence(presence: Option<&Presence>) -> Self {
        let mut rt = Self::default();
        if let Some(presence) = presence {
            rt.apply_presence(presence);
        }
        rt
    }

    fn apply_presence(&mut self, presence: &Presence) {
        self.online = presence.o == 1;
        self.foreground = presence.o == 1 && presence.fg == 1;
        self.presence_ts = presence.t;
        if !self.online {
            self.hello_at = None;
            self.direct = None;
            self.page = None;
        }
    }
}

/// Phone devices remembered by presence at most; a shared broker account can carry many.
const PRESENCE_CACHE_MAX: usize = 512;

#[derive(Default)]
pub(crate) struct Revs {
    pub inbox: u64,
    pub follow: u64,
    pub slot: u64,
    pub away: u64,
    pub marks: u64,
}

pub(crate) struct Actor {
    last_update_status: Option<String>,
    recovery_loaded: bool,
    recovered_deliveries: HashMap<String, HashMap<String, requests::PhoneDelivery>>,
    last_checkpoint: Option<Value>,
    pub host: Arc<dyn Host>,
    pub cfg: IosChannelConfig,
    pub user: String,
    pub mac_id: String,
    pub epoch: String,
    pub store: Store,
    pub transport: Arc<dyn BrokerTransport>,
    pub outbox: Outbox,
    pub status: Arc<SharedStatus>,
    pub pusher: Arc<dyn PushClient>,
    pub cmd_tx: UnboundedSender<Cmd>,

    pub connected: bool,
    pub via: Option<String>,
    pub last_error: Option<String>,
    failed_subscriptions: BTreeMap<String, String>,
    /// Snapshots go to online phones shortly after (re)connecting, once presence has arrived.
    pub sync_at: Option<i64>,

    host_sessions: HashMap<String, peer_client::HostSession>,
    pub rt: HashMap<String, PhoneRt>,
    /// Latest presence of every phone device seen on this broker connection, paired or not. A
    /// retained presence message arrives once, when subscribing, which is usually long before the
    /// phone gets paired.
    pub presence_cache: HashMap<String, Presence>,
    pub pairing: Option<pairing::Pairing>,
    last_paired_ticket: Option<String>,
    last_paired_phone_name: Option<String>,
    server: Option<local_transfer::Server>,
    direct_retry: Option<(i64, i64)>,
    pub revs: Revs,
    pub requests: requests::Requests,
    pub uploads: Uploads,
    /// Pictures of the history phones asked for lately (docs/specs/ios-history-pictures.md HP7).
    pub history_assets: assets::HistoryAssets,
    /// What each phone was sent in full lately, to tell a repeated fetch from a first one in the local counts
    /// (docs/specs/ios-attachment-traffic.md §6.6). Memory only, and bounded.
    pub sent_chunks: assets::SentChunks,
    /// The previews of picture files: the cache, the requests waiting for one, and the cap on previews made at once
    /// (docs/specs/ios-attachment-traffic.md §6.5).
    pub previews: preview::Previews,
    /// Agent list cache, Follow bookkeeping and tasks waiting for their session.
    pub live: agents::Live,
    /// Phones watching the todos.
    pub todos: todos::TodoLive,
    /// Last slot state announced to the phones (`None` until the first tick).
    pub last_slot: Option<SlotInfo>,
    /// Last away picture announced to the phones (`None` until the first tick).
    pub last_away: Option<AwayView>,
    /// The marks table as the last tick read it (`None` until the first look).
    last_marks: Option<Arc<Vec<wire::MarkEntry>>>,

    pub dirty: bool,
    pub last_flush_ms: i64,
    pub traffic_storage_issue: bool,
    pub last_prune_ms: i64,
    pub traffic_measurement_started: i64,
}

fn month_of(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m").to_string())
        .unwrap_or_default()
}

/// Display names come from the network: keep them short and printable.
pub(crate) fn sanitize_name(raw: &str, platform: Option<&str>) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        if platform == Some("android") {
            "Android".into()
        } else {
            "iPhone".into()
        }
    } else {
        cleaned
    }
}

impl Actor {
    fn inbox_ready(&self) -> bool {
        self.recovery_loaded
            && !self.host.updating()
            && self
                .host
                .pending_ios_requests()
                .is_ok_and(|ids| ids.iter().all(|id| self.requests.find(id).is_some()))
    }

    fn load_recovery(&mut self) -> Result<(), String> {
        let saved = self.host.load_recovery()?;
        if let Some(saved) = saved {
            if saved["macId"].as_str() != Some(&self.mac_id) {
                self.recovery_loaded = true;
                return Ok(());
            }
            if saved["version"] != 1 {
                return Err("unsupported mobile checkpoint".into());
            }
            let mut deliveries: HashMap<String, HashMap<String, requests::PhoneDelivery>> =
                serde_json::from_value(saved["deliveries"].clone())
                    .map_err(|error| error.to_string())?;
            let uploads = Uploads::restore(saved["uploads"].clone(), self.store.dir())
                .map_err(|error| error.to_string())?;
            for delivery in deliveries
                .values_mut()
                .flat_map(|phones| phones.values_mut())
            {
                delivery.alert_attempted |= delivery.pushed;
            }
            self.recovered_deliveries = deliveries;
            self.uploads = uploads;
        }
        self.recovery_loaded = true;
        self.sync_at = Some(self.now() + 250);
        Ok(())
    }

    fn checkpoint(&mut self, sync: bool) -> Result<(), String> {
        if !self.recovery_loaded {
            return Err("mobile checkpoint is still loading".into());
        }
        let mut deliveries = self.recovered_deliveries.clone();
        for pending in &self.requests.pending {
            deliveries.insert(pending.view.id.clone(), pending.phones.clone());
        }
        let uploads = if sync {
            self.uploads.snapshot().map_err(|error| error.to_string())?
        } else {
            serde_json::to_value(&self.uploads).map_err(|error| error.to_string())?
        };
        let snapshot = serde_json::json!({"version":1, "macId":self.mac_id, "deliveries":deliveries, "uploads":uploads});
        if self.last_checkpoint.as_ref() != Some(&snapshot) {
            self.host.save_recovery(&snapshot)?;
            self.last_checkpoint = Some(snapshot);
        }
        Ok(())
    }

    fn new(
        host: Arc<dyn Host>,
        cfg: IosChannelConfig,
        store: Store,
        transport: Arc<dyn BrokerTransport>,
        pusher: Arc<dyn PushClient>,
        status: Arc<SharedStatus>,
        cmd_tx: UnboundedSender<Cmd>,
    ) -> Self {
        let now = host.now_ms();
        let mac_id = store.state.mac_id.clone();
        let outbox = Outbox::spawn(transport.clone());
        let previews = preview::Previews::new(host.preview_maker());
        let mut actor = Self {
            last_update_status: None,
            recovery_loaded: false,
            recovered_deliveries: HashMap::new(),
            last_checkpoint: None,
            user: if cfg.mode.is_direct() {
                wire::DIRECT_USER.to_owned()
            } else {
                cfg.username.clone()
            },
            server: None,
            direct_retry: None,
            mac_id,
            epoch: hex16(),
            store,
            transport,
            outbox,
            status,
            pusher,
            cmd_tx,
            host,
            cfg,
            connected: false,
            via: None,
            last_error: None,
            failed_subscriptions: BTreeMap::new(),
            sync_at: None,
            host_sessions: HashMap::new(),
            rt: HashMap::new(),
            presence_cache: HashMap::new(),
            pairing: None,
            last_paired_ticket: None,
            last_paired_phone_name: None,
            revs: Revs::default(),
            requests: requests::Requests::default(),
            uploads: Uploads::default(),
            history_assets: assets::HistoryAssets::default(),
            sent_chunks: assets::SentChunks::default(),
            previews,
            live: agents::Live::default(),
            todos: todos::TodoLive::default(),
            last_slot: None,
            last_away: None,
            last_marks: None,
            dirty: false,
            last_flush_ms: now,
            traffic_storage_issue: false,
            last_prune_ms: now,
            traffic_measurement_started: now,
        };
        actor.prepare_traffic();
        let ids: Vec<String> = actor
            .store
            .state
            .phones
            .iter()
            .map(|p| p.phone_id.clone())
            .collect();
        for id in ids {
            actor.rt.insert(id, PhoneRt::default());
        }
        // A pairing that never completed (daemon stopped mid-handshake) is discarded on start.
        let stale: Vec<String> = actor
            .store
            .state
            .phones
            .iter()
            .filter(|p| p.state == PhoneState::PendingConfirm)
            .map(|p| p.phone_id.clone())
            .collect();
        for id in stale {
            actor.store.remove_phone(&id);
            actor.rt.remove(&id);
        }
        let result = actor.store.expire_outcomes(now);
        actor.report_mac_error(result);
        actor.store.journal_prune(now);
        if let Err(error) = actor.load_recovery() {
            eprintln!("askhuman: waiting to recover mobile delivery: {error}");
        }
        actor.sweep_upload_files();
        actor.store.clean_retired_mesh_keys();
        actor.restore_mac_requests();
        actor.refresh_status();
        actor
    }

    pub(crate) fn now(&self) -> i64 {
        self.host.now_ms()
    }

    pub(crate) fn refresh_status(&self) {
        self.status
            .connected
            .store(self.connected, Ordering::Relaxed);
        self.status
            .has_active_phone
            .store(self.store.state.has_active_phone(), Ordering::Relaxed);
        self.status
            .has_paired_mac
            .store(self.has_mac_target(), Ordering::Relaxed);
        self.status
            .pending_outbound
            .store(!self.store.mesh.peer_outbox.is_empty(), Ordering::Release);
        self.status.has_mac_work.store(
            self.store.mesh.has_paired_macs() || self.store.mesh.has_pending_mac_pairing(),
            Ordering::Relaxed,
        );
        self.status
            .live_watch
            .store(self.live_watch_total(), Ordering::Relaxed);
    }

    pub(crate) fn mac_name(&self) -> String {
        let configured = self.cfg.mac_name.trim();
        if configured.is_empty() {
            self.host.mac_name()
        } else {
            configured.to_string()
        }
    }

    pub(crate) fn mac_icon(&self) -> &'static str {
        self.cfg.effective_mac_icon()
    }

    async fn run(
        mut self,
        mut cmds: UnboundedReceiver<Cmd>,
        mut events: UnboundedReceiver<TransportEvent>,
    ) {
        if self.cfg.mode.is_direct() {
            self.start_direct().await;
        }
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                Some(event) = events.recv(), if self.cfg.mode.is_broker() => self.on_transport(event).await,
                cmd = cmds.recv() => match cmd {
                    #[cfg(test)]
                    Some(Cmd::Crash) => break,
                    Some(Cmd::Suspend(done)) => {
                        let result = self.checkpoint(true);
                        if result.is_ok() { self.shutdown(&mut events).await; }
                        let stopped = result.is_ok();
                        let _ = done.send(result);
                        if stopped { break; }
                    }
                    Some(Cmd::Shutdown(done)) => {
                        self.shutdown(&mut events).await;
                        let _ = done.send(());
                        break;
                    }
                    Some(Cmd::Retire(done)) => {
                        self.drop_requests("Mobile gateway restarted");
                        self.shutdown(&mut events).await;
                        let _ = done.send(());
                        break;
                    }
                    Some(cmd) => self.on_cmd(cmd).await,
                    None => {
                        self.shutdown(&mut events).await;
                        break;
                    }
                },
                _ = ticker.tick() => self.tick().await,
            }
            if let Err(error) = self.checkpoint(false) {
                eprintln!("askhuman: waiting to save mobile delivery: {error}");
            }
        }
    }

    async fn on_cmd(&mut self, cmd: Cmd) {
        match cmd {
            #[cfg(test)]
            Cmd::Crash => unreachable!("handled in run"),
            Cmd::DirectInbound(id, frame, reply) => {
                let _ = reply.send(self.direct_inbound(id, frame).await);
            }
            Cmd::DirectPeerFrame(id, frame, done) => {
                self.direct_frame(&id, &frame).await;
                let _ = done.send(());
            }
            Cmd::DirectPeerClosed(id) => self.peer_closed(&id).await,
            Cmd::DirectFailed(error) => {
                self.pair_cancel().await;
                self.direct_failed(error);
            }
            Cmd::Direct(phone, id, event) => self.on_direct(&phone, &id, event).await,
            Cmd::PageOutput(phone, head, bytes, done) => {
                self.page_output(&phone, head, bytes, done)
            }
            Cmd::MacInviteStart(reply) => {
                let _ = reply.send(self.start_invite().await);
            }
            Cmd::MacInviteCancel(id, reply) => {
                let result = self
                    .close_invite(&id, mesh::InviteStage::Cancelled, "cancelled")
                    .await;
                let _ = reply.send(result);
            }
            Cmd::MacJoin(code, reply) => {
                let _ = reply.send(self.start_join(&code).await);
            }
            Cmd::MacJoinCancel(id, reply) => {
                let result = self
                    .close_join(&id, mesh::JoinStage::Cancelled, "cancelled")
                    .await;
                let _ = reply.send(result);
            }
            Cmd::MacDecide(id, claim, allow, committed, reply) => {
                let result = self
                    .decide(&id, &claim, allow)
                    .await
                    .map(|()| {
                        let result = committed.map_or(Ok(()), |f| f());
                        self.host.on_mac_pairing_ended(&id, &claim);
                        result
                    })
                    .and_then(|r| r);
                let _ = reply.send(result);
            }
            Cmd::MacRevoke(id, reply) => {
                let _ = reply.send(self.remove_mac(&id, true).await);
            }
            Cmd::MacRename(id, alias, reply) => {
                let alias = mac_pairing::mac_name(&alias);
                let _ = reply
                    .send(self.update_mac(&id, |p| p.alias = (!alias.is_empty()).then_some(alias)));
            }
            Cmd::MacSetIcon(id, icon, reply) => {
                let normalized = super::device_icon::normalize(&icon).map(str::to_string);
                let _ = reply.send(self.update_mac(&id, |p| p.icon_override = normalized));
            }
            Cmd::MacSetReceivePaused(id, paused, reply) => {
                let result = self.update_mac(&id, |p| p.receive_paused = paused);
                if result.is_ok() {
                    self.update_receive_mode(&id);
                }
                let _ = reply.send(result);
            }
            Cmd::PairStart(reply) => {
                let result = self.pair_start().await;
                let _ = reply.send(result);
            }
            Cmd::PairCancel => self.pair_cancel().await,
            Cmd::PairDecision {
                ticket_id,
                allow,
                reply,
            } => {
                let _ = reply.send(self.pair_decision(&ticket_id, allow).await);
            }
            Cmd::Revoke { phone_id, reply } => {
                let _ = reply.send(self.revoke(&phone_id).await);
            }
            Cmd::Rename { phone_id, name } => {
                if let Some(phone) = self.store.state.phone_mut(&phone_id) {
                    phone.alias_name = Some(sanitize_name(&name, phone.platform.as_deref()));
                    self.store.save_state();
                }
            }
            Cmd::SetPhoneIcon { phone_id, icon } => {
                let normalized = super::device_icon::normalize(&icon).map(str::to_string);
                if let Some(phone) = self.store.state.phone_mut(&phone_id) {
                    phone.icon_override = normalized;
                    self.store.save_state();
                }
            }
            Cmd::UpdateMacIdentity { name, icon } => {
                let prev_name = self.mac_name();
                let prev_icon = self.mac_icon();
                self.cfg.mac_name = name;
                self.cfg.mac_icon = icon;
                let next_name = self.mac_name();
                let next_icon = self.mac_icon();
                if next_name != prev_name || next_icon != prev_icon {
                    let info = wire::MacInfo {
                        mac_name: next_name,
                        mac_icon: Some(next_icon.to_string()),
                    };
                    for target in self.live_recipients() {
                        self.send(&target, &info);
                    }
                }
            }
            Cmd::State(reply) => {
                let _ = reply.send(self.state_view());
            }
            Cmd::Deliver(request) => self.deliver(*request).await,
            Cmd::Resolve {
                request_id,
                resolution,
                approval_phone_only,
                done,
            } => {
                self.resolve_with_privacy(&request_id, resolution, approval_phone_only);
                if let Some(done) = done {
                    let _ = done.send(());
                }
            }
            Cmd::PushResult {
                phone_id,
                reg_generation,
                probe_nonce,
                outcome,
            } => self.on_push_result(&phone_id, reg_generation, probe_nonce, outcome),
            Cmd::Run(work) => work(self),
            Cmd::Shutdown(_) | Cmd::Suspend(_) | Cmd::Retire(_) => unreachable!("handled in run"),
        }
    }

    pub(crate) fn state_view(&self) -> GatewayState {
        let phones = self
            .store
            .state
            .phones
            .iter()
            .map(|p| {
                let rt = self.rt.get(&p.phone_id);
                PhoneView {
                    platform: Some(p.platform.clone().unwrap_or_else(|| "ios".into())),
                    push_transport: Some(self.push_transport(p).into()),
                    phone_id: p.phone_id.clone(),
                    name: p.name.clone(),
                    alias_name: p.alias_name.clone(),
                    icon: p.icon.clone(),
                    icon_override: p.icon_override.clone(),
                    state: match p.state {
                        PhoneState::PendingConfirm => "pendingConfirm",
                        PhoneState::Active => "active",
                    }
                    .into(),
                    online: rt.is_some_and(|r| r.online),
                    foreground: rt.is_some_and(|r| r.foreground),
                    direct: rt
                        .and_then(|r| r.direct.as_ref())
                        .is_some_and(local_transfer::Direct::is_connected),
                    created_at: p.created_at,
                    last_seen_at: p.last_seen_at,
                    push: p.push.as_ref().map(|reg| reg.status.clone()),
                    key_backend: self.store.key_backend(&p.phone_id).map(|b| {
                        match b {
                            super::store::KeyBackend::Keychain => "keychain",
                            super::store::KeyBackend::File => "file",
                        }
                        .to_string()
                    }),
                }
            })
            .collect();
        GatewayState {
            last_paired_ticket: self.last_paired_ticket.clone(),
            last_paired_phone_name: self.last_paired_phone_name.clone(),
            direct_port: self.server.as_ref().map(|s| s.port),
            direct_hosts: self.server.as_ref().map(|s| s.hosts()).unwrap_or_default(),
            bonjour: self
                .server
                .as_ref()
                .is_some_and(local_transfer::Server::is_registered),
            connected: self.connected,
            via: self.via.clone(),
            last_error: self
                .store
                .mesh_load_error
                .clone()
                .or_else(|| self.last_error.clone())
                .or_else(|| self.store.key_error()),
            mac_id: self.mac_id.clone(),
            mac_name: self.mac_name(),
            mac_icon: Some(self.mac_icon().to_string()),
            detected_mac_icon: Some(super::device_icon::detect_local().to_string()),
            phones,
            failed_subscriptions: self.failed_subscriptions.clone(),
            mac_peers: self
                .store
                .mesh
                .peers
                .values()
                .map(|peer| {
                    let s = self.host_sessions.get(&peer.host_id);
                    MacPeerView {
                        peer: peer.clone(),
                        online: self.connected && s.is_some_and(|s| s.online),
                        hello_ready: self.connected
                            && s.is_some_and(peer_client::HostSession::ready),
                    }
                })
                .collect(),
            mac_invites: self.store.mesh.invites.values().cloned().collect(),
            mac_joins: self.store.mesh.joins.values().cloned().collect(),
            pairing: self.pairing_view(),
            traffic: self.current_traffic(),
            traffic_breakdown: self.current_breakdown(),
            traffic_records: self
                .traffic_records()
                .into_iter()
                .filter(|r| r.device_kind == super::traffic::DeviceKind::Mac)
                .collect(),
            usage_records: self.traffic_records(),
            traffic_storage_issue: self.traffic_storage_issue,
            traffic_synced_at: self.store.state.traffic_synced_at.clone(),
            pending_requests: self.requests.pending_count(),
            mac_idle_secs: self.host.mac_idle_secs(),
        }
    }

    // ------------------------------------------------------------ transport events

    async fn on_transport(&mut self, event: TransportEvent) {
        match event {
            TransportEvent::Published {
                bytes,
                announce,
                receipt,
            } => {
                if let Some(id) = receipt {
                    self.mac_puback(&id);
                }
                self.count_traffic(false, bytes, announce)
            }
            TransportEvent::TrafficUncertain => self.uncertain_traffic(),
            TransportEvent::SubscriptionFailed { topic } => {
                self.subscription_failed(topic, "broker refused subscription".into())
            }
            TransportEvent::Connected { via } => self.on_connected(via).await,
            TransportEvent::Disconnected {
                reason,
                auth_failed,
            } => self.on_disconnected(reason, auth_failed),
            TransportEvent::Message {
                topic,
                payload,
                retain: _,
            } => self.on_message(&topic, &payload).await,
        }
    }

    fn subscription_failed(&mut self, topic: String, reason: String) {
        self.last_error = Some(format!("cannot subscribe to {topic}: {reason}"));
        self.failed_subscriptions.insert(topic, reason);
    }

    async fn subscribe_filter(&mut self, topic: &str) {
        if let Err(error) = self.transport.subscribe(topic).await {
            self.subscription_failed(topic.into(), error);
        }
    }

    async fn on_connected(&mut self, via: String) {
        self.failed_subscriptions.clear();
        self.last_error = None;
        self.expire_mac_pairings().await;
        self.connected = true;
        self.trace(format_args!("broker connected via {via}"));
        if (via == "tls" || via == "wss")
            && self.store.state.last_transport.as_deref() != Some(via.as_str())
        {
            self.store.state.last_transport = Some(via.clone());
            self.store.save_state();
        }
        self.via = Some(via);
        // Clean session: every subscription has to be issued again.
        let mut topics = vec![
            wire::topic_up(&self.user, &self.mac_id),
            wire::topic_presence_filter(&self.user),
            wire::topic_down(&self.user, &self.mac_id),
        ];
        if let Some(pairing) = &self.pairing {
            topics.push(wire::topic_pair(&self.user, &pairing.ticket_id));
        }
        topics.extend(self.mac_filters());
        for topic in topics {
            self.subscribe_filter(&topic).await;
        }
        let broker = self.fingerprint();
        for p in self
            .store
            .mesh
            .publications
            .iter()
            .filter(|p| p.broker_fingerprint == broker)
        {
            self.outbox.send_durable(p);
        }
        self.publish_presence(true);
        self.sync_at = Some(self.now() + 1_000);
        self.refresh_status();
    }

    fn on_disconnected(&mut self, reason: String, auth_failed: bool) {
        self.connected = false;
        for rt in self.rt.values_mut() {
            rt.direct = None;
            rt.page = None;
        }
        self.via = None;
        let sessions = self.rt.values().filter(|rt| rt.hello_at.is_some()).count();
        self.trace(format_args!(
            "broker disconnected ({reason}); {sessions} phone(s) had said hello"
        ));
        self.last_error = Some(if auth_failed {
            "Broker rejected the credentials (wrong username or password, or the plan's quota is used up)".to_string()
        } else {
            reason
        });
        // Presence is only trustworthy while connected; the retained messages come back after
        // the next subscribe. What a phone said in its `hello` stays: that handshake belongs to the phone's own session,
        // which this Mac's outage did not end, and nothing would make the phone say hello again (its own link is intact,
        // and the broker may not publish the Mac's will). Forgetting it left a phone that stayed in the foreground
        // without any live update until it happened to reconnect. A phone whose session did end comes back with a
        // presence that says offline, and that clears it (`PhoneRt::apply_presence`).
        for rt in self.rt.values_mut() {
            rt.online = false;
            rt.foreground = false;
            if let Some(m) = &mut rt.mac_receiver {
                m.activity = None;
                m.confirmed.clear();
                m.synced = false;
            } else {
                rt.watches.clear();
            }
        }
        self.flush_follow_notices(self.now());
        self.tick_notifications(self.now());
        self.disconnect_macs();
        self.presence_cache.clear();
        self.sync_at = None;
        self.refresh_status();
    }

    pub(crate) fn publish_presence(&self, online: bool) {
        if self.cfg.mode.is_direct() {
            return;
        }
        let presence = Presence {
            u: self.host.update_status(),
            o: online as u8,
            t: self.now() / 1000,
            r: "mac".into(),
            fg: 0,
            e: online.then(|| self.epoch.clone()),
        };
        let payload = serde_json::to_vec(&presence).expect("presence serializes");
        self.outbox.send(
            wire::topic_presence(&self.user, &self.mac_id),
            payload,
            true,
        );
    }

    // ------------------------------------------------------------ inbound

    async fn on_message(&mut self, topic: &str, payload: &[u8]) {
        self.count_traffic(true, payload.len(), false);
        if let Some(device) = wire::presence_device(&self.user, topic) {
            self.count_message(true, "presence", payload.len());
            self.announce_traffic();
            self.on_presence(&device, payload);
            return;
        }
        if let Some((ticket, phase, claim)) = invite::parse_mac_pair_topic(&self.user, topic) {
            if !payload.is_empty() {
                let result = self
                    .mac_pair_packet(&ticket, phase, &claim, topic, payload)
                    .await;
                self.report_mac_error(result);
            }
            return;
        }
        if topic == wire::topic_down(&self.user, &self.mac_id) {
            self.mac_channel_packet(topic, payload, true).await;
            return;
        }
        if topic == wire::topic_up(&self.user, &self.mac_id) {
            if self.store.mesh.peers.is_empty()
                || !self.mac_channel_packet(topic, payload, false).await
            {
                self.on_up(topic, payload).await;
            }
            return;
        }
        if let Some(ticket_id) = topic.strip_prefix(&format!("ah/{}/p/", self.user)) {
            self.count_message(true, "pair", payload.len());
            self.announce_traffic();
            self.on_pair_topic(topic, ticket_id, payload).await;
        }
    }

    fn on_presence(&mut self, device: &str, payload: &[u8]) {
        if device == self.mac_id || device.starts_with("mac:") {
            return;
        }
        let Ok(presence) = serde_json::from_slice::<Presence>(payload) else {
            return;
        };
        if presence.r == "mac" && presence.o == 1 {
            if let Some(p) = self.store.mesh.pending_unpairs.get(device).filter(|p| {
                p.packet.broker_fingerprint == self.fingerprint() && p.expires_at_ms > self.now()
            }) {
                self.outbox.send_durable(&p.packet);
            }
        }
        if presence.r == "mac" {
            self.mac_presence(device, presence);
            return;
        }
        if presence.r != "phone" {
            return;
        }
        if self.presence_cache.len() < PRESENCE_CACHE_MAX
            || self.presence_cache.contains_key(device)
        {
            self.presence_cache
                .insert(device.to_string(), presence.clone());
        }
        let was_live = self.is_live(device);
        let before = self.rt.get(device).map(|rt| (rt.online, rt.foreground));
        if let Some(rt) = self.rt.get_mut(device) {
            // The phone's live views stay registered when it leaves the foreground: they are served only while it is
            // live (`tick_watch`), and the next `hello` forgets them.
            rt.apply_presence(&presence);
        }
        if let Some(rt) = self.rt.get(device) {
            if before != Some((rt.online, rt.foreground)) {
                self.trace(format_args!(
                    "phone {} presence: online {}, foreground {}, live {}",
                    agents::short_id(device),
                    rt.online,
                    rt.foreground,
                    self.is_live(device)
                ));
            }
        }
        // Once in the background the phone follows the ordinary idle policy,
        // even if it left before acknowledging a foreground request.
        if was_live
            && self
                .rt
                .get(device)
                .is_some_and(|rt| rt.bg_mqtt_push && !rt.foreground)
        {
            for request in &mut self.requests.pending {
                if let Some(delivery) = request.phones.get_mut(device) {
                    delivery.mqtt_sent_ms = None;
                }
            }
        }
        // The app reports "foreground" only after its first sync, so a phone that said hello
        // first counts as live only from here on: whatever changed in between (a new request
        // above all) was not sent to it live and its hello snapshots predate it. Send it what
        // differs from what it holds, and nothing when nothing changed.
        if !was_live && self.is_live(device) {
            self.catch_up(device);
        }
        if self
            .rt
            .get(device)
            .is_some_and(|rt| before != Some((rt.online, rt.foreground)))
        {
            self.on_notification_presence(device);
        }
        self.refresh_status();
    }

    /// Runtime state for a phone that just got paired: starts from what its presence said before.
    pub(crate) fn new_phone_rt(&self, phone_id: &str) -> PhoneRt {
        PhoneRt::with_presence(self.presence_cache.get(phone_id))
    }

    /// Opens one message of the up topic, in either wire format: the phone it came from, that phone's pairing state, the
    /// message (the header, for a blob frame) and the raw bytes a blob frame carries. `None` when it is not from a phone
    /// this Mac is paired with, or does not authenticate, or carries a blob other than an upload chunk or preview data.
    fn open_up(
        &self,
        topic: &str,
        payload: &[u8],
    ) -> Option<(String, PhoneState, Plain, Option<Vec<u8>>)> {
        let frame = envelope::parse_frame_from_phone(payload).ok()?;
        if frame.sender == self.mac_id {
            return None;
        }
        let state = self.store.state.phone(&frame.sender)?.state;
        // A re-pair must also recover a phone whose previous keys were lost.
        if let Some(staged) = self
            .pairing
            .as_ref()
            .and_then(|p| p.replacement_keys(&frame.sender))
            .filter(|keys| keys.kid == frame.kid)
        {
            if let Ok(Opened::Message(plain)) =
                envelope::open_message(&staged.p2m, Scope::Topic(topic), &frame)
            {
                return (plain.t == t::PAIR_DONE).then_some((
                    frame.sender,
                    PhoneState::PendingConfirm,
                    plain,
                    None,
                ));
            }
        }
        let keys = self.store.keys(&frame.sender)?;
        if frame.kid != keys.kid {
            return None;
        }
        let opened = envelope::open_message(&keys.p2m, Scope::Topic(topic), &frame).ok()?;
        let (plain, blob) = match opened {
            Opened::Message(plain) => (plain, None),
            // The bytes ride behind the header: a header that also says them is two messages in one.
            Opened::Blob { head, bytes } => {
                if !matches!(head.t.as_str(), t::UPLOAD_CHUNK | t::PREVIEW_DATA)
                    || head.b.get("data").is_some()
                {
                    return None;
                }
                (head, Some(bytes))
            }
        };
        if state == PhoneState::Active && plain.t == t::PAIR_DONE {
            return None;
        }
        Some((frame.sender, state, plain, blob))
    }

    async fn on_up(&mut self, topic: &str, payload: &[u8]) {
        let Some((phone_id, state, plain, blob)) = self.open_up(topic, payload) else {
            self.count_message(true, "rejected", payload.len());
            return;
        };
        self.count_message(true, &plain.t, payload.len());
        if plain.t != "traffic.usage" {
            self.announce_traffic();
        }
        if self.accept_up(&phone_id, &plain, state) {
            self.dispatch(&phone_id, plain, blob, payload.len(), true)
                .await;
        }
    }

    fn accept_up(&mut self, phone_id: &str, plain: &Plain, state: PhoneState) -> bool {
        let now = self.now();
        if plain.ts.abs_diff(now) > CLOCK_SKEW_MS as u64 {
            self.send_error(
                phone_id,
                &plain.i,
                "clock_skew",
                Some("Check the clocks on the device and the phone"),
            );
            return false;
        }
        // Preview pages enforce their own sequence, so streams cannot fill the session dedup table.
        if plain.t != t::PREVIEW_DATA
            && !self
                .rt
                .entry(phone_id.to_owned())
                .or_default()
                .dedup
                .insert(&plain.i, now)
        {
            return false;
        }
        // A phone that is still completing its pairing may only say `pair.done`.
        if state == PhoneState::PendingConfirm && plain.t != t::PAIR_DONE {
            return false;
        }
        self.touch_phone(phone_id, now);
        true
    }

    fn touch_phone(&mut self, phone_id: &str, now: i64) {
        if let Some(phone) = self.store.state.phone_mut(phone_id) {
            phone.last_seen_at = now;
            self.dirty = true;
        }
    }

    /// Acts on one message of a phone. `blob` is the raw bytes of a blob frame, whose header is `plain`. `wire_len` is the
    /// size of the envelope it came in, for the messages that are counted by what they ask for.
    async fn dispatch(
        &mut self,
        phone_id: &str,
        plain: Plain,
        blob: Option<Vec<u8>>,
        wire_len: usize,
        broker: bool,
    ) {
        macro_rules! body {
            ($ty:ty) => {
                match serde_json::from_value::<$ty>(plain.b.clone()) {
                    Ok(body) => body,
                    Err(_) => {
                        self.send_error(phone_id, &plain.i, "bad_request", None);
                        return;
                    }
                }
            };
        }
        match plain.t.as_str() {
            "traffic.usage" if self.cfg.mode.is_direct() => {}
            "traffic.usage" => {
                let sync = body!(wire::TrafficSync);
                self.on_traffic_sync(phone_id, sync);
            }
            t::PAIR_DONE => {
                let done = body!(wire::PairDone);
                self.on_pair_done(phone_id, done).await;
            }
            t::HELLO => {
                let hello = body!(wire::Hello);
                self.on_hello(phone_id, hello).await;
            }
            t::RESYNC => {
                let resync = body!(wire::Resync);
                self.trace(format_args!(
                    "phone {} asked for a fresh {}",
                    agents::short_id(phone_id),
                    resync.stream
                ));
                self.send_stream_snapshot(phone_id, &resync.stream);
            }
            t::PING => {
                let ping = body!(wire::Ping);
                self.send(phone_id, &wire::Pong { t: ping.t });
            }
            t::UNPAIR => {
                self.remove_phone(phone_id);
            }
            t::PUSH_REGISTER => {
                let reg = body!(wire::PushRegister);
                self.on_push_register(phone_id, reg);
            }
            t::PUSH_UNREGISTER => self.on_push_unregister(phone_id, body!(wire::PushUnregister)),
            t::PUSH_ACK => self.on_push_ack(phone_id, body!(wire::PushAck)),
            t::PUSH_PROBE => self.on_push_probe(phone_id, body!(wire::PushProbe)),
            t::PUSH_PROBE_ACK => self.on_push_probe_ack(phone_id, body!(wire::PushProbeAck)),
            t::REQUEST_GET => {
                let get = body!(wire::RequestGet);
                self.on_request_get(phone_id, &get.request_id);
            }
            t::REQUEST_ACK => {
                let ack = body!(wire::RequestAck);
                self.on_request_ack(phone_id, &ack.request_id);
            }
            t::REQUEST_SEEN => {
                let seen = body!(wire::RequestSeen);
                self.on_request_seen(phone_id, &seen.request_id);
            }
            t::NOTE_ACK_BATCH => {
                let batch = body!(wire::NoteAckBatch);
                self.on_note_ack_batch(phone_id, &plain.i, batch);
            }
            t::ANSWER_SUBMIT => {
                let submit = body!(wire::AnswerSubmit);
                self.on_answer_submit(phone_id, submit);
            }
            t::CONFIRM_DECIDE => {
                let decide = body!(wire::ConfirmDecide);
                self.on_confirm_decide(phone_id, decide).await;
            }
            t::ASSET_LINK_GET => self.on_asset_link_get(phone_id, body!(wire::AssetLinkGet)),
            t::HTML_GET => self.on_html_get(phone_id, body!(wire::HtmlGet), wire_len),
            t::DIRECT_REQUEST => self.request_direct(phone_id, body!(wire::DirectRequest)),
            t::PREVIEW_START => self.start_page(phone_id, body!(wire::PreviewStart)),
            t::PREVIEW_END => self.close_page(phone_id, body!(wire::PreviewEnd)),
            t::PREVIEW_DATA => {
                if let Some(data) = blob {
                    self.page_input(phone_id, body!(wire::PreviewData), &data, broker)
                }
            }
            t::ASSET_GET => match serde_json::from_value::<wire::AssetGet>(plain.b.clone()) {
                Ok(get) => self.on_asset_get(phone_id, get, wire_len),
                Err(_) => {
                    self.count_asset_get(AssetPart::GetUnresolved, wire_len);
                    self.send_error(phone_id, &plain.i, "bad_request", None);
                }
            },
            t::UPLOAD_BEGIN => {
                let begin = body!(wire::UploadBegin);
                self.on_upload_begin(phone_id, begin);
            }
            t::UPLOAD_CHUNK => {
                let chunk = body!(wire::UploadChunk);
                self.on_upload_chunk(phone_id, chunk, blob);
            }
            t::UPLOAD_CANCEL => {
                let cancel = body!(wire::UploadCancel);
                self.on_upload_cancel(phone_id, cancel);
            }
            t::FOLLOW_SET => {
                let set = body!(wire::FollowSet);
                self.on_follow_set(phone_id, set);
            }
            t::WATCH_OPEN => {
                let open = body!(wire::WatchOpen);
                self.on_watch_open(phone_id, &open.agent_key);
            }
            t::WATCH_CLOSE => {
                let close = body!(wire::WatchClose);
                self.on_watch_close(phone_id, &close.agent_key);
            }
            t::INTERJECT_SEND => {
                let send = body!(wire::InterjectSend);
                self.on_interject_send(phone_id, send);
            }
            t::INTERJECT_CLEAR => {
                let clear = body!(wire::InterjectClear);
                self.on_interject_clear(phone_id, clear);
            }
            t::INTERJECT_QUERY => {
                let query = body!(wire::InterjectQuery);
                self.on_interject_query(phone_id, query);
            }
            t::TASK_OPTIONS_GET => {
                let get = body!(wire::TaskOptionsGet);
                self.on_task_options_get(phone_id, get)
            }
            t::TASK_TODOS_GET => {
                let get = body!(wire::TaskTodosGet);
                self.on_task_todos_get(phone_id, &get.workspace_id);
            }
            t::TASK_SKILLS_GET => {
                let get = body!(wire::TaskSkillsGet);
                self.on_task_skills_get(phone_id, plain.i, get);
            }
            t::TASK_CREATE => {
                let create = body!(wire::TaskCreate);
                self.on_task_create(phone_id, create);
            }
            t::SLOT_TAKE => {
                let take = body!(wire::SlotTake);
                self.on_slot_take(phone_id, &take.client_msg_id);
            }
            t::AWAY_SET => {
                let set = body!(wire::AwaySet);
                self.on_away_set(phone_id, &plain.i, set);
            }
            t::AWAY_SESSION_SET => {
                let set = body!(wire::AwaySessionSet);
                self.on_away_session_set(phone_id, &plain.i, set);
            }
            t::SESSION_EDIT => {
                let edit = body!(wire::SessionEdit);
                self.on_session_edit(phone_id, edit);
            }
            t::TODO_PROJECTS_GET => self.on_todo_projects_get(phone_id),
            t::TODO_LIST_GET => {
                let get = body!(wire::TodoListGet);
                self.on_todo_list_get(phone_id, &get.id);
            }
            t::TODO_GET => {
                let get = body!(wire::TodoGet);
                self.on_todo_get(phone_id, &get.todo_id);
            }
            t::TODO_OP => {
                let op = body!(wire::TodoOp);
                self.on_todo_op(phone_id, op).await;
            }
            t::TODO_WATCH => {
                let watch = body!(wire::TodoWatch);
                self.on_todo_watch(phone_id, watch.on);
            }
            t::HISTORY_SESSION_GET => {
                let get = body!(wire::SessionHistoryGet);
                self.on_session_history_get(phone_id, get);
            }
            t::HISTORY_EXCHANGE_GET => {
                let get = body!(wire::HistoryExchangeGet);
                self.on_history_exchange_get(phone_id, get);
            }
            _ => self.send_error(phone_id, &plain.i, "unknown_type", None),
        }
    }

    // ------------------------------------------------------------ outbound

    /// Seals `body` for one phone and queues it. Messages larger than the broker allows are dropped.
    pub(crate) fn send<M: Msg>(&mut self, phone_id: &str, body: &M) -> bool {
        self.send_value(phone_id, M::TYPE, body.to_value())
    }

    pub(crate) fn send_value(&mut self, phone_id: &str, msg_type: &str, body: Value) -> bool {
        self.send_value_as(phone_id, msg_type, body, None)
    }

    fn seal_downlink(
        &self,
        phone_id: &str,
        msg_type: &str,
        mut body: Value,
    ) -> Option<(String, Vec<u8>)> {
        let (device_id, keys) = self.downlink_keys(phone_id)?;
        // The list streams go compressed to a phone that said it opens them (docs/specs/ios-traffic-reduction.md §3.3).
        // Never compress an `inbox.snapshot` that carries full request text in `inlineViews`.
        let has_inline_views = msg_type == t::INBOX_SNAPSHOT
            && body
                .get("inlineViews")
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty());
        let mut compress = wire::is_compressible(msg_type)
            && !has_inline_views
            && self.rt.get(phone_id).is_some_and(|rt| rt.compression);
        if let Some(receiver) = self.mac_receiver(phone_id) {
            body["macSession"] = Value::String(receiver.nonce.clone());
            if matches!(
                msg_type,
                t::INBOX_SNAPSHOT | t::REQUEST_NEW | t::REQUEST_FULL
            ) {
                body["receiveRev"] = receiver.receive_rev.into();
            }
            if matches!(msg_type, t::WATCH_FRAME | t::WATCH_CLOSED) {
                body["generation"] = receiver.watch_generation.into();
            }
            if matches!(msg_type, t::REQUEST_NEW | t::REQUEST_FULL) {
                compress = receiver.deflate;
            }
        }
        let format = if self.phone_takes_binary(phone_id) {
            Format::Binary
        } else {
            Format::Json
        };
        let now = self.now();
        let plain = Plain::new(msg_type, body, now);
        let topic = wire::topic_down(&self.user, &device_id);
        let bytes = envelope::seal_plain_as(
            &keys.m2p,
            Scope::Topic(&topic),
            &self.mac_id,
            keys.kid,
            &plain,
            compress,
            format,
        );
        Some((topic, bytes))
    }

    pub(super) fn fits_downlink(&self, phone_id: &str, msg_type: &str, body: Value) -> bool {
        self.seal_downlink(phone_id, msg_type, body)
            .is_some_and(|(_, bytes)| bytes.len() <= wire::MAX_ENVELOPE_BYTES)
    }

    pub(crate) fn send_value_as(
        &mut self,
        phone_id: &str,
        msg_type: &str,
        body: Value,
        part: Option<AssetPart>,
    ) -> bool {
        let Some((topic, bytes)) = self.seal_downlink(phone_id, msg_type, body) else {
            return false;
        };
        self.route_down(phone_id, topic, msg_type, bytes, part)
    }

    /// Whether what goes to this phone is sealed in the binary envelope: it said in its last `hello` that it opens it, this
    /// Mac agreed, and it is still online past that `hello` (docs/specs/ios-attachment-traffic.md §5.3).
    pub(crate) fn phone_takes_binary(&self, phone_id: &str) -> bool {
        self.rt
            .get(phone_id)
            .is_some_and(|rt| rt.binary && rt.hello_at.is_some())
    }

    /// Seals a blob frame (the message `head` without the bytes it carries, then `bytes`) for a phone and queues it.
    /// `false` when it was not sent: the phone does not take binary frames, the sender or key id does not fit the binary
    /// header, or the result is over the broker's limit. The caller then sends the same message as JSON. The sealed bytes
    /// are also counted under `part` of the attachment traffic.
    pub(crate) fn send_blob(
        &mut self,
        phone_id: &str,
        msg_type: &str,
        head: Value,
        bytes: &[u8],
        part: Option<AssetPart>,
    ) -> bool {
        let Some((topic, frame)) = self.sealed_blob(phone_id, msg_type, head, bytes) else {
            return false;
        };
        self.route_down(phone_id, topic, msg_type, frame, part)
    }

    fn route_down(
        &mut self,
        phone_id: &str,
        topic: String,
        msg_type: &str,
        bytes: Vec<u8>,
        part: Option<AssetPart>,
    ) -> bool {
        let direct = self.cfg.mode.is_direct();
        let Some(sender) = self.direct_sender(phone_id).filter(|_| {
            direct
                || !matches!(
                    msg_type,
                    t::DIRECT_OFFER | t::HELLO_ACK | t::UNPAIRED | t::HTML_CHUNK | t::PUSH_DELIVER
                ) && self.mac_receiver(phone_id).is_none()
        }) else {
            return !direct && self.queue_down(topic, msg_type, bytes, part);
        };
        if bytes.len() > wire::MAX_ENVELOPE_BYTES {
            return false;
        }
        let sent = match msg_type {
            t::ASSET_CHUNK => sender.try_send_bulk(bytes),
            _ => sender.try_send_high(bytes),
        };
        match sent {
            Ok(()) => true,
            Err(err) => {
                self.drop_direct_link(phone_id);
                !direct && self.queue_down(topic, msg_type, err, part)
            }
        }
    }

    fn sealed_blob(
        &self,
        phone_id: &str,
        msg_type: &str,
        head: Value,
        bytes: &[u8],
    ) -> Option<(String, Vec<u8>)> {
        if !self.phone_takes_binary(phone_id) {
            return None;
        }
        let (device_id, keys) = self.downlink_keys(phone_id)?;
        let now = self.now();
        let mut head = head;
        if let Some(receiver) = self.mac_receiver(phone_id) {
            head["macSession"] = Value::String(receiver.nonce.clone());
        }
        let head = Plain::new(msg_type, head, now);
        let topic = wire::topic_down(&self.user, &device_id);
        let frame = envelope::seal_blob(
            &keys.m2p,
            Scope::Topic(&topic),
            &self.mac_id,
            keys.kid,
            &head,
            bytes,
        )?;
        Some((topic, frame))
    }

    /// Counts sealed wire bytes in the traffic ledger and hands them to the outbox; `false` for one over the broker's limit.
    fn queue_down(
        &mut self,
        topic: String,
        msg_type: &str,
        bytes: Vec<u8>,
        part: Option<AssetPart>,
    ) -> bool {
        if bytes.len() > wire::MAX_ENVELOPE_BYTES {
            return false;
        }
        self.count_message(false, msg_type, bytes.len());
        if let Some(part) = part {
            self.count_asset_part(part, bytes.len());
        }
        if matches!(
            msg_type,
            t::NOTE_ACK_BATCH_ACK | t::ANSWER_ACK | t::CONFIRM_ACK | t::PUSH_DELIVER
        ) {
            self.outbox.send_priority(topic, bytes, false);
        } else {
            self.outbox
                .send_with_traffic(topic, bytes, false, msg_type != "traffic.usage");
        }
        true
    }

    pub(crate) fn send_error(
        &mut self,
        phone_id: &str,
        reference: &str,
        code: &str,
        message: Option<&str>,
    ) {
        self.send(
            phone_id,
            &wire::ErrorBody {
                reference: reference.to_string(),
                code: code.to_string(),
                message: message.map(str::to_string),
            },
        );
    }

    /// Phones that receive deltas: online, foreground and past their hello.
    pub(crate) fn live_phones(&self) -> Vec<String> {
        self.store
            .state
            .active_phones()
            .filter(|p| self.is_live(&p.phone_id))
            .map(|p| p.phone_id.clone())
            .collect()
    }

    /// Active phone sessions and all synced Macs, including Macs with passive receiving paused.
    fn live_recipients(&self) -> Vec<String> {
        self.live_phones()
            .into_iter()
            .chain(
                self.rt
                    .iter()
                    .filter(|(_, rt)| rt.mac_receiver.as_ref().is_some_and(|m| m.synced))
                    .map(|(id, _)| id.clone()),
            )
            .collect()
    }

    // ------------------------------------------------------------ hello and snapshots

    async fn on_hello(&mut self, phone_id: &str, hello: wire::Hello) {
        if hello.proto != PROTO {
            self.send_error(phone_id, &hello.nonce, "unsupported_proto", None);
            return;
        }
        let now = self.now();
        let was_live = self.is_live(phone_id);
        let caps = self.phone_caps();
        let bg_mqtt_push = hello.bg_mqtt_push && caps.bg_mqtt_push;
        let sync_deferred = hello.defer_sync && bg_mqtt_push;
        if let Some(phone) = self.store.state.phone_mut(phone_id) {
            if hello.platform.is_some() {
                phone.platform = hello.platform;
            }
            phone.bg_mqtt_push = bg_mqtt_push;
            phone.lifecycle_results = hello.lifecycle_results;
            if let Some(icon) = hello
                .device_icon
                .as_deref()
                .and_then(super::device_icon::normalize)
            {
                phone.icon = Some(icon.to_string());
            }
            self.store.save_state();
        }
        if let Some(rt) = self.rt.get_mut(phone_id) {
            if self.cfg.mode.is_broker() {
                rt.direct = None;
                rt.page = None;
            } else {
                rt.online = true;
                rt.foreground = hello.foreground.unwrap_or(true);
            }
            rt.hello_at = Some(now);
            rt.bg_mqtt_push = bg_mqtt_push;
            rt.sync_deferred = sync_deferred;
            rt.pending_displayed_reconcile = (sync_deferred
                && !hello.displayed_overflow
                && !hello.displayed_request_ids.is_empty())
            .then(|| hello.displayed_request_ids.into_iter().take(64).collect());
            rt.traffic_sync = hello.traffic_usage && caps.traffic_usage;
            rt.lean_watch = hello.lean_watch;
            rt.lean_agents = hello.lean_agents && caps.lean_agents;
            rt.compression = hello.compression;
            rt.binary = hello.binary && caps.binary;
            rt.inline_snapshot = hello.inline_snapshot;
            rt.inline_assets = hello.inline_assets && caps.inline_assets;
            rt.message_refs = hello.message_refs && caps.message_refs;
            rt.agent_refs = hello.agent_refs && caps.agent_refs;
            rt.session_marks = hello.session_marks && caps.session_marks;
            rt.device_name = sanitize_name(
                &hello.device_name,
                self.store
                    .state
                    .phone(phone_id)
                    .and_then(|p| p.platform.as_deref()),
            );
            // A hello starts a session: the phone dropped what it held and what it had open. It asks for its live
            // views again after the snapshot it is sent now, and the snapshots below become the baseline that
            // `catch_up` compares with.
            rt.watches.clear();
            rt.sent_streams.clear();
        }
        if self.cfg.mode.is_direct() {
            let bg_keepalive = self
                .rt
                .get(phone_id)
                .is_some_and(|rt| rt.bg_mqtt_push && !rt.foreground);
            if let Some(sender) = self.direct_sender(phone_id) {
                sender.set_background_keepalive(bg_keepalive);
            }
            if was_live && bg_keepalive {
                for request in &mut self.requests.pending {
                    if let Some(delivery) = request.phones.get_mut(phone_id) {
                        delivery.mqtt_sent_ms = None;
                    }
                }
            }
        }
        let live = self.is_live(phone_id);
        self.trace(format_args!(
            "phone {} hello (app {}, lean agents {}, compression {}, binary {}); live now: {live}",
            agents::short_id(phone_id),
            hello.app_ver,
            hello.lean_agents,
            hello.compression,
            hello.binary
        ));
        self.send_hello_sync(phone_id, &hello.nonce, caps, sync_deferred);
        // The phone may have been offline while the relay finished its probe.
        if self.rt[phone_id]
            .probe
            .as_ref()
            .and_then(|p| p.status())
            .is_some()
        {
            self.send_push_state(phone_id);
        }
        if self.can_bg_mqtt(phone_id) {
            self.on_notification_presence(phone_id);
        }
        self.refresh_status();
    }

    fn phone_caps(&self) -> Caps {
        let mut caps = self.host.caps();
        caps.traffic_usage &= self.cfg.mode.is_broker();
        caps
    }

    fn send_hello_sync(&mut self, phone_id: &str, nonce: &str, caps: Caps, sync_deferred: bool) {
        let ack = wire::HelloAck {
            sync_deferred,
            direct_hosts: self.server.as_ref().map(|s| s.hosts()),
            direct_port: self.server.as_ref().map(|s| s.port),
            direct_fixed_host: self.server.as_ref().and_then(|_| self.cfg.fixed_host()),
            nonce: nonce.to_string(),
            epoch: self.epoch.clone(),
            mac_name: self.mac_name(),
            mac_icon: Some(self.mac_icon().to_string()),
            caps,
            slot: self.host.slot(),
        };
        self.send(phone_id, &ack);
        if sync_deferred {
            return;
        }
        self.send_snapshots(phone_id);
        // The ledger only goes along when the phone has not had it for a while. Otherwise it waits for the tick (the
        // hello itself already marked it pending), or for the phone to ask.
        if self.cfg.mode.is_broker() && self.traffic_due(phone_id, self.now()) {
            self.send_traffic(phone_id);
        }
    }

    /// The current state of every stream, as the phone gets it after `hello`.
    fn send_snapshots(&mut self, phone_id: &str) {
        for stream in ["inbox", "agents", "follow", "slot", "away", "marks"] {
            self.send_stream_snapshot(phone_id, stream);
        }
    }

    /// What a phone that has become live since its `hello` may have missed, and nothing else: each stream is sent
    /// only when it differs from what the phone was last sent of it (docs/specs/ios-traffic-reduction.md §3.1).
    /// A stream without a baseline counts as different. The Agents list goes as a delta, not as a snapshot: the
    /// list is the large one, and the phone's own gap detection asks for a snapshot when a delta does not fit.
    fn catch_up(&mut self, phone_id: &str) {
        self.trace(format_args!(
            "phone {} became live: catching up",
            agents::short_id(phone_id)
        ));
        for stream in ["inbox", "agents", "follow", "slot", "away", "marks"] {
            self.sync_stream(phone_id, stream, true);
        }
    }

    pub(crate) fn send_stream_snapshot(&mut self, phone_id: &str, stream: &str) {
        self.sync_stream(phone_id, stream, false);
    }

    /// Sends the state of one stream; with `only_changed`, only when the phone was not already sent exactly this.
    fn sync_stream(&mut self, phone_id: &str, stream: &str, only_changed: bool) {
        if self.rt.get(phone_id).is_some_and(|rt| rt.sync_deferred) {
            return;
        }
        if stream == "inbox" && self.mac_receiver(phone_id).is_some() {
            self.send_mac_snapshot(phone_id);
            return;
        }
        match stream {
            "inbox" => {
                if !self.inbox_ready() {
                    self.sync_at = Some(self.now() + 250);
                    return;
                }
                let summary_snapshot = self.inbox_snapshot();
                let baseline = summary_snapshot.to_value();
                let held = self
                    .rt
                    .get(phone_id)
                    .and_then(|rt| rt.sent_streams.get("inbox"));
                if only_changed && held == Some(&baseline) {
                    return;
                }
                let inline = self.rt.get(phone_id).is_some_and(|rt| rt.inline_snapshot);
                let message = if inline {
                    self.inbox_snapshot_with_inline(phone_id)
                } else {
                    summary_snapshot
                };
                if self.send(phone_id, &message) {
                    if let Some(rt) = self.rt.get_mut(phone_id) {
                        rt.sent_streams.insert("inbox", baseline);
                    }
                }
            }
            "agents" if only_changed => {
                self.refresh_agents_if_stale();
                self.send_agents_delta(phone_id);
            }
            "agents" => self.send_agents_snapshot(phone_id),
            "follow" => {
                let keys = self
                    .store
                    .state
                    .phone(phone_id)
                    .map(|p| p.follow_set.clone())
                    .unwrap_or_default();
                let state = wire::FollowState {
                    rev: self.revs.follow,
                    keys,
                    error: None,
                };
                self.send_baselined(phone_id, "follow", &state, only_changed);
            }
            "slot" => {
                let slot = self.host.slot();
                let state = wire::SlotState {
                    rev: self.revs.slot,
                    active: slot.active,
                    auto_activation: slot.auto_activation,
                };
                self.send_baselined(phone_id, "slot", &state, only_changed);
            }
            "away" => {
                if let Some(view) = self.host.away() {
                    let state = away_state(self.revs.away, view);
                    self.send_baselined(phone_id, "away", &state, only_changed);
                }
            }
            "marks" => self.sync_marks(phone_id, only_changed),
            _ => {}
        }
    }

    /// Sends the snapshot of a stream and remembers its body as what the phone holds of it. With `only_changed`,
    /// a body equal to the one the phone was last sent is not sent again.
    fn send_baselined<M: Msg>(
        &mut self,
        phone_id: &str,
        stream: &'static str,
        message: &M,
        only_changed: bool,
    ) {
        let body = message.to_value();
        let held = self
            .rt
            .get(phone_id)
            .and_then(|rt| rt.sent_streams.get(stream));
        if only_changed && held == Some(&body) {
            return;
        }
        if self.send(phone_id, message) {
            if let Some(rt) = self.rt.get_mut(phone_id) {
                rt.sent_streams.insert(stream, body);
            }
        }
    }

    // ------------------------------------------------------------ phones

    /// Drops a pairing for good (the phone asked for it, or the user revoked it).
    pub(crate) fn remove_phone(&mut self, phone_id: &str) -> bool {
        if self
            .pairing
            .as_ref()
            .is_some_and(|p| p.replacement_keys(phone_id).is_some())
        {
            self.pairing = None;
        }
        self.requests.forget_phone(phone_id);
        self.todos.watchers.remove(phone_id);
        self.drop_phone_uploads(phone_id);
        self.live
            .follow_notices
            .retain(|notice| notice.phone_id != phone_id);
        self.rt.remove(phone_id);
        let removed = self.store.remove_phone(phone_id);
        self.refresh_status();
        removed
    }

    async fn revoke(&mut self, phone_id: &str) -> bool {
        if self.store.state.phone(phone_id).is_none() {
            return false;
        }
        if self.cfg.mode.is_direct() {
            if let Some(sender) = self.direct_sender(phone_id) {
                if let Some((_, frame)) =
                    self.seal_downlink(phone_id, t::UNPAIRED, wire::Unpaired {}.to_value())
                {
                    sender.send_terminal(frame).await;
                }
            }
        } else {
            self.drop_direct_link(phone_id);
            self.send(phone_id, &wire::Unpaired {});
            self.outbox.flush().await;
        }
        self.remove_phone(phone_id)
    }

    // ------------------------------------------------------------ timers

    async fn tick(&mut self) {
        let now = self.now();
        if self.direct_retry.is_some_and(|(at, _)| now >= at) {
            self.start_direct().await;
        }
        let update = self.host.update_status();
        if update != self.last_update_status {
            self.last_update_status = update;
            if self.connected {
                self.publish_presence(true);
            }
        }
        if !self.recovery_loaded {
            if let Err(error) = self.load_recovery() {
                eprintln!("askhuman: waiting to recover mobile delivery: {error}");
                return;
            }
        }
        self.tick_pairing(now).await;
        if self.cfg.mode.is_broker() {
            self.expire_mac_pairings().await;
            self.tick_mac_clients(now);
        }
        self.tick_requests(now);
        self.prune_uploads(now);
        self.tick_slot();
        self.tick_away();
        self.tick_marks();
        self.tick_agents(now);
        self.tick_follow(now);
        self.flush_follow_notices(now);
        self.tick_notifications(now);
        self.tick_watch(now);
        self.tick_tasks(now);
        self.tick_todos(now);
        self.tick_traffic(now);
        if let Some(at) = self.sync_at {
            if now >= at {
                self.sync_at = None;
                let online: Vec<String> = self
                    .store
                    .state
                    .active_phones()
                    .filter(|p| {
                        self.rt
                            .get(&p.phone_id)
                            .is_some_and(|rt| rt.online && rt.foreground && !rt.sync_deferred)
                    })
                    .map(|p| p.phone_id.clone())
                    .collect();
                for phone_id in online {
                    let live = self.is_live(&phone_id);
                    self.trace(format_args!(
                        "phone {} gets fresh snapshots after the broker link came back (live: {live})",
                        agents::short_id(&phone_id)
                    ));
                    for stream in ["inbox", "agents", "follow", "slot", "marks"] {
                        self.send_stream_snapshot(&phone_id, stream);
                    }
                }
            }
        }
        if self.dirty && now - self.last_flush_ms >= 30_000 {
            self.dirty = false;
            self.last_flush_ms = now;
            self.persist_traffic();
        }
        if now - self.last_prune_ms >= 3_600_000 {
            self.last_prune_ms = now;
            let result = self.store.expire_outcomes(now);
            self.report_mac_error(result);
            self.store.journal_prune(now);
            self.sweep_upload_files();
        }
    }

    /// Tells the live phones when the slot (is iOS the active channel?) changes.
    fn tick_slot(&mut self) {
        let slot = self.host.slot();
        let previous = self.last_slot.replace(slot.clone());
        if previous.is_none_or(|previous| previous == slot) {
            return;
        }
        self.revs.slot += 1;
        for phone_id in self.live_phones() {
            self.send(
                &phone_id,
                &wire::SlotState {
                    rev: self.revs.slot,
                    active: slot.active,
                    auto_activation: slot.auto_activation,
                },
            );
        }
    }

    /// Tells the live phones when the away picture (global switch, per-session settings, waiting
    /// escalations) changes, whoever changed it: the tray, the console, the CLI, IM or a phone.
    fn tick_away(&mut self) {
        let Some(view) = self.host.away() else {
            return;
        };
        let away_changed = self
            .last_away
            .replace(view.clone())
            .is_some_and(|old| old != view);
        if !away_changed {
            return;
        }
        self.revs.away += 1;
        let state = away_state(self.revs.away, view);
        for key in self.live_recipients() {
            self.send(&key, &state);
        }
    }

    fn on_away_set(&mut self, phone_id: &str, message_id: &str, set: wire::AwaySet) {
        let op = away_operation(&set);
        self.apply_away(phone_id, message_id, &op);
    }

    fn on_away_session_set(&mut self, phone_id: &str, message_id: &str, set: wire::AwaySessionSet) {
        let setting = match set.setting.as_str() {
            "follow" => SessionSetting::Follow,
            "away" => SessionSetting::Away,
            "mute" => SessionSetting::Mute,
            "normal" => SessionSetting::Normal,
            _ => {
                self.send_error(phone_id, message_id, "bad_request", None);
                return;
            }
        };
        let session_id = set.session_id.trim();
        if session_id.is_empty() || session_id.len() > 256 {
            self.send_error(phone_id, message_id, "bad_request", None);
            return;
        }
        let op = AwayOp::Session {
            session_key: crate::daemon::away::sid_key(session_id),
            setting,
            note: set.note,
        };
        self.apply_away(phone_id, message_id, &op);
    }

    /// Hands the operation to the daemon and tells every live phone what became of it at once,
    /// instead of at the next tick.
    fn apply_away(&mut self, phone_id: &str, message_id: &str, op: &AwayOp) {
        if !self.host.away_apply(op) {
            self.send_error(phone_id, message_id, "unsupported_type", None);
            return;
        }
        self.tick_away();
    }

    async fn shutdown(&mut self, events: &mut UnboundedReceiver<TransportEvent>) {
        self.publish_presence(false);
        if self.dirty {
            self.store.save_state();
        }
        if let Some(server) = self.server.take() {
            server.stop().await;
        }
        if self.cfg.mode.is_broker() {
            self.outbox.flush().await;
            self.transport.disconnect().await;
        }
        while let Ok(event) = events.try_recv() {
            match event {
                TransportEvent::Published {
                    bytes,
                    announce,
                    receipt,
                } => {
                    if let Some(id) = receipt {
                        self.mac_puback(&id);
                    }
                    self.count_traffic(false, bytes, announce)
                }
                TransportEvent::Message { payload, .. } => {
                    self.count_traffic(true, payload.len(), false)
                }
                TransportEvent::TrafficUncertain => self.uncertain_traffic(),
                _ => {}
            }
        }
        self.announce_traffic();
        self.persist_traffic();
        self.dirty = false;
        self.connected = false;
        self.refresh_status();
    }
}

/// Legacy start/end commands only affect away mode. An explicit muteAll value selects
/// a computer-wide mode, including the deliberate transition from pause to automatic replies.
fn away_operation(set: &wire::AwaySet) -> AwayOp {
    use crate::daemon::away::GlobalMode;
    match set.mute_all {
        None if set.on => AwayOp::Start {
            note: set.note.clone(),
        },
        None => AwayOp::End,
        Some(mute) => AwayOp::SetGlobal {
            mode: if mute {
                GlobalMode::Mute
            } else if set.on {
                GlobalMode::Away
            } else {
                GlobalMode::Off
            },
            note: set.note.clone(),
        },
    }
}

/// The wire form of the away picture.
fn away_state(rev: u64, view: AwayView) -> wire::AwayState {
    wire::AwayState {
        mute_all: Some(view.paused_since_ms.is_some()),
        paused_since_ms: view.paused_since_ms,
        rev,
        global: view.global,
        sessions: view.sessions,
        escalated_waiting: view.escalated_waiting,
    }
}

fn hex16() -> String {
    crypto::random_bytes::<8>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
