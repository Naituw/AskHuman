//! Test helpers for the gateway: a virtual-clock host, a recording push client and `TestPhone`,
//! a phone-side implementation of the protocol built on the same crypto as the Mac.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use super::requests::{AskSink, ConfirmSink};
use super::{
    FrameData, GatewayDeps, Host, InterjectResult, IosGateway, StagedFile, TaskChoices, TaskLaunch,
    TaskSkillsReply, TodoApplied, TodoChoices, TodoPick,
};
use crate::config::IosChannelConfig;
use crate::ios::crypto::{self, KeyPair, PairContext};
use crate::ios::envelope::{self, Format, Opened, Plain, Scope};
use crate::ios::push::{PushClient, PushOutcome};
use crate::ios::store::{JournalLookup, JournalResult, PhoneKeys, Store};
use crate::ios::transport::{
    BrokerTransport, LoopbackBroker, LoopbackTransport, TransportEvent, Will,
};
use crate::ios::views::AssetSource;
use crate::ios::webpush::UnifiedPushDelivery;
use crate::ios::wire::{
    self, t, AgentRef, AgentView, AskView, CanInterject, Caps, ConfirmChoiceView,
    ConfirmDetailView, ConfirmView, Msg, OptionView, PairCode, Presence, ProjectRef, QuestionView,
    RelayPush, RequestView, SlotInfo, KID_TICKET,
};
use crate::models::{AskRequest, ChannelResult, MessagePrompt, OptionItem, Question};

pub const BASE_MS: i64 = 1_800_000_000_000;
pub const USER: &str = "u1";

// ---------------------------------------------------------------- host and push

type SubmissionReceipts = HashMap<(String, String), (String, JournalResult)>;

/// Clock follows tokio's (pausable) time, so tests run instantly and deterministically. The
/// scripted fields stand in for the daemon's Agent registry, terminal and interject queue.
pub struct TestHost {
    pub batch_note_ack: bool,
    pub submission_receipts: Mutex<SubmissionReceipts>,
    pub recovery: Mutex<Option<Value>>,
    pub updating: std::sync::atomic::AtomicBool,
    pub pending_ios: Mutex<Vec<String>>,
    start: tokio::time::Instant,
    name: String,
    pub remote: Mutex<Vec<(String, String, Value)>>,
    pub mac_requests: Mutex<Vec<super::MacPairingRequest>>,
    pub traces: Mutex<Vec<String>>,
    pub slot: Mutex<SlotInfo>,
    pub agents: Mutex<Vec<AgentView>>,
    pub frames: Mutex<HashMap<String, FrameData>>,
    pub note_modes: Mutex<HashMap<String, crate::models::ReplyMode>>,
    /// The scripted answer from the daemon's note router and the requests it received.
    pub note_route: Mutex<Result<Option<crate::history::NoteReply>, String>>,
    pub note_route_delay_ms: AtomicU64,
    pub note_routes: Mutex<Vec<(String, ChannelResult, bool)>>,
    /// What `interject` answers; `None` means "queued, one pending".
    pub interject_result: Mutex<Option<InterjectResult>>,
    pub interject_delay_ms: AtomicU64,
    pub interject_ids: Mutex<Vec<String>>,
    /// `(phone, agent, text, file count)` of every interjection that reached the host.
    pub interjects: Mutex<Vec<(String, String, String, usize)>>,
    pub interject_pending: Mutex<(u64, String)>,
    /// Files of the latest interjection.
    pub staged: Mutex<Vec<StagedFile>>,
    pub cleared: Mutex<Vec<String>>,
    pub choices: Mutex<TaskChoices>,
    pub options_requests: Mutex<Vec<wire::TaskOptionsGet>>,
    pub todos: Mutex<TodoChoices>,
    pub task_skills_reply: Mutex<TaskSkillsReply>,
    pub task_skills_calls: Mutex<Vec<(String, String, bool)>>,
    /// The scripted todo screen: what `todo_projects` and `todo_list` answer, and what
    /// `todo_apply` does (`None` = succeeds with the scripted list of the project).
    pub todo_projects_reply: Mutex<wire::TodoProjects>,
    pub todo_lists: Mutex<HashMap<String, wire::TodoList>>,
    /// What `todo_detail` answers by todo id, and every id it was asked for.
    pub todo_details: Mutex<HashMap<String, wire::TodoDetail>>,
    pub todo_detail_calls: Mutex<Vec<String>>,
    pub todo_apply_result: Mutex<Option<TodoApplied>>,
    /// Every write that reached the host.
    pub todo_ops: Mutex<Vec<wire::TodoOp>>,
    /// What `todo_rev` answers; a test bumps it to simulate a write by someone else.
    pub todo_store_rev: AtomicU64,
    pub todo_refreshes: AtomicUsize,
    /// The pending todos `todo_picks` finds, by project key.
    pub todo_pick_store: Mutex<HashMap<String, Vec<TodoPick>>>,
    /// The repository `project_repo` names for a project key; a key not listed has none (sync off).
    pub project_repos: Mutex<HashMap<String, String>>,
    /// The scripted session history: the page `session_history` answers by agent key (the phone's own
    /// `req_id` is filled in), and every request that reached the host.
    pub session_pages: Mutex<HashMap<String, wire::SessionHistory>>,
    pub session_history_calls: Mutex<Vec<wire::SessionHistoryGet>>,
    /// The scripted history records `history_exchange` answers by id, and every request that reached the host.
    pub history_exchanges: Mutex<HashMap<String, wire::SessionExchange>>,
    pub history_exchange_calls: Mutex<Vec<wire::HistoryExchangeGet>>,
    /// The scripted pictures of the history `history_picture` finds by asset id, and every id it was asked for.
    pub history_pictures: Mutex<HashMap<String, AssetSource>>,
    pub history_picture_calls: Mutex<Vec<String>>,
    pub task_result: Mutex<Result<(), String>>,
    /// Virtual time `task_create` takes.
    pub task_delay_ms: AtomicU64,
    pub launches: Mutex<Vec<TaskLaunch>>,
    pub slot_taken: AtomicUsize,
    /// Virtual time of the Mac's last keyboard / mouse input; `None` = the idle time is unknown.
    pub last_input_ms: Mutex<Option<i64>>,
    /// What `alert_after_secs` answers; `0` pushes at once (the default keeps older tests simple).
    pub alert_after: AtomicU64,
    /// The Mac's away engine; `away_supported` false makes the host act like one without away mode.
    pub away_engine: crate::daemon::away::AwayEngine,
    pub away_supported: std::sync::atomic::AtomicBool,
    pub escalated_waiting: std::sync::atomic::AtomicU32,
    /// Every away operation a phone asked for.
    pub away_ops: Mutex<Vec<crate::daemon::away::AwayOp>>,
    /// Whether the host declares `Caps::binary`; false makes it act like a Mac that predates the binary format.
    pub binary_supported: std::sync::atomic::AtomicBool,
    /// Whether the host declares `Caps::asset_preview`; false makes it act like a Mac that predates previews.
    pub preview_supported: std::sync::atomic::AtomicBool,
    /// Whether the host declares `Caps::session_marks`; false makes it act like a Mac that predates marks.
    pub marks_supported: std::sync::atomic::AtomicBool,
    /// The marks table `session_marks` answers; a test changes it to simulate a person editing on this Mac.
    pub marks: Mutex<Vec<wire::MarkEntry>>,
    /// Whether the host fails to keep the copy of the marks another Mac sent (a disk that cannot be written).
    pub remote_marks_unkept: std::sync::atomic::AtomicBool,
    /// Whether `session_marks` can tell nothing now, as a host that is going away.
    pub marks_unavailable: std::sync::atomic::AtomicBool,
    /// Every `session.edit` that reached the host, and the refusal the next ones get (`None` = they succeed and the
    /// mark lands in `marks`).
    pub session_edits: Mutex<Vec<wire::SessionEdit>>,
    pub session_edit_refusal: Mutex<Option<String>>,
    /// Virtual time `session_edit` takes (a title waits for the Agent's terminal).
    pub session_edit_delay_ms: AtomicU64,
    /// Request IDs this test host still tracks for terminal outcome reconciliation per origin.
    pub remote_tracked: Mutex<HashMap<String, BTreeSet<String>>>,
    /// Request IDs locally dismissed on this test host (refused popup admission on upsert).
    pub remote_dismissed: Mutex<HashMap<String, BTreeSet<String>>>,
    /// What makes the previews (`Host::preview_maker`): counts, can be held back and scripted.
    pub previews: Arc<FakePreviews>,
}

/// A preview maker a test can count, hold back and script. Its previews are bytes that are not an image and
/// are not any slice of the original, so a test can tell which of the two reached the phone.
pub struct FakePreviews {
    /// How many times a preview was made.
    pub calls: AtomicUsize,
    /// How many of them run at the same time, at most.
    pub most_running: AtomicUsize,
    running: AtomicUsize,
    /// The original each call was given.
    pub seen: Mutex<Vec<Vec<u8>>>,
    /// While true `make` waits (on its blocking thread).
    pub held: AtomicBool,
    /// What the next calls come to: a preview of this many bytes, or a reason there is none.
    answer: Mutex<Result<usize, ah_preview::Skip>>,
}

impl FakePreviews {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            most_running: AtomicUsize::new(0),
            running: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
            held: AtomicBool::new(false),
            answer: Mutex::new(Ok(5_000)),
        })
    }

    /// The preview of `len` bytes that every call from now on returns.
    pub fn make_previews_of(&self, len: usize) {
        *self.answer.lock().unwrap() = Ok(len);
    }

    /// Every call from now on finds the picture not worth a preview, for `reason`.
    pub fn skip_with(&self, reason: ah_preview::Skip) {
        *self.answer.lock().unwrap() = Err(reason);
    }

    /// The bytes of a preview of `len` bytes.
    pub fn bytes_of(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 ^ 0x5a).collect()
    }

    /// Waits (in real time) until `n` calls have started.
    pub async fn started(&self, n: usize) {
        for _ in 0..2_000 {
            if self.calls.load(Ordering::SeqCst) >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("fewer than {n} previews were started");
    }
}

impl crate::ios::preview::PreviewMaker for FakePreviews {
    fn make(&self, original: &[u8]) -> Result<ah_preview::Preview, ah_preview::Skip> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().unwrap().push(original.to_vec());
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_running.fetch_max(now, Ordering::SeqCst);
        // A held call gives up after ten seconds, so a test that forgets to release it fails instead of hanging.
        for _ in 0..10_000 {
            if !self.held.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
        match *self.answer.lock().unwrap() {
            Ok(len) => Ok(ah_preview::Preview {
                avif: Self::bytes_of(len),
                width: 1,
                height: 1,
            }),
            Err(skip) => Err(skip),
        }
    }
}

impl TestHost {
    pub fn new() -> Arc<Self> {
        Self::at("Test Mac", tokio::time::Instant::now())
    }

    pub fn at(name: &str, start: tokio::time::Instant) -> Arc<Self> {
        Arc::new(Self {
            name: name.into(),
            batch_note_ack: true,
            submission_receipts: Mutex::default(),
            remote: Default::default(),
            mac_requests: Mutex::default(),
            traces: Mutex::default(),
            recovery: Mutex::new(None),
            updating: std::sync::atomic::AtomicBool::new(false),
            pending_ios: Mutex::new(Vec::new()),
            start,
            slot: Mutex::new(SlotInfo {
                active: true,
                auto_activation: true,
            }),
            agents: Mutex::new(Vec::new()),
            frames: Mutex::new(HashMap::new()),
            note_modes: Mutex::new(HashMap::new()),
            note_route: Mutex::new(Ok(None)),
            note_route_delay_ms: AtomicU64::new(0),
            note_routes: Mutex::new(Vec::new()),
            interject_result: Mutex::new(None),
            interject_delay_ms: AtomicU64::new(0),
            interject_ids: Mutex::new(Vec::new()),
            interjects: Mutex::new(Vec::new()),
            interject_pending: Mutex::new((0, String::new())),
            staged: Mutex::new(Vec::new()),
            cleared: Mutex::new(Vec::new()),
            choices: Mutex::new(sample_choices()),
            options_requests: Mutex::default(),
            todos: Mutex::new(TodoChoices::default()),
            task_skills_reply: Mutex::new(TaskSkillsReply::failed()),
            task_skills_calls: Mutex::new(Vec::new()),
            todo_projects_reply: Mutex::new(wire::TodoProjects::empty()),
            todo_lists: Mutex::new(HashMap::new()),
            todo_details: Mutex::new(HashMap::new()),
            todo_detail_calls: Mutex::new(Vec::new()),
            todo_apply_result: Mutex::new(None),
            todo_ops: Mutex::new(Vec::new()),
            todo_store_rev: AtomicU64::new(1),
            todo_refreshes: AtomicUsize::new(0),
            todo_pick_store: Mutex::new(HashMap::new()),
            project_repos: Mutex::new(HashMap::new()),
            session_pages: Mutex::new(HashMap::new()),
            session_history_calls: Mutex::new(Vec::new()),
            history_exchanges: Mutex::new(HashMap::new()),
            history_exchange_calls: Mutex::new(Vec::new()),
            history_pictures: Mutex::new(HashMap::new()),
            history_picture_calls: Mutex::new(Vec::new()),
            task_result: Mutex::new(Ok(())),
            task_delay_ms: AtomicU64::new(0),
            launches: Mutex::new(Vec::new()),
            slot_taken: AtomicUsize::new(0),
            last_input_ms: Mutex::new(None),
            alert_after: AtomicU64::new(0),
            away_engine: crate::daemon::away::AwayEngine::in_memory(),
            away_supported: std::sync::atomic::AtomicBool::new(true),
            escalated_waiting: std::sync::atomic::AtomicU32::new(0),
            away_ops: Mutex::new(Vec::new()),
            binary_supported: std::sync::atomic::AtomicBool::new(true),
            preview_supported: std::sync::atomic::AtomicBool::new(true),
            marks_supported: std::sync::atomic::AtomicBool::new(true),
            remote_marks_unkept: std::sync::atomic::AtomicBool::new(false),
            marks_unavailable: std::sync::atomic::AtomicBool::new(false),
            marks: Mutex::new(Vec::new()),
            session_edits: Mutex::new(Vec::new()),
            session_edit_refusal: Mutex::new(None),
            session_edit_delay_ms: AtomicU64::new(0),
            remote_tracked: Mutex::new(HashMap::new()),
            remote_dismissed: Mutex::new(HashMap::new()),
            previews: FakePreviews::new(),
        })
    }

    /// How long the Mac must be idle before a request the phone has not looked at is pushed.
    pub fn remote_event(&self, origin: &str, ty: &str, body: Value) {
        self.remote
            .lock()
            .unwrap()
            .push((origin.to_owned(), ty.to_owned(), body));
    }
    pub fn remote_values(&self, ty: &str) -> Vec<Value> {
        self.remote
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, t, _)| t == ty)
            .map(|(_, _, b)| b.clone())
            .collect()
    }
    pub fn set_alert_after(&self, secs: u64) {
        self.alert_after.store(secs, Ordering::SeqCst);
    }

    /// The user touches the keyboard right now.
    pub fn touch_input(&self) {
        *self.last_input_ms.lock().unwrap() = Some(self.now_ms());
    }

    /// The user last touched the keyboard `secs` seconds ago.
    pub fn idle_for(&self, secs: u64) {
        *self.last_input_ms.lock().unwrap() = Some(self.now_ms() - secs as i64 * 1000);
    }

    /// Replaces the Agent list.
    pub fn set_agents(&self, agents: Vec<AgentView>) {
        *self.agents.lock().unwrap() = agents;
    }

    /// Changes one Agent in place (state, tool, …).
    pub fn update_agent(&self, key: &str, change: impl FnOnce(&mut AgentView)) {
        let mut agents = self.agents.lock().unwrap();
        if let Some(agent) = agents.iter_mut().find(|a| a.key == key) {
            change(agent);
        }
    }

    /// A frame of a host that has the latest text (`null` while it is buffering its first paragraph),
    /// next to the legacy `text` of the same words.
    pub fn set_latest_frame(&self, key: &str, sig: &str, text: &str, latest: serde_json::Value) {
        self.frames.lock().unwrap().insert(
            key.to_string(),
            FrameData {
                frame: serde_json::json!({
                    "phase": "working",
                    "title": "Refactor",
                    "text": text,
                    "latestText": latest,
                    "steps": [],
                    "todos": [],
                }),
                sig: sig.to_string(),
                ended: false,
            },
        );
    }

    pub fn set_frame(&self, key: &str, sig: &str, text: &str, ended: bool) {
        self.frames.lock().unwrap().insert(
            key.to_string(),
            FrameData {
                frame: serde_json::json!({
                    "phase": if ended { "ended" } else { "working" },
                    "title": "Refactor",
                    "text": text,
                    "steps": [],
                    "todos": [],
                }),
                sig: sig.to_string(),
                ended,
            },
        );
    }
}

#[async_trait]
impl Host for TestHost {
    fn remote_held_ids(&self, origin: &str) -> Vec<String> {
        self.remote_tracked
            .lock()
            .unwrap()
            .get(origin)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default()
    }
    fn on_remote_upsert(
        &self,
        origin: &str,
        summary: &wire::RequestSummary,
        _from_snapshot: bool,
    ) -> bool {
        !self
            .remote_dismissed
            .lock()
            .unwrap()
            .get(origin)
            .is_some_and(|ids| ids.contains(&summary.id))
    }
    fn on_mac_pairing_request(&self, request: &super::MacPairingRequest) {
        self.mac_requests.lock().unwrap().push(request.clone());
    }
    fn on_remote_snapshot(&self, id: &str, s: &wire::InboxSnapshot) {
        self.remote_event(id, "snapshot", s.to_value());
    }
    fn on_remote_body_ready(&self, id: &str, v: &wire::RequestView) {
        self.remote_event(id, "body", serde_json::json!(v));
    }
    fn on_remote_resolved(&self, id: &str, v: &wire::ResolvedOutcome) {
        if let Some(tracked) = self.remote_tracked.lock().unwrap().get_mut(id) {
            tracked.remove(&v.id);
        }
        if let Some(dismissed) = self.remote_dismissed.lock().unwrap().get_mut(id) {
            dismissed.remove(&v.id);
        }
        self.remote_event(id, "outcome", serde_json::json!(v));
    }
    fn on_remote_connection(&self, id: &str, online: bool) {
        self.remote_event(id, "online", online.into());
    }
    fn on_remote_away(&self, id: &str, state: &wire::AwayState) {
        self.remote_event(id, wire::t::AWAY_STATE, state.to_value());
    }
    fn on_remote_marks(&self, id: &str, state: &wire::MarksState) -> bool {
        self.remote_event(id, wire::t::MARKS_STATE, state.to_value());
        !self.remote_marks_unkept.load(Ordering::SeqCst)
    }
    fn on_remote_session_edit(&self, id: &str, result: &wire::SessionEditResult) {
        self.remote_event(id, wire::t::SESSION_EDIT_RESULT, result.to_value());
    }
    async fn read_transcript_page(
        &self,
        get: super::mx::TranscriptGet,
    ) -> super::mx::TranscriptPage {
        super::mx::TranscriptPage {
            agent_key: get.agent_key,
            op_id: get.op_id,
            events: vec![serde_json::json!({"cursor":get.cursor})],
            next_cursor: Some("next".into()),
            error: None,
        }
    }
    fn on_remote_transcript(&self, id: &str, page: &super::mx::TranscriptPage) {
        self.remote_event(id, super::mx::TranscriptPage::TYPE, page.to_value());
    }
    fn on_remote_asset_link(&self, id: &str, link: &wire::AssetLink) {
        self.remote_event(id, t::ASSET_LINK, link.to_value());
    }
    fn on_remote_session_history(&self, id: &str, page: &wire::SessionHistory) {
        self.remote_event(id, t::HISTORY_SESSION, page.to_value());
    }
    fn on_remote_error(&self, id: &str, op: &str, reason: &str) {
        self.remote_event(id, "error", serde_json::json!({"op":op,"reason":reason}));
    }
    fn on_remote_asset_ready(
        &self,
        id: &str,
        asset: &str,
        requested: Option<&str>,
        actual: Option<&str>,
        bytes: &[u8],
    ) {
        let mut body =
            serde_json::json!({"id":asset,"sha256":crate::ios::crypto::sha256_hex(bytes)});
        if let Some(v) = requested {
            body["requested"] = v.into();
        }
        if let Some(v) = actual {
            body["actual"] = v.into();
        }
        self.remote_event(id, "asset", body);
    }
    fn on_remote_watch(&self, r: super::RemoteReply<'_>) {
        self.remote_event(r.origin, r.message_type, r.body.clone());
    }
    fn on_remote_task_result(&self, r: super::RemoteReply<'_>) {
        self.remote_event(r.origin, r.message_type, r.body.clone());
    }
    fn on_remote_interject(&self, r: super::RemoteReply<'_>) {
        self.remote_event(r.origin, r.message_type, r.body.clone());
    }
    fn on_remote_upload(&self, r: super::RemoteReply<'_>) {
        self.remote_event(r.origin, r.message_type, r.body.clone());
    }
    fn on_remote_todos(&self, r: super::RemoteReply<'_>) {
        self.remote_event(r.origin, r.message_type, r.body.clone());
    }
    fn on_remote_submit_ack(&self, r: super::RemoteReply<'_>) {
        self.remote_event(r.origin, r.message_type, r.body.clone());
    }
    fn capture_trace(&self, message: &str) {
        self.traces.lock().unwrap().push(message.into());
    }

    fn updating(&self) -> bool {
        self.updating.load(Ordering::SeqCst)
    }

    fn pending_ios_requests(&self) -> Result<Vec<String>, String> {
        Ok(self.pending_ios.lock().unwrap().clone())
    }

    fn load_recovery(&self) -> Result<Option<Value>, String> {
        Ok(self.recovery.lock().unwrap().clone())
    }

    fn save_recovery(&self, value: &Value) -> Result<(), String> {
        *self.recovery.lock().unwrap() = Some(value.clone());
        Ok(())
    }
    fn now_ms(&self) -> i64 {
        BASE_MS + self.start.elapsed().as_millis() as i64
    }

    fn mac_name(&self) -> String {
        self.name.clone()
    }

    fn submission_receipt(
        &self,
        id: &str,
        phone: &str,
        hash: &str,
    ) -> Result<JournalLookup, String> {
        let receipts = self.submission_receipts.lock().unwrap();
        Ok(match receipts.get(&(phone.into(), id.into())) {
            Some((stored, _)) if stored != hash => JournalLookup::Conflict,
            Some((_, result)) => JournalLookup::Replay(Some(result.clone())),
            None => JournalLookup::New,
        })
    }

    fn caps(&self) -> Caps {
        Caps {
            bg_mqtt_push: true,
            push_probe: true,
            unified_push: true,
            traffic_usage: true,
            traffic_sync: false,
            live_update: false,
            new_task: true,
            task_skills: true,
            interject: true,
            watch: true,
            todos: true,
            answer_todos: true,
            away: true,
            annotations: true,
            attachment_annotations: true,
            html_annotations: true,
            session_history: true,
            history_pictures: true,
            lean_agents: true,
            binary: self.binary_supported.load(Ordering::SeqCst),
            html_blocks: true,
            attachment_links: true,
            attachment_images: true,
            asset_preview: self.preview_supported.load(Ordering::SeqCst),
            notes: true,
            batch_note_ack: self.batch_note_ack,
            inline_assets: true,
            message_refs: true,
            agent_refs: true,
            session_marks: self.marks_supported.load(Ordering::SeqCst),
            local_transfer: true,
        }
    }

    fn note_reply_mode(&self, request_id: &str) -> Option<crate::models::ReplyMode> {
        self.note_modes.lock().unwrap().get(request_id).copied()
    }

    async fn route_note_reply(
        &self,
        request_id: &str,
        result: &ChannelResult,
        wake: bool,
    ) -> Result<Option<crate::history::NoteReply>, String> {
        self.note_routes
            .lock()
            .unwrap()
            .push((request_id.to_owned(), result.clone(), wake));
        let delay = self.note_route_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        self.note_route.lock().unwrap().clone()
    }

    fn preview_maker(&self) -> Arc<dyn crate::ios::preview::PreviewMaker> {
        self.previews.clone()
    }

    fn slot(&self) -> SlotInfo {
        self.slot.lock().unwrap().clone()
    }

    fn away(&self) -> Option<crate::ios::gateway::AwayView> {
        if !self.away_supported.load(Ordering::SeqCst) {
            return None;
        }
        let mut snapshot = self.away_engine.snapshot();
        snapshot.escalated_waiting = self.escalated_waiting.load(Ordering::SeqCst);
        Some(crate::ios::gateway::AwayView::from_snapshot(&snapshot))
    }

    fn session_marks(&self) -> Option<Arc<Vec<wire::MarkEntry>>> {
        if self.marks_unavailable.load(Ordering::SeqCst) {
            return None;
        }
        Some(Arc::new(self.marks.lock().unwrap().clone()))
    }

    async fn session_edit(&self, edit: &wire::SessionEdit) -> wire::SessionEditResult {
        self.session_edits.lock().unwrap().push(edit.clone());
        let delay = self.session_edit_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        if let Some(reason) = self.session_edit_refusal.lock().unwrap().clone() {
            return wire::SessionEditResult::refused(edit, reason);
        }
        let mut result = wire::SessionEditResult {
            client_msg_id: edit.client_msg_id.clone(),
            agent_key: edit.agent_key.clone(),
            op: edit.op,
            ok: true,
            error: None,
            mark: None,
            title: None,
        };
        match edit.op {
            wire::SessionEditOp::SetMark => {
                let mut table = self.marks.lock().unwrap();
                table.retain(|entry| entry.key != edit.agent_key);
                if let Some(mark) = &edit.mark {
                    table.push(wire::MarkEntry {
                        key: edit.agent_key.clone(),
                        glyph: mark.glyph.clone(),
                        color: mark.color.clone(),
                        label: mark.label.clone(),
                        updated_at_ms: self.now_ms() as u64,
                    });
                    table.sort_by(|a, b| a.key.cmp(&b.key));
                }
                result.mark = edit.mark.clone();
            }
            wire::SessionEditOp::SetTitle => {
                result.title = Some(wire::SessionTitleView {
                    title: edit.title.clone().unwrap_or_default().trim().to_string(),
                    layers: vec![wire::SessionTitleLayer {
                        id: "askhuman".into(),
                        state: "done".into(),
                        detail: "saved".into(),
                        level: None,
                    }],
                });
            }
        }
        result
    }

    fn away_apply(&self, op: &crate::daemon::away::AwayOp) -> bool {
        if !self.away_supported.load(Ordering::SeqCst) {
            return false;
        }
        self.away_ops.lock().unwrap().push(op.clone());
        self.away_engine.apply(op, self.now_ms() as u64);
        true
    }

    fn mac_idle_secs(&self) -> Option<u64> {
        let last = (*self.last_input_ms.lock().unwrap())?;
        Some((self.now_ms() - last).max(0) as u64 / 1000)
    }

    fn alert_after_secs(&self) -> u64 {
        self.alert_after.load(Ordering::SeqCst)
    }

    fn agents(&self) -> Vec<AgentView> {
        self.agents.lock().unwrap().clone()
    }

    fn watch_frame(&self, agent_key: &str) -> Option<FrameData> {
        self.frames.lock().unwrap().get(agent_key).cloned()
    }

    async fn interject(
        &self,
        phone_id: &str,
        client_msg_id: &str,
        agent_key: &str,
        text: &str,
        files: Vec<StagedFile>,
    ) -> InterjectResult {
        self.interject_ids
            .lock()
            .unwrap()
            .push(client_msg_id.to_string());
        self.interjects.lock().unwrap().push((
            phone_id.to_string(),
            agent_key.to_string(),
            text.to_string(),
            files.len(),
        ));
        *self.staged.lock().unwrap() = files;
        tokio::time::sleep(Duration::from_millis(
            self.interject_delay_ms.load(Ordering::SeqCst),
        ))
        .await;
        self.interject_result
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(InterjectResult {
                started_control: None,
                status: "queued",
                reason: None,
                pending: 1,
            })
    }

    fn interject_clear(&self, agent_key: &str) -> bool {
        self.cleared.lock().unwrap().push(agent_key.to_string());
        *self.interject_pending.lock().unwrap() = (0, String::new());
        true
    }

    fn interject_query(&self, agent_key: &str, editable: bool, take: bool) -> wire::InterjectState {
        let mut queue = self.interject_pending.lock().unwrap();
        let (count, text) = if editable && take {
            std::mem::take(&mut *queue)
        } else {
            queue.clone()
        };
        wire::InterjectState {
            client_msg_id: None,
            agent_key: agent_key.into(),
            pending: queue.0,
            text: Some(text),
            editable: Some(queue.0),
            recalled: (editable && take).then_some(count),
            revision: None,
        }
    }

    async fn task_choices(&self, request: wire::TaskOptionsGet) -> TaskChoices {
        self.options_requests.lock().unwrap().push(request);
        self.choices.lock().unwrap().clone()
    }

    async fn task_todos(&self, _workspace: &str) -> TodoChoices {
        self.todos.lock().unwrap().clone()
    }

    async fn task_skills(
        &self,
        workspace: &str,
        agent_kind: &str,
        force_reload: bool,
    ) -> TaskSkillsReply {
        self.task_skills_calls.lock().unwrap().push((
            workspace.to_string(),
            agent_kind.to_string(),
            force_reload,
        ));
        self.task_skills_reply.lock().unwrap().clone()
    }

    async fn task_create(&self, launch: TaskLaunch) -> Result<(), String> {
        let delay = self.task_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        self.launches.lock().unwrap().push(launch);
        self.task_result.lock().unwrap().clone()
    }

    async fn take_slot(&self) {
        self.slot_taken.fetch_add(1, Ordering::SeqCst);
        self.slot.lock().unwrap().active = true;
    }

    async fn todo_projects(&self) -> wire::TodoProjects {
        self.todo_projects_reply.lock().unwrap().clone()
    }

    async fn todo_list(&self, project_id: &str) -> wire::TodoList {
        self.todo_lists
            .lock()
            .unwrap()
            .get(project_id)
            .cloned()
            .unwrap_or_else(|| wire::TodoList::missing(project_id, self.todo_rev()))
    }

    async fn todo_detail(&self, todo_id: &str) -> wire::TodoDetail {
        self.todo_detail_calls
            .lock()
            .unwrap()
            .push(todo_id.to_string());
        self.todo_details
            .lock()
            .unwrap()
            .get(todo_id)
            .cloned()
            .unwrap_or_else(|| wire::TodoDetail::missing(todo_id, self.todo_rev()))
    }

    async fn todo_apply(&self, op: &wire::TodoOp) -> TodoApplied {
        self.todo_ops.lock().unwrap().push(op.clone());
        let list = self.todo_lists.lock().unwrap().get(&op.id).cloned();
        match self.todo_apply_result.lock().unwrap().clone() {
            Some(mut result) => {
                result.list = result.list.or(list);
                result
            }
            None => TodoApplied::ok(None, list),
        }
    }

    fn todo_rev(&self) -> u64 {
        self.todo_store_rev.load(Ordering::SeqCst)
    }

    fn todo_refresh(&self) {
        self.todo_refreshes.fetch_add(1, Ordering::SeqCst);
    }

    fn todo_picks(&self, project_key: &str, ids: &[String]) -> Vec<TodoPick> {
        let store = self.todo_pick_store.lock().unwrap();
        let known = store.get(project_key).map(Vec::as_slice).unwrap_or(&[]);
        ids.iter()
            .filter_map(|id| known.iter().find(|pick| &pick.id == id).cloned())
            .collect()
    }

    fn project_repo(&self, project_key: &str) -> Option<String> {
        self.project_repos.lock().unwrap().get(project_key).cloned()
    }

    async fn session_history(&self, get: &wire::SessionHistoryGet) -> wire::SessionHistory {
        self.session_history_calls.lock().unwrap().push(get.clone());
        let mut page = self
            .session_pages
            .lock()
            .unwrap()
            .get(&get.agent_key)
            .cloned()
            .unwrap_or_else(|| wire::SessionHistory::empty(&get.req_id, &get.agent_key));
        page.req_id = get.req_id.clone();
        page.agent_key = get.agent_key.clone();
        page
    }

    async fn history_exchange(&self, get: &wire::HistoryExchangeGet) -> wire::HistoryExchange {
        self.history_exchange_calls
            .lock()
            .unwrap()
            .push(get.clone());
        let mut answer = wire::HistoryExchange::empty(&get.req_id, &get.id);
        answer.item = self.history_exchanges.lock().unwrap().get(&get.id).cloned();
        answer
    }

    async fn history_picture(&self, asset_id: &str) -> Option<AssetSource> {
        self.history_picture_calls
            .lock()
            .unwrap()
            .push(asset_id.to_string());
        self.history_pictures.lock().unwrap().get(asset_id).cloned()
    }
}

/// An Agent session as the daemon would describe it.
pub fn sample_agent(key: &str, state: &str) -> AgentView {
    let (kind, session) = key.split_once(':').unwrap_or(("claude", key));
    AgentView {
        key: key.to_string(),
        kind: kind.to_string(),
        kind_label: "Claude Code".into(),
        session_id: session.to_string(),
        title: format!("Task {session}"),
        project: ProjectRef {
            key: "/tmp/proj".into(),
            name: "proj".into(),
            repo: None,
        },
        cwd: None,
        state: state.to_string(),
        quiescence: None,
        started_at: BASE_MS - 60_000,
        last_activity_at: BASE_MS,
        active_elapsed_secs: 30,
        turn_steps: 0,
        current_tool: None,
        waiting_request_id: None,
        waiting_preview: None,
        parent_session_id: None,
        spawned_by_collab: false,
        spawn_label: None,
        supervisor_session_id: None,
        waiting_supervisor: false,
        silent: false,
        placement_label: None,
        pending_interject: 0,
        editable_interject: Some(0),
        last_turn_failed: false,
        last_turn_result: None,
        can_interject: CanInterject {
            ok: state == "working",
            reason: (state != "working").then(|| "notWorking".to_string()),
        },
        followed: false,
    }
}

/// Workspaces and Agents a phone can pick from.
pub fn sample_choices() -> TaskChoices {
    TaskChoices {
        options: wire::TaskOptions {
            req_id: None,
            attachments_supported: Some(true),
            enabled: true,
            blocked: None,
            permission_mode: "ask".into(),
            workspaces: vec![wire::WorkspaceOption {
                id: "ws1".into(),
                label: "proj".into(),
                subtitle: "~/dev".into(),
                pinned: true,
                last_used_at: BASE_MS,
            }],
            agents: vec![wire::AgentOption {
                speed_control: None,
                max_control: None,
                mark_preset: None,
                kind: "claude".into(),
                label: "Claude Code".into(),
                ready: true,
                subtitle: "hooks".into(),
                permission_selectable: true,
                reason: None,
                models: None,
                default_model: None,
            }],
        },
        workspaces: HashMap::from([("ws1".to_string(), "/tmp/proj".to_string())]),
    }
}

#[derive(Default)]
pub struct FakePusher {
    pub sent: Mutex<Vec<RelayPush>>,
    pub sent_unified: Mutex<Vec<UnifiedPushDelivery>>,
    pub outcome: Mutex<Option<PushOutcome>>,
}

impl FakePusher {
    pub fn count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    pub fn last(&self) -> Option<RelayPush> {
        self.sent.lock().unwrap().last().cloned()
    }

    pub fn unified_count(&self) -> usize {
        self.sent_unified.lock().unwrap().len()
    }

    pub fn last_unified(&self) -> Option<UnifiedPushDelivery> {
        self.sent_unified.lock().unwrap().last().cloned()
    }
}

#[async_trait]
impl PushClient for FakePusher {
    async fn send(
        &self,
        _relay_url: &str,
        push: &RelayPush,
        _provider: Option<&str>,
    ) -> PushOutcome {
        self.sent.lock().unwrap().push(push.clone());
        self.outcome
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(PushOutcome::Accepted)
    }

    async fn send_unified_push(&self, delivery: &UnifiedPushDelivery) -> PushOutcome {
        self.sent_unified.lock().unwrap().push(delivery.clone());
        self.outcome
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(PushOutcome::Accepted)
    }
}

// ---------------------------------------------------------------- sinks

pub struct FakeAsk {
    pub unavailable: AtomicBool,
    pub recovery: Mutex<Option<Arc<crate::daemon::recovery::RequestContext>>>,
    pub results: Mutex<Vec<ChannelResult>>,
    pub note_replies: Mutex<Vec<Option<crate::history::NoteReply>>>,
    pub receipts: Mutex<Vec<crate::daemon::recovery::Receipt>>,
    pub win: AtomicBool,
    pub lost: Mutex<Vec<String>>,
    /// Channel that decided the request; like the real coordinator, unset until somebody did.
    pub decided: Mutex<Option<String>>,
    /// Directive updates in order: the directive for the answer, then `None` if it lost.
    pub directives: Mutex<Vec<Option<crate::daemon::away::Directive>>>,
}

impl FakeAsk {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            unavailable: AtomicBool::new(false),
            recovery: Mutex::new(None),
            results: Mutex::new(Vec::new()),
            note_replies: Mutex::new(Vec::new()),
            receipts: Mutex::new(Vec::new()),
            win: AtomicBool::new(true),
            lost: Mutex::new(Vec::new()),
            decided: Mutex::new(None),
            directives: Mutex::new(Vec::new()),
        })
    }
}

impl AskSink for FakeAsk {
    fn operation(&self) -> Result<Option<crate::daemon::recovery::Operation>, ()> {
        self.recovery
            .lock()
            .unwrap()
            .as_ref()
            .map(|context| context.operation().ok_or(()))
            .transpose()
    }

    fn try_submit_identified(
        &self,
        result: ChannelResult,
        receipt: &crate::daemon::recovery::Receipt,
        directive: Option<crate::daemon::away::Directive>,
        note_reply: Option<crate::history::NoteReply>,
    ) -> bool {
        let carries_directive =
            directive.is_some() && result.action == crate::models::ChannelAction::Send;
        if carries_directive {
            self.directives.lock().unwrap().push(directive);
        }
        let accepted = self.submit(result, receipt, note_reply);
        if !accepted && carries_directive {
            self.directives.lock().unwrap().push(None);
        }
        accepted
    }

    fn winner(&self) -> Option<String> {
        self.decided.lock().unwrap().clone()
    }

    fn surface_lost(&self, reason: &str) {
        self.lost.lock().unwrap().push(reason.to_string());
    }
}

impl FakeAsk {
    fn submit(
        &self,
        result: ChannelResult,
        receipt: &crate::daemon::recovery::Receipt,
        note_reply: Option<crate::history::NoteReply>,
    ) -> bool {
        if self.unavailable.load(Ordering::SeqCst) {
            return false;
        }
        self.results.lock().unwrap().push(result);
        let won = self.win.load(Ordering::SeqCst);
        *self.decided.lock().unwrap() = Some(if won { "ios" } else { "popup" }.into());
        if won {
            self.note_replies.lock().unwrap().push(note_reply);
            self.receipts.lock().unwrap().push(receipt.clone());
        }
        won
    }
}

pub struct FakeConfirm {
    pub decisions: Mutex<Vec<(usize, Option<String>)>>,
    pub result: Mutex<Result<bool, String>>,
    pub lost: Mutex<Vec<String>>,
    pub decided: Mutex<Option<String>>,
}

impl FakeConfirm {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            decisions: Mutex::new(Vec::new()),
            result: Mutex::new(Ok(true)),
            lost: Mutex::new(Vec::new()),
            decided: Mutex::new(None),
        })
    }
}

impl ConfirmSink for FakeConfirm {
    fn decide(&self, wire_index: usize, comment: Option<String>) -> Result<bool, String> {
        self.decisions.lock().unwrap().push((wire_index, comment));
        let result = self.result.lock().unwrap().clone();
        match &result {
            Ok(true) => *self.decided.lock().unwrap() = Some("ios".into()),
            Ok(false) => *self.decided.lock().unwrap() = Some("feishu".into()),
            Err(_) => {}
        }
        result
    }

    fn winner(&self) -> Option<String> {
        self.decided.lock().unwrap().clone()
    }

    fn surface_lost(&self, reason: &str) {
        self.lost.lock().unwrap().push(reason.to_string());
    }
}

// ---------------------------------------------------------------- sample requests

pub fn sample_ask(id: &str) -> (Arc<AskRequest>, RequestView) {
    let ask = AskRequest {
        recovery: None,
        id: id.to_string(),
        is_markdown: true,
        message: MessagePrompt {
            development: None,
            text: "Pick a deployment strategy".into(),
            files: Vec::new(),
        },
        questions: vec![
            Question::new(
                "Which environment?".into(),
                vec![
                    OptionItem::new("staging", false),
                    OptionItem::new("production", true),
                ],
            ),
            Question::new(
                "Anything else?".into(),
                vec![OptionItem::new("no", false), OptionItem::new("yes", false)],
            ),
        ],
        select_only: false,
        single: false,
        output_format: Default::default(),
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
    };
    let view = RequestView {
        popup_kind: None,
        note_alert: false,
        id: id.to_string(),
        kind: "ask".into(),
        sequence: None,
        created_at: BASE_MS,
        agent: AgentRef {
            kind: "codex".into(),
            label: "Codex".into(),
        },
        project: ProjectRef {
            key: "/tmp/proj".into(),
            name: "proj".into(),
            repo: None,
        },
        session_title: None,
        agent_key: None,
        session_info: None,
        source: "Codex".into(),
        content_hash: String::new(),
        truncated: false,
        escalated: false,
        ask: Some(AskView {
            quick_reply: None,
            is_markdown: true,
            message: wire::MessageView {
                text: ask.message.text.clone(),
                files: Vec::new(),
            },
            questions: ask
                .questions
                .iter()
                .map(|q| QuestionView {
                    text: q.message.clone(),
                    options: q
                        .predefined_options
                        .iter()
                        .map(|o| OptionView {
                            text: o.text.clone(),
                            recommended: o.recommended,
                            todo: false,
                        })
                        .collect(),
                })
                .collect(),
            select_only: false,
            single: false,
            whats_next: false,
            todo_queue: false,
            quick_replies: Vec::new(),
            r#async: false,
            reply_mode: None,
            away_report: false,
            annotatable: false,
        }),
        confirm: None,
        inline_assets: Vec::new(),
        refs: Vec::new(),
    };
    (Arc::new(ask), view)
}

pub fn sample_confirm(id: &str, expires_at: i64) -> RequestView {
    RequestView {
        popup_kind: None,
        note_alert: false,
        id: id.to_string(),
        kind: "confirm".into(),
        sequence: None,
        created_at: BASE_MS,
        agent: AgentRef {
            kind: "claude".into(),
            label: "Claude Code".into(),
        },
        project: ProjectRef {
            key: "/tmp/proj".into(),
            name: "proj".into(),
            repo: None,
        },
        session_title: None,
        agent_key: None,
        session_info: None,
        source: "Claude Code".into(),
        content_hash: String::new(),
        truncated: false,
        escalated: false,
        ask: None,
        confirm: Some(ConfirmView {
            title: "Permission request".into(),
            context: Vec::new(),
            detail: ConfirmDetailView {
                summary: "Run git status".into(),
                body_md: "```sh\ngit status\n```".into(),
            },
            choices: vec![
                ConfirmChoiceView {
                    wire_index: 0,
                    label: "Allow".into(),
                    description: String::new(),
                    role: "primary".into(),
                    recommended: false,
                },
                ConfirmChoiceView {
                    wire_index: 2,
                    label: "Deny".into(),
                    description: String::new(),
                    role: "destructive".into(),
                    recommended: false,
                },
            ],
            default_index: Some(0),
            input: None,
            dismiss_index: Some(2),
            submit_label: "Submit".into(),
            expires_at,
        }),
        inline_assets: Vec::new(),
        refs: Vec::new(),
    }
}

// ---------------------------------------------------------------- fixture

pub fn test_config() -> IosChannelConfig {
    IosChannelConfig {
        enabled: true,
        host: "broker.test".into(),
        port: 8883,
        ws_port: 8084,
        username: USER.into(),
        password: "pw".into(),
        relay_url: "https://relay.test".into(),
        mac_name: String::new(),
        mac_icon: String::new(),
        insecure_local: false,
        // The gateway reads the push timing from the host (`TestHost::set_alert_after`), not here.
        alert_after_secs: 0,
        ..Default::default()
    }
}

pub struct Fixture {
    pub broker: LoopbackBroker,
    /// The Mac's own broker connection (for simulating network loss and recovery).
    pub transport: Arc<LoopbackTransport>,
    pub gateway: IosGateway,
    pub host: Arc<TestHost>,
    pub pusher: Arc<FakePusher>,
    pub mac_id: String,
    pub dir: tempfile::TempDir,
}

impl Fixture {
    pub async fn new() -> Self {
        Self::build(
            tempfile::tempdir().unwrap(),
            LoopbackBroker::new(),
            TestHost::new(),
        )
        .await
    }

    pub async fn build(
        dir: tempfile::TempDir,
        broker: LoopbackBroker,
        host: Arc<TestHost>,
    ) -> Self {
        Self::build_with_network(dir, broker, host, true).await
    }

    pub async fn build_with_network(
        dir: tempfile::TempDir,
        broker: LoopbackBroker,
        host: Arc<TestHost>,
        online: bool,
    ) -> Self {
        let store = Store::open_with(dir.path().to_path_buf(), false);
        let mac_id = store.state.mac_id.clone();
        let will = Will {
            topic: wire::topic_presence(USER, &mac_id),
            payload: serde_json::to_vec(&Presence {
                u: None,
                o: 0,
                t: 0,
                r: "mac".into(),
                fg: 0,
                e: None,
            })
            .unwrap(),
            retain: true,
        };
        let id = format!("mac-{mac_id}");
        let prefix = format!("ah/{USER}/");
        let (transport, events) = if online {
            broker.connect(&id, Some(will), Some(&prefix))
        } else {
            broker.offline_endpoint(&id, Some(will), Some(&prefix))
        };
        let pusher = Arc::new(FakePusher::default());
        let gateway = IosGateway::start(GatewayDeps {
            host: host.clone(),
            cfg: test_config(),
            store,
            transport: transport.clone(),
            events,
            pusher: pusher.clone(),
        });
        let fixture = Self {
            broker,
            transport,
            gateway,
            host,
            pusher,
            mac_id,
            dir,
        };
        fixture.settle().await;
        fixture
    }

    /// Lets the actor process what is queued (virtual time keeps ticking while idle).
    pub async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    /// Stops the gateway and starts a new one on the same storage and broker.
    pub async fn restart(self) -> Self {
        self.gateway.shutdown().await;
        let Self {
            broker, host, dir, ..
        } = self;
        Self::build(dir, broker, host).await
    }

    pub async fn handoff(self) -> Self {
        self.gateway.suspend().await.unwrap();
        let Self {
            broker, host, dir, ..
        } = self;
        Self::build(dir, broker, host).await
    }

    pub async fn pair_phone(&self) -> TestPhone {
        let mut phone = TestPhone::connect(self).await;
        phone.pair(self).await;
        phone
    }

    /// Like [`Self::pair_phone`], but the phone never registered for push.
    pub async fn pair_phone_without_push(&self) -> TestPhone {
        let mut phone = TestPhone::connect(self).await;
        phone.push_handle = None;
        phone.pair(self).await;
        phone
    }

    /// A paired phone that is online, in the foreground and has said hello.
    pub async fn live_phone(&self) -> TestPhone {
        self.live_phone_with(|_| {}).await
    }

    /// Like [`Self::live_phone`], with `configure` run before the hello (what the hello declares).
    pub async fn live_phone_with(&self, configure: impl FnOnce(&mut TestPhone)) -> TestPhone {
        let mut phone = self.pair_phone().await;
        configure(&mut phone);
        phone.set_presence(true, true).await;
        phone.hello().await;
        phone
    }
}

// ---------------------------------------------------------------- phone

/// One message a [`TestPhone`] received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub ty: String,
    pub compressed: bool,
    /// It came in the binary envelope.
    pub binary: bool,
    /// It was a blob frame: the bytes came raw behind the header. The message in the phone's queue then has them
    /// as base64 in `data`, the way the JSON form of the same message has them.
    pub blob: bool,
    pub bytes: usize,
}

pub struct TestPhone {
    pub name: String,
    pub platform: Option<String>,
    pub phone_id: String,
    transport: Arc<LoopbackTransport>,
    events: UnboundedReceiver<TransportEvent>,
    mac_id: String,
    pub keys: Option<PhoneKeys>,
    pub sas: String,
    pub push_handle: Option<String>,
    /// Whether its `hello` says that it merges lean watch frames.
    pub lean_watch: bool,
    /// Whether its `hello` says that it shows a working Agent nobody watches without live activity.
    pub lean_agents: bool,
    /// Whether its `hello` says that it opens compressed envelopes.
    pub compression: bool,
    /// Whether its `hello` says that it opens the links to todos in a message and renders `refs`.
    pub message_refs: bool,
    /// Whether its `hello` says that it opens inline agent session links and renders `kind == "agent"` `refs`.
    pub agent_refs: bool,
    /// Whether its `hello` says that it draws marks on sessions (`marks.state`, `session.edit`).
    pub session_marks: bool,
    /// Whether its `hello` says that it takes full views inline in `inbox.snapshot`.
    pub inline_snapshot: bool,
    /// Whether its `hello` says that it opens binary envelopes and blob frames. Once the Mac's `hello.ack` declares
    /// the same, the phone sends in binary too (`upload.chunk` as a blob frame), like the app does.
    pub binary: bool,
    /// The Mac's `hello.ack` said it opens binary frames.
    mac_binary: bool,
    /// How many messages the phone sent as blob frames.
    pub blobs_sent: usize,
    /// What it sends on the pairing channel goes in the binary envelope, which the Mac must not take there (the
    /// pairing channel is JSON only).
    pub pair_in_binary: bool,
    /// Every message that came in on its topic, in order: what it was, whether the envelope was compressed and how
    /// many bytes it took on the wire.
    pub received: Vec<Received>,
    ticket_key: Option<[u8; 32]>,
    pair_topic: Option<String>,
    queue: VecDeque<Plain>,
    pair_queue: VecDeque<Plain>,
    /// The host's virtual clock, so that what the phone sends is stamped with the time the Mac
    /// sees (the Mac drops messages more than `CLOCK_SKEW_MS` off).
    clock_start: tokio::time::Instant,
}

impl TestPhone {
    pub async fn reconnect(&self) {
        self.transport.reconnect();
        self.transport
            .subscribe(&wire::topic_down(USER, &self.phone_id))
            .await
            .unwrap();
        self.set_presence(true, true).await;
    }

    pub async fn connect(fx: &Fixture) -> Self {
        let phone_id = crypto::new_id();
        let will = Will {
            topic: wire::topic_presence(USER, &phone_id),
            payload: serde_json::to_vec(&Presence {
                u: None,
                o: 0,
                t: 0,
                r: "phone".into(),
                fg: 0,
                e: None,
            })
            .unwrap(),
            retain: true,
        };
        let (transport, events) = fx.broker.connect(
            &format!("phone-{phone_id}"),
            Some(will),
            Some(&format!("ah/{USER}/")),
        );
        transport
            .subscribe(&wire::topic_down(USER, &phone_id))
            .await
            .unwrap();
        Self {
            phone_id,
            transport,
            events,
            mac_id: fx.mac_id.clone(),
            keys: None,
            sas: String::new(),
            push_handle: Some("handle-1".into()),
            name: "Test iPhone".into(),
            platform: None,
            lean_watch: false,
            lean_agents: false,
            compression: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
            inline_snapshot: false,
            binary: false,
            mac_binary: false,
            blobs_sent: 0,
            pair_in_binary: false,
            received: Vec::new(),
            ticket_key: None,
            pair_topic: None,
            queue: VecDeque::new(),
            pair_queue: VecDeque::new(),
            clock_start: fx.host.start,
        }
    }

    /// The phone's clock: the host's virtual time.
    fn now_ms(&self) -> i64 {
        BASE_MS + self.clock_start.elapsed().as_millis() as i64
    }

    pub async fn set_presence(&self, online: bool, foreground: bool) {
        let presence = Presence {
            u: None,
            o: online as u8,
            t: BASE_MS / 1000,
            r: "phone".into(),
            fg: foreground as u8,
            e: None,
        };
        self.transport
            .publish(
                &wire::topic_presence(USER, &self.phone_id),
                serde_json::to_vec(&presence).unwrap(),
                true,
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // ------------------------------------------------------------ pairing

    /// Sends `pair.request` from a pairing code and returns once the Mac showed the check code.
    pub async fn knock(&mut self, code: &str) {
        let code = PairCode::decode(code).expect("valid pair code");
        let ticket_secret: [u8; 32] = crypto::b64u_decode(&code.ts).unwrap().try_into().unwrap();
        let mac_public: [u8; 32] = crypto::b64u_decode(&code.ek).unwrap().try_into().unwrap();
        let key_pair = KeyPair::generate();
        let shared = key_pair.diffie_hellman(&mac_public).expect("contributory");
        let keys = crypto::derive_pair_keys(
            &shared,
            &PairContext {
                mac_id: &code.m,
                phone_id: &self.phone_id,
                ticket_id: &code.t,
                ticket_secret: &ticket_secret,
                mac_public: &mac_public,
                phone_public: &key_pair.public,
            },
        );
        self.sas = crypto::sas_code(&keys.sas);
        self.keys = Some(PhoneKeys::from_pair_keys(&keys));
        let k_t = crypto::ticket_key(&ticket_secret, &code.t);
        let topic = wire::topic_pair(USER, &code.t);
        self.ticket_key = Some(k_t);
        self.pair_topic = Some(topic.clone());
        self.transport.subscribe(&topic).await.unwrap();
        self.send_on_pair_topic(
            &k_t,
            &topic,
            &wire::PairRequest {
                platform: self.platform.clone(),
                phone_id: self.phone_id.clone(),
                name: self.name.clone(),
                ek: crypto::b64u(&key_pair.public),
                app_ver: "1.0".into(),
                proto: wire::PROTO,
            },
        )
        .await;
    }

    async fn send_on_pair_topic<M: Msg>(&self, k_t: &[u8; 32], topic: &str, body: &M) {
        let plain = Plain::new(M::TYPE, body.to_value(), BASE_MS);
        let format = if self.pair_in_binary {
            Format::Binary
        } else {
            Format::Json
        };
        let bytes = envelope::seal_plain_as(
            k_t,
            Scope::Topic(topic),
            &self.phone_id,
            KID_TICKET,
            &plain,
            false,
            format,
        );
        self.transport.publish(topic, bytes, false).await.unwrap();
    }

    /// Full pairing in which the user compares the check codes and allows.
    pub async fn pair(&mut self, fx: &Fixture) {
        let info = fx.gateway.pair_start().await.expect("pair start");
        self.knock(&info.code).await;
        let _ = self.recv_pair(t::PAIR_PENDING).await;
        let state = fx.gateway.state().await.unwrap();
        let view = state.pairing.expect("pairing in progress");
        assert_eq!(view.stage, "pending");
        assert_eq!(
            view.sas.as_deref(),
            Some(self.sas.as_str()),
            "check codes match"
        );
        fx.gateway
            .pair_decision(&info.ticket_id, true)
            .await
            .unwrap();
        self.finish_pairing().await;
        fx.settle().await;
    }

    /// After the Mac allowed: wait for `pair.accept` and confirm with `pair.done`.
    pub async fn finish_pairing(&mut self) {
        let _ = self.recv(t::PAIR_ACCEPT).await;
        let with_push = self.push_handle.is_some();
        self.send(&wire::PairDone {
            name: self.name.clone(),
            handle: self.push_handle.clone(),
            env: with_push.then(|| "dev".to_string()),
            expires_at: with_push.then_some(BASE_MS / 1000 + 86_400 * 100),
        })
        .await;
    }

    // ------------------------------------------------------------ messaging

    pub async fn send<M: Msg>(&mut self, body: &M) -> String {
        let plain = Plain::new(M::TYPE, body.to_value(), self.now_ms());
        let id = plain.i.clone();
        self.send_plain(plain).await;
        id
    }

    pub async fn send_plain(&mut self, plain: Plain) {
        let keys = self.keys.clone().expect("paired");
        let topic = wire::topic_up(USER, &self.mac_id);
        let bytes = self.seal_up(&keys, &topic, &plain);
        self.transport.publish(&topic, bytes, false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    /// The wire bytes of one message to the Mac, in the format the two agreed on: binary once both declared it (never
    /// for `hello`, which starts the handshake), and `upload.chunk` as a blob frame, as the app sends it.
    fn seal_up(&mut self, keys: &PhoneKeys, topic: &str, plain: &Plain) -> Vec<u8> {
        let scope = Scope::Topic(topic);
        if !(self.binary && self.mac_binary) || plain.t == t::HELLO {
            return envelope::seal_plain(&keys.p2m, scope, &self.phone_id, keys.kid, plain);
        }
        if plain.t == t::UPLOAD_CHUNK {
            let mut head = plain.clone();
            let raw = head
                .b
                .as_object_mut()
                .and_then(|body| body.remove("data"))
                .and_then(|data| crypto::b64u_decode(data.as_str()?));
            if let Some(raw) = raw {
                if let Some(frame) =
                    envelope::seal_blob(&keys.p2m, scope, &self.phone_id, keys.kid, &head, &raw)
                {
                    self.blobs_sent += 1;
                    return frame;
                }
            }
        }
        envelope::seal_plain_as(
            &keys.p2m,
            scope,
            &self.phone_id,
            keys.kid,
            plain,
            false,
            Format::Binary,
        )
    }

    /// Publishes raw bytes on the Mac's up topic (garbage, replays, foreign senders).
    pub async fn send_raw_up(&self, bytes: Vec<u8>) {
        let topic = wire::topic_up(USER, &self.mac_id);
        self.transport.publish(&topic, bytes, false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    fn absorb(&mut self, event: TransportEvent) {
        let TransportEvent::Message { topic, payload, .. } = event else {
            return;
        };
        if topic == wire::topic_down(USER, &self.phone_id) {
            // The phone's own topic takes both wire formats.
            let Ok(frame) = envelope::parse_frame(&payload) else {
                return;
            };
            if frame.sender != self.mac_id {
                return;
            }
            let Some(keys) = &self.keys else {
                return;
            };
            let Ok(opened) = envelope::open_message(&keys.m2p, Scope::Topic(&topic), &frame) else {
                return;
            };
            let (plain, blob) = match opened {
                Opened::Message(plain) => (plain, false),
                // Put the bytes back where the JSON form has them, so that a test reads a chunk the same way
                // whichever format it came in.
                Opened::Blob { mut head, bytes } => {
                    head.b["data"] = Value::from(crypto::b64u(&bytes));
                    (head, true)
                }
            };
            self.received.push(Received {
                ty: plain.t.clone(),
                compressed: frame.compressed,
                binary: frame.binary,
                blob,
                bytes: payload.len(),
            });
            self.queue.push_back(plain);
        } else if Some(&topic) == self.pair_topic.as_ref() {
            // The pairing channel is JSON only.
            let Ok(env) = envelope::parse(&payload) else {
                return;
            };
            if env.f != self.mac_id {
                return;
            }
            if let Some(k_t) = &self.ticket_key {
                if let Ok(plain) = envelope::open_plain(k_t, Scope::Topic(&topic), &env) {
                    self.pair_queue.push_back(plain);
                }
            }
        }
    }

    fn pump_ready(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.absorb(event);
        }
    }

    pub async fn recv(&mut self, ty: &str) -> Plain {
        self.recv_within(ty, Duration::from_secs(5))
            .await
            .unwrap_or_else(|| panic!("no `{ty}` message; queued: {:?}", self.queued_types()))
    }

    pub async fn recv_within(&mut self, ty: &str, within: Duration) -> Option<Plain> {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            self.pump_ready();
            if let Some(position) = self.queue.iter().position(|p| p.t == ty) {
                return self.queue.remove(position);
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match tokio::time::timeout(remaining, self.events.recv()).await {
                Ok(Some(event)) => self.absorb(event),
                _ => return None,
            }
        }
    }

    pub async fn recv_body<T: DeserializeOwned>(&mut self, ty: &str) -> T {
        let plain = self.recv(ty).await;
        serde_json::from_value(plain.b).expect("body decodes")
    }

    pub async fn recv_pair(&mut self, ty: &str) -> Plain {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            self.pump_ready();
            if let Some(position) = self.pair_queue.iter().position(|p| p.t == ty) {
                return self.pair_queue.remove(position).unwrap();
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "no `{ty}` on the pair topic");
            if let Ok(Some(event)) = tokio::time::timeout(remaining, self.events.recv()).await {
                self.absorb(event);
            }
        }
    }

    /// Whether a `ty` message shows up within `within`.
    pub async fn gets(&mut self, ty: &str, within: Duration) -> bool {
        self.recv_within(ty, within).await.is_some()
    }

    pub fn queued_types(&self) -> Vec<String> {
        self.queue.iter().map(|p| p.t.clone()).collect()
    }

    pub fn clear_queue(&mut self) {
        self.pump_ready();
        self.queue.clear();
    }

    /// Hello handshake; the four snapshots stay in the queue for the test to inspect.
    pub async fn hello(&mut self) -> wire::HelloAck {
        self.hello_with(|_| {}).await
    }

    pub async fn android_hello(&mut self, deferred: bool) -> wire::HelloAck {
        self.hello_with(|h| {
            h.platform = Some("android".into());
            h.bg_mqtt_push = true;
            h.defer_sync = deferred;
        })
        .await
    }

    pub async fn hello_with(&mut self, configure: impl FnOnce(&mut wire::Hello)) -> wire::HelloAck {
        let nonce = crypto::new_msg_id();
        // A handshake starts from "the Mac does not take binary", whatever the last one said.
        self.mac_binary = false;
        let mut hello = wire::Hello {
            platform: self.platform.clone(),
            bg_mqtt_push: false,
            defer_sync: false,
            displayed_request_ids: Vec::new(),
            displayed_overflow: false,
            foreground: None,
            device_kind: None,
            receive_paused: false,
            mac_request_deflate: false,
            mac_full_view: false,
            held_request_ids: Vec::new(),
            traffic_usage: false,
            traffic_sync: false,
            nonce: nonce.clone(),
            proto: wire::PROTO,
            app_ver: "1.0".into(),
            device_name: self.name.clone(),
            device_icon: None,
            lifecycle_results: true,
            lean_watch: self.lean_watch,
            lean_agents: self.lean_agents,
            compression: self.compression,
            binary: self.binary,
            inline_snapshot: self.inline_snapshot,
            inline_assets: true,
            message_refs: self.message_refs,
            agent_refs: self.agent_refs,
            session_marks: self.session_marks,
        };
        configure(&mut hello);
        self.send(&hello).await;
        let ack: wire::HelloAck = self.recv_body(t::HELLO_ACK).await;
        assert_eq!(ack.nonce, nonce);
        self.mac_binary = ack.caps.binary;
        ack
    }
}
