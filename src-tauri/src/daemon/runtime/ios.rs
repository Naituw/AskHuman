//! iOS channel glue: owns the gateway's lifecycle inside the daemon, adapts daemon state to the
//! gateway's `Host`, and serves the management operations of the settings window and the CLI
//! (docs/plans/ios-channel.md §4.3).

use serde_json::Value;
use std::sync::Weak;

use super::ios_agents::{self, ProjectCache};
use super::*;
use crate::config::IosChannelConfig;
use crate::ios::gateway::{
    AwayView, FrameData, GatewayDeps, Host, InterjectResult, IosGateway, StagedFile, TaskChoices,
    TaskLaunch, TaskSkillsReply, TodoApplied, TodoChoices, TodoPick,
};
use crate::ios::push::HttpPushClient;
use crate::ios::store::Store;
use crate::ios::transport::{ConnectParams, RumqttcTransport, Will};
use crate::ios::views::AssetSource;
use crate::ios::wire::{self, Caps, Presence, SlotInfo};

#[derive(Clone, PartialEq, Eq)]
enum Endpoint {
    Broker {
        host: String,
        port: u16,
        ws_port: u16,
        username: String,
        password: String,
        insecure_local: bool,
    },
    Direct {
        host: String,
        port: u16,
    },
}

#[derive(Clone, PartialEq, Eq)]
struct ConnKey {
    endpoint: Endpoint,
    relay_url: String,
    mac_name: String,
}

impl ConnKey {
    fn of(cfg: &IosChannelConfig) -> Self {
        Self {
            endpoint: if cfg.mode.is_direct() {
                Endpoint::Direct {
                    host: cfg.direct_host.trim().to_string(),
                    port: cfg.effective_direct_port(),
                }
            } else {
                Endpoint::Broker {
                    host: cfg.host.trim().to_string(),
                    port: cfg.port,
                    ws_port: cfg.ws_port,
                    username: cfg.username.trim().to_string(),
                    password: cfg.password.clone(),
                    insecure_local: cfg.insecure_local,
                }
            },
            // The address in effect, so switching between "public" and an address equal to the
            // built-in one does not reconnect the gateway.
            relay_url: cfg.effective_relay_url(),
            mac_name: cfg.mac_name.trim().to_string(),
        }
    }
}

#[test]
fn connection_key_tracks_only_the_selected_endpoint() {
    let mut cfg = IosChannelConfig::default();
    let broker = ConnKey::of(&cfg);
    cfg.direct_host = " mac.example ".into();
    cfg.direct_port = 48791;
    assert!(broker == ConnKey::of(&cfg));
    cfg.mode = crate::config::IosTransportMode::Direct;
    let direct = ConnKey::of(&cfg);
    assert!(broker != direct);
    cfg.direct_host = "mac.example".into();
    cfg.direct_port = 0;
    cfg.username = "user1".into();
    cfg.host = "broker.example".into();
    cfg.password = "test".into();
    assert!(direct == ConnKey::of(&cfg));
    cfg.direct_port = 1234;
    assert!(direct != ConnKey::of(&cfg));
    cfg.direct_port = 0;
    cfg.direct_host.clear();
    assert!(direct != ConnKey::of(&cfg));
    cfg.mode = crate::config::IosTransportMode::Broker;
    assert!(broker != ConnKey::of(&cfg));
}

/// A running gateway and the settings it was started with.
pub(super) struct IosSlot {
    pub(super) gateway: Arc<IosGateway>,
    key: ConnKey,
}

/// What the gateway asks the daemon about.
use super::ios_multiplex::RemoteBridge as Bridge;
use crate::ios::gateway::RemoteReply;

struct DaemonHost {
    state: Weak<ServerState>,
    computer_name: String,
    projects: ProjectCache,
}

#[async_trait::async_trait]
impl Host for DaemonHost {
    fn remote_held_ids(&self, origin: &str) -> Vec<String> {
        self.state
            .upgrade()
            .map(|s| s.remote.held_ids(&s.registry, origin))
            .unwrap_or_default()
    }
    fn on_remote_upsert(
        &self,
        origin: &str,
        summary: &wire::RequestSummary,
        from_snapshot: bool,
    ) -> bool {
        self.state
            .upgrade()
            .is_some_and(|s| Bridge::upsert(&s, origin, summary, from_snapshot))
    }
    fn on_remote_hello(&self, peer: &crate::ios::multiplex::store::MacPeer, ack: &wire::HelloAck) {
        if let Some(s) = self.state.upgrade() {
            let dropped = s.remote.hello(peer, ack);
            super::ios_multiplex::fail_interject_waiters(
                &s,
                &peer.host_id,
                dropped,
                "Origin reconnected",
            );
            Bridge::publish_hosts(&s);
        }
    }
    fn on_remote_info(&self, peer: &crate::ios::multiplex::store::MacPeer) {
        if let Some(s) = self.state.upgrade() {
            s.remote.update_peer(peer);
            Bridge::publish_hosts(&s);
        }
    }
    fn draft_binding(&self, id: &str) -> Option<crate::history::DraftKey> {
        self.state
            .upgrade()?
            .registry
            .ask(id)?
            .show
            .draft_key
            .clone()
    }
    fn on_remote_draft_binding(&self, host: &str, id: &str, mut binding: crate::history::DraftKey) {
        if let Some(e) = self
            .state
            .upgrade()
            .and_then(|s| s.registry.remote_by_origin(host, id))
        {
            binding.session_key = binding
                .session_key
                .map(|session| format!("remote/{host}/{session}"));
            e.mirror.lock().unwrap().draft_binding = Some(binding);
        }
    }
    fn on_remote_body_ready(&self, origin: &str, view: &wire::RequestView) {
        if let Some(state) = self.state.upgrade() {
            Bridge::body(&state, origin, view);
        }
    }
    fn on_remote_resolved(&self, origin: &str, outcome: &wire::ResolvedOutcome) {
        if let Some(state) = self.state.upgrade() {
            Bridge::resolved(&state, origin, outcome);
        }
    }
    fn on_remote_agents(&self, origin: &str, agents: &[wire::AgentView]) {
        if let Some(state) = self.state.upgrade() {
            state.remote.agents(origin, agents);
            broadcast_agents_state(&state);
        }
    }
    fn on_remote_watch(&self, reply: RemoteReply<'_>) {
        if let Some(state) = self.state.upgrade() {
            Bridge::reply(&state, reply);
        }
    }
    fn on_remote_transcript(
        &self,
        origin: &str,
        page: &crate::ios::multiplex::wire::TranscriptPage,
    ) {
        if let Some(state) = self.state.upgrade() {
            Bridge::transcript(&state, origin, page);
        }
    }
    fn on_remote_away(&self, origin: &str, snapshot: &wire::AwayState) {
        if let Some(state) = self.state.upgrade() {
            state.remote.away(origin, snapshot);
            Bridge::publish_hosts(&state);
        }
    }
    fn on_remote_marks(&self, origin: &str, marks: &wire::MarksState) -> bool {
        super::ios_marks::receive(origin, marks)
    }
    fn on_remote_session_edit(&self, origin: &str, result: &wire::SessionEditResult) {
        if let Some(state) = self.state.upgrade() {
            state.remote.session_edit_result(origin, result);
        }
    }
    fn on_remote_asset_ready(
        &self,
        origin: &str,
        id: &str,
        requested_variant: Option<&str>,
        variant: Option<&str>,
        bytes: &[u8],
    ) {
        if let Some(state) = self.state.upgrade() {
            Bridge::asset(&state, origin, id, requested_variant, variant, bytes);
        }
    }
    fn on_remote_connection(&self, origin: &str, online: bool) {
        if let Some(state) = self.state.upgrade() {
            let dropped = state.remote.connection(origin, online);
            if !online {
                super::ios_multiplex::fail_interject_waiters(
                    &state,
                    origin,
                    dropped,
                    "Origin disconnected",
                );
                Bridge::disconnect_asset_links(&state, Some(origin));
            }
            Bridge::publish_hosts(&state);
        }
    }
    fn on_remote_unpaired(&self, origin: &str) {
        if let Some(state) = self.state.upgrade() {
            Bridge::unpaired(&state, origin);
        }
    }
    fn on_remote_error(&self, origin: &str, op: &str, reason: &str) {
        if let Some(state) = self.state.upgrade() {
            super::ios_multiplex::error(&state, origin, op, reason);
        }
    }
    fn on_remote_submit_ack(&self, reply: RemoteReply<'_>) {
        if let Some(state) = self.state.upgrade() {
            Bridge::reply(&state, reply);
        }
    }
    fn on_remote_task_result(&self, reply: RemoteReply<'_>) {
        if let Some(state) = self.state.upgrade() {
            Bridge::reply(&state, reply);
        }
    }
    fn on_remote_todos(&self, reply: RemoteReply<'_>) {
        if let Some(state) = self.state.upgrade() {
            Bridge::reply(&state, reply);
        }
    }
    fn on_remote_asset_link(&self, id: &str, link: &wire::AssetLink) {
        if let Some(state) = self.state.upgrade() {
            Bridge::asset_link(&state, id, link);
        }
    }
    fn on_remote_session_history(&self, origin: &str, page: &wire::SessionHistory) {
        if let Some(state) = self.state.upgrade() {
            Bridge::session_history(&state, origin, page);
        }
    }
    fn on_remote_interject(&self, reply: RemoteReply<'_>) {
        if let Some(state) = self.state.upgrade() {
            Bridge::reply(&state, reply);
        }
    }
    fn on_remote_upload(&self, reply: RemoteReply<'_>) {
        if let Some(state) = self.state.upgrade() {
            Bridge::reply(&state, reply);
        }
    }
    fn on_mac_pairing_request(&self, request: &crate::ios::gateway::MacPairingRequest) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        match state
            .registry
            .pairing_approval(request, &state.config_snapshot().general.language)
        {
            Ok(Some(card)) => {
                tokio::spawn(async move {
                    super::ios_multiplex::pairing_card(&state, card).await;
                });
            }
            Ok(None) => {}
            Err(e) => log(&format!("pairing approval: {e}")),
        }
    }
    fn on_mac_pairing_ended(&self, ticket: &str, claim: &str) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        for e in state.registry.in_flight_confirm_entries() {
            if e.pairing
                .as_ref()
                .is_some_and(|p| p.ticket_id == ticket && p.claim_id == claim)
            {
                e.coordinator.cancel();
                e.cancel.notify_waiters();
                super::inbox::prune_inbox(&state);
                state.registry.remove_confirm(&e.request_id);
            }
        }
    }

    fn update_status(&self) -> Option<String> {
        let state = self.state.upgrade()?;
        if *state.exit_intent.lock().unwrap() == super::super::handoff::Intent::Stop {
            return None;
        }
        if let Some(runtime) = &state.recovery {
            if runtime.is_restoring() {
                return Some("recovering".into());
            }
            if runtime.suspending.load(Ordering::SeqCst) {
                return Some("updating".into());
            }
        }
        let pending = state.update.lock().unwrap().pending;
        pending.then(|| "pending".into())
    }
    fn pending_ios_requests(&self) -> Result<Vec<String>, String> {
        let Some(state) = self.state.upgrade() else {
            return Err("daemon unavailable".into());
        };
        state
            .recovery
            .as_ref()
            .map(|runtime| {
                runtime
                    .store
                    .awaiting_channel("ios")
                    .map_err(|error| error.to_string())
            })
            .unwrap_or(Ok(Vec::new()))
    }

    fn load_recovery(&self) -> Result<Option<Value>, String> {
        let Some(state) = self.state.upgrade() else {
            return Err("daemon unavailable".into());
        };
        state
            .recovery
            .as_ref()
            .map(|runtime| {
                runtime
                    .store
                    .metadata("ios/gateway")
                    .map_err(|error| error.to_string())
            })
            .unwrap_or(Ok(None))
    }

    fn save_recovery(&self, value: &Value) -> Result<(), String> {
        let Some(state) = self.state.upgrade() else {
            return Err("daemon unavailable".into());
        };
        state
            .recovery
            .as_ref()
            .map(|runtime| {
                runtime
                    .store
                    .set_metadata("ios/gateway", value)
                    .map_err(|error| error.to_string())
            })
            .unwrap_or(Ok(()))
    }
    fn updating(&self) -> bool {
        self.state.upgrade().is_none_or(|state| {
            state.recovery.as_ref().is_some_and(|runtime| {
                runtime.is_restoring() || runtime.suspending.load(Ordering::SeqCst)
            })
        })
    }

    fn submission_receipt(
        &self,
        id: &str,
        phone: &str,
        hash: &str,
    ) -> Result<crate::ios::store::JournalLookup, String> {
        let Some(state) = self.state.upgrade() else {
            return Err("daemon unavailable".into());
        };
        state
            .recovery
            .as_ref()
            .map(|runtime| {
                runtime
                    .store
                    .receipt(id, phone, hash)
                    .map_err(|error| error.to_string())
            })
            .unwrap_or(Ok(crate::ios::store::JournalLookup::New))
    }
    fn mac_name(&self) -> String {
        self.computer_name.clone()
    }

    fn caps(&self) -> Caps {
        desktop_caps()
    }

    fn note_reply_mode(&self, request_id: &str) -> Option<crate::models::ReplyMode> {
        let state = self.state.upgrade()?;
        let entry = state.registry.ask(request_id)?;
        Some(notes::reply_mode(&state, &entry))
    }

    async fn route_note_reply(
        &self,
        request_id: &str,
        result: &ChannelResult,
        wake: bool,
    ) -> Result<Option<crate::history::NoteReply>, String> {
        let Some((state, entry)) = self
            .state
            .upgrade()
            .and_then(|state| state.registry.ask(request_id).map(|entry| (state, entry)))
        else {
            return Err(notes::Reject::Unavailable.into_reason());
        };
        notes::route_reply(&state, &entry, result, wake)
            .await
            .map(notes::Route::into_reply)
            .map_err(notes::Reject::into_reason)
    }

    fn agents(&self) -> Vec<wire::AgentView> {
        match self.state.upgrade() {
            Some(state) => ios_agents::agent_views(&state, &self.projects),
            None => Vec::new(),
        }
    }

    fn watch_frame(&self, agent_key: &str) -> Option<FrameData> {
        ios_agents::watch_frame(&self.state.upgrade()?, agent_key)
    }

    async fn interject(
        &self,
        phone_id: &str,
        client_msg_id: &str,
        agent_key: &str,
        text: &str,
        files: Vec<StagedFile>,
    ) -> InterjectResult {
        match self.state.upgrade() {
            Some(state) => {
                ios_agents::interject(&state, phone_id, client_msg_id, agent_key, text, files).await
            }
            None => InterjectResult::rejected("unavailable"),
        }
    }

    async fn edit_remote_interject(
        &self,
        mode: crate::ios::gateway::QueueEdit,
        operation_id: &str,
        key: &str,
        text: &str,
        files: Vec<StagedFile>,
        expected_revision: Option<u64>,
    ) -> InterjectResult {
        let Some(state) = self.state.upgrade() else {
            return InterjectResult::rejected("unavailable");
        };
        ios_agents::edit_queue(
            &state,
            mode,
            key,
            text,
            files,
            operation_id,
            expected_revision,
        )
        .await
    }

    fn interject_clear(&self, agent_key: &str) -> bool {
        self.state
            .upgrade()
            .is_some_and(|state| ios_agents::interject_clear(&state, agent_key))
    }

    fn interject_query(&self, agent_key: &str, editable: bool, take: bool) -> wire::InterjectState {
        match self.state.upgrade() {
            Some(state) => ios_agents::interject_query(&state, agent_key, editable, take),
            None => wire::InterjectState {
                agent_key: agent_key.into(),
                ..Default::default()
            },
        }
    }

    fn interject_take_editable(
        &self,
        agent_key: &str,
        max_bytes: usize,
        commit: &mut dyn FnMut(&wire::InterjectState) -> Result<(), String>,
    ) -> Option<wire::InterjectState> {
        let state = self.state.upgrade()?;
        ios_agents::interject_take_editable(&state, agent_key, max_bytes, commit)
    }

    async fn task_choices(&self, request: wire::TaskOptionsGet) -> TaskChoices {
        match self.state.upgrade() {
            Some(state) => ios_tasks::choices_with(&state, request).await,
            None => TaskChoices::blocked("agentDefault", "unavailable"),
        }
    }

    async fn task_todos(&self, workspace: &str) -> TodoChoices {
        let workspace = workspace.to_string();
        tokio::task::spawn_blocking(move || ios_tasks::todos(&workspace))
            .await
            .unwrap_or_default()
    }

    async fn task_skills(
        &self,
        workspace: &str,
        agent_kind: &str,
        force_reload: bool,
    ) -> TaskSkillsReply {
        ios_tasks::skills(workspace, agent_kind, force_reload).await
    }

    async fn task_create(&self, launch: TaskLaunch) -> Result<(), String> {
        match self.state.upgrade() {
            Some(state) => ios_tasks::create(&state, launch).await,
            None => Err("unavailable".to_string()),
        }
    }

    async fn take_slot(&self) {
        if let Some(state) = self.state.upgrade() {
            let _ = set_active_channel(&state, "ios").await;
        }
    }

    async fn todo_projects(&self) -> wire::TodoProjects {
        match self.state.upgrade() {
            Some(state) => ios_todos::projects(&state).await,
            None => wire::TodoProjects::empty(),
        }
    }

    async fn todo_list(&self, project_id: &str) -> wire::TodoList {
        match self.state.upgrade() {
            Some(state) => ios_todos::list(&state, project_id).await,
            None => wire::TodoList::missing(project_id, 0),
        }
    }

    async fn todo_detail(&self, todo_id: &str) -> wire::TodoDetail {
        ios_todos::detail(todo_id).await
    }

    async fn todo_apply(&self, op: &wire::TodoOp) -> TodoApplied {
        match self.state.upgrade() {
            Some(state) => ios_todos::apply(&state, op).await,
            None => TodoApplied::refused("failed", "unavailable", None),
        }
    }

    fn todo_rev(&self) -> u64 {
        ios_todos::rev()
    }

    fn todo_refresh(&self) {
        ios_todos::refresh();
    }

    fn todo_picks(&self, project_key: &str, ids: &[String]) -> Vec<TodoPick> {
        // The local phase of a sync tick, like every other read of the project's todos.
        crate::todo_sync::service::before_read(project_key);
        let entries = crate::todos::list(project_key);
        let lang = crate::i18n::Lang::current();
        ids.iter()
            .filter_map(|id| entries.iter().find(|entry| &entry.id == id))
            .map(|entry| TodoPick {
                id: entry.id.clone(),
                assignment: crate::todo_refs::assignment(lang, &entry.text, &entry.id),
            })
            .collect()
    }

    fn project_repo(&self, project_key: &str) -> Option<String> {
        use crate::todo_sync::identity::{FsResolver, IdentityResolver};
        // Nothing is read while sync is off: no other Mac could use the answer.
        if project_key.is_empty() || !crate::todo_sync::service::is_enabled() {
            return None;
        }
        FsResolver.resolve(project_key, None, 0).p
    }

    async fn session_history(&self, get: &wire::SessionHistoryGet) -> wire::SessionHistory {
        ios_history::session_history(self.state.upgrade(), get).await
    }

    async fn history_exchange(&self, get: &wire::HistoryExchangeGet) -> wire::HistoryExchange {
        ios_history::history_exchange(self.state.upgrade(), get).await
    }

    async fn history_picture(&self, asset_id: &str) -> Option<AssetSource> {
        ios_history::history_picture(asset_id).await
    }

    fn slot(&self) -> SlotInfo {
        let Some(state) = self.state.upgrade() else {
            return slot_info(false);
        };
        let active = state.active_channel.lock().unwrap().as_deref() == Some("ios");
        slot_info(active)
    }

    fn mac_idle_secs(&self) -> Option<u64> {
        crate::idle::secs_since_last_input()
    }

    fn alert_after_secs(&self) -> u64 {
        let Some(state) = self.state.upgrade() else {
            return 0;
        };
        let (ios_secs, away) = {
            let config = state.config.lock().unwrap();
            (
                config.channels.ios.effective_alert_after_secs(),
                config.general.away.clone(),
            )
        };
        // While away, an escalated question reaches the phone sooner (special-replies D14).
        away.alert_after_secs(ios_secs, state.away.any_away())
    }

    fn away(&self) -> Option<AwayView> {
        let state = self.state.upgrade()?;
        Some(AwayView::from_snapshot(&super::away_ops::away_snapshot(
            &state,
        )))
    }

    async fn read_transcript_page(
        &self,
        get: crate::ios::multiplex::wire::TranscriptGet,
    ) -> crate::ios::multiplex::wire::TranscriptPage {
        super::ios_multiplex::transcript_page(self.state.upgrade().as_deref(), get).await
    }

    fn away_apply(&self, op: &crate::daemon::away::AwayOp) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        super::away_ops::apply_away_op(&state, op);
        true
    }

    fn session_marks(&self) -> Option<Arc<Vec<wire::MarkEntry>>> {
        // The daemon is going away when its state is gone: no table, rather than an empty one a device would take for
        // "no marks".
        self.state
            .upgrade()
            .map(|state| super::ios_marks::table(&state))
    }

    async fn session_edit(&self, edit: &wire::SessionEdit) -> wire::SessionEditResult {
        match self.state.upgrade() {
            Some(state) => super::ios_marks::edit(&state, edit).await,
            None => wire::SessionEditResult::refused(edit, "unavailable"),
        }
    }
}

pub(super) fn desktop_caps() -> Caps {
    Caps {
        bg_mqtt_push: true,
        push_probe: true,
        unified_push: true,
        traffic_usage: true,
        traffic_sync: false,
        live_update: true,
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
        binary: true,
        html_blocks: true,
        attachment_links: true,
        attachment_images: true,
        asset_preview: true,
        notes: true,
        batch_note_ack: true,
        inline_assets: true,
        message_refs: true,
        agent_refs: true,
        session_marks: true,
        local_transfer: true,
    }
}

/// What the phone is told about the slot. Questions reach iOS whichever channel is active
/// (`docs/specs/ios-alert-timing.md` D1), so the phone is always told that nothing needs taking
/// over (`auto_activation: false`: it shows "every question is sent to this phone" and no
/// take-over button); `active` only says which channel last answered.
fn slot_info(active: bool) -> SlotInfo {
    SlotInfo {
        active,
        auto_activation: false,
    }
}

/// Name this computer goes by in the Finder / Settings, for the phone's device list.
pub(super) fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    {
        for args in [
            &["--get", "ComputerName"][..],
            &["--get", "LocalHostName"][..],
        ] {
            if let Ok(out) = std::process::Command::new("scutil").args(args).output() {
                let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if out.status.success() && !name.is_empty() {
                    return name;
                }
            }
        }
    }
    for var in ["COMPUTERNAME", "HOSTNAME", "HOST"] {
        if let Ok(name) = std::env::var(var) {
            if !name.trim().is_empty() {
                return name.trim().to_string();
            }
        }
    }
    if let Ok(out) = std::process::Command::new("hostname").output() {
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !name.is_empty() {
            return name;
        }
    }
    "Device".to_string()
}

fn build_gateway(state: &Arc<ServerState>, cfg: &IosChannelConfig) -> Arc<IosGateway> {
    let store = Store::open(state.remote.store_dir.clone());
    use crate::ios::transport::{BrokerTransport, NullBrokerTransport};
    let (transport, events): (Arc<dyn BrokerTransport>, _) = if cfg.mode.is_direct() {
        (
            Arc::new(NullBrokerTransport),
            tokio::sync::mpsc::unbounded_channel().1,
        )
    } else {
        let mac_id = store.state.mac_id.clone();
        let user = cfg.username.trim().to_string();
        let will = Will {
            topic: wire::topic_presence(&user, &mac_id),
            payload: serde_json::to_vec(&Presence {
                u: None,
                o: 0,
                t: 0,
                r: "mac".into(),
                fg: 0,
                e: None,
            })
            .expect("presence serializes"),
            retain: true,
        };
        let client_suffix: String = crate::ios::crypto::random_bytes::<4>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let (transport, events) = RumqttcTransport::spawn(ConnectParams {
            host: cfg.host.trim().to_string(),
            tls_port: cfg.port,
            wss_port: cfg.ws_port,
            username: user,
            password: cfg.password.clone(),
            client_id: format!("mac-{mac_id}-{client_suffix}"),
            will,
            prefer: store.state.last_transport.clone(),
            insecure_local: cfg.insecure_local,
        });
        (transport, events)
    };
    let host = Arc::new(DaemonHost {
        state: Arc::downgrade(state),
        computer_name: computer_name(),
        projects: ProjectCache::default(),
    });
    Arc::new(IosGateway::start(GatewayDeps {
        host,
        cfg: cfg.clone(),
        store,
        transport,
        events,
        pusher: Arc::new(HttpPushClient::new()),
    }))
}

/// The running gateway, if any (no side effects). Never waits for a gateway that is being built.
pub(super) fn ios_gateway(state: &ServerState) -> Option<Arc<IosGateway>> {
    state.ios.current().map(|slot| slot.gateway.clone())
}

/// Whether a phone is paired and the channel is configured, i.e. an iOS surface is worth
/// attaching to a request.
pub(super) fn ios_can_deliver(state: &ServerState, config: &AppConfig) -> bool {
    crate::app::is_ios_active(config)
        && ios_gateway(state).is_some_and(|gateway| gateway.has_content_peer())
}

/// Idempotently brings the gateway in line with the current configuration: starts it when the
/// channel is enabled and complete, replaces it when the connection settings changed, stops it
/// when the channel was disabled. Requests held by a replaced gateway go to its successor.
pub(super) async fn ensure_ios_gateway(state: &Arc<ServerState>) -> Option<Arc<IosGateway>> {
    reconcile_ios_gateway(state, build_gateway).await
}

/// `ensure_ios_gateway` with the construction of a gateway injected, so tests can supply one that
/// talks to a loopback broker instead of a real one.
async fn reconcile_ios_gateway(
    state: &Arc<ServerState>,
    build: impl FnOnce(&Arc<ServerState>, &IosChannelConfig) -> Arc<IosGateway>,
) -> Option<Arc<IosGateway>> {
    // A gateway must not start once the daemon is on its way out: during a live-update handoff the
    // successor owns the broker session (the same MQTT client id would kick it off), and at
    // shutdown nothing is left to serve.
    let leaving = || handoff_suspending(state) || state.closing.load(Ordering::SeqCst);
    if leaving() {
        return None;
    }

    let (current, replaced, config) = {
        // One (re)build at a time, and never while anything that has to answer promptly can be
        // waiting for it: building opens the store and spawns the transport and a subprocess, and
        // readers of the slot (`ios_gateway`, Status, the handoff) do not take this gate.
        let attempt = state.ios.begin_connect().await;
        // Look again now that it is this call's turn. A handoff or shutdown that began while it
        // queued only waited for the connect that held the gate, so it has already been past the
        // slot and will not wait for this call: nothing may be built after it. (The routers
        // re-check the same way, see `ensure_dd_router`.)
        if leaving() {
            return None;
        }
        // Read after the gate. Whoever ran before this call has already applied the configuration
        // it saw, so the last caller always reconciles against the newest one.
        let config = state.config_snapshot();
        let wanted = crate::app::is_ios_active(&config).then(|| ConnKey::of(&config.channels.ios));
        if let Some(running) = attempt
            .current()
            .filter(|running| Some(&running.key) == wanted.as_ref())
        {
            running
                .gateway
                .update_mac_identity(&config.channels.ios.mac_name, &config.channels.ios.mac_icon);
            super::ios_multiplex::RemoteBridge::publish_hosts(state);
            return Some(running.gateway.clone());
        }
        let old = attempt.clear();
        let replaced = old.is_some();
        if let Some(old) = old {
            old.gateway.retire().await;
        }
        if leaving() {
            return None;
        }
        let current = match wanted {
            Some(key) => {
                let gateway = build(state, &config.channels.ios);
                let slot = Arc::new(IosSlot {
                    gateway: gateway.clone(),
                    key,
                });
                match attempt.install(&slot, leaving) {
                    Installed::Shared { replaced } => {
                        debug_assert!(
                            replaced.is_none(),
                            "the previous gateway retired under the connect gate"
                        );
                        Some(gateway)
                    }
                    // The daemon started leaving, or the slot was emptied for good, while this was
                    // being built: nobody will use it. The gate is still held, so a handoff waits
                    // for the gateway to be gone before the process is replaced.
                    Installed::Private | Installed::Suspended => {
                        gateway.retire().await;
                        None
                    }
                }
            }
            None => None,
        };
        (current, replaced, config)
    };
    match &current {
        Some(gw) => {
            log("iOS gateway started");
            if let Some(gs) = gw.state().await {
                state.remote.seed_peers(&gs.mac_peers);
                // The marks kept for a Mac that was unpaired while this daemon was not running are gone with it.
                let paired: Vec<String> = gs.mac_peers.iter().map(|p| p.host_id.clone()).collect();
                if let Err(error) = crate::agents::session_marks::retain_remote(&paired) {
                    log(&format!("session marks: cannot drop stale copies: {error}"));
                }
                super::ios_multiplex::RemoteBridge::publish_hosts(state);
            }
        }
        None if replaced => {
            log("iOS gateway stopped");
            Bridge::clear_hosts(state);
            super::ios_multiplex::RemoteBridge::publish_hosts(state);
        }
        None => {}
    }
    // iOS and Mac multiplex delivery do not depend on the active IM slot (`with_ios`): deliver any
    // eligible in-flight requests that arrived before this gateway instance became ready, as well
    // as requests handed back by a retired gateway on configuration change.
    if current.is_some() {
        backfill_inflight(state, "ios", &config).await;
    }
    current
}

/// Graceful end of the daemon: tell the phones this Mac is going offline.
pub(super) async fn stop_ios_gateway(state: &Arc<ServerState>) {
    // Never waits for a gateway that is still being built: that one finds the slot invalidated
    // when it is done and shuts itself down (see `ensure_ios_gateway`).
    if let Some(slot) = state.ios.invalidate() {
        slot.gateway.shutdown().await;
    }
}

/// Management operations (settings window and CLI).
pub(super) async fn handle_ios_op(
    state: &Arc<ServerState>,
    op: ipc::IosOp,
) -> Result<ipc::IosResult, String> {
    if op.mac_management()
        || matches!(
            &op,
            ipc::IosOp::PairStart
                | ipc::IosOp::PairDecision { .. }
                | ipc::IosOp::Revoke { .. }
                | ipc::IosOp::Rename { .. }
                | ipc::IosOp::SetPhoneIcon { .. }
        )
    {
        crate::development::routing::require_config_writes()?;
    }
    if let ipc::IosOp::State = op {
        return Ok(ipc::IosResult::State {
            state: match ios_gateway(state) {
                Some(gateway) => gateway.state().await.map(Box::new),
                None => None,
            },
        });
    }
    let gateway = ensure_ios_gateway(state).await.ok_or_else(|| {
        "the iOS channel is not enabled or its connection settings are incomplete".to_string()
    })?;
    match op {
        ipc::IosOp::MacInvite => {
            let invite = gateway.mac_invite_start().await?;
            Ok(ipc::IosResult::MacInvitation {
                code: invite.encode(),
                ticket_id: invite.t,
                expires_at_ms: invite.x * 1000,
            })
        }
        ipc::IosOp::MacJoin { code } => Ok(ipc::IosResult::MacJoinState {
            join: gateway.mac_join(&code).await?,
        }),
        ipc::IosOp::MacInviteCancel { ticket_id } => {
            gateway.mac_invite_cancel(&ticket_id).await?;
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::MacJoinCancel { ticket_id } => {
            gateway.mac_join_cancel(&ticket_id).await?;
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::MacDecision {
            ticket_id,
            claim_id,
            allow,
        } => {
            gateway.mac_decide(&ticket_id, &claim_id, allow).await?;
            if allow {
                let config = state.config_snapshot();
                backfill_inflight(state, "ios", &config).await;
            }
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::MacSetReceivePaused { host_id, paused } => {
            gateway.mac_set_receive_paused(&host_id, paused).await?;
            state.remote.set_paused(&host_id, paused);
            super::ios_multiplex::RemoteBridge::publish_hosts(state);
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::MacRename { host_id, alias } => {
            gateway.mac_rename(&host_id, &alias).await?;
            state.remote.set_name(&host_id, &alias);
            super::ios_multiplex::RemoteBridge::publish_hosts(state);
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::MacSetIcon { host_id, icon } => {
            gateway.mac_set_icon(&host_id, &icon).await?;
            if let Some(gs) = gateway.state().await {
                if let Some(peer) = gs.mac_peers.iter().find(|p| p.host_id == host_id) {
                    state.remote.update_peer(&peer.peer);
                }
            }
            super::ios_multiplex::RemoteBridge::publish_hosts(state);
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::MacRevoke { host_id } => {
            gateway.mac_revoke(&host_id).await?;
            Bridge::unpaired(state, &host_id);
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::State => unreachable!("handled above"),
        ipc::IosOp::PairStart => {
            let info = gateway.pair_start().await?;
            Ok(ipc::IosResult::Pairing {
                ticket_id: info.ticket_id,
                code: info.code,
                expires_at_ms: info.expires_at_ms,
            })
        }
        ipc::IosOp::PairCancel => {
            gateway.pair_cancel();
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::PairDecision { ticket_id, allow } => {
            gateway.pair_decision(&ticket_id, allow).await?;
            if allow {
                let config = state.config_snapshot();
                backfill_inflight(state, "ios", &config).await;
            }
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::Revoke { phone_id } => Ok(ipc::IosResult::Done {
            found: gateway.revoke(&phone_id).await,
        }),
        ipc::IosOp::Rename { phone_id, name } => {
            gateway.rename(&phone_id, &name);
            Ok(ipc::IosResult::Done { found: true })
        }
        ipc::IosOp::SetPhoneIcon { phone_id, icon } => {
            gateway.set_phone_icon(&phone_id, &icon);
            Ok(ipc::IosResult::Done { found: true })
        }
    }
}

/// Build a live local [`crate::agent_refs::ResolutionIndex`] from the daemon's `AgentRegistry`,
/// in-flight human requests (`waiting`), `session-titles.json`, and recent own `history.jsonl`.
pub(super) fn live_agent_ref_index(state: &ServerState) -> crate::agent_refs::ResolutionIndex {
    let records = state.agents.records_snapshot();
    let waiting: std::collections::HashSet<String> = state
        .registry
        .in_flight_human_agent_requests()
        .into_iter()
        .map(|(sid, _, _)| sid)
        .collect();
    let explicit = crate::agents::session_titles::entries_snapshot();
    let history = crate::history::own_session_summaries();
    crate::agent_refs::ResolutionIndex::from_local(&records, &waiting, &explicit, &history)
}

/// The surface to attach to a request. Only used for delivery candidates, which exist only while
/// the gateway runs, so this never has to (re)start it: that keeps the async call graph acyclic
/// (`ensure_ios_gateway` re-delivers in-flight requests through the attach functions).
///
/// `session` is the Agent session that asks, for the title the phone shows.
pub(super) fn ios_channel_for(
    state: &Arc<ServerState>,
    entry: &RequestEntry,
    session: Option<crate::channels::ios::SessionRef>,
) -> Option<Arc<dyn Channel>> {
    let gateway = ios_gateway(state)?;
    let weak = Arc::downgrade(state);
    let resolver = Arc::new(move |texts: &[&str]| {
        crate::ios::message_refs::resolve_with_agent_index(texts, || match weak.upgrade() {
            Some(live) => live_agent_ref_index(&live),
            None => crate::agent_refs::ResolutionIndex::load_local_from_disk(),
        })
    });
    Some(Arc::new(
        crate::channels::ios::IosChannel::new(gateway, &entry.request_id, entry.seq)
            .with_session(session)
            .with_stop_kind(entry.show.kind == crate::ipc::PopupRequestKind::Stop)
            .with_quiet_feedback(entry.quiet_feedback)
            .with_refs_resolver(resolver),
    ))
}

/// Where to find the title of the Agent session a request comes from; `None` when the caller is
/// no known Agent or did not say which session it is.
pub(super) fn ios_session_ref(
    state: &ServerState,
    kind: Option<AgentKind>,
    session_id: Option<&str>,
) -> Option<crate::channels::ios::SessionRef> {
    let kind = kind?;
    let session_id = session_id.map(str::trim).filter(|id| !id.is_empty())?;
    Some(crate::channels::ios::SessionRef {
        kind,
        session_id: session_id.to_string(),
        cached_title: state.agents.cached_session_title(kind, session_id),
        codex: state.config.lock().unwrap().codex_desktop.clone(),
    })
}

#[cfg(test)]
#[path = "ios_p3_tests.rs"]
mod p3_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ios::gateway::testkit::Fixture;

    #[test]
    fn desktop_caps_advertises_batch_note_ack() {
        assert!(desktop_caps().batch_note_ack);
    }

    #[tokio::test]
    async fn the_full_phone_view_keeps_the_registry_sequence_after_recovery() {
        use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};

        let fx = Fixture::new().await;
        let mut phone = fx.live_phone().await;
        let state = super::super::test_state(fx.dir.path());
        configure(&state, true, "test");
        reconcile_ios_gateway(&state, |_, _| Arc::new(fx.gateway.clone()))
            .await
            .unwrap();

        let task: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "Continue?"}, "questions": [], "isMarkdown": true,
            "project": "project", "source": "Codex", "lang": "en"
        }))
        .unwrap();
        let call = Call::new();
        let store = Arc::new(Store::open(&fx.dir.path().join("order.sqlite3")).unwrap());
        let saved = Request {
            id: call.id.clone(),
            task: Task::Ask(Box::new(task.clone())),
            show: None,
            created_at_ms: 300,
        };
        store.accept(&saved, &call, "task-hash").unwrap();
        let first = RequestRegistry::new();
        first.create(task.clone(), None);
        let context = |restoring| RequestContext::new(store.clone(), call.id.clone(), restoring);
        let (original, _) = first
            .create_recoverable(task.clone(), None, None, context(false), None)
            .unwrap();
        assert_eq!(original.seq, 1);
        let (restored, _) = state
            .registry
            .create_recoverable(task, None, None, context(true), None)
            .unwrap();
        let channel = ios_channel_for(&state, &restored, None).unwrap();
        channel.start(
            restored.request(),
            &im_conversation_origin(&restored, None),
            restored.coordinator.clone(),
        );
        let arrival: wire::RequestNew = phone.recv_body(wire::t::REQUEST_NEW).await;
        assert_eq!(arrival.request.sequence, Some(original.seq));
        phone
            .send(&wire::RequestGet {
                request_id: call.id,
            })
            .await;
        let full: wire::RequestFull = phone.recv_body(wire::t::REQUEST_FULL).await;
        assert_eq!(full.request, arrival.request);
    }

    #[tokio::test]
    async fn a_phone_note_reply_is_queued_and_committed_with_its_receipt() {
        use crate::daemon::recovery::{Call, Receipt, Request, RequestContext, Store, Task};
        use crate::history::NoteDelivery;
        use crate::ios::store::{JournalLookup, JournalResult};
        use crate::ios::wire::Msg;
        use crate::models::{ChannelAction, QuestionAnswer, ReplyMode};

        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let host = DaemonHost {
            state: Arc::downgrade(&state),
            computer_name: "Test Mac".into(),
            projects: ProjectCache::default(),
        };
        assert!(host.caps().notes);
        let store = Arc::new(Store::open(&dir.path().join("recovery.sqlite3")).unwrap());
        let call = Call::new();
        let task: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "The original note"},
            "questions": [{"message": "", "predefinedOptions": ["Received"]}],
            "isMarkdown": true, "source": "Pi", "lang": "en",
            "async": true, "selectOnly": true, "single": true, "recordHistory": false,
            "noteId": "note-01020304", "nativeRequestId": "note/original", "agentKind": "pi", "agentSessionId": "session"
        }))
        .unwrap();
        let saved = Request {
            id: call.id.clone(),
            task: Task::Ask(Box::new(task.clone())),
            show: None,
            created_at_ms: 1,
        };
        store.accept(&saved, &call, "task-hash").unwrap();
        let context = RequestContext::new(store.clone(), saved.id.clone(), false);
        let (entry, _) = state
            .registry
            .create_recoverable(task, None, None, context, None)
            .unwrap();
        assert_eq!(host.note_reply_mode(&saved.id), Some(ReplyMode::Off));
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![QuestionAnswer {
                user_input: Some("Follow-up".into()),
                ..Default::default()
            }],
            annotations: vec![crate::annotations::UserAnnotation {
                quote: "passage".into(),
                note: "why?".into(),
            }],
            ..ChannelResult::cancel("ios")
        };
        state.agents.apply_event(
            AgentKind::Pi,
            LifecycleEvent::SessionStart,
            "session",
            None,
            None,
            0,
        );
        state
            .agent_controls
            .poll(
                "session",
                &crate::agents::control::ControlSignal {
                    generation: uuid::Uuid::new_v4().to_string(),
                    pid: 42,
                    idle: true,
                    operation_id: None,
                    status: None,
                    turn_id: None,
                    rename: None,
                },
            )
            .unwrap();
        assert_eq!(host.note_reply_mode(&saved.id), Some(ReplyMode::Wake));
        assert_eq!(
            host.route_note_reply(&saved.id, &result, false).await,
            Err("needsWake".into()),
        );
        assert!(state.interject.snapshot("session").is_empty());

        state.agents.apply_event(
            AgentKind::Pi,
            LifecycleEvent::TurnStart,
            "session",
            None,
            None,
            0,
        );
        assert_eq!(host.note_reply_mode(&saved.id), Some(ReplyMode::Interject));
        // Confirming a wake on an older view must not start another turn once the Agent is working.
        let reply = host
            .route_note_reply(&saved.id, &result, true)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply.delivery, NoteDelivery::Interject);
        let snapshot = state.interject.snapshot("session");
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].1.note_id.as_deref(), Some("note-01020304"));
        assert_eq!(snapshot[0].1.in_reply_to, None);
        assert!(crate::prompts::interjection_entry_body(&snapshot[0].1)
            .starts_with("<note_reply note_id=\"note-01020304\">\nFollow-up\n\n"));
        assert_eq!(snapshot[0].1.message, "Follow-up");
        assert_eq!(snapshot[0].1.annotations, result.annotations);

        let ack = wire::AnswerAck {
            client_msg_id: "phone-answer".into(),
            request_id: saved.id.clone(),
            status: "accepted".into(),
            reason: None,
        };
        let receipt = Receipt {
            winner_device: None,
            phone_id: "phone".into(),
            client_msg_id: ack.client_msg_id.clone(),
            hash: "answer-hash".into(),
            result: JournalResult {
                msg_type: wire::t::ANSWER_ACK.into(),
                body: ack.to_value(),
            },
            at_ms: 1,
        };
        assert!(entry.coordinator.try_submit_identified(
            result,
            &receipt,
            None,
            Some(reply.clone())
        ));
        let stored = store.request(&saved.id).unwrap().unwrap().decision.unwrap();
        let answer: ChannelResult = serde_json::from_value(stored["answer"].clone()).unwrap();
        assert!(answer.answers.is_empty() && answer.annotations.is_empty());
        assert_eq!(stored["note_reply"], serde_json::to_value(reply).unwrap());
        let JournalLookup::Replay(Some(replayed)) = store
            .receipt(&ack.client_msg_id, "phone", "answer-hash")
            .unwrap()
        else {
            panic!("the decision must retain the phone receipt");
        };
        assert_eq!(replayed.body, ack.to_value());
    }

    /// Settings the channel counts as complete; two hosts give two different connections.
    fn configure(state: &ServerState, enabled: bool, host: &str) {
        let mut config = state.config.lock().unwrap();
        let ios = &mut config.channels.ios;
        ios.enabled = enabled;
        ios.host = host.into();
        ios.username = "u1".into();
        ios.password = "pw".into();
    }

    /// A gateway on a loopback broker, plus what has to stay alive for it to keep running.
    async fn loopback_gateway() -> (Arc<IosGateway>, Box<dyn std::any::Any>) {
        let Fixture {
            gateway,
            broker,
            transport,
            host,
            pusher,
            dir,
            ..
        } = Fixture::new().await;
        (
            Arc::new(gateway),
            Box::new((broker, transport, host, pusher, dir)),
        )
    }

    /// A retired gateway's actor is gone, so it takes no more commands. (On a live gateway this
    /// would stop it, which is also an answer: the assertions below expect it to be gone.)
    async fn is_retired(gateway: &IosGateway) -> bool {
        gateway.suspend().await.is_err()
    }

    #[tokio::test(start_paused = true)]
    async fn replacement_opens_trust_after_a_queued_revocation_commits() {
        use crate::ios::{
            gateway::{
                testkit::{test_config, TestHost},
                GatewayDeps,
            },
            store::Store,
        };
        let host = Fixture::new().await;
        let remote = Fixture::build(
            tempfile::tempdir().unwrap(),
            host.broker.clone(),
            TestHost::new(),
        )
        .await;
        let code = host.gateway.mac_invite_start().await.unwrap();
        let join = remote.gateway.mac_join(&code.encode()).await.unwrap();
        host.settle().await;
        host.gateway
            .mac_decide(&code.t, &join.claim_id, true)
            .await
            .unwrap();
        host.settle().await;
        let path = host.dir.path();
        assert!(Store::open_with(path.into(), false)
            .mesh
            .peers
            .contains_key(&remote.mac_id));
        let state = super::super::test_state(path);
        configure(&state, true, "broker-a");
        reconcile_ios_gateway(&state, |_, _| Arc::new(host.gateway.clone()))
            .await
            .unwrap();
        configure(&state, true, "broker-b");
        let replace = reconcile_ios_gateway(&state, |_, _| {
            let store = Store::open_with(path.into(), false);
            assert!(
                store.mesh.peers.is_empty(),
                "successor opened a stale snapshot"
            );
            let (transport, events) =
                host.broker
                    .connect(&format!("mac-{}", host.mac_id), None, None);
            Arc::new(IosGateway::start(GatewayDeps {
                store,
                cfg: test_config(),
                host: host.host.clone(),
                pusher: host.pusher.clone(),
                transport,
                events,
            }))
        });
        let (revoked, successor) =
            tokio::join!(biased; host.gateway.mac_revoke(&remote.mac_id), replace);
        revoked.unwrap();
        let successor = successor.unwrap();
        successor.mac_invite_start().await.unwrap();
        assert!(Store::open_with(path.into(), false).mesh.peers.is_empty());
        assert!(successor.state().await.unwrap().mac_peers.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn state_reads_the_current_gateway_without_waiting_for_construction() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        configure(&state, true, "broker-a");
        let building = state.ios.begin_connect().await;
        assert!(matches!(
            tokio::time::timeout(
                std::time::Duration::from_millis(50),
                handle_ios_op(&state, ipc::IosOp::State)
            )
            .await,
            Ok(Ok(ipc::IosResult::State { state: None }))
        ));
        drop(building);

        let (gateway, _keep) = loopback_gateway().await;
        reconcile_ios_gateway(&state, |_, _| gateway.clone()).await;
        configure(&state, false, "broker-a");
        assert!(matches!(
            handle_ios_op(&state, ipc::IosOp::State).await,
            Ok(ipc::IosResult::State { state: Some(_) })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn the_gateway_follows_the_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let (first, _keep_first) = loopback_gateway().await;
        let (second, _keep_second) = loopback_gateway().await;

        // Nothing is built for a channel that is not complete.
        configure(&state, false, "broker-a");
        assert!(
            reconcile_ios_gateway(&state, |_, _| panic!("a disabled channel builds nothing"))
                .await
                .is_none()
        );

        // Complete: started, and kept as long as the connection settings stay the same.
        configure(&state, true, "broker-a");
        let started = reconcile_ios_gateway(&state, |_, _| first.clone())
            .await
            .expect("started");
        assert!(Arc::ptr_eq(&started, &first));
        let kept = reconcile_ios_gateway(&state, |_, _| panic!("unchanged settings build nothing"))
            .await
            .expect("kept");
        assert!(Arc::ptr_eq(&kept, &first));

        // Other connection settings: a new gateway takes over and the old one is shut down.
        configure(&state, true, "broker-b");
        let replaced = reconcile_ios_gateway(&state, |_, _| second.clone())
            .await
            .expect("replaced");
        assert!(Arc::ptr_eq(&replaced, &second));
        assert!(Arc::ptr_eq(&ios_gateway(&state).unwrap(), &second));
        assert!(
            is_retired(&first).await,
            "the replaced gateway is shut down"
        );

        // Switched off: stopped.
        configure(&state, false, "broker-b");
        assert!(
            reconcile_ios_gateway(&state, |_, _| panic!("a disabled channel builds nothing"))
                .await
                .is_none()
        );
        assert!(ios_gateway(&state).is_none());
        assert!(
            is_retired(&second).await,
            "the disabled gateway is shut down"
        );
    }

    /// A handoff or a shutdown that begins while a gateway is still being built must not leave
    /// that gateway running: nothing would ever use it, and it would hold the broker session the
    /// successor daemon needs.
    #[tokio::test(start_paused = true)]
    async fn a_gateway_built_while_the_daemon_is_leaving_is_shut_down_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        configure(&state, true, "broker-a");
        let (built, _keep) = loopback_gateway().await;

        let outcome = reconcile_ios_gateway(&state, |state, _| {
            state.closing.store(true, Ordering::SeqCst);
            built.clone()
        })
        .await;

        assert!(outcome.is_none());
        assert!(ios_gateway(&state).is_none());
        assert!(is_retired(&built).await);

        // Once leaving, nothing is built at all.
        assert!(
            reconcile_ios_gateway(&state, |_, _| panic!("a leaving daemon builds nothing"))
                .await
                .is_none()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_gateway_built_while_the_slot_is_emptied_for_good_is_shut_down_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        configure(&state, true, "broker-a");
        let (built, _keep) = loopback_gateway().await;

        // The same invalidation `stop_ios_gateway` and live-update preparation perform.
        let outcome = reconcile_ios_gateway(&state, |state, _| {
            assert!(state.ios.invalidate().is_none());
            built.clone()
        })
        .await;

        assert!(outcome.is_none());
        assert!(ios_gateway(&state).is_none());
        assert!(is_retired(&built).await);
    }

    /// A caller that found the daemon staying and then queued behind a connect has to look again
    /// when its turn comes: a handoff that began meanwhile only waits for the connect that holds
    /// the gate, so it has already gone past the slot and does not wait for callers still queued.
    #[tokio::test(start_paused = true)]
    async fn a_reconcile_queued_behind_the_gate_builds_nothing_once_the_daemon_is_leaving() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        configure(&state, true, "broker-a");

        let in_progress = state.ios.begin_connect().await;
        let mut queued = Box::pin(reconcile_ios_gateway(&state, |_, _| {
            panic!("a leaving daemon builds nothing")
        }));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut queued)
                .await
                .is_err(),
            "the reconcile waits for the gate"
        );

        // The daemon starts leaving while the reconcile is queued; then its turn comes.
        state.closing.store(true, Ordering::SeqCst);
        drop(in_progress);

        assert!(queued.await.is_none());
        assert!(ios_gateway(&state).is_none());
    }

    #[test]
    fn the_phone_is_never_asked_to_take_over() {
        // Whatever channel answered last, iOS gets every question: no take-over to offer.
        assert_eq!(
            slot_info(true),
            SlotInfo {
                active: true,
                auto_activation: false
            }
        );
        assert_eq!(
            slot_info(false),
            SlotInfo {
                active: false,
                auto_activation: false
            }
        );
    }

    #[tokio::test]
    async fn a_request_without_other_surfaces_waits_only_for_gateway_construction() {
        use crate::onboarding::probe::{native_id, ProbeTarget, IOS};
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone().await;
        let state = super::super::test_state(fx.dir.path());
        configure(&state, true, "broker-a");
        let task: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "Continue?"}, "questions": [], "isMarkdown": false,
            "source": "AskHuman", "lang": "en",
            "nativeRequestId": native_id(ProbeTarget::Channel(IOS), "startup")
        }))
        .unwrap();
        let (entry, mut outcome) = state.registry.create(task.clone(), None);
        let mut writer: Writer = Box::new(tokio::io::sink());
        let building = state.ios.begin_connect().await;
        {
            let mut dispatch = std::pin::pin!(dispatch_entry_to_human(
                &state,
                &entry,
                &mut writer,
                false,
                None,
                false,
                false
            ));
            assert!(futures_util::poll!(&mut dispatch).is_pending());
            let slot = Arc::new(IosSlot {
                gateway: Arc::new(fx.gateway.clone()),
                key: ConnKey::of(&state.config_snapshot().channels.ios),
            });
            assert!(matches!(
                building.install(&slot, || false),
                Installed::Shared { .. }
            ));
            drop(building);
            dispatch.await;
        }
        assert!(outcome.try_recv().is_err());
        let arrival: wire::RequestNew = phone.recv_body(wire::t::REQUEST_NEW).await;
        assert_eq!(arrival.request.id, entry.request_id);

        // Request preparation runs on Tauri's runtime. Only fast-forward the stalled construction.
        tokio::time::pause();
        state.ios.invalidate();
        let _stalled = state.ios.begin_connect().await;
        let (entry, mut outcome) = state.registry.create(task, None);
        dispatch_entry_to_human(&state, &entry, &mut writer, false, None, false, false).await;
        assert_eq!(
            outcome.recv().await.unwrap().exit_code,
            crate::app::EXIT_NO_CHANNEL
        );
    }

    #[tokio::test]
    async fn initial_gateway_startup_backfills_inflight_requests_while_popup_is_active() {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone().await;
        let state = super::super::test_state(fx.dir.path());
        configure(&state, true, "broker-a");
        *state.active_channel.lock().unwrap() = Some("popup".into());

        // Accepted before `reconcile_ios_gateway` finishes (e.g. startup race or keychain prompt).
        let ordinary: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "What should we do next?"},
            "questions": [],
            "isMarkdown": true,
            "project": "AskHuman",
            "source": "Antigravity",
            "lang": "zh"
        }))
        .unwrap();
        let (ordinary_entry, _rx) = state.registry.create(ordinary, None);

        // Popup-only probe and local-only dev verification requests must stay off iOS/Multiplex.
        let popup_probe: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "Popup self-test"},
            "questions": [],
            "isMarkdown": false,
            "source": "AskHuman",
            "lang": "en",
            "nativeRequestId": crate::onboarding::probe::native_id(
                crate::onboarding::probe::ProbeTarget::Popup,
                "nonce1"
            )
        }))
        .unwrap();
        let (probe_entry, _probe_rx) = state.registry.create(popup_probe, None);

        let mut local_dev: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "Local dev check"},
            "questions": [],
            "isMarkdown": false,
            "source": "AskHuman",
            "lang": "en"
        }))
        .unwrap();
        local_dev.message.development = Some(Box::new(
            crate::development::verification::VerificationInfo {
                id: "v-local".into(),
                worktree: fx.dir.path().to_path_buf(),
                delivery: crate::development::verification::Delivery::Local,
                relay: false,
                local_popup: false,
                test_profile: None,
                diagnostics: None,
                build: crate::development::build::BuildInfo {
                    version: 1,
                    worktree: fx.dir.path().to_path_buf(),
                    binary: fx.dir.path().join("AskHuman"),
                    source_fingerprint: "source".into(),
                    binary_fingerprint: "binary".into(),
                    git_commit: None,
                    created_at_ms: 1,
                },
            },
        ));
        let (local_entry, _local_rx) = state.registry.create(local_dev, None);

        assert!(!ordinary_entry.coordinator.has_channel("ios"));
        reconcile_ios_gateway(&state, |_, _| Arc::new(fx.gateway.clone()))
            .await
            .expect("gateway started");

        assert!(ordinary_entry.coordinator.has_channel("ios"));
        assert!(!probe_entry.coordinator.has_channel("ios"));
        assert!(!local_entry.coordinator.has_channel("ios"));

        let arrival: wire::RequestNew = phone.recv_body(wire::t::REQUEST_NEW).await;
        assert_eq!(arrival.request.id, ordinary_entry.request_id);
    }

    #[tokio::test]
    async fn replacing_gateway_backfills_inflight_requests_even_when_popup_is_active() {
        let first_fx = Fixture::new().await;
        let mut first_phone = first_fx.live_phone().await;
        let second_fx = Fixture::new().await;
        let mut second_phone = second_fx.live_phone().await;

        let state = super::super::test_state(first_fx.dir.path());
        configure(&state, true, "broker-a");
        *state.active_channel.lock().unwrap() = Some("popup".into());

        reconcile_ios_gateway(&state, |_, _| Arc::new(first_fx.gateway.clone()))
            .await
            .expect("first gateway started");

        let task: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "Pending handoff"},
            "questions": [],
            "isMarkdown": true,
            "source": "Codex",
            "lang": "en"
        }))
        .unwrap();
        let (entry, _rx) = state.registry.create(task, None);
        let session = ios_session_ref(&state, None, None);
        let ch = ios_channel_for(&state, &entry, session).unwrap();
        assert!(entry.coordinator.register(ch.clone()));
        ch.start(
            entry.request(),
            &im_conversation_origin(&entry, None),
            entry.coordinator.clone(),
        );
        let first_arrival: wire::RequestNew = first_phone.recv_body(wire::t::REQUEST_NEW).await;
        assert_eq!(first_arrival.request.id, entry.request_id);

        configure(&state, true, "broker-b");
        reconcile_ios_gateway(&state, |_, _| Arc::new(second_fx.gateway.clone()))
            .await
            .expect("second gateway replaced first");

        assert!(entry.coordinator.has_channel("ios"));
        let arrival: wire::RequestNew = second_phone.recv_body(wire::t::REQUEST_NEW).await;
        assert_eq!(arrival.request.id, entry.request_id);
    }

    #[tokio::test(start_paused = true)]
    async fn upsert_working_resumption_retires_a_failed_turn_even_without_a_poll() {
        use crate::agents::result::{Observation, TurnOutcome, TurnResult};
        use crate::ios::gateway::testkit;

        let fx = Fixture::new().await;
        let state = super::super::test_state(fx.dir.path());
        configure(&state, true, "test");
        reconcile_ios_gateway(&state, |_, _| Arc::new(fx.gateway.clone()))
            .await
            .expect("gateway attached");
        let key = "claude:s1";
        fx.host
            .set_agents(vec![testkit::sample_agent(key, "working")]);
        let mut phone = fx.live_phone().await;
        let snap: wire::AgentsSnapshot = phone.recv_body(wire::t::AGENTS_SNAPSHOT).await;
        assert_eq!(snap.agents.len(), 1);
        assert_eq!(snap.agents[0].key, key);
        assert_eq!(snap.agents[0].state, "working");
        phone.set_presence(true, false).await; // suspend agent polling

        // Record a failed turn in the registry and notify the gateway.
        state
            .agents
            .upsert_working(AgentKind::Claude, "s1", None, None);
        let failure = Observation {
            turn_id: Some("t1".into()),
            result: Some(TurnResult {
                id: String::new(),
                outcome: TurnOutcome::Failed,
                notify: None,
                source: None,
                reason: Some("error".into()),
                summary: Some("boom".into()),
                turn_id: Some("t1".into()),
                at: 0,
            }),
            ..Default::default()
        };
        state.agents.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            "s1",
            None,
            None,
            0,
            Some(&failure),
        );
        fx.gateway.agent_event(crate::ios::gateway::AgentEventInfo {
            agent_key: key.into(),
            event: crate::ios::gateway::AgentEventKind::TurnEnd,
            failed: true,
            result: state.agents.last_turn_result(AgentKind::Claude, "s1"),
            started_control: None,
        });

        // Resume through upsert_working while polling is suspended, then force idle.
        assert!(super::super::upsert_working_and_notify(
            &state,
            AgentKind::Claude,
            "s1",
            None,
            None,
        ));
        assert!(state.agents.force_idle("s1"));
        assert!(state
            .agents
            .last_turn_result(AgentKind::Claude, "s1")
            .is_none());

        // Drain queued TurnEnd/TurnStart commands while the phone is still in the background
        // so returning to foreground cannot interleave between them in Actor::run's select!.
        let _ = fx.gateway.state().await;

        // When the phone returns and refreshes, the stale failure must not reappear.
        // Drain both lifecycle commands before presence arrives on the separate broker queue.
        fx.gateway.state().await.unwrap();
        fx.host.set_agents(vec![testkit::sample_agent(key, "idle")]);
        phone.set_presence(true, true).await;
        fx.gateway.refresh_agents_now(key.into());
        let delta: wire::AgentsDelta = phone.recv_body(wire::t::AGENTS_DELTA).await;
        let agent = delta.upsert.iter().find(|a| a.key == key).unwrap();
        assert_eq!(agent.state, "idle");
        assert!(!agent.last_turn_failed);
        assert!(agent.last_turn_result.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn desktop_status_only_resumption_retires_a_failed_turn_even_without_a_poll() {
        use crate::agents::result::{Observation, TurnOutcome, TurnResult};
        use crate::codex_desktop::{Session, SessionMeta};
        use crate::ios::gateway::testkit;

        let fx = Fixture::new().await;
        let state = super::super::test_state(fx.dir.path());
        configure(&state, true, "test");
        reconcile_ios_gateway(&state, |_, _| Arc::new(fx.gateway.clone()))
            .await
            .expect("gateway attached");
        let sid = "s1";
        let key = "codex:s1";
        fx.host
            .set_agents(vec![testkit::sample_agent(key, "working")]);
        let mut phone = fx.live_phone().await;
        let snap: wire::AgentsSnapshot = phone.recv_body(wire::t::AGENTS_SNAPSHOT).await;
        assert_eq!(snap.agents.len(), 1);
        assert_eq!(snap.agents[0].key, key);
        assert_eq!(snap.agents[0].state, "working");
        phone.set_presence(true, false).await; // suspend agent polling

        // Record a failed turn in the registry and notify the gateway.
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let failure = Observation {
            turn_id: Some("t1".into()),
            result: Some(TurnResult {
                id: String::new(),
                outcome: TurnOutcome::Failed,
                notify: None,
                source: None,
                reason: Some("error".into()),
                summary: Some("boom".into()),
                turn_id: Some("t1".into()),
                at: 0,
            }),
            ..Default::default()
        };
        state.agents.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            0,
            Some(&failure),
        );
        fx.gateway.agent_event(crate::ios::gateway::AgentEventInfo {
            agent_key: key.into(),
            event: crate::ios::gateway::AgentEventKind::TurnEnd,
            failed: true,
            result: state.agents.last_turn_result(AgentKind::Codex, sid),
            started_control: None,
        });

        let desktop_snapshot = |status: &str| Session {
            meta: Some(SessionMeta {
                id: sid.into(),
                title: "Desktop task".into(),
                manual_title: None,
                cwd: "/tmp/SampleApp".into(),
            }),
            owner: None,
            state: Arc::new(serde_json::json!({
                "threadRuntimeStatus": { "type": status }
            })),
            revision: None,
            connected: true,
            error: None,
        };
        // Deliver status-only desktop snapshots (active -> idle) while polling is suspended.
        super::super::agent_control::observe_desktop(&state, sid, &desktop_snapshot("active"));
        assert!(state.agents.session_working(AgentKind::Codex, sid));
        assert!(state
            .agents
            .last_turn_result(AgentKind::Codex, sid)
            .is_none());
        super::super::agent_control::observe_desktop(&state, sid, &desktop_snapshot("idle"));
        assert!(!state.agents.session_working(AgentKind::Codex, sid));
        assert!(state
            .agents
            .last_turn_result(AgentKind::Codex, sid)
            .is_none());

        // Drain queued TurnEnd/TurnStart commands while the phone is still in the background
        // so returning to foreground cannot interleave between them in Actor::run's select!.
        let _ = fx.gateway.state().await;

        // Returning to foreground must not resurrect the retired failure.
        // Drain both lifecycle commands before presence arrives on the separate broker queue.
        fx.gateway.state().await.unwrap();
        fx.host.set_agents(vec![testkit::sample_agent(key, "idle")]);
        phone.set_presence(true, true).await;
        fx.gateway.refresh_agents_now(key.into());
        let delta: wire::AgentsDelta = phone.recv_body(wire::t::AGENTS_DELTA).await;
        let agent = delta.upsert.iter().find(|a| a.key == key).unwrap();
        assert_eq!(agent.state, "idle");
        assert!(!agent.last_turn_failed);
        assert!(agent.last_turn_result.is_none());
    }
}
