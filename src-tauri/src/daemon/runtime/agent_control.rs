//! One-shot messages, native delivery receipts and proof of a new turn.
use super::*;
use crate::agents::control::{ConsoleMessage, FallbackReservation, Operation};
use crate::agents::messenger::{
    AdapterResult, AgentMessenger, DeliveryAdapter, DeliveryOutcome, EffectiveState,
    MessageRequest, NativeDelivery, QueueMode, Sender, Transport,
};
use crate::agents::registry::AgentState;
use crate::agents::result::{Observation, TurnOutcome, TurnResult};
use crate::agents::{codex_cli, grok_rpc};
use crate::antigravity_desktop::{DeliveryStrategy, LsSendRequest, SurfaceHint};
use crate::integrations::rex_terminal::{self, DeliveryMode};
use crate::ios::gateway::{AgentEventInfo, InterjectResult};
use crate::models::FileAttachment;
use crate::pi_host::{self, PiSendMode};
use serde_json::{json, Value};
use std::collections::HashSet;

/// The continuation instruction of a failure card. The `--show-last` pointer stays neutral on
/// purpose: it does not claim anything about what the Agent was doing when the turn stopped.
pub(super) const CONTINUE_PROMPT: &str = "Inspect why the previous attempt stopped and what has already been completed. Continue the current task from its existing progress, without repeating successful operations. If you cannot proceed, explain the blocker and ask for the specific help you need. If needed, you can run `AskHuman --show-last` to see the latest AskHuman question and the answer given to it.";

/// Cursor sends neither `stop` nor `sessionEnd` once it gives up on a turn after exhausting its
/// retries, so the turn would stay "working" until a backstop. Its structured log is the only
/// first-party record of that outcome: tail it read-only and feed the failure into the registry
/// like any other failed `TurnEnd`. This never talks to Cursor and never starts a request
/// (`docs/specs/agent-failure-inbox.md` §4).
pub(super) async fn watch_cursor_log(state: Arc<ServerState>) {
    use crate::agents::cursor_log::{default_root, BlindSpot, Tailer};
    // Project Dev Instances never act on the user's real Cursor.
    if crate::development::session::requires_test_profile() {
        return;
    }
    let Some(root) = default_root() else {
        return;
    };
    let mut tailer: Option<Tailer> = None;
    let mut blind = BlindSpot::default();
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        // Following the log is a few `stat` calls per poll, and only the switch can ask for it. A
        // follower dropped while the switch is off restarts at the end of the logs when it is on
        // again: what happened meanwhile is not news.
        if !crate::integrations::agent_stop::enabled(AgentKind::Cursor) {
            tailer = None;
            blind = BlindSpot::default();
            continue;
        }
        let mut current = tailer.take().unwrap_or_else(|| Tailer::new(root.clone()));
        let polled = tokio::task::spawn_blocking(move || {
            let now = std::time::Instant::now();
            let failures = current.poll(now);
            let malformed = current.take_malformed(now);
            let following_nothing = current.is_blind();
            (current, failures, malformed, following_nothing)
        })
        .await;
        let Ok((current, failures, malformed, following_nothing)) = polled else {
            continue;
        };
        tailer = Some(current);
        if let Some(count) = malformed {
            log(&format!(
                "cursor log: {count} unreadable agent.turn.outcome line(s) in the last hour; the Cursor log format may have changed"
            ));
        }
        for failure in failures {
            apply_cursor_failure(&state, &failure);
        }
        // A reader that follows nothing only matters while a Cursor session could fail, and the
        // registry is asked only then. `has_working` reads nothing of Cursor's: a full snapshot
        // would refresh titles from Cursor's own database.
        let blind_now = following_nothing && state.agents.has_working(AgentKind::Cursor);
        if let Some(blind_for) = blind.observe(std::time::Instant::now(), blind_now) {
            log(&format!(
                "cursor log: no structured log has been followed for {} min while a Cursor session is working; a turn Cursor gives up on would raise no failure card (has the Cursor log layout changed?)",
                blind_for.as_secs() / 60
            ));
        }
    }
}

/// One failed turn from Cursor's log, applied as a failed `TurnEnd` of a session the hooks already
/// registered.
fn apply_cursor_failure(state: &Arc<ServerState>, failure: &crate::agents::cursor_log::Failure) {
    let sid = failure.conversation_id.as_str();
    // The log names every conversation Cursor ran, including ones this daemon never heard of
    // (subagents, other windows, sessions from before the daemon started). Only a session the
    // hooks registered can have a turn to end, and this source must not invent sessions.
    if !state.agents.knows_session(AgentKind::Cursor, sid)
        || !crate::development::session::native_binding_allowed(AgentKind::Cursor, sid)
        || !failure_confirmation::enabled(AgentKind::Cursor, sid)
    {
        return;
    }
    log(&format!(
        "cursor log: failed turn session={} retries={}",
        sid.chars().take(8).collect::<String>(),
        failure
            .retries
            .map_or_else(|| "?".to_string(), |retries| retries.to_string())
    ));
    let observation = Observation {
        turn_id: Some(failure.request_id.clone()),
        result: Some(TurnResult {
            notify: None,
            source: Some("cursorLog".into()),
            id: String::new(),
            outcome: TurnOutcome::Failed,
            turn_id: Some(failure.request_id.clone()),
            reason: Some("runtime_error".into()),
            summary: failure.summary(Lang::current()),
            at: 0,
        }),
        ..Observation::default()
    };
    apply(
        state,
        AgentKind::Cursor,
        sid,
        LifecycleEvent::TurnEnd,
        observation,
        None,
    );
    broadcast_agents_state(state);
    state.watch.notify.notify_one();
}

pub(super) async fn watch_codex_cli(state: Arc<ServerState>) {
    let mut observer = crate::agents::codex_cli::Observer::default();
    loop {
        let enabled = crate::integrations::agent_stop::enabled(AgentKind::Codex)
            && crate::integrations::agent_launch::codex_version().is_some_and(|v| v >= (0, 163, 0));
        let snapshot = state.agents.snapshot();
        let candidates: Vec<_> = snapshot
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| {
                enabled
                    && record["kind"] == "codex"
                    && record["state"] == "working"
                    && !crate::codex_desktop::is_desktop_session(record)
            })
            .filter_map(|record| {
                let sid = record["sessionId"].as_str()?;
                let turn = record["activeTurnId"].as_str()?;
                (crate::development::session::native_binding_allowed(AgentKind::Codex, sid)
                    && failure_confirmation::enabled(AgentKind::Codex, sid))
                .then(|| (sid.to_string(), turn.to_string()))
            })
            .take(32)
            .collect();
        if candidates.is_empty() {
            observer.close();
        } else {
            for (sid, turn) in candidates {
                let Some(home) = codex_home(&sid) else {
                    continue;
                };
                if let Some(observation) = observer.failed_turn(&home, &sid, &turn).await {
                    apply(
                        &state,
                        AgentKind::Codex,
                        &sid,
                        LifecycleEvent::TurnEnd,
                        observation,
                        None,
                    );
                    broadcast_agents_state(&state);
                    state.watch.notify.notify_one();
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

pub(super) fn operation_id(phone: &str, message: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(serde_json::to_vec(&["ios-interject", phone, message]).unwrap());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    uuid::Uuid::from_bytes(bytes).to_string()
}

/// Capability checks and execution share a backend. Stand-ins opt into each protocol separately.
#[allow(async_fn_in_trait)]
pub(super) trait NativeChat {
    /// Whether the session's chat can be messaged at all, judged from files alone (never by
    /// attaching to anything).
    fn available(&self, kind: AgentKind, session_id: &str) -> bool;
    fn dsh_can_steer(&self) -> bool {
        false
    }
    async fn steer_dsh(
        &self,
        _request: &MessageRequest,
        _text: &str,
        _owner: Option<u32>,
    ) -> NativeDelivery {
        NativeDelivery::NotSent("nativeUnavailable")
    }
    fn pi_host_available(&self, _sid: &str) -> bool {
        false
    }
    async fn send_pi_host(&self, _command: pi_host::Command) -> pi_host::Delivery {
        NativeDelivery::NotSent("nativeUnavailable")
    }
    fn antigravity_presence_conflict(&self, _sid: &str, _owner_pid: u32) -> bool {
        false
    }
    fn antigravity_ls_available(
        &self,
        _surface: SurfaceHint,
        _sid: &str,
        _owner_pid: Option<u32>,
    ) -> bool {
        false
    }
    async fn send_antigravity_ls(&self, _request: LsSendRequest<'_>) -> NativeDelivery {
        NativeDelivery::NotSent("nativeUnavailable")
    }
    fn codex_homes(&self, _sid: &str) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    fn codex_cli_available(&self, _sid: &str) -> bool {
        false
    }
    async fn probe_codex_cli(
        &self,
        _sid: &str,
        _steer: bool,
        _expected_turn_id: Option<&str>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    async fn send_codex_cli(
        &self,
        _request: &MessageRequest,
        _text: &str,
        _state: EffectiveState,
        _expected_turn_id: Option<&str>,
    ) -> codex_cli::CodexCliSend {
        codex_cli::CodexCliSend::NotSent("nativeUnavailable")
    }
    fn grok_rpc_available(&self, _sid: &str) -> bool {
        false
    }
    async fn send_grok_rpc(
        &self,
        _request: &MessageRequest,
        _text: &str,
        _state: EffectiveState,
    ) -> grok_rpc::GrokSend {
        grok_rpc::GrokSend::NotSent("nativeUnavailable")
    }
    async fn send_cursor(
        &self,
        session_id: &str,
        id: &str,
        text: &str,
    ) -> crate::cursor_desktop::MessageResult;
    /// Puts `text` into an idle conversation of the Antigravity App. `directory` is the
    /// conversation's project folder when the registry knows it.
    async fn send_antigravity(
        &self,
        session_id: &str,
        text: &str,
        directory: Option<&str>,
    ) -> AntigravitySend;
    /// Puts `text` into a DeepSeek Harness session that is idle or ended, through a host that runs
    /// the plugin. `owner_pid` is the host process that reported the session; it is asked first.
    async fn send_dsh(
        &self,
        session_id: &str,
        operation_id: &str,
        text: &str,
        owner_pid: Option<u32>,
    ) -> crate::dsh_host::Delivery;
}

/// How the Antigravity App's route answered one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AntigravitySend {
    /// The sidecar's `agentapi send-message` succeeded. That is delivery, not a turn: the
    /// conversation's own hook proves the turn started, or nothing does.
    Delivered,
    /// Nothing was sent.
    NotSent,
    /// It may have been sent.
    Unknown,
}

/// The real bridges.
#[derive(Clone, Copy)]
pub(super) struct LiveChats;

/// The home directory of a sandbox can still be the real account's home.
fn system_chats_allowed() -> bool {
    use crate::development::routing::{inherited, TargetKind};
    !cfg!(test)
        && inherited().is_ok_and(|target| target.is_none_or(|t| t.kind == TargetKind::System))
}

fn codex_home(sid: &str) -> Option<std::path::PathBuf> {
    use crate::development::session;
    if session::requires_test_profile() {
        return session::for_native(AgentKind::Codex, sid)
            .filter(|profile| profile.prepared)
            .map(|profile| profile.directory);
    }
    if !system_chats_allowed() {
        return None;
    }
    // A validated rollout identifies a custom CODEX_HOME without a recursive directory scan.
    let rollout = crate::agents::session_paths::get(AgentKind::Codex, sid);
    let home = rollout.as_deref().and_then(|path| {
        path.ancestors()
            .find(|dir| dir.ends_with("sessions") || dir.ends_with("archived_sessions"))?
            .parent()
    });
    Some(
        home.map(ToOwned::to_owned)
            .unwrap_or_else(crate::paths::codex_dir),
    )
}

pub(super) async fn watch_expiring_codex(
    agents: &AgentRegistry,
    now: u64,
    chats: &impl NativeChat,
) -> Vec<(crate::agents::registry::AgentRecord, codex_cli::Hosted)> {
    let probes = agents.expiring_codex(now).into_iter().map(|rec| {
        let homes = chats.codex_homes(&rec.session_id);
        async move {
            let host = codex_cli::Hosted::watch(homes, rec.session_id.clone()).await?;
            Some((rec, host))
        }
    });
    futures_util::future::join_all(probes)
        .await
        .into_iter()
        .flatten()
        .collect()
}

fn antigravity_surface(rec: &Value, owner: Option<u32>) -> Option<SurfaceHint> {
    use crate::agents::antigravity_hook::{surface, Surface};
    match surface(rec["transcriptPath"].as_str()) {
        Surface::App => Some(SurfaceHint::App),
        Surface::Cli => Some(SurfaceHint::Cli),
        Surface::Acp | Surface::Ide => None,
        Surface::Unknown => Some(if owner.is_some() {
            SurfaceHint::Cli
        } else {
            SurfaceHint::App
        }),
    }
}

impl NativeChat for LiveChats {
    fn dsh_can_steer(&self) -> bool {
        crate::dsh_host::can_steer(crate::dsh_host::manager())
    }

    async fn steer_dsh(
        &self,
        request: &MessageRequest,
        text: &str,
        owner: Option<u32>,
    ) -> NativeDelivery {
        use crate::dsh_host::{self, SteerAgentSender};
        let sender_agent = match &request.sender {
            Sender::Agent {
                from_kind,
                from_session_id,
                from_title,
            } => Some(SteerAgentSender {
                kind: from_kind.as_str().into(),
                session_id: from_session_id.clone(),
                title: from_title.clone(),
            }),
            _ => None,
        };
        dsh_host::steer(
            dsh_host::manager(),
            &request.session_id,
            &request.operation_id,
            text,
            &request.attachments,
            sender_agent,
            owner,
            dsh_host::COMMAND_TIMEOUT,
        )
        .await
    }

    fn pi_host_available(&self, sid: &str) -> bool {
        pi_host::can_deliver(pi_host::manager(), sid)
    }

    async fn send_pi_host(&self, command: pi_host::Command) -> pi_host::Delivery {
        pi_host::deliver(pi_host::manager(), command, pi_host::COMMAND_TIMEOUT).await
    }

    fn antigravity_presence_conflict(&self, sid: &str, owner_pid: u32) -> bool {
        system_chats_allowed()
            && crate::agents::antigravity_presence::inspect(owner_pid, sid).is_conflict()
    }

    fn antigravity_ls_available(
        &self,
        surface: SurfaceHint,
        sid: &str,
        owner_pid: Option<u32>,
    ) -> bool {
        system_chats_allowed()
            && crate::antigravity_desktop::has_live_discovery(surface, sid, owner_pid)
    }

    async fn send_antigravity_ls(&self, request: LsSendRequest<'_>) -> NativeDelivery {
        crate::antigravity_desktop::send_ls(request).await
    }

    fn codex_homes(&self, sid: &str) -> Vec<std::path::PathBuf> {
        let Some(home) = codex_home(sid) else {
            return Vec::new();
        };
        let mut homes = vec![home];
        if system_chats_allowed() {
            homes.push(crate::paths::codex_dir());
            homes.extend(crate::integrations::agent_profiles::enabled_roots(
                AgentKind::Codex,
            ));
        }
        homes
    }

    fn codex_cli_available(&self, sid: &str) -> bool {
        codex_home(sid).is_some_and(|home| codex_cli::socket_available(&home))
    }

    async fn probe_codex_cli(
        &self,
        sid: &str,
        steer: bool,
        expected_turn_id: Option<&str>,
    ) -> Result<(), &'static str> {
        let home = codex_home(sid).ok_or("nativeUnavailable")?;
        // Let the bounded probe close its socket even if the caller cancels the dry run.
        let sid = sid.to_owned();
        let expected_turn_id = expected_turn_id.map(str::to_owned);
        tokio::spawn(async move {
            codex_cli::probe_send(&home, &sid, steer, expected_turn_id.as_deref()).await
        })
        .await
        .unwrap_or(Err("nativeUnavailable"))
    }

    async fn send_codex_cli(
        &self,
        request: &MessageRequest,
        text: &str,
        state: EffectiveState,
        expected_turn_id: Option<&str>,
    ) -> codex_cli::CodexCliSend {
        let sid = &request.session_id;
        let Some(home) = codex_home(sid) else {
            return codex_cli::CodexCliSend::NotSent("nativeUnavailable");
        };
        let id = &request.operation_id;
        if state == EffectiveState::Working {
            codex_cli::steer_working(&home, sid, id, text, &request.attachments, expected_turn_id)
                .await
        } else {
            codex_cli::send_idle(&home, sid, id, text, &request.attachments).await
        }
    }

    fn grok_rpc_available(&self, sid: &str) -> bool {
        (system_chats_allowed() || crate::development::session::requires_test_profile())
            && grok_rpc::available(sid)
    }

    async fn send_grok_rpc(
        &self,
        request: &MessageRequest,
        text: &str,
        state: EffectiveState,
    ) -> grok_rpc::GrokSend {
        let sid = &request.session_id;
        let id = &request.operation_id;
        if state == EffectiveState::Working {
            grok_rpc::steer_working(sid, id, text, &request.attachments).await
        } else {
            grok_rpc::send_idle(sid, id, text, &request.attachments).await
        }
    }

    fn available(&self, kind: AgentKind, session_id: &str) -> bool {
        match kind {
            AgentKind::Cursor => {
                system_chats_allowed() && crate::cursor_desktop::messages_available(session_id)
            }
            AgentKind::Antigravity => {
                system_chats_allowed() && crate::antigravity_desktop::message_probe()(session_id)
            }
            // Any connected host can resume a session of its own home; which one holds it is
            // found out when the message goes.
            AgentKind::Dsh => crate::dsh_host::can_deliver(crate::dsh_host::manager()),
            _ => false,
        }
    }

    async fn send_cursor(
        &self,
        session_id: &str,
        id: &str,
        text: &str,
    ) -> crate::cursor_desktop::MessageResult {
        crate::cursor_desktop::send_message(session_id, id, text).await
    }

    async fn send_antigravity(
        &self,
        session_id: &str,
        text: &str,
        directory: Option<&str>,
    ) -> AntigravitySend {
        use crate::antigravity_desktop::{send_message, Failure, Message};
        match send_message(Message {
            conversation: session_id.into(),
            text: text.into(),
            directory: directory.map(std::path::PathBuf::from),
        })
        .await
        {
            Ok(()) => AntigravitySend::Delivered,
            Err(Failure::NotSent(_)) => AntigravitySend::NotSent,
            Err(Failure::Unclear(_)) => AntigravitySend::Unknown,
        }
    }

    async fn send_dsh(
        &self,
        session_id: &str,
        operation_id: &str,
        text: &str,
        owner_pid: Option<u32>,
    ) -> crate::dsh_host::Delivery {
        crate::dsh_host::deliver(
            crate::dsh_host::manager(),
            session_id,
            operation_id,
            text,
            owner_pid,
            crate::dsh_host::COMMAND_TIMEOUT,
        )
        .await
    }
}

/// What the journal records when no Cursor window has the chat loaded. The bridge says `notFound`
/// for that, but to every caller `notFound` means "the registry does not know this session",
/// which is not what happened, so the journal gets a word of its own and each caller says it in
/// its own way: [`for_phone`], the failure card's text, [`console_refusal`].
pub(super) const CHAT_NOT_LOADED: &str = "chatNotLoaded";

fn cursor_refusal(reason: &str) -> &str {
    match reason {
        "notFound" => CHAT_NOT_LOADED,
        other => other,
    }
}

/// The phone's app knows no `chatNotLoaded`: "the original Agent is unavailable" is the nearest
/// thing it can say truthfully.
pub(super) fn for_phone(mut result: InterjectResult) -> InterjectResult {
    if result.reason.as_deref() == Some(CHAT_NOT_LOADED) {
        result.reason = Some("nativeUnavailable".into());
    }
    result
}

/// Cursor reads a database per chat and snapshots follow every Agent event.
/// Sending always asks again, so a stale answer can at worst show an unavailable composer.
const CHAT_ANSWER_TTL: Duration = Duration::from_secs(20);

static CHAT_ANSWERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool)>>,
> = std::sync::LazyLock::new(Default::default);

/// [`NativeChat::available`] with the answer remembered for [`CHAT_ANSWER_TTL`].
pub(super) fn cached_chat(kind: AgentKind, session_id: &str) -> bool {
    // DSH connections and Antigravity settings must reflect changes on the next list.
    if kind != AgentKind::Cursor {
        return LiveChats.available(kind, session_id);
    }
    let now = std::time::Instant::now();
    let key = format!("{}:{session_id}", kind.as_str());
    let answers = CHAT_ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(at, ok)) = answers.get(&key) {
        if now.duration_since(at) < CHAT_ANSWER_TTL {
            return ok;
        }
    }
    drop(answers);
    // The lookup reads files: never hold the lock across it.
    let ok = LiveChats.available(kind, session_id);
    let mut answers = CHAT_ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    if answers.len() > 256 {
        answers.retain(|_, (at, _)| now.duration_since(*at) < CHAT_ANSWER_TTL);
    }
    answers.insert(key, (now, ok));
    ok
}

pub(super) fn snapshot_chat() -> impl Fn(AgentKind, &str) -> bool {
    let allowed = system_chats_allowed();
    let app = std::cell::LazyCell::new(crate::antigravity_desktop::message_probe);
    move |kind, sid| match kind {
        AgentKind::Antigravity => allowed && app(sid),
        _ => cached_chat(kind, sid),
    }
}

/// Check each record with the same probe for one list. Keep delivery on fresh observations.
pub(super) fn send_probe<'a, 'r>(
    state: &'a ServerState,
    records: impl IntoIterator<Item = &'r Value>,
) -> impl Fn(&Value) -> crate::ios::wire::CanInterject + 'a {
    let probe = SendProbe::for_list(records);
    let has_chat = snapshot_chat();
    move |rec| preview_send(state, rec, &has_chat, probe.as_ref())
}

struct SendProbe {
    codex: HashSet<String>,
    sockets: std::cell::RefCell<HashMap<std::path::PathBuf, bool>>,
    antigravity: crate::antigravity_desktop::DiscoveryProbe,
}

impl SendProbe {
    fn for_list<'a>(records: impl IntoIterator<Item = &'a Value>) -> Option<Self> {
        if !system_chats_allowed() {
            return None;
        }
        let ids = records
            .into_iter()
            .filter(|r| {
                r["kind"] == "codex" && r["state"] != "working" && r["desktop"]["connected"] != true
            })
            .filter_map(|r| r["sessionId"].as_str());
        Some(Self {
            codex: crate::codex_desktop::queue_sendable(ids),
            sockets: Default::default(),
            antigravity: crate::antigravity_desktop::DiscoveryProbe::new(
                crate::paths::integration_home().join(".gemini"),
            ),
        })
    }
}

pub(super) fn can_send(state: &Arc<ServerState>, rec: &Value) -> crate::ios::wire::CanInterject {
    can_send_with(state, rec, &cached_chat)
}

/// Whether a message to this session could be typed into its Rex terminal: it is still running
/// (an ended session keeps the process and terminal it had, and nobody is there to read), it runs
/// in one on this Mac, and its Agent's screen is one that [`crate::integrations::rex_terminal`]
/// can read. Only what the registry already knows is looked at; whether the terminal is ready is
/// found out when the message is typed.
fn terminal_offered(kind: AgentKind, rec: &Value) -> bool {
    matches!(rec["state"].as_str(), Some("idle" | "working"))
        && crate::integrations::rex_terminal::offered(
            kind,
            rec["terminal"].as_str(),
            rec["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()),
        )
}

pub(super) fn effective_state(state: &ServerState, rec: &Value) -> EffectiveState {
    let sid = rec["sessionId"].as_str().unwrap_or_default();
    let waiting_request = rec["waitingRequestId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .is_some_and(|id| state.registry.ask(id).is_none_or(|entry| !entry.held));
    let lifecycle = rec["state"].as_str().unwrap_or_default();
    EffectiveState::resolve(
        lifecycle,
        state.registry.waiting_for_session(sid) || waiting_request,
        lifecycle != "ended"
            && rec["kind"] == "antigravity"
            && state.antigravity_trees.parked_for_wakeup(sid),
    )
}

pub(super) fn messenger(
    state: &ServerState,
    rec: &Value,
    has_chat: &dyn Fn(AgentKind, &str) -> bool,
) -> Option<AgentMessenger> {
    resolve_messenger(state, rec, &LiveChats, has_chat, None)
}

pub(super) fn messenger_for(
    state: &ServerState,
    rec: &Value,
    chats: &impl NativeChat,
) -> Option<AgentMessenger> {
    resolve_messenger(
        state,
        rec,
        chats,
        &|kind, sid| chats.available(kind, sid),
        None,
    )
}

pub(super) fn native_active_turn_id(rec: &Value) -> Option<&str> {
    (!rec["syntheticTurnId"].as_bool().unwrap_or(false))
        .then(|| rec["activeTurnId"].as_str())
        .flatten()
}

pub(super) async fn plan_send_dry_run_with(
    messenger: &AgentMessenger,
    sender: &Sender,
    sid: &str,
    expected_turn_id: Option<&str>,
    chats: &impl NativeChat,
) -> Result<Transport, &'static str> {
    let mut reason = None;
    for adapter in messenger.plan(sender) {
        if adapter != Transport::CodexCli {
            return Ok(adapter);
        }
        if let Some(host) = &messenger.codex_host {
            host.prepare(chats.codex_homes(sid), sid).await?;
            return Ok(adapter);
        }
        let steer = messenger.state == EffectiveState::Working;
        match chats
            .probe_codex_cli(sid, steer, steer.then_some(expected_turn_id).flatten())
            .await
        {
            Ok(()) => return Ok(adapter),
            Err("stateChanged") => return Err("stateChanged"),
            Err(err) => reason = Some(err),
        }
    }
    Err(reason.unwrap_or(if messenger.pending {
        "controlStarting"
    } else {
        messenger.unavailable
    }))
}

fn resolve_messenger(
    state: &ServerState,
    rec: &Value,
    chats: &impl NativeChat,
    has_chat: &dyn Fn(AgentKind, &str) -> bool,
    probe: Option<&SendProbe>,
) -> Option<AgentMessenger> {
    messenger_for_state(
        state,
        rec,
        chats,
        has_chat,
        effective_state(state, rec),
        |kind, sid| state.agent_controls.pending(kind, sid),
        probe,
    )
}

pub(super) fn can_continue_failure(state: &ServerState, rec: &Value) -> bool {
    can_continue_failure_with(state, rec, &LiveChats)
}

pub(super) fn can_continue_failure_with(
    state: &ServerState,
    rec: &Value,
    chats: &impl NativeChat,
) -> bool {
    // A failure needs a wake even when another card could carry a hook message.
    let effective =
        EffectiveState::resolve(rec["state"].as_str().unwrap_or_default(), false, false);
    if !effective.wakes() {
        return false;
    }
    messenger_for_state(
        state,
        rec,
        chats,
        &|kind, sid| chats.available(kind, sid),
        effective,
        |_, _| false,
        None,
    )
    .is_some_and(|messenger| {
        messenger
            .can_send(&Sender::human("failure-confirmation"))
            .is_ok()
    })
}

pub(super) fn can_wake_when_idle(
    state: &ServerState,
    kind: AgentKind,
    sid: &str,
    chats: &impl NativeChat,
) -> Result<Transport, &'static str> {
    let snapshot = state.agents.snapshot();
    let rec = session_record(&snapshot, kind, sid).ok_or("notFound")?;
    // Stop precedes TurnEnd. Probe the future idle route independently of transient operations.
    let messenger = messenger_for_state(
        state,
        rec,
        chats,
        &|k, s| chats.available(k, s),
        EffectiveState::Idle,
        |_, _| false,
        None,
    )
    .ok_or("idleUnsupported")?;
    messenger.can_send(&Sender::Agent {
        from_kind: kind,
        from_session_id: sid.to_owned(),
        from_title: None,
    })
}

fn messenger_for_state(
    state: &ServerState,
    rec: &Value,
    chats: &impl NativeChat,
    has_chat: &dyn Fn(AgentKind, &str) -> bool,
    effective: EffectiveState,
    pending: impl FnOnce(AgentKind, &str) -> bool,
    preview: Option<&SendProbe>,
) -> Option<AgentMessenger> {
    let kind = AgentKind::parse(rec["kind"].as_str()?)?;
    let sid = rec["sessionId"].as_str()?;
    if !crate::development::session::native_binding_allowed(kind, sid) {
        return None;
    }
    let wake = effective.wakes();
    let silent = rec["silent"] == true;
    let live = matches!(effective, EffectiveState::Idle | EffectiveState::Working);
    let legacy_desktop = rec["desktop"]["connected"] == true;
    let codex_host = (kind == AgentKind::Codex && effective == EffectiveState::Idle)
        .then(|| state.agents.codex_host(sid))
        .flatten();
    let native = wake
        && codex_host.is_none()
        && match kind {
            AgentKind::Cursor | AgentKind::Antigravity => has_chat(kind, sid),
            AgentKind::Codex => {
                legacy_desktop
                    || preview.map_or_else(
                        || {
                            system_chats_allowed()
                                && crate::codex_desktop::queue_send_available(sid)
                        },
                        |probe| probe.codex.contains(sid),
                    )
            }
            _ => false,
        };
    let owner = rec["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
    let rex = (live || effective == EffectiveState::Parked)
        && !legacy_desktop
        && terminal_offered(kind, rec)
        && !(kind == AgentKind::Antigravity
            && owner.is_some_and(|pid| {
                preview.map_or_else(
                    || chats.antigravity_presence_conflict(sid, pid),
                    |probe| probe.antigravity.conflict(sid, pid),
                )
            }));
    let cli_available = || match preview {
        None => chats.codex_cli_available(sid),
        Some(probe) => codex_home(sid).is_some_and(|home| {
            *probe
                .sockets
                .borrow_mut()
                .entry(home)
                .or_insert_with_key(|home| codex_cli::socket_available(home))
        }),
    };
    Some(AgentMessenger {
        kind,
        state: effective,
        silent,
        legacy_desktop,
        native,
        dsh_send: kind == AgentKind::Dsh && wake && has_chat(kind, sid),
        dsh_steer: kind == AgentKind::Dsh && !wake && chats.dsh_can_steer(),
        pi_host: kind == AgentKind::Pi && chats.pi_host_available(sid),
        pi_legacy_idle: kind == AgentKind::Pi
            && wake
            && state.agent_controls.pi_generation(sid).is_some(),
        antigravity_ls: kind == AgentKind::Antigravity
            && effective != EffectiveState::WaitingHuman
            && antigravity_surface(rec, owner).is_some_and(|surface| {
                !(surface == SurfaceHint::Cli && effective == EffectiveState::Ended)
                    && preview.map_or_else(
                        || chats.antigravity_ls_available(surface, sid, owner),
                        |probe| probe.antigravity.available(surface, sid, owner),
                    )
            }),
        codex_cli: kind == AgentKind::Codex
            && live
            && !legacy_desktop
            && codex_host
                .as_ref()
                .map_or_else(cli_available, codex_cli::Hosted::live),
        codex_host,
        grok_rpc: kind == AgentKind::Grok && live && chats.grok_rpc_available(sid),
        rex,
        pending: pending(kind, sid),
        unavailable: if kind == AgentKind::Codex && crate::codex_desktop::is_desktop_session(rec) {
            "desktopDisconnected"
        } else if silent && !wake {
            "nativeUnavailable"
        } else {
            "idleUnsupported"
        },
    })
}

/// `has_chat` says whether the session has a native chat to be messaged (a Cursor Desktop chat, an
/// Antigravity App conversation); it is asked at most once, and only for the states and the Agents
/// that need it.
pub(super) fn can_send_with(
    state: &Arc<ServerState>,
    rec: &Value,
    has_chat: &dyn Fn(AgentKind, &str) -> bool,
) -> crate::ios::wire::CanInterject {
    preview_send(state, rec, has_chat, None)
}

fn preview_send(
    state: &ServerState,
    rec: &Value,
    has_chat: &dyn Fn(AgentKind, &str) -> bool,
    probe: Option<&SendProbe>,
) -> crate::ios::wire::CanInterject {
    let reason = resolve_messenger(state, rec, &LiveChats, has_chat, probe)
        .ok_or("notFound")
        .and_then(|m| m.can_send(&Sender::human("preview")))
        .err();
    crate::ios::wire::CanInterject {
        ok: reason.is_none(),
        reason: reason.map(str::to_owned),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttemptOutcome {
    Succeeded,
    RejectedRetryable,
    Uncertain { terminal_leftover: bool },
}

enum Receipt {
    Delivered,
    NativeQueued,
    HookQueued,
    Rejected,
    Unknown,
}

fn receipt(op: &Operation) -> Receipt {
    match op.status.as_str() {
        "started" | "confirmed" | "desktopDelivered" => Receipt::Delivered,
        "desktopQueued" | "accepted" if !op.pending() => Receipt::NativeQueued,
        "hookQueued" => Receipt::HookQueued,
        "rejected" => Receipt::Rejected,
        _ => Receipt::Unknown,
    }
}

pub(super) fn classify_attempt(op: &Operation) -> AttemptOutcome {
    use AttemptOutcome::*;
    match receipt(op) {
        Receipt::Delivered | Receipt::NativeQueued => Succeeded,
        Receipt::Rejected if op.reason.as_deref() != Some("terminalLeftover") => RejectedRetryable,
        Receipt::Rejected => Uncertain {
            terminal_leftover: true,
        },
        Receipt::HookQueued | Receipt::Unknown => Uncertain {
            terminal_leftover: false,
        },
    }
}

fn saved_outcome(state: &ServerState, op: &Operation) -> DeliveryOutcome {
    let transport = op.transport.unwrap_or(match op.kind {
        AgentKind::Cursor => Transport::CursorDesktop,
        AgentKind::Antigravity => Transport::AntigravityApp,
        AgentKind::Codex => Transport::CodexDesktop,
        AgentKind::Dsh => Transport::DshHost,
        AgentKind::Pi => Transport::PiControl,
        _ => Transport::Rex,
    });
    let tier = transport.tier();
    let transport = transport.name();
    match receipt(op) {
        Receipt::Delivered => DeliveryOutcome::Delivered {
            tier,
            transport,
            woke: op.wakes,
            started_control: op.started_control(),
        },
        Receipt::NativeQueued => DeliveryOutcome::NativeQueued {
            woke: op.wakes,
            tier,
            transport,
        },
        Receipt::HookQueued => DeliveryOutcome::HookQueued {
            tier,
            pending: state.interject.pending_count(&op.session_id),
        },
        Receipt::Rejected => {
            DeliveryOutcome::rejected(op.reason.as_deref().unwrap_or("stateChanged"))
        }
        Receipt::Unknown => DeliveryOutcome::Unknown { tier, transport },
    }
}

pub(super) fn wire_receipt(outcome: DeliveryOutcome) -> InterjectResult {
    let (status, pending, started_control) = match outcome {
        DeliveryOutcome::Delivered {
            started_control, ..
        } => ("delivered", 0, started_control),
        DeliveryOutcome::NativeQueued { .. } => ("queued", 0, None),
        DeliveryOutcome::HookQueued { pending, .. } => ("queued", pending as u64, None),
        DeliveryOutcome::Unknown { .. } => return InterjectResult::rejected("controlUnknown"),
        DeliveryOutcome::Rejected { reason } => return InterjectResult::rejected(&reason),
    };
    InterjectResult {
        status,
        pending,
        started_control,
        reason: None,
    }
}

pub(super) struct Message<'a> {
    pub phone: &'a str,
    pub message_id: &'a str,
    pub kind: AgentKind,
    pub sid: &'a str,
    pub text: &'a str,
    pub files: Vec<FileAttachment>,
    pub expected_result_id: Option<String>,
    pub continuation_instruction: Option<&'a str>,
}

pub(super) async fn send(state: &Arc<ServerState>, message: Message<'_>) -> InterjectResult {
    send_with(state, message, &LiveChats).await
}

pub(super) async fn send_with(
    state: &Arc<ServerState>,
    message: Message<'_>,
    chats: &impl NativeChat,
) -> InterjectResult {
    let mut request = MessageRequest::new(
        message.kind,
        message.sid,
        Sender::human(message.phone),
        message.text,
        message.files,
    );
    request.operation_id = operation_id(message.phone, message.message_id);
    request.expected_result_id = message.expected_result_id;
    request.continuation_instruction = message.continuation_instruction.map(str::to_owned);
    wire_receipt(deliver(state, &request, chats).await)
}

fn operation_text(request: &MessageRequest) -> String {
    if request.expected_result_id.is_none() {
        return request.visible_text();
    }
    match request
        .continuation_instruction
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        Some(text) => format!("{CONTINUE_PROMPT}\n\nUser instruction:\n{text}"),
        None => CONTINUE_PROMPT.into(),
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct ExpectedTurn<'a> {
    pub(super) id: Option<&'a str>,
    pub(super) gen: Option<u64>,
}

impl<'a> ExpectedTurn<'a> {
    fn from_record(rec: &'a Value) -> Self {
        Self {
            id: rec["activeTurnId"].as_str(),
            gen: rec["turnGen"].as_u64(),
        }
    }

    fn matches(self, live: Self) -> bool {
        self.id.is_none_or(|id| live.id == Some(id))
            && self.gen.is_none_or(|gen| live.gen == Some(gen))
    }
}

pub(super) async fn deliver(
    state: &Arc<ServerState>,
    request: &MessageRequest,
    chats: &impl NativeChat,
) -> DeliveryOutcome {
    let gate = state.agent_controls.send_gate.lock().await;
    deliver_checked(state, request, chats, None, ExpectedTurn::default(), gate).await
}

/// Keep a collaboration decision bound to the state observed before authorization,
/// even when another send held the gate or a human took time to answer.
pub(super) async fn deliver_agent_message(
    state: &Arc<ServerState>,
    request: &MessageRequest,
    expected: EffectiveState,
    expected_turn: ExpectedTurn<'_>,
    gate: tokio::sync::MutexGuard<'_, ()>,
) -> DeliveryOutcome {
    deliver_agent_message_with(state, request, &LiveChats, expected, expected_turn, gate).await
}

pub(super) async fn deliver_agent_message_with(
    state: &Arc<ServerState>,
    request: &MessageRequest,
    chats: &impl NativeChat,
    expected: EffectiveState,
    expected_turn: ExpectedTurn<'_>,
    gate: tokio::sync::MutexGuard<'_, ()>,
) -> DeliveryOutcome {
    deliver_checked(state, request, chats, Some(expected), expected_turn, gate).await
}

fn session_record<'a>(snapshot: &'a Value, kind: AgentKind, sid: &str) -> Option<&'a Value> {
    snapshot
        .as_array()?
        .iter()
        .find(|rec| rec["kind"] == kind.as_str() && rec["sessionId"] == sid)
}

fn wake_still_eligible(state: &ServerState, kind: AgentKind, sid: &str) -> bool {
    session_record(&state.agents.snapshot(), kind, sid)
        .is_some_and(|rec| effective_state(state, rec).wakes())
}

fn request_receipt(
    state: &ServerState,
    request: &MessageRequest,
    op: &Operation,
) -> DeliveryOutcome {
    match saved_outcome(state, op) {
        DeliveryOutcome::Rejected { reason } if !request.allow_wake && reason == "stateChanged" => {
            DeliveryOutcome::rejected("notWorking")
        }
        outcome => outcome,
    }
}

async fn deliver_checked(
    state: &Arc<ServerState>,
    request: &MessageRequest,
    chats: &impl NativeChat,
    expected_state: Option<EffectiveState>,
    expected_turn: ExpectedTurn<'_>,
    gate: tokio::sync::MutexGuard<'_, ()>,
) -> DeliveryOutcome {
    let store = &state.agent_controls;
    let id = &request.operation_id;
    let sid = &request.session_id;
    let kind = request.kind;
    match store.existing(id) {
        Ok(Some(previous)) => {
            if previous.kind != kind
                || previous.session_id != *sid
                || previous.phone_id != request.sender.surface()
                || previous.text != operation_text(request)
                || previous.files != request.attachments
                || previous.expected_result_id != request.expected_result_id
            {
                return DeliveryOutcome::rejected("conflict");
            }
            return request_receipt(state, request, &previous);
        }
        Err(error) => {
            log(&format!("cannot read delivery receipt: {error:#}"));
            return DeliveryOutcome::rejected("controlUnknown");
        }
        Ok(None) => {}
    }
    let _delivery = match state.close_coord.begin_delivery((kind, sid.clone())) {
        Ok(guard) => guard,
        Err(reason) => return DeliveryOutcome::rejected(reason),
    };
    super::collab::revoke_approval(state, kind, sid);
    let snapshot = state.agents.snapshot();
    let Some(rec) = session_record(&snapshot, kind, sid) else {
        return DeliveryOutcome::rejected("notFound");
    };
    let Some(target) = messenger_for(state, rec, chats) else {
        return DeliveryOutcome::rejected("notFound");
    };
    if expected_state.is_some_and(|expected| expected != target.state) {
        return DeliveryOutcome::rejected("stateChanged");
    }
    if !expected_turn.matches(ExpectedTurn::from_record(rec)) {
        return DeliveryOutcome::rejected(if request.allow_wake {
            "stateChanged"
        } else {
            "notWorking"
        });
    }
    if let Some(expected) = request.expected_result_id.as_deref() {
        if !target.state.wakes() {
            return DeliveryOutcome::rejected("stateChanged");
        }
        if !valid_result(rec, expected) {
            return DeliveryOutcome::rejected("resultChanged");
        }
    }
    // Recheck supervision after the send gate. Only an idle note target may bypass confirmation.
    if !request.allow_wake
        && request.reply_context.is_some()
        && target.state == EffectiveState::Idle
        && collab::coordinating(state, kind, sid)
    {
        let mut request = request.clone();
        request.allow_wake = true;
        return deliver_planned(state, &request, chats, &target, rec, gate).await;
    }
    deliver_planned(state, request, chats, &target, rec, gate).await
}

async fn deliver_planned(
    state: &Arc<ServerState>,
    request: &MessageRequest,
    chats: &impl NativeChat,
    target: &AgentMessenger,
    rec: &Value,
    gate: tokio::sync::MutexGuard<'_, ()>,
) -> DeliveryOutcome {
    let store = &state.agent_controls;
    let id = &request.operation_id;
    let sid = &request.session_id;
    let kind = request.kind;
    let mut guard = Some(gate);
    let reserved = AtomicBool::new(false);
    let operation = |adapter, status: &str, wakes| Operation {
        wakes,
        transport: Some(adapter),
        id: id.clone(),
        kind,
        session_id: sid.clone(),
        phone_id: request.sender.surface().into(),
        generation: None,
        text: operation_text(request),
        files: request.attachments.clone(),
        expected_result_id: request.expected_result_id.clone(),
        status: status.into(),
        reason: None,
        turn_id: None,
    };
    // Reserve the receipt before a hook can consume the append.
    let journal_hook = request.allow_hook
        && request.queue_mode == QueueMode::Append
        && matches!(request.sender, Sender::Human { .. } | Sender::Agent { .. });
    let pure_hook = journal_hook
        && matches!(
            target.can_send(&request.sender),
            Ok(Transport::Lossless | Transport::Deny)
        );
    if pure_hook {
        if let Err(error) = store.begin(operation(Transport::hook(kind), "hookPending", false)) {
            log(&format!("cannot reserve hook receipt: {error:#}"));
            return DeliveryOutcome::rejected("controlUnknown");
        }
    }
    let initial_turn = ExpectedTurn::from_record(rec);
    let hook_reserved = AtomicBool::new(pure_hook);
    let hook_guard = || {
        if pure_hook {
            return Ok(());
        }
        // A native or terminal attempt may have outlived the turn it was steering.
        // Idle and ended sessions cannot rely on a future hook even when wake is allowed.
        let live_state = session_record(&state.agents.snapshot(), kind, sid).map(|live| {
            (
                effective_state(state, live).wakes(),
                initial_turn.matches(ExpectedTurn::from_record(live)),
            )
        });
        let refusal = match live_state {
            Some((false, true)) => None,
            Some((false, false)) if request.allow_wake => None,
            Some((false, false)) => Some("notWorking"),
            Some((true, _)) | None => Some(if request.allow_wake {
                "stateChanged"
            } else {
                "notWorking"
            }),
        };
        let has_receipt = reserved.load(Ordering::Relaxed);
        if let Some(reason) = refusal {
            if has_receipt {
                store.reject(id, reason).map_err(|error| {
                    log(&format!("cannot reject stale hook fallback: {error:#}"));
                    "controlUnknown"
                })?;
            }
            return Err(reason);
        }
        if has_receipt || journal_hook {
            let reservation = if has_receipt {
                store.fallback(id, Transport::hook(kind), "hookPending")
            } else {
                store.try_begin(operation(Transport::hook(kind), "hookPending", false))
            };
            match reservation {
                Ok(FallbackReservation::Reserved) => hook_reserved.store(true, Ordering::Relaxed),
                Ok(FallbackReservation::Busy) => unreachable!("hooks bypass pending sends"),
                Err(error) => {
                    log(&format!("cannot reserve hook fallback: {error:#}"));
                    return Err("controlUnknown");
                }
            }
        }
        Ok(())
    };
    let mut busy = false;
    let mut reserve = |adapter| {
        if busy {
            return Err(AdapterResult::NotSent("controlStarting".into()));
        }
        if target.state.wakes() && !wake_still_eligible(state, kind, sid) {
            if guard.is_some() {
                drop(guard.take());
            } else if let Err(error) = store.reject(id, "stateChanged") {
                log(&format!("cannot reject stale wake: {error:#}"));
                return Err(AdapterResult::Final(DeliveryOutcome::rejected(
                    "controlUnknown",
                )));
            }
            return Err(AdapterResult::Final(DeliveryOutcome::rejected(
                "stateChanged",
            )));
        }
        let status = if target.state == EffectiveState::Working
            || (target.state == EffectiveState::Parked && adapter != Transport::Rex)
        {
            "steering"
        } else {
            "queued"
        };
        let reservation = if guard.is_some() {
            let mut operation = operation(adapter, status, target.state.wakes());
            if kind == AgentKind::Pi && !target.pi_host {
                operation.generation = store.pi_generation(sid);
            }
            store.try_begin(operation)
        } else {
            store.fallback(id, adapter, status)
        };
        match reservation {
            Ok(FallbackReservation::Reserved) => {
                reserved.store(true, Ordering::Relaxed);
                // Keep same-ID retries behind the gate until a receipt exists.
                drop(guard.take());
                Ok(())
            }
            Ok(FallbackReservation::Busy) => {
                busy = true;
                Err(AdapterResult::NotSent("controlStarting".into()))
            }
            Err(error) => {
                log(&format!("cannot reserve delivery: {error:#}"));
                Err(AdapterResult::Unknown)
            }
        }
    };
    let mut outcome = target
        .send_with_hook_guard(request, &state.interject, hook_guard, |adapter| {
            let reservation = reserve(adapter);
            async move {
                if let Err(result) = reservation {
                    return result;
                }
                // Re-verify wake eligibility after reservation closes the window where a
                // competing TurnStart ran before the operation became cancellable (`queued`),
                // without clobbering an op already picked up by legacy Pi polling.
                if target.state.wakes() && !wake_still_eligible(state, kind, sid) {
                    let cancelled = match store.reject_if_queued(id, "stateChanged") {
                        Ok(true) => true,
                        Ok(false) => matches!(
                            store.existing(id),
                            Ok(Some(op)) if op.status == "rejected"
                        ),
                        Err(error) => {
                            log(&format!("cannot cancel stale wake: {error:#}"));
                            return AdapterResult::Unknown;
                        }
                    };
                    if cancelled {
                        return AdapterResult::Final(DeliveryOutcome::rejected("stateChanged"));
                    }
                }
                match deliver_immediate(state, request, chats, adapter, target, rec).await {
                    Ok(op) => match request_receipt(state, request, &op) {
                        DeliveryOutcome::Rejected { reason } if reason == "terminalLeftover" => {
                            AdapterResult::Leftover
                        }
                        // A turn transition invalidated the requested delivery mode.
                        DeliveryOutcome::Rejected { reason }
                            if (target.state.wakes() && reason == "stateChanged")
                                || (!request.allow_wake
                                    && matches!(
                                        reason.as_str(),
                                        "notWorking" | "stateChanged"
                                    )) =>
                        {
                            AdapterResult::Final(DeliveryOutcome::Rejected { reason })
                        }
                        // Only NotSent lets the router try another adapter, including a hook.
                        DeliveryOutcome::Rejected { reason } => AdapterResult::NotSent(reason),
                        outcome => AdapterResult::Final(outcome),
                    },
                    Err(error) => {
                        log(&format!("cannot confirm delivery: {error:#}"));
                        AdapterResult::Unknown
                    }
                }
            }
        })
        .await;
    let reserved = reserved.into_inner();
    let hook_queued = matches!(outcome, DeliveryOutcome::HookQueued { .. });
    if hook_reserved.load(Ordering::Relaxed) {
        if hook_queued {
            if let Err(error) = store.finish(id, "hookQueued", None) {
                log(&format!("cannot save hook receipt: {error:#}"));
                let transport = Transport::hook(kind);
                outcome = DeliveryOutcome::Unknown {
                    tier: transport.tier(),
                    transport: transport.name(),
                };
            }
        } else if matches!(outcome, DeliveryOutcome::Rejected { .. }) {
            if let Err(error) = store.reject(id, "queue") {
                log(&format!("cannot reject hook receipt: {error:#}"));
                outcome = DeliveryOutcome::rejected("controlUnknown");
            }
        }
    } else if reserved
        && matches!(&outcome, DeliveryOutcome::Rejected { reason } if reason == "controlStarting")
    {
        if let Err(error) = store.reject(id, "controlStarting") {
            log(&format!("cannot save busy fallback receipt: {error:#}"));
            outcome = DeliveryOutcome::rejected("controlUnknown");
        }
    }
    drop(guard);
    if reserved && !pure_hook {
        super::collab::control_operation_finished(state, kind, sid);
    }
    if hook_queued {
        state.collab_notify.notify_waiters();
        broadcast_agents_state(state);
    }
    outcome
}

fn pi_command(request: &MessageRequest, text: String, mode: PiSendMode) -> pi_host::Command {
    let sender_agent = match &request.sender {
        Sender::Agent {
            from_kind,
            from_session_id,
            from_title,
        } => Some(pi_host::PiAgentSender {
            kind: from_kind.as_str().into(),
            session_id: from_session_id.clone(),
            title: from_title.clone(),
        }),
        _ => None,
    };
    pi_host::Command::Send {
        session_id: request.session_id.clone(),
        operation_id: request.operation_id.clone(),
        text,
        files: request
            .attachments
            .iter()
            .map(|file| pi_host::PiFile {
                path: file.path.clone(),
                name: file.name.clone(),
                is_image: file.is_image,
            })
            .collect(),
        mode,
        no_wake: !request.allow_wake,
        sender_agent,
    }
}

fn record_native(state: &ServerState, id: &str, result: NativeDelivery) -> anyhow::Result<()> {
    let store = &state.agent_controls;
    match result {
        NativeDelivery::Delivered => store.confirm_mid_turn(id),
        NativeDelivery::Accepted => store.finish(id, "accepted", None),
        NativeDelivery::NotSent(reason) => store.reject(id, reason),
        NativeDelivery::Unknown => store.finish(id, "unknown", None),
    }
}

/// Only the original session's host can confirm a command, including before its reply.
pub(super) fn host_event(state: &ServerState, kind: AgentKind, sid: &str, id: &str, status: &str) {
    let store = &state.agent_controls;
    let Ok(Some(op)) = store.existing(id) else {
        return;
    };
    if op.kind != kind
        || op.session_id != sid
        || op.generation.is_some()
        || !matches!(
            op.transport,
            Some(Transport::DshHost | Transport::PiControl)
        )
    {
        return;
    }
    match status {
        "delivered" => {
            if let Err(error) = store.confirm_mid_turn(id) {
                log(&format!("cannot confirm host delivery: {error:#}"));
            }
        }
        "started" => {
            store.started(kind, sid, Some(id), None);
        }
        _ => {}
    }
}

/// The router has selected exactly one transport. Only the transport can classify submission.
async fn deliver_immediate(
    state: &Arc<ServerState>,
    request: &MessageRequest,
    chats: &impl NativeChat,
    adapter: Transport,
    target: &AgentMessenger,
    rec: &Value,
) -> anyhow::Result<Operation> {
    let store = &state.agent_controls;
    let id = &request.operation_id;
    let kind = request.kind;
    let sid = &request.session_id;
    let effective = target.state;
    let mid_turn = !effective.wakes();
    let text_only = matches!(
        adapter,
        Transport::Rex
            | Transport::CursorDesktop
            | Transport::AntigravityApp
            | Transport::AntigravityLs
    ) || (adapter == Transport::DshHost && !mid_turn);
    let mut text = if !text_only && request.reply_context.is_some() {
        request.visible_text_with_files(&[])
    } else {
        operation_text(request)
    };
    if request.reply_context.is_none()
        && !request.attachments.is_empty()
        && request.text.trim().is_empty()
    {
        text.truncate(text.trim_end().len());
    }
    if request.reply_context.is_none() && text_only {
        for file in &request.attachments {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&format!("Attached file: {} ({})", file.name, file.path));
        }
    }
    let owner = rec["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
    let legacy_pi = adapter == Transport::PiControl && !target.pi_host;
    let hosted = if let (Transport::CodexCli, Some(host)) = (adapter, &target.codex_host) {
        let prepared = host.prepare(chats.codex_homes(sid), sid).await;
        let expected = ExpectedTurn::from_record(rec);
        let current = state.agents.snapshot();
        let eligible = session_record(&current, kind, sid).is_some_and(|live| {
            effective_state(state, live) == EffectiveState::Idle
                && expected.matches(ExpectedTurn::from_record(live))
                && state
                    .agents
                    .codex_host(sid)
                    .is_some_and(|current| host.same_connection(&current))
        });
        match prepared {
            Ok(sender) if eligible => Some(sender),
            other => {
                store.reject_if_queued(id, other.err().unwrap_or("stateChanged"))?;
                return store
                    .existing(id)?
                    .ok_or_else(|| anyhow::anyhow!("control receipt disappeared"));
            }
        }
    } else {
        None
    };
    if !legacy_pi && adapter != Transport::Rex && !mid_turn {
        let turn_id =
            (adapter == Transport::AntigravityApp).then(|| uuid::Uuid::new_v4().to_string());
        if !store.dispatch_optional(id, turn_id.as_deref())? {
            return store
                .existing(id)?
                .ok_or_else(|| anyhow::anyhow!("control receipt disappeared"));
        }
    }
    match adapter {
        Transport::Rex => {
            let mode = match effective {
                EffectiveState::Idle => DeliveryMode::Idle,
                EffectiveState::Parked => DeliveryMode::Parked,
                EffectiveState::Working if !request.allow_wake => DeliveryMode::WorkingSteerNoWake,
                EffectiveState::Working => DeliveryMode::WorkingSteer,
                EffectiveState::WaitingHuman | EffectiveState::Ended => {
                    unreachable!("Rex is unavailable")
                }
            };
            let expected_turn = ExpectedTurn::from_record(rec);
            match terminal_owner(state, chats, request, mode, expected_turn) {
                Ok(pid) => {
                    return send_to_terminal(
                        state,
                        chats,
                        request,
                        pid,
                        &text,
                        mode,
                        expected_turn,
                    )
                    .await;
                }
                Err(reason) => store.reject(id, reason)?,
            }
        }
        Transport::PiControl if legacy_pi => {} // Only the legacy extension polls the journal.
        Transport::PiControl => {
            let mode = if mid_turn {
                PiSendMode::Steer
            } else {
                PiSendMode::Idle
            };
            let command = pi_command(request, text, mode);
            record_native(state, id, chats.send_pi_host(command).await)?;
        }
        Transport::AntigravityLs => {
            let result = match antigravity_surface(rec, owner) {
                Some(surface) => {
                    chats
                        .send_antigravity_ls(LsSendRequest {
                            session_id: sid,
                            operation_id: id,
                            text: &text,
                            strategy: if mid_turn {
                                DeliveryStrategy::NextInvocation
                            } else {
                                DeliveryStrategy::WhenIdle
                            },
                            surface,
                            owner_pid: owner,
                        })
                        .await
                }
                None => NativeDelivery::NotSent("nativeUnavailable"),
            };
            record_native(state, id, result)?;
        }
        Transport::CodexCli => {
            use codex_cli::CodexCliSend;
            let result = if let Some(sender) = hosted {
                sender.start(sid, id, &text, &request.attachments).await
            } else {
                let expected_turn_id = (mid_turn && !request.allow_wake)
                    .then(|| native_active_turn_id(rec))
                    .flatten();
                chats
                    .send_codex_cli(request, &text, effective, expected_turn_id)
                    .await
            };
            match result {
                CodexCliSend::Delivered { turn_id } if target.codex_host.is_some() => {
                    store.finish(id, "started", Some(turn_id))?
                }
                CodexCliSend::Delivered { .. } => store.confirm_mid_turn(id)?,
                CodexCliSend::NativeQueued { .. } => store.finish(id, "accepted", None)?,
                CodexCliSend::NotSent(reason) => store.reject(id, reason)?,
                CodexCliSend::Unknown => store.finish(id, "unknown", None)?,
            }
        }
        Transport::GrokRpc => {
            use grok_rpc::GrokSend;
            match chats.send_grok_rpc(request, &text, effective).await {
                GrokSend::Delivered { turn_id } if !mid_turn => {
                    store.finish(id, "started", Some(turn_id))?
                }
                GrokSend::Delivered { .. } => store.confirm_mid_turn(id)?,
                GrokSend::NativeQueued { .. } => store.finish(id, "accepted", None)?,
                GrokSend::NotSent(reason) => store.reject(id, reason)?,
                GrokSend::Unknown => store.finish(id, "unknown", None)?,
            }
        }
        Transport::CodexDesktop => {
            let native = crate::codex_desktop::Operation::Send {
                id: id.clone(),
                session_id: sid.clone(),
                text,
                files: request
                    .attachments
                    .iter()
                    .map(|file| file.path.clone())
                    .collect(),
            };
            let desktop = crate::codex_desktop::shared();
            let result = if !mid_turn {
                desktop.execute_idle(native).await
            } else if request.allow_wake {
                desktop.execute(native).await
            } else {
                desktop.execute_active(native).await
            };
            match result {
                Ok(result) if result["status"] == "queued" => {
                    store.finish(id, "desktopQueued", None)?
                }
                Ok(result) if result["transport"] == "queue" => {
                    store.finish(id, "desktopDelivered", None)?
                }
                Ok(_) if mid_turn => store.confirm_mid_turn(id)?,
                Ok(_) => store.finish(id, "accepted", None)?,
                Err(_) if crate::codex_desktop::actions::outcome_unknown(id) => {
                    store.finish(id, "unknown", None)?
                }
                Err(error) => store.reject(
                    id,
                    if error.contains("chat is no longer active") {
                        "notWorking"
                    } else if error.contains("chat started another turn") {
                        "stateChanged"
                    } else {
                        "nativeUnavailable"
                    },
                )?,
            }
        }
        Transport::CursorDesktop => match chats.send_cursor(sid, id, &text).await {
            crate::cursor_desktop::MessageResult::Started(turn_id) => {
                store.finish(id, "accepted", Some(turn_id.clone()))?;
                apply(
                    state,
                    kind,
                    sid,
                    LifecycleEvent::TurnStart,
                    Observation {
                        turn_id: Some(turn_id),
                        control_operation_id: Some(id.clone()),
                        ..Observation::default()
                    },
                    None,
                );
            }
            crate::cursor_desktop::MessageResult::Rejected(reason) => {
                store.reject(id, cursor_refusal(&reason))?
            }
            crate::cursor_desktop::MessageResult::Unknown => store.finish(id, "unknown", None)?,
        },
        Transport::AntigravityApp => match chats
            .send_antigravity(sid, &text, rec["cwd"].as_str())
            .await
        {
            AntigravitySend::Delivered => {}
            AntigravitySend::NotSent => store.reject(id, "nativeUnavailable")?,
            AntigravitySend::Unknown => store.finish(id, "unknown", None)?,
        },
        Transport::DshHost if mid_turn => {
            record_native(state, id, chats.steer_dsh(request, &text, owner).await)?;
        }
        Transport::DshHost => {
            let result = chats.send_dsh(sid, id, &text, owner).await;
            // A queued DSH prompt is proven by its own TurnStart.
            if result != NativeDelivery::Delivered {
                record_native(state, id, result)?;
            }
        }
        Transport::Lossless | Transport::Deny => unreachable!("hook transports use the queue"),
    }
    broadcast_agents_state(state);
    if adapter == Transport::CodexDesktop && !mid_turn && rec["desktop"]["connected"] == true {
        if let Some(session) = crate::codex_desktop::shared().session(sid) {
            observe_desktop(state, sid, &session);
        }
    }
    if mid_turn {
        return store
            .existing(id)?
            .ok_or_else(|| anyhow::anyhow!("control receipt disappeared"));
    }
    store.wait_for_submission(id, start_window(kind)).await
}

/// How long a message to an Antigravity conversation waits for the turn it starts to be announced
/// by that conversation's `PreInvocation` hook. The conversation wakes up on its own after the
/// sidecar delivered the message, so this is the model's start-up, not a network call.
const ANTIGRAVITY_START_WINDOW: Duration = Duration::from_secs(15);

/// How long a message waits for the turn it starts to be announced. A DeepSeek Harness session
/// that is not live is loaded from its history first, which is a matter of seconds.
const DSH_START_WINDOW: Duration = Duration::from_secs(15);

fn start_window(kind: AgentKind) -> Duration {
    match kind {
        AgentKind::Antigravity => ANTIGRAVITY_START_WINDOW,
        AgentKind::Dsh => DSH_START_WINDOW,
        _ => Duration::from_secs(5),
    }
}

// A native RPC or the terminal paste can outlive the conversation that owned the PID.
fn terminal_owner(
    state: &ServerState,
    chats: &impl NativeChat,
    request: &MessageRequest,
    mode: DeliveryMode,
    expected_turn: ExpectedTurn<'_>,
) -> Result<u32, &'static str> {
    let kind = request.kind;
    let sid = &request.session_id;
    let owner = state
        .agents
        .terminal_owner(kind, sid, request.expected_result_id.as_deref())
        .ok_or("stateChanged")?;
    let lifecycle = match owner.state {
        AgentState::Working => "working",
        AgentState::Idle => "idle",
        AgentState::Ended => "ended",
    };
    let effective = EffectiveState::resolve(
        lifecycle,
        state.registry.waiting_for_session(sid),
        owner.state != AgentState::Ended
            && kind == AgentKind::Antigravity
            && state.antigravity_trees.parked_for_wakeup(sid),
    );
    match mode {
        DeliveryMode::Idle => {
            if effective != EffectiveState::Idle {
                return Err("stateChanged");
            }
            if !owner.valid_failure_result {
                return Err("resultChanged");
            }
        }
        DeliveryMode::Parked => {
            if effective != EffectiveState::Parked
                || !matches!(owner.state, AgentState::Idle | AgentState::Working)
            {
                return Err("stateChanged");
            }
        }
        DeliveryMode::WorkingSteer | DeliveryMode::WorkingSteerNoWake => {
            if mode == DeliveryMode::WorkingSteerNoWake
                && (owner.state != AgentState::Working
                    || !expected_turn.matches(ExpectedTurn {
                        id: owner.active_turn_id.as_deref(),
                        gen: Some(owner.turn_gen),
                    }))
            {
                return Err("notWorking");
            }
            if effective == EffectiveState::WaitingHuman {
                return Err("stateChanged");
            }
            if !matches!(owner.state, AgentState::Idle | AgentState::Working) {
                return Err("stateChanged");
            }
        }
    }
    let pid = owner.pid.ok_or("terminalUnavailable")?;
    if owner.shares_process
        || (kind == AgentKind::Antigravity && chats.antigravity_presence_conflict(sid, pid))
    {
        return Err("terminalUnavailable");
    }
    Ok(pid)
}

/// Wakes stay cancellable until dispatch. Steers correlate the exact pasted prompt with
/// UserPromptSubmit without reserving a new turn.
async fn send_to_terminal(
    state: &Arc<ServerState>,
    chats: &impl NativeChat,
    request: &MessageRequest,
    pid: u32,
    text: &str,
    mode: DeliveryMode,
    expected_turn: ExpectedTurn<'_>,
) -> anyhow::Result<Operation> {
    use rex_terminal::Outcome;
    use sha2::{Digest, Sha256};

    let id = &request.operation_id;
    let kind = request.kind;
    let sid = &request.session_id;
    let store = &state.agent_controls;
    let steering = mode.steering();
    let correlate = steering && matches!(kind, AgentKind::Claude | AgentKind::Codex);
    let mut owner_error: Option<&'static str> = None;
    let outcome = rex_terminal::deliver(kind, pid, text, mode, || {
        let owner = terminal_owner(state, chats, request, mode, expected_turn);
        if owner != Ok(pid) {
            owner_error = owner
                .err()
                .filter(|code| matches!(*code, "notWorking" | "stateChanged"));
            return false;
        }
        if !steering {
            return store.dispatch(id, &uuid::Uuid::new_v4().to_string());
        }
        if !state.agents.has_active_session(kind, sid) {
            owner_error = Some("stateChanged");
            return false;
        }
        if correlate {
            let Some(prompt) = rex_terminal::sanitize(text) else {
                return false;
            };
            let hash = format!("{:x}", Sha256::digest(prompt.as_bytes()));
            return store.register_steering_prompt(kind, sid, id, &hash);
        }
        matches!(store.existing(id), Ok(Some(op)) if op.status == "steering")
    })
    .await;
    let confirmed = if correlate && matches!(outcome, Outcome::Submitted { .. }) {
        let window = Duration::from_millis(if cfg!(test) { 50 } else { 1500 });
        store.wait_for_steering_confirm(id, window).await
    } else {
        Ok(false)
    };
    store.clear_steering_prompt(id);
    match outcome {
        Outcome::Submitted { .. } => {
            if steering && !confirmed? {
                store.finish(id, "accepted", None)?;
            }
        }
        Outcome::NotSent(reason) => {
            if store
                .existing(id)?
                .is_some_and(|op| matches!(op.status.as_str(), "queued" | "steering"))
            {
                let code = owner_error.unwrap_or_else(|| reason.code());
                store.reject(id, code)?;
            }
        }
        Outcome::Left => store.reject(id, "terminalLeftover")?,
        Outcome::Unknown => store.finish(id, "unknown", None)?,
    }
    broadcast_agents_state(state);
    log(&format!(
        "terminal message to {} {sid}: {outcome:?}",
        kind.as_str()
    ));
    store.wait_for_submission(id, start_window(kind)).await
}

/// Matches the turn that an Agent's hook announces to the message that started it. The hook
/// cannot carry our operation's id, so the turn that starts while one message is waiting answers
/// it: the event takes the message's id and the turn id the daemon named at dispatch, which is
/// what [`ControlStore::started`] and the phone's follow look for. Claude, Codex and Grok hooks may
/// carry a turn id of their own, which is then the turn's; ours stands in for a missing one.
pub(super) fn claim_turn_start(
    state: &Arc<ServerState>,
    kind: AgentKind,
    session_id: &str,
    event: LifecycleEvent,
    observation: &mut Observation,
) {
    if event != LifecycleEvent::TurnStart
        || !matches!(
            kind,
            AgentKind::Antigravity | AgentKind::Claude | AgentKind::Grok | AgentKind::Codex
        )
    {
        return;
    }
    // Only Rex and the App sidecar reserve a turn id at dispatch. A manual turn during
    // LS discovery or Grok's session lookup does not acknowledge the pending RPC.
    if let Some(operation) = state
        .agent_controls
        .awaiting_start(kind, session_id)
        .filter(|operation| operation.turn_id.is_some())
    {
        observation.control_operation_id = Some(operation.id);
        if kind == AgentKind::Antigravity || observation.turn_id.is_none() {
            observation.turn_id = operation.turn_id;
            observation.synthetic_turn_id = true;
        }
    }
}

/// What the journal records as the sender of a message typed in the Mac's own console. No phone
/// ever has this id, so nothing in the phone gateway reacts to such a message.
const CONSOLE_SENDER: &str = "mac-console";
/// The same ceiling as a message from the phone.
const CONSOLE_MAX_CHARS: usize = 20_000;

/// Expose the shared send decision on every record and keep canMessage specific to wakes.
pub(super) fn mark_messageable(
    state: &Arc<ServerState>,
    snapshot: &mut Value,
    has_chat: &dyn Fn(AgentKind, &str) -> bool,
) {
    let Some(records) = snapshot.as_array_mut() else {
        return;
    };
    let probe = SendProbe::for_list(records.iter());
    for rec in records.iter_mut() {
        let can = preview_send(state, rec, has_chat, probe.as_ref());
        if can.ok && effective_state(state, rec).wakes() {
            rec["canMessage"] = Value::Bool(true);
        }
        rec["canInterject"] = serde_json::json!(can);
    }
}

/// Explain a rejected native message to the console or its source IM channel.
pub(super) fn message_refusal(reason: &str, lang: crate::i18n::Lang) -> String {
    use crate::i18n::Lang::{En, Zh};
    match (reason, lang) {
        ("conflict", Zh) => "这条消息已有一次处理中的发送记录，请先查看原会话确认后再发。".into(),
        ("conflict", En) => "An earlier send for this message is already recorded. Check the original session before sending again.".into(),
        (CHAT_NOT_LOADED, Zh) => "Cursor 里没有打开这个聊天，没有发送。请先在 Cursor 里打开它，再试一次。".into(),
        (CHAT_NOT_LOADED, En) => "Cursor has not opened this chat in any window, so nothing was sent. Open it in Cursor and try again.".into(),
        ("nativeUnavailable" | "idleUnsupported" | "desktopDisconnected", Zh) => "原会话的消息通道暂不可用，没有发送。请在 Agent 中打开原会话后重试。".into(),
        ("nativeUnavailable" | "idleUnsupported" | "desktopDisconnected", En) => "The original session’s message channel is unavailable. Open the session in the Agent and try again.".into(),
        ("stateChanged" | "resultChanged", Zh) => "这个聊天此刻不空闲（正在运行、等你确认，或有排队的消息），没有发送。".into(),
        ("stateChanged" | "resultChanged", En) => "This chat is not idle right now (it is running, waiting for you, or has a queued message), so nothing was sent.".into(),
        ("controlStarting", Zh) => "上一条消息还在等 Agent 开始运行，请稍候再发。".into(),
        ("controlStarting", En) => "The previous message is still waiting for the Agent to start. Try again in a moment.".into(),
        ("terminalUnavailable", Zh) => "没能操作这个会话所在的终端（Rex 没有响应，或终端里运行的已不是这个 Agent），没有发送。".into(),
        ("terminalUnavailable", En) => "The terminal of this session could not be used (Rex did not answer, or the terminal no longer runs this Agent), so nothing was sent.".into(),
        ("terminalNotReady", Zh) => "Agent 的输入框此刻没有就绪（它正在运行、在等你确认，或在显示菜单），没有发送。".into(),
        ("terminalNotReady", En) => "The Agent’s input box is not ready right now (it is running, waiting for you, or showing a menu), so nothing was sent.".into(),
        ("terminalDraft", Zh) => "终端的输入框里有一段无法安全保留的草稿，为免覆盖它，没有发送。".into(),
        ("terminalDraft", En) => "The terminal’s input box holds a draft that cannot be kept safely, so nothing was sent to avoid overwriting it.".into(),
        ("terminalRefusedText", Zh) => "这条消息不能原样打进终端（为空、超过 8000 字，或以 / 之类 Agent 会当成命令的字符开头），没有发送。".into(),
        ("terminalRefusedText", En) => "This message cannot be typed into the terminal as it is (empty, longer than 8000 characters, or starting with a character such as / that the Agent takes for a command), so nothing was sent.".into(),
        ("queueChanged", Zh) => "排队中的消息在你编辑期间已被 Agent 读取或修改，未发送。".into(),
        ("queueChanged", En) => "The queued message changed or was already read by the Agent while you were editing, so nothing was sent.".into(),
        ("terminalLeftover", Zh) => "消息已经打进终端的输入框，但没能确认发送，也没能清掉。请到终端里查看输入框。".into(),
        ("terminalLeftover", En) => "The message was typed into the terminal’s input box, but it could not be sent or cleared. Check the input box in the terminal.".into(),
        ("notFound", Zh) => "找不到这个会话，没有发送。".into(),
        ("notFound", En) => "This session cannot be found, so nothing was sent.".into(),
        ("empty", Zh) => "没有可发送的内容。".into(),
        ("empty", En) => "There is nothing to send.".into(),
        ("tooLong", Zh) => format!("消息太长（上限 {CONSOLE_MAX_CHARS} 字），没有发送。"),
        ("tooLong", En) => format!("The message is too long (limit {CONSOLE_MAX_CHARS} characters), so nothing was sent."),
        (other, Zh) => format!("没有发送（{other}）。"),
        (other, En) => format!("Nothing was sent ({other})."),
    }
}

/// The words for an answer that may or may not have reached the chat.
pub(super) fn message_unknown(lang: crate::i18n::Lang) -> String {
    match lang {
        crate::i18n::Lang::Zh => "消息可能已经发出。请先检查 Agent 里的原会话，再决定要不要再发一条。".into(),
        crate::i18n::Lang::En => "The message may have been sent. Check the original session in the Agent before sending another.".into(),
    }
}

/// Keep the Desktop operation ID so the legacy IPC adapter can replay its durable receipt.
pub(super) async fn desktop_operation(
    state: &Arc<ServerState>,
    operation: crate::codex_desktop::Operation,
) -> Result<Value, String> {
    let crate::codex_desktop::Operation::Send {
        id,
        session_id,
        text,
        files,
    } = operation
    else {
        return crate::codex_desktop::shared().execute(operation).await;
    };
    let lang = Lang::current();
    let files = crate::cli::file_attachment::resolve(&files, lang)?;
    let mut request = MessageRequest::new(
        AgentKind::Codex,
        &session_id,
        Sender::human(CONSOLE_SENDER),
        &text,
        files,
    );
    request.operation_id = id;
    let receipt = console_receipt(deliver(state, &request, &LiveChats).await, lang);
    if let Some(message) = receipt["message"].as_str() {
        return Err(message.into());
    }
    Ok(receipt)
}

/// The console keeps its draft on rejected or uncertain delivery.
pub(super) async fn send_from_console(
    state: &Arc<ServerState>,
    message: ConsoleMessage,
) -> Result<Value, String> {
    send_from_console_with(state, message, &LiveChats, crate::i18n::Lang::current()).await
}

pub(super) async fn send_from_console_with(
    state: &Arc<ServerState>,
    message: ConsoleMessage,
    chats: &impl NativeChat,
    lang: crate::i18n::Lang,
) -> Result<Value, String> {
    let rejected = |reason: &str| {
        Ok(
            json!({"status": "rejected", "reason": reason, "message": message_refusal(reason, lang)}),
        )
    };
    if message.id.is_empty() || message.id.len() > 128 {
        return Err("Invalid operation ID".into());
    }
    if message.text.trim().is_empty() && message.files.is_empty() {
        return rejected("empty");
    }
    if message.text.chars().count() > CONSOLE_MAX_CHARS {
        return rejected("tooLong");
    }
    let mut request = MessageRequest::new(
        message.kind,
        &message.session_id,
        Sender::human(CONSOLE_SENDER),
        &message.text,
        message.files,
    );
    request.operation_id = operation_id(CONSOLE_SENDER, &message.id);
    Ok(console_receipt(deliver(state, &request, chats).await, lang))
}

pub(super) fn console_receipt(outcome: DeliveryOutcome, lang: Lang) -> Value {
    match outcome {
        DeliveryOutcome::Unknown { .. } => {
            json!({"status":"unknown","message":message_unknown(lang)})
        }
        DeliveryOutcome::Rejected { reason } if reason == "terminalLeftover" => {
            json!({"status":"unknown","reason":reason,"message":message_refusal("terminalLeftover",lang)})
        }
        DeliveryOutcome::Rejected { reason }
            if matches!(
                reason.as_str(),
                "controlUnknown" | "conflict" | "interrupted" | "desktopUnknown"
            ) =>
        {
            json!({"status":"unknown","message":message_unknown(lang)})
        }
        DeliveryOutcome::Rejected { reason } => {
            json!({"status":"rejected","reason":reason,"message":message_refusal(&reason,lang)})
        }
        _ => json!({"status":"accepted","delivery":outcome}),
    }
}

pub(super) fn valid_result(rec: &Value, id: &str) -> bool {
    !id.is_empty()
        && rec["lastTurnResult"]["id"] == id
        && matches!(
            rec["lastTurnResult"]["outcome"].as_str(),
            Some("failed" | "incomplete")
        )
}

pub(super) fn apply(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: &str,
    event: LifecycleEvent,
    observation: Observation,
    cwd: Option<String>,
) {
    apply_inner(state, kind, sid, event, observation, cwd, false);
}

/// Applies a deferred lifecycle transition only if the session is still active inside the
/// `routing` lock, preventing an asynchronous settlement from racing explicit force-close or
/// `SessionEnd` and reviving an ended record.
pub(super) fn apply_if_active(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: &str,
    event: LifecycleEvent,
    observation: Observation,
    cwd: Option<String>,
) {
    apply_inner(state, kind, sid, event, observation, cwd, true);
}

fn apply_inner(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: &str,
    event: LifecycleEvent,
    observation: Observation,
    cwd: Option<String>,
    require_active: bool,
) {
    let started_control = state
        .agent_controls
        .started(
            kind,
            sid,
            observation.control_operation_id.as_deref(),
            observation.turn_id.as_deref(),
        )
        .and_then(|operation| operation.started_control());
    if state.closing.load(Ordering::SeqCst) {
        return;
    }
    let ended_while_working =
        event == LifecycleEvent::SessionEnd && state.agents.session_working(kind, sid);
    let failed = observation
        .result
        .as_ref()
        .is_some_and(|r| r.outcome.needs_attention());
    let (applied, turn_end_outcome) = {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        if require_active && !state.agents.has_active_session(kind, sid) {
            return;
        }
        let applied =
            state
                .agents
                .apply_observed(kind, event, sid, None, cwd, 0, Some(&observation));
        if applied.accepted {
            state.close_coord.invalidate_probe(kind, sid);
        }
        // Publish TurnEnd notices under the same routing lock as the working->idle transition.
        let outcome = if applied.accepted && event == LifecycleEvent::TurnEnd {
            super::collab::turn_ended_under_routing(state, &mut routing, kind, sid, failed)
        } else {
            super::collab::TurnEndOutcome::default()
        };
        (applied, outcome)
    };
    if turn_end_outcome.notified {
        super::collab::notify_update(state);
    }
    let reported = if !applied.accepted {
        false
    } else if event == LifecycleEvent::TurnEnd {
        super::collab::on_turn_end_auto_close_check(state, kind, sid);
        turn_end_outcome.reported
    } else {
        super::collab::observe_lifecycle(state, kind, sid, event, failed || ended_while_working)
    };
    if applied.changed {
        state.agents.persist();
        inbox::refresh_note_modes(state);
        if applied.accepted {
            state
                .activity_timeline
                .record(kind, sid, event, None, failed, super::now_ms());
            state.watch.notify.notify_one();
        } else {
            state.collab_notify.notify_waiters();
        }
    }
    if applied.accepted && event == LifecycleEvent::TurnStart {
        state.agent_controls.cancel_unsubmitted(kind, sid);
    }
    if applied.accepted && event == LifecycleEvent::TurnEnd {
        release_todo_claims(kind, sid);
    }
    if applied.accepted || event == LifecycleEvent::TurnEnd && started_control.is_some() {
        if !reported {
            failure_confirmation::observe(state, kind, sid, event);
        }
        if let Some(gateway) = ios_gateway(state) {
            gateway.agent_event(AgentEventInfo {
                agent_key: ios_agents::agent_key(kind, sid),
                event: ios_agents::event_kind(event),
                failed: observation
                    .result
                    .as_ref()
                    .is_some_and(|result| result.outcome == TurnOutcome::Failed),
                result: state.agents.last_turn_result(kind, sid),
                started_control,
            });
        }
    }
}

pub(super) fn observe_desktop(
    state: &Arc<ServerState>,
    sid: &str,
    session: &crate::codex_desktop::Session,
) {
    if !session.connected {
        return;
    }
    let Some(meta) = session.meta.as_ref() else {
        return;
    };
    let turns = crate::codex_desktop::protocol::turns(&session.state);
    if let Some(turn) = turns.last() {
        if let Some((event, mut observation)) = desktop_observation(turn) {
            // The App preserves our UUID separately from the server-generated message id.
            let ids: Vec<&str> = turn["params"]["clientUserMessageId"]
                .as_str()
                .into_iter()
                .chain(
                    crate::codex_desktop::protocol::entities(&turn["items"])
                        .into_iter()
                        .filter(|item| item["type"] == "userMessage")
                        .flat_map(|item| {
                            [
                                item["id"].as_str(),
                                item["clientId"].as_str(),
                                item["clientUserMessageId"].as_str(),
                            ]
                        })
                        .flatten(),
                )
                .collect();
            observation.control_operation_id =
                state
                    .agent_controls
                    .message_operation(AgentKind::Codex, sid, &ids);
            if event == LifecycleEvent::TurnEnd {
                // The canonical latest turn is also proof of a fast new round missed between polls.
                let start = Observation {
                    turn_id: observation.turn_id.clone(),
                    control_operation_id: observation.control_operation_id.clone(),
                    ..Observation::default()
                };
                apply(
                    state,
                    AgentKind::Codex,
                    sid,
                    LifecycleEvent::TurnStart,
                    start,
                    Some(meta.cwd.clone()),
                );
            }
            apply(
                state,
                AgentKind::Codex,
                sid,
                event,
                observation,
                Some(meta.cwd.clone()),
            );
        }
    } else {
        let active = session.active();
        let was_working = state.agents.session_working(AgentKind::Codex, sid);
        state
            .agents
            .update_desktop(sid, &meta.title, &meta.cwd, active);
        if active && !was_working {
            super::notify_working_resumed(state, AgentKind::Codex, sid);
        }
    }
    if let Some(superseded) = state.agents.annotate_desktop_manual(
        sid,
        &meta.title,
        meta.manual_title.as_deref(),
        &meta.cwd,
    ) {
        state.agents.persist();
        broadcast_agents_state(state);
        state.watch.notify.notify_one();
        inbox::notify_session_title_changed(state, AgentKind::Codex, sid, Some(&superseded));
        if let Some(gateway) = ios_gateway(state) {
            gateway.refresh_agents_now(ios_agents::agent_key(AgentKind::Codex, sid));
        }
    }
}

fn desktop_observation(turn: &Value) -> Option<(LifecycleEvent, Observation)> {
    let id = turn["turnId"].as_str()?.to_owned();
    let status = turn["status"].as_str()?;
    let event = if status == "inProgress" {
        LifecycleEvent::TurnStart
    } else {
        LifecycleEvent::TurnEnd
    };
    let outcome = match status {
        "inProgress" => None,
        "completed" => Some(TurnOutcome::Completed),
        "failed" => Some(TurnOutcome::Failed),
        "interrupted" => Some(TurnOutcome::Interrupted),
        _ => Some(TurnOutcome::Unknown),
    };
    let result = outcome.map(|outcome| TurnResult {
        notify: (outcome == TurnOutcome::Completed)
            .then(|| {
                crate::codex_desktop::protocol::entities(&turn["items"])
                    .into_iter()
                    .rev()
                    .find(|item| {
                        matches!(
                            item["type"].as_str(),
                            Some("agentMessage" | "assistantMessage")
                        )
                    })
                    .and_then(|item| item["text"].as_str())
                    .and_then(crate::agents::codex_heartbeat::parse)
                    .map(|output| output.notify)
            })
            .flatten(),
        source: Some("codexDesktop".into()),
        id: String::new(),
        outcome,
        turn_id: Some(id.clone()),
        reason: (outcome == TurnOutcome::Failed).then(|| "runtime_error".into()),
        summary: turn["error"]["message"]
            .as_str()
            .map(|s| s.chars().filter(|c| !c.is_control()).take(320).collect()),
        at: 0,
    });
    Some((
        event,
        Observation {
            turn_id: Some(id),
            result,
            ..Observation::default()
        },
    ))
}

#[cfg(test)]
pub(super) mod tests;
