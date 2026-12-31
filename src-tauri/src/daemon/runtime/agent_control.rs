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
pub(super) mod tests {
    use super::*;
    use crate::cursor_desktop::MessageResult;
    use crate::i18n::Lang;
    use std::sync::Mutex as StdMutex;

    /// The native chats, existing only in the test: they record what they are asked to send and
    /// answer with whatever the test queued. Nothing here can reach a real Cursor or Antigravity.
    struct Chat {
        native: Option<NativeDelivery>,
        calls: StdMutex<Vec<(Call, String)>>,
        exists: bool,
        reply: StdMutex<Option<MessageResult>>,
        sent: StdMutex<Vec<(String, String, String)>>,
        /// Whether an Antigravity conversation can be messaged, and what the route answers.
        antigravity_exists: bool,
        switch_after_ls: bool,
        pause_ls: Option<tokio::sync::Notify>,
        turn_on_ls_lookup: Option<Arc<ServerState>>,
        turn_on_ls_send: Option<Arc<ServerState>>,
        pause_codex: Option<tokio::sync::Notify>,
        homes: Vec<std::path::PathBuf>,
        #[cfg(unix)]
        host_calls: Arc<StdMutex<Vec<Value>>>,
        rotate_on_grok_send: Option<Arc<ServerState>>,
        antigravity_reply: StdMutex<Option<AntigravitySend>>,
        antigravity_sent: StdMutex<Vec<(String, String, Option<String>)>>,
        /// Whether a DeepSeek Harness host is connected, and what it answers.
        dsh_exists: bool,
        dsh_reply: StdMutex<Option<crate::dsh_host::Delivery>>,
        dsh_sent: StdMutex<Vec<DshSent>>,
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        DshSteer,
        Pi(PiSendMode),
        Antigravity(DeliveryStrategy, SurfaceHint, Option<u32>),
        Codex(EffectiveState, Option<String>),
        CodexProbe(bool, Option<String>),
        Grok(EffectiveState),
    }

    /// One message put to a DeepSeek Harness host: session, operation, text, owner process.
    type DshSent = (String, String, String, Option<u32>);

    impl Chat {
        fn new(exists: bool, reply: Option<MessageResult>) -> Self {
            Self {
                native: None,
                calls: Default::default(),
                exists,
                reply: StdMutex::new(reply),
                sent: Default::default(),
                antigravity_exists: false,
                switch_after_ls: false,
                pause_ls: None,
                turn_on_ls_lookup: None,
                turn_on_ls_send: None,
                pause_codex: None,
                homes: Vec::new(),
                #[cfg(unix)]
                host_calls: Default::default(),
                rotate_on_grok_send: None,
                antigravity_reply: StdMutex::new(None),
                antigravity_sent: Default::default(),
                dsh_exists: false,
                dsh_reply: StdMutex::new(None),
                dsh_sent: Default::default(),
            }
        }
        fn native(answer: NativeDelivery) -> Self {
            Self {
                native: Some(answer),
                ..Self::new(false, None)
            }
        }
        fn record(&self, via: Call, text: &str) -> NativeDelivery {
            self.calls.lock().unwrap().push((via, text.into()));
            self.native.expect("unexpected native send")
        }
        fn antigravity(mut self, exists: bool, reply: Option<AntigravitySend>) -> Self {
            self.antigravity_exists = exists;
            self.antigravity_reply = StdMutex::new(reply);
            self
        }
        fn dsh(mut self, exists: bool, reply: Option<crate::dsh_host::Delivery>) -> Self {
            self.dsh_exists = exists;
            self.dsh_reply = StdMutex::new(reply);
            self
        }
        fn sent(&self) -> Vec<(String, String, String)> {
            self.sent.lock().unwrap().clone()
        }
        fn antigravity_sent(&self) -> Vec<(String, String, Option<String>)> {
            self.antigravity_sent.lock().unwrap().clone()
        }
        fn dsh_sent(&self) -> Vec<DshSent> {
            self.dsh_sent.lock().unwrap().clone()
        }
    }

    impl NativeChat for Chat {
        fn dsh_can_steer(&self) -> bool {
            self.native.is_some()
        }
        async fn steer_dsh(
            &self,
            _: &MessageRequest,
            text: &str,
            _: Option<u32>,
        ) -> NativeDelivery {
            self.record(Call::DshSteer, text)
        }

        fn pi_host_available(&self, _: &str) -> bool {
            self.native.is_some()
        }
        async fn send_pi_host(&self, command: pi_host::Command) -> NativeDelivery {
            let pi_host::Command::Send { mode, text, .. } = command else {
                panic!("expected a message")
            };
            self.record(Call::Pi(mode), &text)
        }

        fn antigravity_presence_conflict(&self, _: &str, _: u32) -> bool {
            self.switch_after_ls && !self.calls.lock().unwrap().is_empty()
        }
        fn antigravity_ls_available(
            &self,
            surface: SurfaceHint,
            sid: &str,
            owner: Option<u32>,
        ) -> bool {
            if let Some(state) = &self.turn_on_ls_lookup {
                turn_starts(state, AgentKind::Antigravity, sid, None);
            }
            self.native.is_some() && (surface == SurfaceHint::App || owner.is_some())
        }
        async fn send_antigravity_ls(&self, request: LsSendRequest<'_>) -> NativeDelivery {
            if let Some(pause) = &self.pause_ls {
                pause.notified().await;
            }
            if let Some(state) = &self.turn_on_ls_send {
                turn_starts(state, AgentKind::Antigravity, request.session_id, None);
            }
            self.record(
                Call::Antigravity(request.strategy, request.surface, request.owner_pid),
                request.text,
            )
        }

        fn codex_homes(&self, _: &str) -> Vec<std::path::PathBuf> {
            self.homes.clone()
        }
        fn codex_cli_available(&self, _: &str) -> bool {
            self.native.is_some()
        }
        async fn probe_codex_cli(
            &self,
            sid: &str,
            steer: bool,
            expected_turn_id: Option<&str>,
        ) -> Result<(), &'static str> {
            match self.record(
                Call::CodexProbe(steer, expected_turn_id.map(str::to_owned)),
                sid,
            ) {
                NativeDelivery::NotSent(reason) => Err(reason),
                NativeDelivery::Delivered => Ok(()),
                _ => panic!("unexpected probe response"),
            }
        }
        async fn send_codex_cli(
            &self,
            _: &MessageRequest,
            text: &str,
            state: EffectiveState,
            expected_turn_id: Option<&str>,
        ) -> codex_cli::CodexCliSend {
            use codex_cli::CodexCliSend;
            if let Some(pause) = &self.pause_codex {
                pause.notified().await;
            }
            match self.record(
                Call::Codex(state, expected_turn_id.map(str::to_owned)),
                text,
            ) {
                NativeDelivery::Delivered => CodexCliSend::Delivered {
                    turn_id: "active".into(),
                },
                NativeDelivery::Accepted => CodexCliSend::NativeQueued {
                    queue_id: "queued".into(),
                },
                NativeDelivery::Unknown => CodexCliSend::Unknown,
                NativeDelivery::NotSent(reason) => CodexCliSend::NotSent(reason),
            }
        }

        fn grok_rpc_available(&self, _: &str) -> bool {
            self.native.is_some()
        }
        async fn send_grok_rpc(
            &self,
            _: &MessageRequest,
            text: &str,
            state: EffectiveState,
        ) -> grok_rpc::GrokSend {
            use grok_rpc::GrokSend;
            if let Some(server) = &self.rotate_on_grok_send {
                in_rex(server, AgentKind::Grok, "new", REX_PID);
            }
            match self.record(Call::Grok(state), text) {
                NativeDelivery::Delivered => GrokSend::Delivered {
                    turn_id: "turn".into(),
                },
                NativeDelivery::Accepted => GrokSend::NativeQueued {
                    turn_id: "queued".into(),
                },
                NativeDelivery::Unknown => GrokSend::Unknown,
                NativeDelivery::NotSent(reason) => GrokSend::NotSent(reason),
            }
        }

        fn available(&self, kind: AgentKind, _session_id: &str) -> bool {
            match kind {
                AgentKind::Cursor => self.exists,
                AgentKind::Antigravity => self.antigravity_exists,
                AgentKind::Dsh => self.dsh_exists,
                _ => false,
            }
        }

        async fn send_dsh(
            &self,
            session_id: &str,
            operation_id: &str,
            text: &str,
            owner_pid: Option<u32>,
        ) -> crate::dsh_host::Delivery {
            self.dsh_sent.lock().unwrap().push((
                session_id.into(),
                operation_id.into(),
                text.into(),
                owner_pid,
            ));
            self.dsh_reply
                .lock()
                .unwrap()
                .take()
                .expect("the test queued no answer for this DeepSeek Harness send")
        }

        async fn send_cursor(&self, session_id: &str, id: &str, text: &str) -> MessageResult {
            self.sent
                .lock()
                .unwrap()
                .push((session_id.into(), id.into(), text.into()));
            self.reply
                .lock()
                .unwrap()
                .take()
                .expect("the test queued no answer for this send")
        }

        async fn send_antigravity(
            &self,
            session_id: &str,
            text: &str,
            directory: Option<&str>,
        ) -> AntigravitySend {
            self.antigravity_sent.lock().unwrap().push((
                session_id.into(),
                text.into(),
                directory.map(str::to_string),
            ));
            self.antigravity_reply
                .lock()
                .unwrap()
                .take()
                .expect("the test queued no answer for this Antigravity send")
        }
    }

    fn state(directory: &std::path::Path) -> Arc<ServerState> {
        super::super::test_state(directory)
    }

    pub(in super::super) fn wake_chats() -> impl NativeChat {
        Chat::native(NativeDelivery::Delivered)
    }

    pub(in super::super) fn unavailable_chats() -> impl NativeChat {
        Chat::new(false, None)
    }

    pub(in super::super) fn cache_cursor_chat(sid: &str) {
        CHAT_ANSWERS
            .lock()
            .unwrap()
            .insert(format!("cursor:{sid}"), (std::time::Instant::now(), true));
    }

    #[cfg(unix)]
    mod hosted_cli {
        use super::*;
        use crate::agents::registry::EndReason;
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::UnixListener;
        use tokio_tungstenite::tungstenite::Message as Frame;

        impl Chat {
            fn listen(
                &mut self,
                home: &std::path::Path,
                behavior: &'static str,
                state: &Arc<ServerState>,
            ) -> Arc<tokio::sync::Notify> {
                let state = state.clone();
                let closed = Arc::new(tokio::sync::Notify::new());
                let signal = closed.clone();
                self.homes.push(home.into());
                let dir = home.join("app-server-control");
                std::fs::create_dir_all(&dir).unwrap();
                let listener = UnixListener::bind(dir.join("app-server-control.sock")).unwrap();
                let calls = self.host_calls.clone();
                tokio::spawn(async move {
                    while let Ok((stream, _)) = listener.accept().await {
                        let calls = calls.clone();
                        let state = state.clone();
                        let signal = signal.clone();
                        tokio::spawn(async move {
                            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                            let mut client = Value::Null;
                            while let Some(Ok(Frame::Text(text))) = ws.next().await {
                                let request: Value = serde_json::from_str(&text).unwrap();
                                let method = request["method"].as_str().unwrap();
                                let params = &request["params"];
                                calls.lock().unwrap().push(request.clone());
                                let result = match method {
                                    "initialize" => json!({}),
                                    "initialized" => continue,
                                    "thread/loaded/list" if params["cursor"].is_null() => {
                                        json!({"data":["other"],"nextCursor":"next"})
                                    }
                                    "thread/loaded/list" => json!({"data":["hosted"]}),
                                    "thread/read" => {
                                        if behavior == "new-turn"
                                            && state
                                                .close_coord
                                                .active_delivery_count(AgentKind::Codex, "hosted")
                                                == 1
                                        {
                                            assert!(!state
                                                .agents
                                                .is_approved_end(AgentKind::Codex, "hosted"));
                                            turn_starts(
                                                &state,
                                                AgentKind::Codex,
                                                "hosted",
                                                Some("manual"),
                                            );
                                        }
                                        let status = match behavior {
                                            "quota" | "running" | "lost" => "systemError",
                                            "notLoaded" | "active" => behavior,
                                            _ => "idle",
                                        };
                                        json!({"thread":{"id":"hosted","originator":"codex-tui","source":"vscode","status":{"type":status},"canAcceptDirectInput":true}})
                                    }
                                    "thread/turns/list" => {
                                        if behavior == "early-unload" {
                                            let event = json!({"method":"thread/status/changed","params":{"threadId":"hosted","status":{"type":"notLoaded"}}});
                                            ws.send(Frame::Text(event.to_string().into()))
                                                .await
                                                .unwrap();
                                        }
                                        let status = match behavior {
                                            "quota" | "lost" => "failed",
                                            "running" => "inProgress",
                                            _ => "completed",
                                        };
                                        json!({"data":[{"id":"old","status":status}]})
                                    }
                                    "turn/start" => {
                                        if behavior == "disconnect" {
                                            return;
                                        }
                                        client = params["clientUserMessageId"].clone();
                                        json!({"turn":{"id":"new"}})
                                    }
                                    "thread/items/list" => {
                                        if behavior == "mismatch" {
                                            client = json!("someone-else");
                                        }
                                        json!({"data":[{"turnId":"new","item":{"type":"userMessage","clientId":client}}]})
                                    }
                                    _ => panic!("unexpected method {method}"),
                                };
                                let response = json!({"id":request["id"],"result":result});
                                ws.send(Frame::Text(response.to_string().into()))
                                    .await
                                    .unwrap();
                                if method == "thread/turns/list" && behavior == "lost" {
                                    break;
                                }
                                if method == "turn/start"
                                    || (method == "thread/turns/list" && behavior == "unload")
                                {
                                    let status = if behavior == "unload" {
                                        "notLoaded"
                                    } else {
                                        "idle"
                                    };
                                    let event = json!({"method":"thread/status/changed","params":{"threadId":"hosted","status":{"type":status}}});
                                    ws.send(Frame::Text(event.to_string().into()))
                                        .await
                                        .unwrap();
                                }
                            }
                            signal.notify_one();
                        });
                    }
                });
                closed
            }

            fn count(&self, method: &str) -> usize {
                self.host_calls
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|v| v["method"] == method)
                    .count()
            }
        }

        async fn sweep(
            state: &ServerState,
            chat: &Chat,
            now: u64,
        ) -> Vec<(AgentKind, String, EndReason)> {
            let mut ended = Vec::new();
            let hosts = watch_expiring_codex(&state.agents, now, chat).await;
            state.agents.ttl_sweep_at(now, hosts, &mut ended);
            ended
        }

        fn idle(state: &ServerState, sid: &str) {
            state.agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::SessionStart,
                sid,
                None,
                None,
                1,
            );
        }

        #[tokio::test]
        async fn issue45_quota_failed_host_survives_four_hours_and_starts_the_same_thread_once() {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let state = state(dir.path());
            let mut chat = Chat::new(false, None);
            chat.listen(dir.path(), "quota", &state);
            let kind = AgentKind::Codex;
            let sid = "hosted";
            state
                .agents
                .upsert_working(AgentKind::Claude, "parent", None, None);
            state
                .agents
                .apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 1);
            state
                .agents
                .set_supervisor(kind, sid, AgentKind::Claude, "parent")
                .unwrap();
            let failed = serde_json::from_value(json!({"turnId":"old","result":{"turnId":"old","outcome":"failed","reason":"quota"}})).unwrap();
            state.agents.apply_observed(
                kind,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                2,
                Some(&failed),
            );
            assert_eq!(record(&state, sid)["lastTurnResult"]["outcome"], "failed");
            for now in [3603, 14402] {
                let ended = sweep(&state, &chat, now).await;
                assert!(ended.is_empty(), "t={now} ended={ended:?}");
                assert!(state.agents.codex_host(sid).unwrap().live());
                assert_eq!(
                    state.agents.supervisor_of(kind, sid),
                    Some((AgentKind::Claude, "parent".into()))
                );
            }
            assert_eq!(chat.count("initialize"), 1);
            let request = MessageRequest::new(kind, sid, Sender::human("test"), "continue", vec![]);
            assert!(matches!(
                deliver(&state, &request, &chat).await,
                DeliveryOutcome::Delivered {
                    woke: true,
                    transport: "codexCli",
                    ..
                }
            ));
            assert_eq!(chat.count("turn/start"), 1);
            assert_eq!(chat.count("thread/resume"), 0);
            let calls = chat.host_calls.lock().unwrap();
            let start = calls.iter().find(|c| c["method"] == "turn/start").unwrap();
            assert_eq!(start["params"]["threadId"], sid);
            assert_eq!(start["params"]["clientUserMessageId"], request.operation_id);
        }

        #[tokio::test]
        async fn issue45_ineligible_hosts_expire_and_reject_delivery() {
            for behavior in [
                "active",
                "notLoaded",
                "running",
                "ambiguous",
                "unload",
                "lost",
            ] {
                let dir = tempfile::tempdir_in("/tmp").unwrap();
                let state = state(dir.path());
                let mut chat = Chat::new(false, None);
                let closed = chat.listen(dir.path(), behavior, &state);
                if behavior == "ambiguous" {
                    chat.listen(&dir.path().join("second"), "ok", &state);
                }
                idle(&state, "hosted");
                let mut ended = sweep(&state, &chat, 3602).await;
                if matches!(behavior, "unload" | "lost") {
                    closed.notified().await;
                    until(|| state.agents.codex_host("hosted").is_none_or(|h| !h.live())).await;
                    ended.extend(sweep(&state, &chat, 14401).await);
                }
                assert_eq!(
                    ended,
                    vec![(AgentKind::Codex, "hosted".into(), EndReason::InactivityTtl)],
                    "{behavior}"
                );
                let request = MessageRequest::new(
                    AgentKind::Codex,
                    "hosted",
                    Sender::human("test"),
                    "continue",
                    vec![],
                );
                assert!(
                    matches!(
                        deliver(&state, &request, &chat).await,
                        DeliveryOutcome::Rejected { .. }
                    ),
                    "{behavior}"
                );
                assert_eq!(
                    chat.count("turn/start")
                        + chat.count("thread/queue/add")
                        + chat.count("thread/resume"),
                    0
                );
            }
        }

        #[tokio::test]
        async fn unload_before_the_last_probe_reply_cannot_pin_an_expired_cli() {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let state = state(dir.path());
            let mut chat = Chat::new(false, None);
            chat.listen(dir.path(), "early-unload", &state);
            idle(&state, "hosted");
            assert_eq!(
                sweep(&state, &chat, 3602).await,
                vec![(AgentKind::Codex, "hosted".into(), EndReason::InactivityTtl)]
            );
            assert_eq!(chat.count("turn/start"), 0);
        }

        #[tokio::test]
        async fn expired_cli_unload_ends_the_registration_without_reconnecting() {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let state = state(dir.path());
            let mut chat = Chat::new(false, None);
            let closed = chat.listen(dir.path(), "unload", &state);
            idle(&state, "hosted");
            let hosts = watch_expiring_codex(&state.agents, 3602, &chat).await;
            assert_eq!(hosts.len(), 1);
            let mut ended = Vec::new();
            state.agents.ttl_sweep_at(3602, hosts, &mut ended);
            closed.notified().await;
            ended.extend(sweep(&state, &chat, 3603).await);
            assert_eq!(
                ended,
                vec![(AgentKind::Codex, "hosted".into(), EndReason::InactivityTtl)]
            );
            assert_eq!(chat.count("initialize"), 1);
            assert_eq!(record(&state, "hosted")["state"], "ended");
        }

        #[tokio::test]
        async fn expired_cli_probe_cannot_pin_a_new_turn_or_an_unloaded_thread() {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let state = state(dir.path());
            let mut chat = Chat::new(false, None);
            chat.listen(dir.path(), "ok", &state);
            idle(&state, "hosted");
            idle(&state, "unloaded");
            let hosts = watch_expiring_codex(&state.agents, 3602, &chat).await;
            assert_eq!(hosts.len(), 1);
            state.agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                "hosted",
                None,
                None,
                3602,
            );
            let mut ended = Vec::new();
            state.agents.ttl_sweep_at(3602, hosts, &mut ended);
            assert_eq!(
                ended,
                vec![(
                    AgentKind::Codex,
                    "unloaded".into(),
                    EndReason::InactivityTtl
                )]
            );
            assert!(state.agents.codex_host("hosted").is_none());
            assert_eq!(record(&state, "hosted")["state"], "working");
        }

        #[tokio::test]
        async fn expired_cli_keeps_the_loaded_thread_number_and_native_route() {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let state = state(dir.path());
            let mut chat = Chat::new(false, None);
            let _server = chat.listen(dir.path(), "ok", &state);
            let sid = "hosted";
            idle(&state, sid);
            let before = record(&state, sid);
            assert_eq!(before["state"], "idle");
            assert!(sweep(&state, &chat, 3601).await.is_empty());
            assert_eq!(chat.count("initialize"), 0);
            let ended = sweep(&state, &chat, 3602).await;
            let after = record(&state, sid);
            let target = messenger_for(&state, &after, &chat).unwrap();
            assert_eq!(
                target.can_send(&Sender::human("mac-console")),
                Ok(Transport::CodexCli)
            );
            assert_eq!(after["state"], "idle");
            assert_eq!(after["seq"], before["seq"]);
            assert_eq!(after["lastActivity"], before["lastActivity"]);
            assert!(ended.is_empty());
            for n in 0..12 {
                let other = format!("ended-{n}");
                idle(&state, &other);
                state.agents.apply_event(
                    AgentKind::Codex,
                    LifecycleEvent::SessionEnd,
                    &other,
                    None,
                    None,
                    2,
                );
            }
            assert!(sweep(&state, &chat, 8000).await.is_empty());
            assert_eq!(chat.count("initialize"), 1);
            assert_eq!(state.agents.ended_session_ids().len(), 10);
            assert_eq!(record(&state, sid)["seq"], before["seq"]);
            let request = MessageRequest::new(
                AgentKind::Codex,
                sid,
                Sender::human("ios"),
                "continue",
                vec![],
            );
            for _ in 0..2 {
                assert!(matches!(
                    deliver(&state, &request, &chat).await,
                    DeliveryOutcome::Delivered {
                        woke: true,
                        transport: "codexCli",
                        ..
                    }
                ));
            }
            assert_eq!(chat.count("turn/start"), 1);
            assert_eq!(chat.count("thread/items/list"), 1);
            assert_eq!(chat.count("thread/queue/add"), 0);
            assert_eq!(
                state
                    .agent_controls
                    .existing(&request.operation_id)
                    .unwrap()
                    .unwrap()
                    .turn_id
                    .as_deref(),
                Some("new")
            );
        }

        #[tokio::test]
        async fn expired_cli_ambiguity_or_uncertain_receipt_never_resends() {
            for behavior in ["duplicate", "disconnect", "mismatch", "new-turn"] {
                let dir = tempfile::tempdir_in("/tmp").unwrap();
                let state = state(dir.path());
                let mut chat = Chat::new(false, None);
                let _server = chat.listen(dir.path(), behavior, &state);
                idle(&state, "hosted");
                assert!(sweep(&state, &chat, 3602).await.is_empty());
                if behavior == "duplicate" {
                    let _second = chat.listen(&dir.path().join("extra"), "ok", &state);
                }
                state
                    .agents
                    .approve_end(AgentKind::Codex, "hosted", 3603, None)
                    .unwrap();
                let request = MessageRequest::new(
                    AgentKind::Codex,
                    "hosted",
                    Sender::human("im:feishu"),
                    "continue",
                    vec![],
                );
                for _ in 0..2 {
                    let outcome = deliver(&state, &request, &chat).await;
                    if matches!(behavior, "duplicate" | "new-turn") {
                        assert!(matches!(outcome, DeliveryOutcome::Rejected { .. }));
                    } else {
                        assert!(matches!(outcome, DeliveryOutcome::Unknown { .. }));
                    }
                }
                assert_eq!(
                    chat.count("turn/start"),
                    usize::from(matches!(behavior, "disconnect" | "mismatch"))
                );
                assert_eq!(state.interject.ordinary_count("hosted"), 0);
                assert_eq!(
                    state
                        .close_coord
                        .active_delivery_count(AgentKind::Codex, "hosted"),
                    0
                );
                assert!(!state.agents.is_approved_end(AgentKind::Codex, "hosted"));
            }
        }
    }

    #[tokio::test]
    async fn idle_wake_capability_probes_working_sessions_as_idle() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let chats = wake_chats();
        for (kind, expected) in [
            (AgentKind::Antigravity, Ok(Transport::AntigravityLs)),
            (AgentKind::Codex, Ok(Transport::CodexCli)),
            (AgentKind::Claude, Err("idleUnsupported")),
        ] {
            let sid = kind.as_str();
            state.agents.upsert_working(kind, sid, Some(12345), None);
            assert_eq!(record(&state, sid)["state"], "working");
            assert_eq!(can_wake_when_idle(&state, kind, sid, &chats), expected);
        }
    }

    async fn codex_dry_run(chat: &Chat) -> Result<Transport, &'static str> {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let sid = "session";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let messenger = messenger_for(&state, &record(&state, sid), chat).unwrap();
        assert_eq!(messenger.state, EffectiveState::Working);
        plan_send_dry_run_with(&messenger, &Sender::human("preview"), sid, None, chat).await
    }

    #[tokio::test]
    async fn dry_run_falls_back_to_lossless_hook_when_codex_cli_probe_is_unavailable() {
        let chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
        let route = codex_dry_run(&chat).await.unwrap();
        assert_eq!(json!(route.tier()), "losslessHook");
        assert_eq!(route.name(), "losslessHook");
    }

    #[tokio::test]
    async fn standalone_codex_without_rex_queues_one_no_wake_hook_and_replays_it() {
        use crate::agents::messenger::DeliveryTier::LosslessHook;
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let kind = AgentKind::Codex;
        turn_starts(&state, kind, "s", None);
        let chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
        let mut request = MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
        request.allow_wake = false;
        let target = messenger_for(&state, &record(&state, "s"), &chat).unwrap();
        assert_eq!(
            plan_send_dry_run_with(&target, &request.sender, "s", None, &chat).await,
            Ok(Transport::Lossless)
        );
        for _ in 0..2 {
            assert_eq!(
                deliver(&state, &request, &chat).await,
                DeliveryOutcome::HookQueued {
                    tier: LosslessHook,
                    pending: 1
                }
            );
        }
        let op = state
            .agent_controls
            .existing(&request.operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(op.status, "hookQueued");
        assert_eq!(op.transport, Some(Transport::Lossless));
        assert_eq!(
            *chat.calls.lock().unwrap(),
            [
                (Call::CodexProbe(true, None), "s".into()),
                (Call::Codex(EffectiveState::Working, None), "hi".into())
            ]
        );
    }

    async fn contend_after_codex_rejection(
        state: &Arc<ServerState>,
        request: &MessageRequest,
        expected: DeliveryOutcome,
    ) -> Operation {
        let mut chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
        chat.pause_codex = Some(tokio::sync::Notify::new());
        let mut send = Box::pin(deliver(state, request, &chat));
        assert!(futures_util::poll!(&mut send).is_pending());

        // A second send reserves the session between native rejection and fallback.
        let store = &state.agent_controls;
        store
            .reject(&request.operation_id, "nativeUnavailable")
            .unwrap();
        store
            .begin(Operation {
                kind: request.kind,
                session_id: request.session_id.clone(),
                status: "steering".into(),
                wakes: false,
                transport: Some(Transport::CodexCli),
                ..queued_operation()
            })
            .unwrap();
        chat.pause_codex.as_ref().unwrap().notify_one();
        assert_eq!(send.await, expected);
        assert!(store.pending(request.kind, &request.session_id));
        assert_eq!(deliver(state, request, &chat).await, expected);
        assert_eq!(chat.calls.lock().unwrap().len(), 1);
        store.existing(&request.operation_id).unwrap().unwrap()
    }

    #[tokio::test]
    async fn pending_send_does_not_block_a_hook_fallback_receipt_or_its_replay() {
        use crate::agents::messenger::DeliveryTier::LosslessHook;
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let kind = AgentKind::Codex;
        turn_starts(&state, kind, "s", Some("active"));
        let request = MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
        let receipt = contend_after_codex_rejection(
            &state,
            &request,
            DeliveryOutcome::HookQueued {
                tier: LosslessHook,
                pending: 1,
            },
        )
        .await;
        assert_eq!(receipt.status, "hookQueued");
        assert_eq!(receipt.transport, Some(Transport::Lossless));
        assert_eq!(state.interject.pending_count("s"), 1);
    }

    #[tokio::test]
    async fn failed_hook_fallback_replays_the_queue_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let kind = AgentKind::Codex;
        turn_starts(&state, kind, "s", Some("active"));
        let chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
        let request = MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
        std::fs::create_dir(dir.path().join("interject.json")).unwrap();
        assert!(matches!(
            deliver(&state, &request, &chat).await,
            DeliveryOutcome::Rejected { .. }
        ));
        assert_eq!(
            deliver(&state, &request, &chat).await,
            DeliveryOutcome::rejected("queue")
        );
        assert_eq!(state.interject.pending_count("s"), 0);
        assert_eq!(chat.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn no_wake_codex_hook_fallback_rejects_a_finished_or_replaced_turn() {
        for (initial, replace) in [(None, false), (None, true), (Some("first"), true)] {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let kind = AgentKind::Codex;
            turn_starts(&state, kind, "s", initial);
            assert_eq!(record(&state, "s")["turnGen"], 1);
            let mut request =
                MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
            request.allow_wake = false;
            let mut chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
            chat.pause_codex = Some(tokio::sync::Notify::new());
            let mut send = Box::pin(deliver(&state, &request, &chat));
            assert!(futures_util::poll!(&mut send).is_pending());
            assert!(state.agent_controls.pending(kind, "s"));

            state
                .agents
                .apply_event(kind, LifecycleEvent::TurnEnd, "s", None, None, 0);
            if replace {
                let next = initial.map(|_| "second");
                turn_starts(&state, kind, "s", next);
                let live = record(&state, "s");
                assert_eq!(live["activeTurnId"].as_str(), next);
                assert_eq!(live["turnGen"], 2);
            } else {
                assert_eq!(record(&state, "s")["state"], "idle");
            }
            chat.pause_codex.as_ref().unwrap().notify_one();
            assert_eq!(send.await, DeliveryOutcome::rejected("notWorking"));
            chat.pause_codex = None;
            assert_eq!(
                deliver(&state, &request, &chat).await,
                DeliveryOutcome::rejected("notWorking")
            );
            assert_eq!(chat.calls.lock().unwrap().len(), 1);
            assert_eq!(state.interject.pending_count("s"), 0);
        }
    }

    #[tokio::test]
    async fn dry_run_reports_native_protocol_when_codex_cli_probe_succeeds() {
        let chat = Chat::native(NativeDelivery::Delivered);
        let route = codex_dry_run(&chat).await.unwrap();
        assert_eq!(json!(route.tier()), "nativeProtocol");
        assert_eq!(route.name(), "codexCli");
        assert_eq!(
            *chat.calls.lock().unwrap(),
            [(Call::CodexProbe(true, None), "session".into())]
        );
    }

    #[tokio::test]
    async fn dry_run_surfaces_state_changed_when_codex_cli_probe_reports_state_changed() {
        let chat = Chat::native(NativeDelivery::NotSent("stateChanged"));
        assert_eq!(codex_dry_run(&chat).await, Err("stateChanged"));
    }

    #[test]
    fn antigravity_ls_respects_surface_owner_and_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let chat = Chat::native(NativeDelivery::Delivered);
        for (surface, lifecycle, pid, available) in [
            ("antigravity-cli", "ended", Some(4242), false),
            ("antigravity", "ended", Some(4242), true),
            ("antigravity-acp", "idle", Some(4242), false),
            ("antigravity-ide", "idle", Some(4242), false),
            ("antigravity-cli", "idle", None, false),
            ("antigravity-cli", "idle", Some(4242), true),
            ("unknown", "ended", Some(4242), false),
            ("unknown", "ended", None, true),
        ] {
            let rec = json!({
                "kind":"antigravity", "sessionId":"s", "state":lifecycle, "pid":pid,
                "transcriptPath":format!("/example/{surface}/brain/s/log")
            });
            let target = messenger_for(&state, &rec, &chat).unwrap();
            assert_eq!(target.antigravity_ls, available, "{rec}");
        }
    }

    #[tokio::test]
    async fn competing_turn_before_idle_dispatch_prevents_ls_send() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let kind = AgentKind::Antigravity;
        state
            .agents
            .apply_event(kind, LifecycleEvent::SessionStart, "ag", None, None, 0);
        let snapshot = state.agents.snapshot();
        let rec = &snapshot[0];
        let chat = Chat::native(NativeDelivery::Delivered);
        let target = messenger_for(&state, rec, &chat).unwrap();
        assert_eq!(target.state, EffectiveState::Idle);
        assert!(target.antigravity_ls);
        let request = MessageRequest::new(kind, "ag", Sender::human("console"), "wake", vec![]);
        let adapter = Transport::AntigravityLs;
        state
            .agent_controls
            .begin(Operation {
                wakes: true,
                transport: Some(adapter),
                id: request.operation_id.clone(),
                kind,
                session_id: request.session_id.clone(),
                phone_id: request.sender.surface().into(),
                generation: None,
                text: operation_text(&request),
                files: vec![],
                expected_result_id: None,
                status: "queued".into(),
                reason: None,
                turn_id: None,
            })
            .unwrap();
        turn_starts(&state, kind, "ag", None);
        let receipt = deliver_immediate(&state, &request, &chat, adapter, &target, rec)
            .await
            .unwrap();
        assert_eq!(receipt.status, "rejected");
        assert_eq!(receipt.reason.as_deref(), Some("stateChanged"));
        assert!(chat.calls.lock().unwrap().is_empty());

        // End-to-end through `deliver`: a `stateChanged` rejection on an idle wake must stop
        // routing instead of falling back to AntigravityApp.
        let dir2 = tempfile::tempdir().unwrap();
        let state2 = super::super::test_state(dir2.path());
        state2
            .agents
            .apply_event(kind, LifecycleEvent::SessionStart, "ag2", None, None, 0);
        let chat2 = Chat::native(NativeDelivery::NotSent("stateChanged"))
            .antigravity(true, Some(AntigravitySend::Delivered));
        let req2 = MessageRequest::new(kind, "ag2", Sender::human("console"), "wake", vec![]);
        assert_eq!(
            deliver(&state2, &req2, &chat2).await,
            DeliveryOutcome::rejected("stateChanged")
        );
        assert!(chat2.antigravity_sent().is_empty());
    }

    #[tokio::test]
    async fn pi_idle_refusal_stops_a_no_wake_steer_before_hook_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let kind = AgentKind::Pi;
        state
            .agents
            .apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 0);
        let chat = Chat::native(NativeDelivery::NotSent("notWorking"));
        let mut request = MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
        request.allow_wake = false;
        assert_eq!(
            deliver(&state, &request, &chat).await,
            DeliveryOutcome::rejected("notWorking")
        );
        assert_eq!(chat.calls.lock().unwrap()[0].0, Call::Pi(PiSendMode::Steer));
        assert_eq!(state.interject.pending_count("s"), 0);
    }

    #[tokio::test]
    async fn native_steers_return_without_a_turn_start_and_replay_the_actual_receipt() {
        use crate::agents::messenger::DeliveryTier::*;
        use AgentKind::*;
        use EffectiveState::{Parked, Working};
        use NativeDelivery::*;
        for (kind, phase, transport, call) in [
            (Dsh, Working, "dshHost", Call::DshSteer),
            (Pi, Working, "piControl", Call::Pi(PiSendMode::Steer)),
            (
                Antigravity,
                Working,
                "antigravityLs",
                Call::Antigravity(
                    DeliveryStrategy::NextInvocation,
                    SurfaceHint::Cli,
                    Some(4242),
                ),
            ),
            (
                Antigravity,
                Parked,
                "antigravityLs",
                Call::Antigravity(
                    DeliveryStrategy::NextInvocation,
                    SurfaceHint::Cli,
                    Some(4242),
                ),
            ),
            (Codex, Working, "codexCli", Call::Codex(Working, None)),
            (Grok, Working, "grokRpc", Call::Grok(Working)),
        ] {
            for answer in [Delivered, Accepted, NotSent("nativeUnavailable"), Unknown] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let sid = "session";
                state.agents.apply_event(
                    kind,
                    LifecycleEvent::TurnStart,
                    sid,
                    (kind == Antigravity).then_some(4242),
                    None,
                    0,
                );
                if kind == Antigravity {
                    state.agents.set_transcript_path(
                        kind,
                        sid,
                        "/example/antigravity-cli/brain/session/log".into(),
                    );
                }
                if phase == Parked {
                    state.antigravity_trees.park_for_test(sid);
                }
                let chat = Chat::native(answer);
                let request =
                    MessageRequest::new(kind, sid, Sender::human("console"), "keep going", vec![]);
                let outcome = deliver(&state, &request, &chat).await;
                let expected = match answer {
                    Delivered => DeliveryOutcome::Delivered {
                        woke: false,
                        tier: NativeProtocol,
                        transport,
                        started_control: None,
                    },
                    Accepted => DeliveryOutcome::NativeQueued {
                        woke: false,
                        tier: NativeProtocol,
                        transport,
                    },
                    NotSent(_) => DeliveryOutcome::HookQueued {
                        tier: if matches!(kind, Pi | Dsh) {
                            HookDeny
                        } else {
                            LosslessHook
                        },
                        pending: 1,
                    },
                    Unknown => DeliveryOutcome::Unknown {
                        tier: NativeProtocol,
                        transport,
                    },
                };
                assert_eq!(outcome, expected, "{kind:?} {phase:?} {answer:?}");
                assert!(json!(outcome).get("woke").is_none());
                assert_eq!(deliver(&state, &request, &chat).await, expected);
                let calls = chat.calls.lock().unwrap();
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].0, call);
                assert_eq!(calls[0].1, request.text);
                assert_eq!(
                    state.interject.pending_count(sid),
                    usize::from(matches!(answer, NotSent(_)))
                );
                assert!(!state.agent_controls.pending(kind, sid));
                assert!(state.agent_controls.awaiting_start(kind, sid).is_none());
                let restarted =
                    crate::agents::control::ControlStore::new(dir.path().join("controls"));
                let receipt = restarted.existing(&request.operation_id).unwrap().unwrap();
                assert_eq!(saved_outcome(&state, &receipt), expected);
            }
        }
    }

    #[tokio::test]
    async fn parked_inbox_retries_as_soon_as_the_competing_control_finishes() {
        use crate::agents::collab::supervision::INBOX_TAG;
        use AgentKind::{Antigravity, Pi};
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
        let sid = "parked-sup";
        let sup = (Antigravity, sid.to_owned());
        state.agents.upsert_working(Antigravity, sid, None, None);
        state.antigravity_trees.park_for_test(sid);
        state.agents.upsert_working(Pi, "child", None, None);
        state
            .agents
            .set_supervisor(Pi, "child", Antigravity, sid)
            .unwrap();

        let mut chat = Chat::native(NativeDelivery::Delivered);
        chat.pause_ls = Some(tokio::sync::Notify::new());
        let request = MessageRequest::new(Antigravity, sid, Sender::human("test"), "busy", vec![]);
        let competing = deliver(&state, &request, &chat);
        tokio::pin!(competing);
        tokio::select! {
            biased;
            _ = &mut competing => panic!("control did not wait for the LS"),
            _ = std::future::ready(()) => {}
        }
        assert!(state.agent_controls.pending(Antigravity, sid));
        let before = Instant::now();
        assert!(super::super::collab::observe_lifecycle(
            &state,
            Pi,
            "child",
            LifecycleEvent::TurnEnd,
            false
        ));
        state.collab_notify.notified().await;
        let routing = &state.collab_supervision.routing;
        {
            let routing = routing.lock().unwrap();
            let retry = &routing.retries[&sup];
            assert!(retry.waiting_control);
            assert!(retry.next_at >= before + Duration::from_secs(5));
            assert!(routing.in_flight.is_empty());
            assert!(state.interject.has_tagged_notice(sid, INBOX_TAG));
        }
        chat.pause_ls.as_ref().unwrap().notify_one();
        assert!(matches!(competing.await, DeliveryOutcome::Delivered { .. }));
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        assert!(!routing.lock().unwrap().retries[&sup].waiting_control);
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
        assert!(state.interject.has_tagged_notice(sid, INBOX_TAG));
    }

    #[tokio::test]
    async fn parked_wake_without_hook_fallback_uses_native_or_rejects_cleanly() {
        use crate::agents::messenger::DeliveryTier::NativeProtocol;
        use AgentKind::Antigravity;
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let sid = "parked-sup";
        state.agents.apply_event(
            Antigravity,
            LifecycleEvent::TurnStart,
            sid,
            Some(4242),
            None,
            0,
        );
        state.agents.set_transcript_path(
            Antigravity,
            sid,
            "/example/antigravity-cli/brain/parked-sup/log".into(),
        );
        state.antigravity_trees.park_for_test(sid);
        // The registry backstop used to demote parked supervisors before the task expired.
        assert!(state.agents.force_idle(sid));

        let sender = Sender::Agent {
            from_kind: AgentKind::Codex,
            from_session_id: "child-1".into(),
            from_title: None,
        };
        let mut wake = MessageRequest::new(
            Antigravity,
            sid,
            sender.clone(),
            "[AskHuman Inbox] 1 pending",
            vec![],
        );
        wake.allow_hook = false;

        let delivered_chat = Chat::native(NativeDelivery::Delivered);
        let gate = state.agent_controls.send_gate.lock().await;
        let delivered = deliver_checked(
            &state,
            &wake,
            &delivered_chat,
            Some(EffectiveState::Parked),
            ExpectedTurn::default(),
            gate,
        )
        .await;
        assert_eq!(
            delivered,
            DeliveryOutcome::Delivered {
                woke: false,
                tier: NativeProtocol,
                transport: "antigravityLs",
                started_control: None,
            }
        );
        assert_eq!(state.interject.pending_count(sid), 0);

        let mut unavailable_wake = MessageRequest::new(
            Antigravity,
            sid,
            sender,
            "[AskHuman Inbox] 1 pending",
            vec![],
        );
        unavailable_wake.allow_hook = false;
        let unavailable_chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
        let gate = state.agent_controls.send_gate.lock().await;
        let rejected = deliver_checked(
            &state,
            &unavailable_wake,
            &unavailable_chat,
            Some(EffectiveState::Parked),
            ExpectedTurn::default(),
            gate,
        )
        .await;
        assert_eq!(rejected, DeliveryOutcome::rejected("nativeUnavailable"));
        assert_eq!(state.interject.pending_count(sid), 0);
    }

    #[tokio::test]
    async fn antigravity_paused_on_running_subagent_is_parked_and_steers_via_next_invocation() {
        use crate::agents::messenger::DeliveryTier::NativeProtocol;
        use crate::agents::result::{TurnOutcome, TurnResult};
        use AgentKind::Antigravity;

        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let sid = "subagent-parked-root";
        state.agents.apply_event(
            Antigravity,
            LifecycleEvent::TurnStart,
            sid,
            Some(4242),
            None,
            0,
        );
        state.agents.set_transcript_path(
            Antigravity,
            sid,
            "/example/antigravity-cli/brain/subagent-parked-root/log".into(),
        );
        state.antigravity_trees.link(sid, "builtin-sub-1");
        state.antigravity_trees.record(
            sid,
            super::super::antigravity_tree::Seen::Waiting(TurnResult {
                notify: None,
                id: String::new(),
                outcome: TurnOutcome::Completed,
                source: Some("hook".into()),
                turn_id: None,
                reason: None,
                summary: None,
                at: 0,
            }),
        );

        let snap = state.agents.snapshot();
        let rec = session_record(&snap, Antigravity, sid).unwrap();
        assert_eq!(effective_state(&state, rec), EffectiveState::Parked);

        let steer = MessageRequest::new(
            Antigravity,
            sid,
            Sender::human("console"),
            "steer while subagent runs",
            vec![],
        );
        let chat = Chat::native(NativeDelivery::Delivered);
        let gate = state.agent_controls.send_gate.lock().await;
        let outcome = deliver_checked(
            &state,
            &steer,
            &chat,
            Some(EffectiveState::Parked),
            ExpectedTurn::default(),
            gate,
        )
        .await;
        assert_eq!(
            outcome,
            DeliveryOutcome::Delivered {
                woke: false,
                tier: NativeProtocol,
                transport: "antigravityLs",
                started_control: None,
            }
        );
        assert_eq!(
            chat.calls.lock().unwrap().as_slice(),
            [(
                Call::Antigravity(
                    DeliveryStrategy::NextInvocation,
                    SurfaceHint::Cli,
                    Some(4242),
                ),
                "steer while subagent runs".to_string(),
            )]
        );
    }

    #[tokio::test]
    async fn ended_antigravity_cli_with_running_subagent_never_accepts_lossless_hook_fallback() {
        use crate::agents::result::{TurnOutcome, TurnResult};
        use AgentKind::Antigravity;

        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let sid = "ended-subagent-cli";
        state.agents.apply_event(
            Antigravity,
            LifecycleEvent::TurnStart,
            sid,
            Some(4242),
            None,
            0,
        );
        state.agents.set_transcript_path(
            Antigravity,
            sid,
            "/example/antigravity-cli/brain/ended-subagent-cli/log".into(),
        );
        state.antigravity_trees.link(sid, "builtin-sub-1");
        state.antigravity_trees.record(
            sid,
            super::super::antigravity_tree::Seen::Waiting(TurnResult {
                notify: None,
                id: String::new(),
                outcome: TurnOutcome::Completed,
                source: Some("hook".into()),
                turn_id: None,
                reason: None,
                summary: None,
                at: 0,
            }),
        );
        assert!(state.antigravity_trees.parked_for_wakeup(sid));

        // Process dies and transitions to ended while stale tree state still exists.
        state.agents.apply_event(
            Antigravity,
            LifecycleEvent::SessionEnd,
            sid,
            Some(4242),
            None,
            0,
        );
        let snap = state.agents.snapshot();
        let rec = session_record(&snap, Antigravity, sid).unwrap();
        assert_eq!(effective_state(&state, rec), EffectiveState::Ended);

        let msg = MessageRequest::new(
            Antigravity,
            sid,
            Sender::human("console"),
            "late message to dead cli",
            vec![],
        );
        let chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
        let outcome = deliver(&state, &msg, &chat).await;
        assert!(
            matches!(outcome, DeliveryOutcome::Rejected { .. }),
            "ended CLI must not enqueue a lossless hook message: {outcome:?}"
        );
        assert_eq!(state.interject.pending_count(sid), 0);
    }

    #[tokio::test]
    async fn attachment_only_messages_use_native_pi_and_dsh_routes() {
        use AgentKind::{Dsh, Pi};
        use LifecycleEvent::{SessionStart, TurnStart};
        for (kind, event, call) in [
            (Pi, SessionStart, Some(Call::Pi(PiSendMode::Idle))),
            (Pi, TurnStart, Some(Call::Pi(PiSendMode::Steer))),
            (Dsh, TurnStart, Some(Call::DshSteer)),
            (Dsh, SessionStart, None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            state.agents.apply_event(kind, event, "s", None, None, 0);
            let chat =
                Chat::native(NativeDelivery::Accepted).dsh(true, Some(NativeDelivery::Accepted));
            let request = MessageRequest::new(
                kind,
                "s",
                Sender::human("console"),
                "",
                vec![FileAttachment {
                    name: "a.png".into(),
                    path: "/tmp/a.png".into(),
                    size: 42,
                    is_image: true,
                }],
            );
            let outcome = deliver(&state, &request, &chat).await;
            assert!(
                matches!(outcome, DeliveryOutcome::NativeQueued { .. }),
                "{kind:?}: {outcome:?}"
            );
            if let Some(call) = call {
                assert_eq!(*chat.calls.lock().unwrap(), [(call, String::new())]);
            } else {
                assert_eq!(
                    chat.dsh_sent(),
                    [(
                        "s".to_string(),
                        request.operation_id,
                        "Attached file: a.png (/tmp/a.png)".to_string(),
                        None,
                    )]
                );
            }
        }
    }

    #[tokio::test]
    async fn idle_protocols_keep_native_modes_and_agent_attribution() {
        use AgentKind::*;
        for (kind, call) in [
            (Pi, Call::Pi(PiSendMode::Idle)),
            (
                Antigravity,
                Call::Antigravity(DeliveryStrategy::WhenIdle, SurfaceHint::App, None),
            ),
            (Codex, Call::Codex(EffectiveState::Idle, None)),
            (Grok, Call::Grok(EffectiveState::Idle)),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            state
                .agents
                .apply_event(kind, LifecycleEvent::SessionStart, "s", None, None, 0);
            if kind == Antigravity {
                state.agents.set_transcript_path(
                    kind,
                    "s",
                    "/example/antigravity/brain/s/log".into(),
                );
            }
            let chat = Chat::native(NativeDelivery::Accepted);
            let request = MessageRequest::new(
                kind,
                "s",
                Sender::Agent {
                    from_kind: Claude,
                    from_session_id: "source-123".into(),
                    from_title: Some("Review".into()),
                },
                "review",
                vec![],
            );
            let outcome = deliver(&state, &request, &chat).await;
            assert!(
                matches!(outcome, DeliveryOutcome::NativeQueued { .. }),
                "{kind:?}: {outcome:?}"
            );
            assert_eq!(
                *chat.calls.lock().unwrap(),
                [(
                    call,
                    "[Message from Agent claude:source-1 (Review)]\nreview".into()
                )]
            );
        }
    }

    #[tokio::test]
    async fn visible_replies_preserve_quote_and_files_with_no_hook_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let kind = AgentKind::Antigravity;
        state
            .agents
            .apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 0);
        let chat = Chat::native(NativeDelivery::Delivered);
        let mut request = MessageRequest::new(
            kind,
            "s",
            Sender::human("popup"),
            "see proof",
            vec![FileAttachment {
                name: "proof.png".into(),
                path: "/tmp/proof.png".into(),
                size: 42,
                is_image: true,
            }],
        );
        request.reply_context = Some(crate::agents::interject::InterjectReply::for_note_id(
            "note-01020304".into(),
            vec![],
        ));
        request.allow_wake = false;
        let outcome = deliver(&state, &request, &chat).await;
        assert!(matches!(outcome, DeliveryOutcome::Delivered { .. }));
        let text = &chat.calls.lock().unwrap()[0].1;
        assert!(text.starts_with("<note_reply note_id=\"note-01020304\">\nsee proof\n\n"));
        assert!(text.ends_with("</note_reply>"));
        assert_eq!(text.matches("/tmp/proof.png").count(), 1);
        assert!(!text.contains("[USER INTERJECTION]"));
        request.sender = Sender::Agent {
            from_kind: AgentKind::Codex,
            from_session_id: "source".into(),
            from_title: None,
        };
        let text = request.visible_text_with_files(&[]);
        assert!(text.starts_with("[Message from Agent codex:source]"));
        assert!(text.ends_with("<note_reply note_id=\"note-01020304\">\nsee proof\n</note_reply>"));
        assert!(!text.contains("/tmp/proof.png"));
        let command = pi_command(&request, text, PiSendMode::Steer);
        let pi_host::Command::Send {
            files,
            sender_agent: Some(sender),
            ..
        } = command
        else {
            panic!()
        };
        assert!(files[0].is_image);
        assert_eq!(files[0].path, request.attachments[0].path);
        assert_eq!(
            (sender.kind.as_str(), sender.session_id.as_str()),
            ("codex", "source")
        );
    }

    #[cfg(unix)]
    mod todo_claims {
        use super::*;
        use crate::{onboarding::testutil, todos};

        fn claim(sid: &str) -> todos::Claim {
            let entry = todos::add("project", sid).unwrap();
            todos::claim_at(
                &todos::todos_file(),
                &todos::todos_lock(),
                "project",
                &entry.id,
                &todos::Actor::Agent {
                    agent_kind: "codex".into(),
                    session_id: Some(sid.into()),
                },
                todos::now_ms(),
                todos::DEFAULT_LEASE_MS,
            )
            .unwrap()
            .claim
        }

        fn observe_end(state: &Arc<ServerState>) {
            // Dropping the runtime waits for the blocking claim release to finish.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let _guard = runtime.enter();
            let (event, observation) =
                desktop_observation(&json!({"turnId":"turn", "status":"completed"})).unwrap();
            apply(state, AgentKind::Codex, "chat", event, observation, None);
        }

        #[test]
        fn accepted_end_releases_only_its_session() {
            if !testutil::in_child() {
                return testutil::run_in_child(
                    module_path!(),
                    "accepted_end_releases_only_its_session",
                );
            }
            let state = state(&testutil::throwaway_home());
            claim("chat");
            let other = claim("other");
            observe_end(&state);
            let entries = todos::list("project");
            assert_eq!(entries[0].claim, None);
            assert_eq!(entries[1].claim, Some(other));
        }

        #[test]
        fn duplicate_end_keeps_a_new_claim() {
            if !testutil::in_child() {
                return testutil::run_in_child(module_path!(), "duplicate_end_keeps_a_new_claim");
            }
            let state = state(&testutil::throwaway_home());
            observe_end(&state);
            let new_claim = claim("chat");
            observe_end(&state);
            assert_eq!(todos::list("project")[0].claim, Some(new_claim));
        }
    }

    /// A session retained in the registry after its lifecycle ended.
    fn ended(state: &Arc<ServerState>, kind: AgentKind, sid: &str) {
        for event in [LifecycleEvent::SessionStart, LifecycleEvent::SessionEnd] {
            state
                .agents
                .apply_event(kind, event, sid, None, Some("/tmp/project".into()), 0);
        }
    }

    fn record(state: &Arc<ServerState>, sid: &str) -> Value {
        state
            .agents
            .snapshot()
            .as_array()
            .unwrap()
            .iter()
            .find(|rec| rec["sessionId"] == sid)
            .cloned()
            .expect("the registry has no such session")
    }

    fn message<'a>(id: &'a str, sid: &'a str, text: &'a str) -> Message<'a> {
        Message {
            phone: "mac-console",
            message_id: id,
            kind: AgentKind::Cursor,
            sid,
            text,
            files: Vec::new(),
            expected_result_id: None,
            continuation_instruction: None,
        }
    }

    fn console(id: &str, sid: &str, text: &str) -> ConsoleMessage {
        ConsoleMessage {
            id: id.into(),
            kind: AgentKind::Cursor,
            session_id: sid.into(),
            text: text.into(),
            files: Vec::new(),
        }
    }

    #[test]
    fn silent_working_cursor_is_not_messageable() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let mut snapshot =
            json!([{"kind":"cursor","sessionId":"chat","state":"working","silent":true}]);
        let can = can_send_with(&state, &snapshot[0], &|_, _| true);
        assert!(!can.ok);
        assert_eq!(can.reason.as_deref(), Some("nativeUnavailable"));
        mark_messageable(&state, &mut snapshot, &|_, _| true);
        assert_eq!(
            snapshot[0]["canInterject"],
            json!({"ok":false,"reason":"nativeUnavailable"})
        );
    }

    #[test]
    fn an_ended_cursor_chat_can_be_messaged_while_the_chat_still_exists() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let rec = record(&state, "chat");
        assert_eq!(rec["state"], "ended");
        assert!(can_send_with(&state, &rec, &|_, _| true).ok);
        let gone = can_send_with(&state, &rec, &|_, _| false);
        assert!(!gone.ok);
        assert_eq!(gone.reason.as_deref(), Some("idleUnsupported"));
    }

    #[test]
    fn list_queue_membership_only_enables_wakes_for_the_matching_thread() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let probe = SendProbe {
            codex: HashSet::from(["queued".into()]),
            sockets: Default::default(),
            antigravity: crate::antigravity_desktop::DiscoveryProbe::new(dir.path().into()),
        };
        let can = |rec| preview_send(&state, &rec, &|_, _| false, Some(&probe)).ok;
        for phase in ["idle", "ended"] {
            assert!(can(
                json!({"kind":"codex","state":phase,"sessionId":"queued"})
            ));
            assert!(!can(
                json!({"kind":"codex","state":phase,"sessionId":"archived"})
            ));
        }
        assert!(!can(
            json!({"kind":"codex","state":"working","sessionId":"queued","silent":true})
        ));
        assert!(!can(
            json!({"kind":"codex","state":"idle","sessionId":"queued","silent":true,"waitingRequestId":"ask"})
        ));
        assert!(can(
            json!({"kind":"codex","state":"idle","sessionId":"other","desktop":{"connected":true}})
        ));
    }

    #[test]
    fn ended_sessions_require_an_available_native_channel() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Pi] {
            let sid = format!("other-{}", kind.as_str());
            ended(&state, kind, &sid);
            let rec = record(&state, &sid);
            // The lookup must not even be asked: it reads Cursor's database.
            let refused =
                can_send_with(&state, &rec, &|_, _| panic!("asked Cursor about {kind:?}"));
            assert!(!refused.ok);
            assert_eq!(
                refused.reason.as_deref(),
                Some("idleUnsupported"),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn desktop_sending_depends_on_the_channel_in_every_lifecycle_state() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        for lifecycle in ["working", "idle", "ended"] {
            let mut rec = json!({"kind":"codex", "sessionId":"desktop", "state":lifecycle,
                "desktop":{"connected":true}});
            assert!(can_send_with(&state, &rec, &|_, _| panic!("Cursor lookup")).ok);
            rec["desktop"]["connected"] = false.into();
            let can = can_send_with(&state, &rec, &|_, _| panic!("Cursor lookup"));
            assert_eq!(can.ok, lifecycle == "working");
            assert_eq!(
                can.reason.as_deref(),
                (lifecycle != "working").then_some("desktopDisconnected")
            );
        }
    }

    #[tokio::test]
    async fn phone_console_and_im_can_continue_an_ended_pi_session() {
        use crate::agents::control::ControlSignal;
        for source in ["phone", "console", "im"] {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            ended(&state, AgentKind::Pi, "pi");
            let signal = ControlSignal {
                generation: uuid::Uuid::new_v4().to_string(),
                pid: std::process::id(),
                idle: true,
                operation_id: None,
                status: None,
                turn_id: None,
                rename: None,
            };
            state.agent_controls.poll("pi", &signal).unwrap();
            assert!(can_continue_failure_with(
                &state,
                &record(&state, "pi"),
                &Chat::new(false, None)
            ));
            let mut snapshot = state.agents.snapshot();
            mark_messageable(&state, &mut snapshot, &|_, _| panic!("Cursor lookup"));
            assert_eq!(snapshot[0]["canMessage"], true);
            assert!(super::super::can_message_session(&state, &snapshot, "pi"));
            let options =
                crate::select::msg_options(&snapshot, &Default::default(), 0, Lang::En, |record| {
                    can_send(&state, record).ok
                });
            assert_eq!(options[0].id, "pi");
            let submit = async {
                match source {
                    "phone" => {
                        let sent = ios_agents::interject(
                            &state,
                            "phone",
                            "m1",
                            "pi:pi",
                            "continue",
                            vec![],
                        )
                        .await;
                        assert_eq!(sent.status, "delivered");
                    }
                    "console" => {
                        let mut input = console("m1", "pi", "continue");
                        input.kind = AgentKind::Pi;
                        let sent = send_from_console_with(
                            &state,
                            input,
                            &Chat::new(false, None),
                            Lang::En,
                        )
                        .await
                        .unwrap();
                        assert_eq!(sent["status"], "accepted");
                    }
                    _ => {
                        let text =
                            super::super::deliver_msg(&state, "test", "pi", "continue", Lang::En)
                                .unwrap();
                        assert_eq!(text, crate::i18n::tr(Lang::En, "autoChannel.msgSubmitting"));
                    }
                }
            };
            let consume = async {
                let command = tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        if let Some(command) =
                            state.agent_controls.poll("pi", &signal).unwrap().operation
                        {
                            break command;
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                })
                .await
                .unwrap();
                assert_eq!(command.text, "continue");
                state
                    .agent_controls
                    .finish(&command.id, "accepted", Some("turn".into()))
                    .unwrap();
                apply(
                    &state,
                    AgentKind::Pi,
                    "pi",
                    LifecycleEvent::TurnStart,
                    Observation {
                        turn_id: Some("turn".into()),
                        control_operation_id: Some(command.id),
                        ..Observation::default()
                    },
                    None,
                );
            };
            tokio::join!(submit, consume);
            assert_eq!(record(&state, "pi")["state"], "working");
            assert_eq!(state.interject.pending_count("pi"), 0);
        }
    }

    #[test]
    fn an_idle_cursor_session_with_no_chat_behind_it_is_a_cli_session() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let rec = json!({"kind":"cursor","sessionId":"cli","state":"idle"});
        assert!(can_send_with(&state, &rec, &|_, _| true).ok);
        let refused = can_send_with(&state, &rec, &|_, _| false);
        assert_eq!(refused.reason.as_deref(), Some("idleUnsupported"));
    }

    fn queued_operation() -> Operation {
        Operation {
            wakes: true,
            transport: None,
            id: operation_id("mac-console", "earlier"),
            kind: AgentKind::Cursor,
            session_id: "chat".into(),
            phone_id: "mac-console".into(),
            generation: None,
            text: "first".into(),
            files: Vec::new(),
            expected_result_id: None,
            status: "queued".into(),
            reason: None,
            turn_id: None,
        }
    }

    #[test]
    fn continuation_attempts_distinguish_final_receipts_from_pending_wakes() {
        use AttemptOutcome::*;
        let mut op = queued_operation();
        for status in ["started", "confirmed", "desktopDelivered", "desktopQueued"] {
            op.status = status.into();
            assert_eq!(classify_attempt(&op), Succeeded, "{status}");
        }
        for status in ["queued", "dispatched", "steering", "unknown", "accepted"] {
            op.status = status.into();
            assert_eq!(
                classify_attempt(&op),
                Uncertain {
                    terminal_leftover: false
                },
                "{status}"
            );
        }
        op.transport = Some(Transport::AntigravityLs);
        assert_eq!(classify_attempt(&op), Succeeded);
        op.status = "rejected".into();
        op.reason = Some("terminalDraft".into());
        assert_eq!(classify_attempt(&op), RejectedRetryable);
        op.reason = Some("terminalLeftover".into());
        assert_eq!(
            classify_attempt(&op),
            Uncertain {
                terminal_leftover: true
            }
        );
    }

    #[test]
    fn failure_continuation_requires_a_wake_channel_for_each_agent() {
        use AgentKind::*;
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let _rex = crate::integrations::rex_terminal::fake::install(None);
        let native = Chat::native(NativeDelivery::Delivered);
        let offline = Chat::new(false, None);
        let cursor = Chat::new(true, None);
        let app = Chat::new(false, None).antigravity(true, None);
        let dsh = Chat::new(false, None).dsh(true, None);
        let rex = json!({"terminal":"rex","pid":4242});
        let cli = json!({"pid":4242,"transcriptPath":"/example/antigravity-cli/brain/s/log"});
        let desktop = json!({"desktop":{"connected":true}});
        for (kind, mut rec, chat, idle, ended) in [
            (Antigravity, cli, &native, true, false),
            (Antigravity, json!({}), &app, true, true),
            (Codex, json!({}), &native, true, false),
            (Codex, desktop, &offline, true, true),
            (Grok, json!({}), &native, true, false),
            (Grok, rex.clone(), &offline, true, false),
            (Claude, rex, &offline, true, false),
            (Claude, json!({}), &offline, false, false),
            (Cursor, json!({}), &cursor, true, true),
            (Cursor, json!({}), &offline, false, false),
            (Pi, json!({}), &native, true, true),
            (Pi, json!({}), &offline, false, false),
            (Dsh, json!({}), &dsh, true, true),
            (Dsh, json!({}), &offline, false, false),
        ] {
            rec["kind"] = kind.as_str().into();
            rec["sessionId"] = "s".into();
            for (status, expected) in [("idle", idle), ("ended", ended), ("working", false)] {
                rec["state"] = status.into();
                assert_eq!(
                    can_continue_failure_with(&state, &rec, chat),
                    expected,
                    "{rec}"
                );
            }
        }
    }

    #[test]
    fn a_second_message_waits_for_the_first_to_start() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        state.agent_controls.begin(queued_operation()).unwrap();
        let rec = record(&state, "chat");
        assert!(can_continue_failure_with(
            &state,
            &rec,
            &Chat::new(true, None)
        ));
        let refused = can_send_with(&state, &rec, &|_, _| true);
        assert_eq!(refused.reason.as_deref(), Some("controlStarting"));
    }

    // MARK: DeepSeek Harness

    fn dsh_message<'a>(id: &'a str, sid: &'a str, text: &'a str) -> Message<'a> {
        Message {
            kind: AgentKind::Dsh,
            ..message(id, sid, text)
        }
    }

    /// A session of a host that has since ended, as the registry keeps it.
    fn dsh_ended(state: &Arc<ServerState>, sid: &str, pid: u32) {
        for event in [LifecycleEvent::SessionStart, LifecycleEvent::SessionEnd] {
            state.agents.apply_event(
                AgentKind::Dsh,
                event,
                sid,
                Some(pid),
                Some("/tmp/project".into()),
                0,
            );
        }
    }

    /// The report the plugin makes when the turn a message started begins: it names the message.
    fn dsh_turn_starts(state: &Arc<ServerState>, sid: &str, operation: &str) {
        apply(
            state,
            AgentKind::Dsh,
            sid,
            LifecycleEvent::TurnStart,
            Observation {
                turn_id: Some("1:1".into()),
                control_operation_id: Some(operation.into()),
                ..Observation::default()
            },
            None,
        );
    }

    #[tokio::test]
    async fn a_message_to_an_idle_dsh_session_is_delivered_once_and_its_own_report_answers_it() {
        use crate::dsh_host::Delivery;
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        dsh_ended(&state, "ds", 4242);
        let owner = record(&state, "ds")["pid"].as_u64().map(|pid| pid as u32);
        let chat = Chat::new(false, None).dsh(true, Some(Delivery::Delivered));
        let operation = operation_id("mac-console", "m1");
        let submit = send_with(&state, dsh_message("m1", "ds", "please continue"), &chat);
        let wake = async {
            until(|| {
                state
                    .agent_controls
                    .awaiting_start(AgentKind::Dsh, "ds")
                    .is_some()
            })
            .await;
            dsh_turn_starts(&state, "ds", &operation);
        };
        let (sent, ()) = tokio::join!(submit, wake);
        assert_eq!(sent.status, "delivered");
        let started = sent.started_control.expect("the turn answered the message");
        assert_eq!(started.phone_id, "mac-console");
        // The host got the text and the operation once, and was told which process reported the
        // session so it is asked first.
        assert_eq!(
            chat.dsh_sent(),
            [(
                "ds".to_string(),
                operation.clone(),
                "please continue".to_string(),
                owner,
            )]
        );
        assert_eq!(record(&state, "ds")["state"], "working");
        // The same message again is answered from the journal; nothing is sent twice.
        let again = send_with(&state, dsh_message("m1", "ds", "please continue"), &chat).await;
        assert_eq!(again.status, "delivered");
        assert_eq!(chat.dsh_sent().len(), 1);
    }

    #[tokio::test]
    async fn the_files_of_a_message_to_dsh_are_named_in_its_text() {
        use crate::dsh_host::Delivery;
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        dsh_ended(&state, "ds", 4242);
        let chat = Chat::new(false, None).dsh(true, Some(Delivery::NotSent("nativeUnavailable")));
        let mut with_file = dsh_message("m1", "ds", "look");
        with_file.files = vec![FileAttachment {
            path: "/tmp/a.png".into(),
            name: "a.png".into(),
            size: 3,
            is_image: true,
        }];
        send_with(&state, with_file, &chat).await;
        assert_eq!(
            chat.dsh_sent()[0].2,
            "look\n\nAttached file: a.png (/tmp/a.png)"
        );
    }

    #[tokio::test]
    async fn a_message_no_host_took_is_rejected_for_the_reason_it_gave_and_never_sent_again() {
        use crate::dsh_host::Delivery;
        for (delivery, reason) in [
            (Delivery::NotSent("nativeUnavailable"), "nativeUnavailable"),
            (Delivery::NotSent("stateChanged"), "stateChanged"),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            dsh_ended(&state, "ds", 4242);
            let chat = Chat::new(false, None).dsh(true, Some(delivery));
            let sent = send_with(&state, dsh_message("m1", "ds", "hello"), &chat).await;
            assert_eq!(sent, InterjectResult::rejected(reason));
            // The stand-in fails the test if it is asked a second time.
            let again = send_with(&state, dsh_message("m1", "ds", "hello"), &chat).await;
            assert_eq!(again, sent);
            assert_eq!(chat.dsh_sent().len(), 1);
            // A refusal leaves nothing waiting, so a new message is a new operation.
            assert!(!state.agent_controls.pending(AgentKind::Dsh, "ds"));
            assert_eq!(record(&state, "ds")["state"], "ended");
        }
    }

    #[tokio::test]
    async fn a_message_that_may_have_reached_a_host_is_unknown_and_not_sent_again() {
        use crate::dsh_host::Delivery;
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        dsh_ended(&state, "ds", 4242);
        let chat = Chat::new(false, None).dsh(true, Some(Delivery::Unknown));
        let sent = send_with(&state, dsh_message("m1", "ds", "hello"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("controlUnknown"));
        let again = send_with(&state, dsh_message("m1", "ds", "hello"), &chat).await;
        assert_eq!(again, sent);
        assert_eq!(chat.dsh_sent().len(), 1);
        assert!(!state.agent_controls.pending(AgentKind::Dsh, "ds"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_delivered_dsh_message_no_turn_answers_becomes_unknown_when_the_window_ends() {
        use crate::dsh_host::Delivery;
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        dsh_ended(&state, "ds", 4242);
        let chat = Chat::new(false, None).dsh(true, Some(Delivery::Delivered));
        let started = tokio::time::Instant::now();
        let sent = send_with(&state, dsh_message("m1", "ds", "hello"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("controlUnknown"));
        // A session that has to be loaded from its history gets more than the usual few seconds.
        assert_eq!(started.elapsed(), DSH_START_WINDOW);
        let operation = state
            .agent_controls
            .existing(&operation_id("mac-console", "m1"))
            .unwrap()
            .unwrap();
        assert_eq!(operation.status, "unknown");
    }

    #[tokio::test]
    async fn a_send_only_dsh_host_cannot_steer_and_a_missing_host_cannot_wake() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        for event in [LifecycleEvent::SessionStart, LifecycleEvent::TurnStart] {
            state.agents.apply_event(
                AgentKind::Dsh,
                event,
                "busy",
                Some(1),
                Some("/tmp/project".into()),
                0,
            );
        }
        // The stand-in has no answer queued: being asked would fail the test.
        let chat = Chat::new(false, None).dsh(true, None);
        let sent = send_with(&state, dsh_message("m1", "busy", "hi"), &chat).await;
        assert_eq!(sent.status, "queued");
        dsh_ended(&state, "gone", 2);
        let chat = Chat::new(false, None).dsh(false, None);
        let sent = send_with(&state, dsh_message("m2", "gone", "hi"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("idleUnsupported"));
        assert!(chat.dsh_sent().is_empty());
    }

    #[test]
    fn dsh_send_capability_is_looked_up_only_when_idle_or_ended() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let working = json!({"kind":"dsh","sessionId":"w","state":"working"});
        assert!(can_send_with(&state, &working, &|_, _| panic!("looked up a working one")).ok);
        for lifecycle in ["idle", "ended"] {
            let rec = json!({"kind":"dsh","sessionId":"i","state":lifecycle});
            assert!(can_send_with(&state, &rec, &|kind, _| kind == AgentKind::Dsh).ok);
            let refused = can_send_with(&state, &rec, &|_, _| false);
            assert_eq!(refused.reason.as_deref(), Some("idleUnsupported"));
        }
    }

    #[tokio::test]
    async fn the_console_can_message_a_dsh_session_only_while_a_host_is_connected() {
        use crate::dsh_host::Delivery;
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        dsh_ended(&state, "ds", 4242);
        let mut snapshot = state.agents.snapshot();
        mark_messageable(&state, &mut snapshot, &|kind, _| kind == AgentKind::Dsh);
        assert_eq!(snapshot[0]["canMessage"], true);
        let mut snapshot = state.agents.snapshot();
        mark_messageable(&state, &mut snapshot, &|_, _| false);
        assert!(snapshot[0].get("canMessage").is_none());
        let chat = Chat::new(false, None).dsh(true, Some(Delivery::NotSent("nativeUnavailable")));
        let answer = send_from_console_with(
            &state,
            ConsoleMessage {
                kind: AgentKind::Dsh,
                ..console("m1", "ds", "hello")
            },
            &chat,
            Lang::En,
        )
        .await
        .unwrap();
        assert_eq!(answer["status"], "rejected");
        assert_eq!(answer["reason"], "nativeUnavailable");
    }

    // MARK: Antigravity

    fn antigravity_message<'a>(id: &'a str, sid: &'a str, text: &'a str) -> Message<'a> {
        Message {
            kind: AgentKind::Antigravity,
            ..message(id, sid, text)
        }
    }

    /// What happens when a message wakes a conversation: its own hook announces a turn, and the
    /// daemon's handler matches that turn to the message before the registry applies it.
    fn conversation_wakes(state: &Arc<ServerState>, sid: &str) {
        let mut observation = Observation::default();
        claim_turn_start(
            state,
            AgentKind::Antigravity,
            sid,
            LifecycleEvent::TurnStart,
            &mut observation,
        );
        apply(
            state,
            AgentKind::Antigravity,
            sid,
            LifecycleEvent::TurnStart,
            observation,
            None,
        );
    }

    async fn until(mut done: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the condition never came true");
    }

    fn completed() -> Observation {
        Observation {
            result: Some(TurnResult {
                notify: None,
                source: Some("test".into()),
                id: String::new(),
                outcome: TurnOutcome::Completed,
                turn_id: None,
                reason: None,
                summary: None,
                at: 0,
            }),
            ..Observation::default()
        }
    }

    #[tokio::test]
    async fn a_message_to_an_idle_antigravity_conversation_is_delivered_once_and_its_turn_answers_it(
    ) {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Antigravity, "ag");
        let chat = Chat::new(false, None).antigravity(true, Some(AntigravitySend::Delivered));
        let submit = send_with(
            &state,
            antigravity_message("m1", "ag", "please continue"),
            &chat,
        );
        let wake = async {
            until(|| {
                state
                    .agent_controls
                    .awaiting_start(AgentKind::Antigravity, "ag")
                    .is_some()
            })
            .await;
            conversation_wakes(&state, "ag");
        };
        let (sent, ()) = tokio::join!(submit, wake);
        assert_eq!(sent.status, "delivered");
        let started = sent.started_control.expect("the turn answered the message");
        assert_eq!(started.phone_id, "mac-console");
        // The route got the text, worded as the user's, and the conversation's folder, once.
        assert_eq!(
            chat.antigravity_sent(),
            [(
                "ag".to_string(),
                "please continue".to_string(),
                Some("/tmp/project".to_string())
            )]
        );
        // The turn the registry runs is the one the operation was told about, so the phone's
        // follow finds the result of the turn its message started.
        let rec = record(&state, "ag");
        assert_eq!(rec["state"], "working");
        assert_eq!(rec["activeTurnId"], started.turn_id);
        apply(
            &state,
            AgentKind::Antigravity,
            "ag",
            LifecycleEvent::TurnEnd,
            completed(),
            None,
        );
        let result = state
            .agents
            .last_turn_result(AgentKind::Antigravity, "ag")
            .unwrap();
        assert_eq!(result.turn_id.as_deref(), Some(started.turn_id.as_str()));
        // The same message again is answered from the journal; nothing is sent twice.
        let again = send_with(
            &state,
            antigravity_message("m1", "ag", "please continue"),
            &chat,
        )
        .await;
        assert_eq!(again.status, "delivered");
        assert_eq!(chat.antigravity_sent().len(), 1);
    }

    #[tokio::test]
    async fn the_files_of_a_message_to_antigravity_are_named_in_its_text() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Antigravity, "ag");
        let chat = Chat::new(false, None).antigravity(true, Some(AntigravitySend::NotSent));
        let mut with_file = antigravity_message("m1", "ag", "look");
        with_file.files = vec![FileAttachment {
            path: "/tmp/a.png".into(),
            name: "a.png".into(),
            size: 3,
            is_image: true,
        }];
        send_with(&state, with_file, &chat).await;
        assert_eq!(
            chat.antigravity_sent()[0].1,
            "look\n\nAttached file: a.png (/tmp/a.png)"
        );
    }

    #[tokio::test]
    async fn a_message_the_route_did_not_send_is_rejected_and_never_tried_again_under_its_id() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Antigravity, "ag");
        let chat = Chat::new(false, None).antigravity(true, Some(AntigravitySend::NotSent));
        let sent = send_with(&state, antigravity_message("m1", "ag", "hello"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("nativeUnavailable"));
        // The stand-in fails the test if it is asked a second time.
        let again = send_with(&state, antigravity_message("m1", "ag", "hello"), &chat).await;
        assert_eq!(again, sent);
        assert_eq!(chat.antigravity_sent().len(), 1);
        // A refusal leaves nothing waiting, so a new message is a new operation.
        assert!(!state.agent_controls.pending(AgentKind::Antigravity, "ag"));
        assert_eq!(record(&state, "ag")["state"], "ended");
        // The console says it in words.
        let answer = send_from_console_with(
            &state,
            ConsoleMessage {
                kind: AgentKind::Antigravity,
                ..console("m2", "ag", "hello")
            },
            &Chat::new(false, None).antigravity(true, Some(AntigravitySend::NotSent)),
            Lang::En,
        )
        .await
        .unwrap();
        assert_eq!(answer["status"], "rejected");
        assert_eq!(answer["reason"], "nativeUnavailable");
    }

    #[tokio::test]
    async fn a_message_that_may_have_been_sent_is_unknown_and_is_not_claimed_by_a_later_turn() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Antigravity, "ag");
        let chat = Chat::new(false, None).antigravity(true, Some(AntigravitySend::Unknown));
        let sent = send_with(&state, antigravity_message("m1", "ag", "hello"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("controlUnknown"));
        let again = send_with(&state, antigravity_message("m1", "ag", "hello"), &chat).await;
        assert_eq!(again, sent);
        assert_eq!(chat.antigravity_sent().len(), 1);
        assert!(!state.agent_controls.pending(AgentKind::Antigravity, "ag"));
        let mut observation = Observation::default();
        claim_turn_start(
            &state,
            AgentKind::Antigravity,
            "ag",
            LifecycleEvent::TurnStart,
            &mut observation,
        );
        assert_eq!(observation.control_operation_id, None);
        assert_eq!(observation.turn_id, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_delivered_message_no_turn_answers_becomes_unknown_when_the_window_ends() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Antigravity, "ag");
        let chat = Chat::new(false, None).antigravity(true, Some(AntigravitySend::Delivered));
        let sent = send_with(&state, antigravity_message("m1", "ag", "hello"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("controlUnknown"));
        let operation = state
            .agent_controls
            .existing(&operation_id("mac-console", "m1"))
            .unwrap()
            .unwrap();
        assert_eq!(operation.status, "unknown");
        // A turn that starts after the window is nobody's answer.
        let mut observation = Observation::default();
        claim_turn_start(
            &state,
            AgentKind::Antigravity,
            "ag",
            LifecycleEvent::TurnStart,
            &mut observation,
        );
        assert_eq!(observation.control_operation_id, None);
    }

    #[test]
    fn a_manual_turn_cannot_confirm_a_pending_native_rpc() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        for (kind, transport) in [
            (AgentKind::Antigravity, Transport::AntigravityLs),
            (AgentKind::Codex, Transport::CodexCli),
            (AgentKind::Grok, Transport::GrokRpc),
        ] {
            let id = operation_id("mac-console", kind.as_str());
            let store = &state.agent_controls;
            store
                .begin(Operation {
                    wakes: true,
                    transport: Some(transport),
                    id: id.clone(),
                    kind,
                    session_id: "s".into(),
                    phone_id: "mac-console".into(),
                    generation: None,
                    text: "hello".into(),
                    files: vec![],
                    expected_result_id: None,
                    status: "queued".into(),
                    reason: None,
                    turn_id: None,
                })
                .unwrap();
            store.finish(&id, "dispatched", None).unwrap();
            let mut observation = Observation {
                turn_id: Some("manual".into()),
                ..Observation::default()
            };
            claim_turn_start(
                &state,
                kind,
                "s",
                LifecycleEvent::TurnStart,
                &mut observation,
            );
            assert_eq!(observation.control_operation_id, None);
            assert_eq!(observation.turn_id.as_deref(), Some("manual"));
        }
    }

    #[test]
    fn only_antigravity_turn_starts_are_matched_to_a_waiting_message() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let id = operation_id("mac-console", "m1");
        state
            .agent_controls
            .begin(Operation {
                wakes: true,
                transport: None,
                id: id.clone(),
                kind: AgentKind::Antigravity,
                session_id: "ag".into(),
                phone_id: "mac-console".into(),
                generation: None,
                text: "hello".into(),
                files: Vec::new(),
                expected_result_id: None,
                status: "queued".into(),
                reason: None,
                turn_id: None,
            })
            .unwrap();
        state
            .agent_controls
            .finish(&id, "dispatched", Some("turn-x".into()))
            .unwrap();
        let claimed = |kind, session: &str, event| {
            let mut observation = Observation::default();
            claim_turn_start(&state, kind, session, event, &mut observation);
            observation.control_operation_id
        };
        let ag = AgentKind::Antigravity;
        assert_eq!(claimed(ag, "ag", LifecycleEvent::TurnStart), Some(id));
        // Not another event, another session, or another Agent.
        assert_eq!(claimed(ag, "ag", LifecycleEvent::Activity), None);
        assert_eq!(claimed(ag, "ag", LifecycleEvent::TurnEnd), None);
        assert_eq!(claimed(ag, "other", LifecycleEvent::TurnStart), None);
        assert_eq!(
            claimed(AgentKind::Cursor, "ag", LifecycleEvent::TurnStart),
            None
        );
    }

    #[tokio::test]
    async fn the_antigravity_sidecar_only_wakes_conversations_the_app_owns() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        for event in [LifecycleEvent::SessionStart, LifecycleEvent::TurnStart] {
            state.agents.apply_event(
                AgentKind::Antigravity,
                event,
                "busy",
                None,
                Some("/tmp/project".into()),
                0,
            );
        }
        // The stand-in has no answer queued: being asked would fail the test.
        let chat = Chat::new(false, None).antigravity(true, None);
        let sent = send_with(&state, antigravity_message("m1", "busy", "hi"), &chat).await;
        assert_eq!(sent.status, "queued");
        // An `agy` conversation is idle and ended like any other, but has no sidecar to carry it.
        ended(&state, AgentKind::Antigravity, "agy");
        let chat = Chat::new(false, None).antigravity(false, None);
        let sent = send_with(&state, antigravity_message("m2", "agy", "hi"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("idleUnsupported"));
        assert!(chat.antigravity_sent().is_empty());
    }

    #[test]
    fn the_antigravity_sidecar_is_looked_up_only_when_idle_or_ended() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let working = json!({"kind":"antigravity","sessionId":"w","state":"working"});
        assert!(can_send_with(&state, &working, &|_, _| panic!("looked up a working one")).ok);
        for lifecycle in ["idle", "ended"] {
            let rec = json!({"kind":"antigravity","sessionId":"i","state":lifecycle});
            let asked = std::cell::RefCell::new(Vec::new());
            let can = can_send_with(&state, &rec, &|kind, sid| {
                asked.borrow_mut().push((kind, sid.to_string()));
                true
            });
            assert!(can.ok, "{lifecycle}");
            assert_eq!(
                asked.into_inner(),
                [(AgentKind::Antigravity, "i".to_string())]
            );
            let refused = can_send_with(&state, &rec, &|_, _| false);
            assert_eq!(refused.reason.as_deref(), Some("idleUnsupported"));
        }
    }

    #[test]
    fn the_console_flags_the_antigravity_conversations_the_app_can_carry_a_message_to() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let mut snapshot = json!([
            {"kind":"antigravity","sessionId":"app","state":"idle"},
            {"kind":"antigravity","sessionId":"app-ended","state":"ended"},
            {"kind":"antigravity","sessionId":"agy","state":"idle"},
            {"kind":"antigravity","sessionId":"busy","state":"working"},
            {"kind":"antigravity","sessionId":"asking","state":"idle","waitingRequestId":"r1"},
        ]);
        mark_messageable(&state, &mut snapshot, &|kind, sid| {
            kind == AgentKind::Antigravity && sid.starts_with("app") || sid == "asking"
        });
        let flagged: Vec<&str> = snapshot
            .as_array()
            .unwrap()
            .iter()
            .filter(|rec| rec["canMessage"] == true)
            .filter_map(|rec| rec["sessionId"].as_str())
            .collect();
        assert_eq!(flagged, ["app", "app-ended"]);
    }

    #[test]
    fn console_exposes_send_decisions_and_only_marks_allowed_wakes() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        state.agent_controls.begin(queued_operation()).unwrap();
        let mut snapshot = json!([
            {"kind":"cursor","sessionId":"busy","state":"working"},
            {"kind":"cursor","sessionId":"asking","state":"idle","waitingRequestId":"r1"},
            {"kind":"cursor","sessionId":"idle","state":"idle"},
            {"kind":"cursor","sessionId":"chat","state":"idle"},
            {"kind":"codex","sessionId":"desktop","state":"idle","terminal":"codex-app","desktop":{"connected":false}},
        ]);
        mark_messageable(&state, &mut snapshot, &|kind, sid| {
            assert_eq!(kind, AgentKind::Cursor);
            assert!(matches!(sid, "idle" | "chat"));
            true
        });
        for index in 0..3 {
            assert_eq!(snapshot[index]["canInterject"], json!({"ok":true}));
        }
        assert_eq!(snapshot[2]["canMessage"], true);
        assert_eq!(
            snapshot[3]["canInterject"],
            json!({"ok":false,"reason":"controlStarting"})
        );
        assert_eq!(
            snapshot[4]["canInterject"],
            json!({"ok":false,"reason":"desktopDisconnected"})
        );
        for index in [0, 1, 3, 4] {
            assert!(snapshot[index].get("canMessage").is_none());
        }
    }

    #[test]
    fn held_failure_cards_do_not_make_ended_sessions_messageable() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Claude, "ended-fail");
        let failure_task = crate::agents::failure::task(
            AgentKind::Claude,
            "ended-fail",
            "/tmp/project",
            &TurnResult {
                notify: None,
                id: "r1".into(),
                outcome: TurnOutcome::Failed,
                source: Some("hook".into()),
                turn_id: None,
                reason: None,
                summary: None,
                at: 0,
            },
            crate::agents::failure::Continuation::Unavailable,
            Lang::En,
        );
        let (entry, _rx) = state.registry.create(failure_task, None);
        assert!(entry.held);
        let mut snapshot = super::super::subs::agents_snapshot_for_gui(&state);
        mark_messageable(&state, &mut snapshot, &|_, _| false);
        let rec = snapshot
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sessionId"] == "ended-fail")
            .unwrap();
        assert_eq!(rec["waitingRequestId"], entry.request_id);
        assert_eq!(effective_state(&state, rec), EffectiveState::Ended);
        assert_eq!(
            rec["canInterject"],
            json!({"ok": false, "reason": "idleUnsupported"})
        );
        assert!(rec.get("canMessage").is_none());
    }

    #[test]
    fn the_console_snapshot_flags_exactly_the_chats_it_can_message() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let mut snapshot = json!([
            {"kind":"cursor","sessionId":"idle","state":"idle"},
            {"kind":"cursor","sessionId":"ended","state":"ended"},
            {"kind":"cursor","sessionId":"gone","state":"ended"},
            {"kind":"cursor","sessionId":"busy","state":"working"},
            {"kind":"cursor","sessionId":"asking","state":"idle","waitingRequestId":"r1"},
            {"kind":"claude","sessionId":"claude","state":"idle"},
            {"kind":"codex","sessionId":"codex","state":"ended"},
            {"kind":"codex","sessionId":"desktop","state":"ended","desktop":{"connected":true}},
        ]);
        mark_messageable(&state, &mut snapshot, &|_, sid| sid != "gone");
        let flagged: Vec<&str> = snapshot
            .as_array()
            .unwrap()
            .iter()
            .filter(|rec| rec["canMessage"] == true)
            .filter_map(|rec| rec["sessionId"].as_str())
            .collect();
        assert_eq!(flagged, ["idle", "ended", "desktop"]);
    }

    #[tokio::test]
    async fn an_unread_note_does_not_block_a_native_wake() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let note = serde_json::from_value(json!({
            "message": {"text": "For later"},
            "questions": [{"message": "", "predefinedOptions": ["Received"]}],
            "isMarkdown": true, "source": "Cursor", "lang": "en",
            "agentKind": "cursor", "agentSessionId": "chat",
            "async": true, "selectOnly": true, "single": true,
            "nativeRequestId": "note/original"
        }))
        .unwrap();
        let (entry, _waiter) = state.registry.create(note, None);
        let chat = Chat::new(
            true,
            Some(MessageResult::Rejected("nativeUnavailable".into())),
        );
        let sent = send_with(&state, message("m1", "chat", "hello"), &chat).await;
        assert_eq!(sent, InterjectResult::rejected("nativeUnavailable"));
        // The route's own rejection proves the note did not trigger the waiting-request gate.
        assert_eq!(chat.sent().len(), 1);
        assert!(entry.held);
        assert_eq!(state.registry.in_flight_count(), 1);
    }

    #[tokio::test]
    async fn a_message_to_an_ended_chat_starts_a_turn_and_brings_the_session_back() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let chat = Chat::new(true, Some(MessageResult::Started("turn-1".into())));
        let sent = send_with(&state, message("m1", "chat", "hello"), &chat).await;
        assert_eq!(sent.status, "delivered");
        assert_eq!(sent.reason, None);
        assert_eq!(sent.started_control.unwrap().turn_id, "turn-1");
        let calls = chat.sent();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            (calls[0].0.as_str(), calls[0].2.as_str()),
            ("chat", "hello")
        );
        let rec = record(&state, "chat");
        assert_eq!(rec["state"], "working");
        assert_eq!(rec["activeTurnId"], "turn-1");
    }

    #[tokio::test]
    async fn a_message_with_files_names_them_in_the_text_cursor_receives() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let chat = Chat::new(true, Some(MessageResult::Started("turn-1".into())));
        let mut with_file = message("m1", "chat", "look");
        with_file.files = vec![FileAttachment {
            path: "/tmp/a.png".into(),
            name: "a.png".into(),
            size: 3,
            is_image: true,
        }];
        assert_eq!(
            send_with(&state, with_file, &chat).await.status,
            "delivered"
        );
        assert_eq!(
            chat.sent()[0].2,
            "look\n\nAttached file: a.png (/tmp/a.png)"
        );
    }

    #[tokio::test]
    async fn a_chat_no_cursor_window_has_open_is_refused_in_each_callers_words() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let chat = Chat::new(true, Some(MessageResult::Rejected("notFound".into())));
        let refused = send_with(&state, message("m1", "chat", "hello"), &chat).await;
        assert_eq!(refused.status, "rejected");
        // The journal and the failure card keep the precise word ...
        assert_eq!(refused.reason.as_deref(), Some(CHAT_NOT_LOADED));
        // ... the phone, which has no such word, gets the nearest true one ...
        assert_eq!(
            for_phone(refused.clone()).reason.as_deref(),
            Some("nativeUnavailable")
        );
        // ... and the console says what to do.
        let answer = send_from_console_with(
            &state,
            console("m2", "chat", "hello"),
            &Chat::new(true, Some(MessageResult::Rejected("notFound".into()))),
            Lang::En,
        )
        .await
        .unwrap();
        assert_eq!(answer["status"], "rejected");
        assert_eq!(answer["reason"], CHAT_NOT_LOADED);
        assert!(answer["message"]
            .as_str()
            .unwrap()
            .contains("has not opened this chat"));
        // Nothing was sent, so the session is as it was.
        assert_eq!(record(&state, "chat")["state"], "ended");
    }

    #[tokio::test]
    async fn a_refusal_is_final_for_its_id_and_never_asks_cursor_twice() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let chat = Chat::new(true, Some(MessageResult::Rejected("busy".into())));
        let first = send_with(&state, message("m1", "chat", "hello"), &chat).await;
        let again = send_with(&state, message("m1", "chat", "hello"), &chat).await;
        assert_eq!(first.reason, again.reason);
        assert_eq!(chat.sent().len(), 1);
    }

    #[tokio::test]
    async fn an_answer_that_never_came_is_reported_as_unknown_and_cannot_be_retried_blindly() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let chat = Chat::new(true, Some(MessageResult::Unknown));
        let answer =
            send_from_console_with(&state, console("m1", "chat", "hello"), &chat, Lang::En)
                .await
                .unwrap();
        assert_eq!(answer["status"], "unknown");
        assert!(answer["message"]
            .as_str()
            .unwrap()
            .contains("may have been sent"));
        // The same id gets the same verdict and never reaches Cursor again.
        let retry = send_from_console_with(&state, console("m1", "chat", "hello"), &chat, Lang::En)
            .await
            .unwrap();
        assert_eq!(retry["status"], "unknown");
        assert_eq!(chat.sent().len(), 1);
        assert_eq!(record(&state, "chat")["state"], "ended");
    }

    #[tokio::test]
    async fn the_console_accepts_a_message_the_chat_took() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let chat = Chat::new(true, Some(MessageResult::Started("turn-1".into())));
        let answer =
            send_from_console_with(&state, console("m1", "chat", "hello"), &chat, Lang::Zh)
                .await
                .unwrap();
        assert_eq!(answer["status"], "accepted");
        // A retry of an accepted message is the same acceptance, not a second message.
        let retry = send_from_console_with(&state, console("m1", "chat", "hello"), &chat, Lang::Zh)
            .await
            .unwrap();
        assert_eq!(retry, answer);
        assert_eq!(chat.sent().len(), 1);
    }

    #[tokio::test]
    async fn the_console_checks_its_input_before_it_looks_at_the_chat() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        ended(&state, AgentKind::Cursor, "chat");
        let chat = Chat::new(true, None);
        let reason =
            |answer: Result<Value, String>| answer.unwrap()["reason"].as_str().unwrap().to_string();
        assert_eq!(
            reason(
                send_from_console_with(&state, console("a", "chat", "  \n"), &chat, Lang::En).await
            ),
            "empty"
        );
        let long = "x".repeat(CONSOLE_MAX_CHARS + 1);
        assert_eq!(
            reason(
                send_from_console_with(&state, console("b", "chat", &long), &chat, Lang::En).await
            ),
            "tooLong"
        );
        assert!(
            send_from_console_with(&state, console("", "chat", "hi"), &chat, Lang::En)
                .await
                .is_err()
        );
        assert!(chat.sent().is_empty());
    }

    #[tokio::test]
    async fn pure_hook_requires_a_durable_receipt_and_rejects_a_failed_enqueue() {
        for failed_path in ["controls", "interject.json"] {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let kind = AgentKind::Cursor;
            state
                .agents
                .apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 0);
            let chat = Chat::new(true, None);
            let request = MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
            if failed_path == "controls" {
                std::fs::write(dir.path().join(failed_path), "unwritable").unwrap();
                assert_eq!(
                    deliver(&state, &request, &chat).await,
                    DeliveryOutcome::rejected("controlUnknown")
                );
            } else {
                std::fs::create_dir(dir.path().join(failed_path)).unwrap();
                assert!(matches!(
                    deliver(&state, &request, &chat).await,
                    DeliveryOutcome::Rejected { .. }
                ));
                assert_eq!(
                    deliver(&state, &request, &chat).await,
                    DeliveryOutcome::rejected("queue")
                );
            }
            assert_eq!(state.interject.pending_count("s"), 0);
            assert!(chat.sent().is_empty());
        }
    }

    #[tokio::test]
    async fn consumed_hook_append_replays_without_requeueing_or_waking_an_idle_chat() {
        use crate::agents::messenger::DeliveryTier::HookDeny;
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let kind = AgentKind::Cursor;
        state
            .agents
            .apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 0);
        let chat = Chat::new(true, None);
        let mut request = MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
        let queued = |pending| DeliveryOutcome::HookQueued {
            tier: HookDeny,
            pending,
        };
        assert_eq!(deliver(&state, &request, &chat).await, queued(1));
        assert!(!state.agent_controls.pending(kind, "s"));
        let disk = crate::agents::control::ControlStore::new(dir.path().join("controls"));
        let op = disk.existing(&request.operation_id).unwrap().unwrap();
        assert_eq!(op.status, "hookQueued");
        assert!(!op.wakes);
        assert_eq!(op.transport, Some(Transport::hook(kind)));
        let second = MessageRequest::new(kind, "s", Sender::human("console"), "next", vec![]);
        assert_eq!(deliver(&state, &second, &chat).await, queued(2));
        assert!(matches!(
            state.interject.poll("s"),
            crate::agents::interject::PollOutcome::Message { .. }
        ));
        state
            .agents
            .apply_event(kind, LifecycleEvent::TurnEnd, "s", None, None, 0);
        assert_eq!(record(&state, "s")["state"], "idle");
        assert_eq!(deliver(&state, &request, &chat).await, queued(0));
        request.text = "changed".into();
        assert_eq!(
            deliver(&state, &request, &chat).await,
            DeliveryOutcome::rejected("conflict")
        );
        assert_eq!(state.interject.pending_count("s"), 0);
        assert!(chat.sent().is_empty());
    }

    #[tokio::test]
    async fn working_cursor_only_queues_and_an_unknown_chat_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        state.agents.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "busy",
            None,
            Some("/tmp/project".into()),
            0,
        );
        let chat = Chat::new(true, None);
        let busy = send_from_console_with(&state, console("m1", "busy", "hi"), &chat, Lang::En)
            .await
            .unwrap();
        assert_eq!(busy["delivery"]["tier"], "hookDeny");
        let unknown =
            send_from_console_with(&state, console("m2", "nobody", "hi"), &chat, Lang::En)
                .await
                .unwrap();
        assert_eq!(unknown["reason"], "notFound");
        assert!(chat.sent().is_empty());
    }

    // MARK: Rex terminal

    const REX_PID: u32 = 4242;

    /// A live session in a Rex terminal, as the registry knows it once its hooks have run.
    fn in_rex(state: &Arc<ServerState>, kind: AgentKind, sid: &str, pid: u32) {
        state.agents.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            sid,
            Some(pid),
            Some("/tmp/project".into()),
            0,
        );
        state.agents.set_terminal_for_test(sid, "rex");
    }

    fn terminal_message<'a>(
        kind: AgentKind,
        id: &'a str,
        sid: &'a str,
        text: &'a str,
    ) -> Message<'a> {
        Message {
            kind,
            ..message(id, sid, text)
        }
    }

    /// What a hook does when an Agent starts a turn: the daemon's handler matches the turn to the
    /// message waiting for it, and the registry applies it.
    fn turn_starts(state: &Arc<ServerState>, kind: AgentKind, sid: &str, hook_turn: Option<&str>) {
        let mut observation = Observation {
            turn_id: hook_turn.map(str::to_string),
            ..Observation::default()
        };
        claim_turn_start(
            state,
            kind,
            sid,
            LifecycleEvent::TurnStart,
            &mut observation,
        );
        apply(
            state,
            kind,
            sid,
            LifecycleEvent::TurnStart,
            observation,
            None,
        );
    }

    mod terminal {
        use super::super::super::antigravity_tree::Seen;
        use super::*;
        use crate::agents::messenger::DeliveryTier::{LosslessHook, RexTerminal};
        use crate::integrations::rex_terminal::fake::{self, Script, Typed};
        use crate::integrations::rex_terminal::{DraftFate, Outcome, Reason};

        fn submitted() -> Outcome {
            Outcome::Submitted {
                draft: DraftFate::None,
            }
        }

        fn no_app_chat() -> Chat {
            Chat::new(false, None).antigravity(false, None)
        }

        #[tokio::test]
        async fn a_message_to_an_idle_session_in_a_rex_terminal_is_typed_and_its_turn_answers_it() {
            for (kind, sid, hook_turn) in [
                (AgentKind::Claude, "cl", None),
                (AgentKind::Codex, "cx", Some("codex-turn")),
                (AgentKind::Grok, "gk", Some("grok-turn")),
                (AgentKind::Antigravity, "ag", None),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let state = state(directory.path());
                in_rex(&state, kind, sid, REX_PID);
                let rex = fake::install(None);
                let rec = record(&state, sid);
                assert_eq!(rec["state"], "idle");
                // Nothing but the terminal carries a message to it.
                assert!(can_send_with(&state, &rec, &|_, _| false).ok, "{kind:?}");
                rex.script(Script::new(submitted()).on_enter({
                    let state = state.clone();
                    move || turn_starts(&state, kind, sid, hook_turn)
                }));
                let sent = send_with(
                    &state,
                    terminal_message(kind, "m1", sid, "please go on"),
                    &no_app_chat(),
                )
                .await;
                assert_eq!(sent.status, "delivered", "{kind:?}");
                let started = sent.started_control.expect("the turn answered the message");
                assert_eq!(
                    rex.typed(),
                    [Typed {
                        pid: REX_PID,
                        text: "please go on".into(),
                        mode: DeliveryMode::Idle,
                        entered: true,
                    }],
                    "{kind:?}"
                );
                // The turn the registry runs is the one the operation was told about; an Agent
                // that names its turns gets to name this one.
                let rec = record(&state, sid);
                assert_eq!(rec["state"], "working");
                assert_eq!(rec["activeTurnId"], started.turn_id);
                if let Some(hook_turn) = hook_turn {
                    assert_eq!(started.turn_id, hook_turn);
                }
                apply(
                    &state,
                    kind,
                    sid,
                    LifecycleEvent::TurnEnd,
                    completed(),
                    None,
                );
                let result = state.agents.last_turn_result(kind, sid).unwrap();
                assert_eq!(result.turn_id.as_deref(), Some(started.turn_id.as_str()));
                // The same message again is answered from the journal; nothing is typed twice.
                let again = send_with(
                    &state,
                    terminal_message(kind, "m1", sid, "please go on"),
                    &no_app_chat(),
                )
                .await;
                assert_eq!(again.status, "delivered");
                assert_eq!(rex.typed().len(), 1);
            }
        }

        fn working_request(state: &Arc<ServerState>, kind: AgentKind) -> MessageRequest {
            in_rex(state, kind, "s", REX_PID);
            turn_starts(state, kind, "s", Some("active"));
            MessageRequest::new(
                kind,
                "s",
                Sender::human("console"),
                "  line one\r\nline\ttwo  ",
                vec![],
            )
        }

        #[tokio::test(start_paused = true)]
        async fn a_matching_prompt_submit_confirms_the_steer_without_starting_a_turn() {
            use sha2::{Digest, Sha256};
            for kind in [AgentKind::Claude, AgentKind::Codex] {
                let directory = tempfile::tempdir().unwrap();
                let state = state(directory.path());
                let request = working_request(&state, kind);
                let sha = format!("{:x}", Sha256::digest(b"line one\nline    two"));
                let (enter, entered) = tokio::sync::oneshot::channel();
                let rex = fake::install(Some(
                    Script::new(submitted())
                        .while_typing({
                            let state = state.clone();
                            let sha = sha.clone();
                            move || {
                                assert!(!state
                                    .agent_controls
                                    .confirm_steering_prompt(kind, "s", &sha))
                            }
                        })
                        .on_enter(move || enter.send(()).unwrap()),
                ));
                let hook = async {
                    entered.await.unwrap();
                    assert!(!state
                        .agent_controls
                        .confirm_steering_prompt(kind, "s", "other"));
                    let event = json!({
                        "type": "agentEvent", "agent": kind.as_str(), "event": "turn-start",
                        "session_id": "s", "prompt_sha256": sha,
                    });
                    let mut reader: Reader =
                        Box::new(std::io::Cursor::new(format!("{event}\n").into_bytes()));
                    let mut writer: Writer = Box::new(tokio::io::sink());
                    control_loop(&mut reader, &mut writer, &state).await;
                };
                let chat = no_app_chat();
                let (outcome, ()) = tokio::join!(deliver(&state, &request, &chat), hook);
                assert_eq!(
                    outcome,
                    DeliveryOutcome::Delivered {
                        woke: false,
                        tier: RexTerminal,
                        transport: "rexTerminal",
                        started_control: None,
                    }
                );
                assert_eq!(record(&state, "s")["activeTurnId"], "active");
                assert_eq!(deliver(&state, &request, &chat).await, outcome);
                assert_eq!(rex.typed().len(), 1);
                assert_eq!(rex.typed()[0].mode, DeliveryMode::WorkingSteer);
                assert!(rex.typed()[0].entered);
                assert!(!state
                    .agent_controls
                    .confirm_steering_prompt(kind, "s", &sha));
                assert_eq!(state.interject.pending_count("s"), 0);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn unconfirmed_steers_have_a_final_native_queue_receipt() {
            use sha2::{Digest, Sha256};
            for kind in [
                AgentKind::Grok,
                AgentKind::Antigravity,
                AgentKind::Claude,
                AgentKind::Codex,
            ] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let request = working_request(&state, kind);
                let chat = no_app_chat();
                let rex = fake::install(Some(Script::new(submitted())));
                let outcome = deliver(&state, &request, &chat).await;
                assert_eq!(
                    outcome,
                    DeliveryOutcome::NativeQueued {
                        woke: false,
                        tier: RexTerminal,
                        transport: "rexTerminal"
                    }
                );
                assert_eq!(deliver(&state, &request, &chat).await, outcome);
                assert_eq!(rex.typed().len(), 1);
                assert_eq!(rex.typed()[0].mode, DeliveryMode::WorkingSteer);
                assert!(rex.typed()[0].entered);
                assert!(!state.agent_controls.pending(kind, "s"));
                assert!(state.agent_controls.awaiting_start(kind, "s").is_none());
                let sha = format!("{:x}", Sha256::digest(b"line one\nline    two"));
                assert!(!state
                    .agent_controls
                    .confirm_steering_prompt(kind, "s", &sha));
                assert_eq!(state.interject.pending_count("s"), 0);
            }
        }

        #[tokio::test]
        async fn only_a_clean_working_refusal_reaches_the_lossless_hook() {
            for (answer, expected, pending) in [
                (
                    Outcome::NotSent(Reason::Draft),
                    DeliveryOutcome::HookQueued {
                        tier: LosslessHook,
                        pending: 1,
                    },
                    1,
                ),
                (
                    Outcome::Left,
                    DeliveryOutcome::rejected("terminalLeftover"),
                    0,
                ),
                (
                    Outcome::Unknown,
                    DeliveryOutcome::Unknown {
                        tier: RexTerminal,
                        transport: "rexTerminal",
                    },
                    0,
                ),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let request = working_request(&state, AgentKind::Claude);
                let rex = fake::install(Some(Script::new(answer)));
                let chat = no_app_chat();
                for _ in 0..2 {
                    assert_eq!(deliver(&state, &request, &chat).await, expected);
                    assert_eq!(state.interject.pending_count("s"), pending);
                }
                assert_eq!(rex.typed().len(), 1);
                assert_eq!(rex.typed()[0].entered, answer == Outcome::Unknown);
                assert!(!state.agent_controls.pending(request.kind, "s"));
            }
        }

        #[tokio::test]
        async fn hosted_codex_only_pins_no_wake_steers_to_the_observed_turn() {
            for allow_wake in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let mut request = working_request(&state, AgentKind::Codex);
                request.allow_wake = allow_wake;
                let rex = fake::install(None);
                let chat = Chat::native(if allow_wake {
                    NativeDelivery::Delivered
                } else {
                    NativeDelivery::NotSent("stateChanged")
                });
                let rec = record(&state, "s");
                let target = messenger_for(&state, &rec, &chat).unwrap();
                let expected = if allow_wake { None } else { Some("active") };
                let plan =
                    plan_send_dry_run_with(&target, &request.sender, "s", expected, &chat).await;
                let outcome = deliver(&state, &request, &chat).await;
                if allow_wake {
                    assert_eq!(plan, Ok(Transport::CodexCli));
                    assert!(matches!(
                        outcome,
                        DeliveryOutcome::Delivered {
                            transport: "codexCli",
                            ..
                        }
                    ));
                } else {
                    assert_eq!(plan, Err("stateChanged"));
                    assert_eq!(outcome, DeliveryOutcome::rejected("notWorking"));
                }
                let calls = chat.calls.lock().unwrap();
                assert_eq!(
                    calls[0].0,
                    Call::CodexProbe(true, expected.map(str::to_owned))
                );
                assert_eq!(
                    calls[1].0,
                    Call::Codex(EffectiveState::Working, expected.map(str::to_owned))
                );
                assert!(rex.typed().is_empty());
                assert_eq!(state.interject.pending_count("s"), 0);
            }
        }

        #[tokio::test]
        async fn codex_steer_skips_the_synthetic_turn_id_of_a_rex_wake() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let kind = AgentKind::Codex;
            in_rex(&state, kind, "s", REX_PID);
            let rex = fake::install(Some(Script::new(submitted()).on_enter({
                let state = state.clone();
                move || turn_starts(&state, kind, "s", None)
            })));
            let wake = send_with(
                &state,
                terminal_message(kind, "wake", "s", "go"),
                &no_app_chat(),
            )
            .await;
            let rec = record(&state, "s");
            assert_eq!(rec["activeTurnId"], wake.started_control.unwrap().turn_id);
            assert_eq!(rec["syntheticTurnId"], true);
            assert_eq!(native_active_turn_id(&rec), None);

            let mut request =
                MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
            request.allow_wake = false;
            let chat = Chat::native(NativeDelivery::Delivered);
            assert!(matches!(
                deliver(&state, &request, &chat).await,
                DeliveryOutcome::Delivered {
                    transport: "codexCli",
                    ..
                }
            ));
            assert_eq!(
                chat.calls.lock().unwrap()[0].0,
                Call::Codex(EffectiveState::Working, None)
            );
            assert_eq!(rex.typed().len(), 1);
            apply(
                &state,
                kind,
                "s",
                LifecycleEvent::TurnEnd,
                completed(),
                None,
            );
            assert!(record(&state, "s").get("syntheticTurnId").is_none());
        }

        #[tokio::test]
        async fn busy_initial_reservation_skips_native_and_rex_and_respects_hook_policy() {
            use std::future::Future;
            use std::task::{Context, Wake, Waker};

            // Observe the receipt when the gate wakes the retry, before the executor polls it again.
            struct RetryWake {
                state: Arc<ServerState>,
                id: String,
                status: StdMutex<Option<String>>,
            }
            impl Wake for RetryWake {
                fn wake(self: Arc<Self>) {
                    let receipt = self.state.agent_controls.existing(&self.id).unwrap();
                    *self.status.lock().unwrap() = receipt.map(|op| op.status);
                }
            }

            for allow_hook in [true, false] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let kind = AgentKind::Codex;
                let mut request = working_request(&state, kind);
                request.allow_wake = false;
                request.allow_hook = allow_hook;
                let rex = fake::install(None);
                let chat = Chat::native(NativeDelivery::Delivered);
                let rec = record(&state, "s");
                let store = &state.agent_controls;
                let other = store
                    .begin(Operation {
                        kind,
                        session_id: "s".into(),
                        wakes: false,
                        status: "steering".into(),
                        transport: Some(Transport::CodexCli),
                        ..queued_operation()
                    })
                    .unwrap();
                store.reject(&other.id, "nativeUnavailable").unwrap();

                // A previously rejected send reclaims the session after planning.
                let gate = store.send_gate.lock().await;
                let target = messenger_for(&state, &rec, &chat).unwrap();
                assert_eq!(
                    store
                        .fallback(&other.id, Transport::Rex, "steering")
                        .unwrap(),
                    FallbackReservation::Reserved
                );

                let first = deliver_planned(&state, &request, &chat, &target, &rec, gate);
                if allow_hook {
                    let observer = Arc::new(RetryWake {
                        state: state.clone(),
                        id: request.operation_id.clone(),
                        status: StdMutex::new(None),
                    });
                    let waker = Waker::from(observer.clone());
                    let mut retry = Box::pin(deliver(&state, &request, &chat));
                    assert!(retry
                        .as_mut()
                        .poll(&mut Context::from_waker(&waker))
                        .is_pending());
                    let outcome = first.await;
                    assert_eq!(
                        observer.status.lock().unwrap().as_deref(),
                        Some("hookQueued")
                    );
                    assert_eq!(
                        outcome,
                        DeliveryOutcome::HookQueued {
                            tier: LosslessHook,
                            pending: 1
                        }
                    );
                    assert_eq!(retry.await, outcome);
                } else {
                    assert_eq!(first.await, DeliveryOutcome::rejected("controlStarting"));
                    assert!(store.existing(&request.operation_id).unwrap().is_none());
                }
                assert!(store.pending(kind, "s"));
                assert!(chat.calls.lock().unwrap().is_empty());
                assert!(rex.typed().is_empty());
                assert_eq!(state.interject.pending_count("s"), usize::from(allow_hook));
            }
        }

        #[tokio::test]
        async fn busy_rex_fallback_after_codex_rejection_replays_the_hook_or_control_starting() {
            for allow_hook in [true, false] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let mut request = working_request(&state, AgentKind::Codex);
                request.allow_wake = false;
                request.allow_hook = allow_hook;
                let rex = fake::install(None);
                let expected = if allow_hook {
                    DeliveryOutcome::HookQueued {
                        tier: LosslessHook,
                        pending: 1,
                    }
                } else {
                    DeliveryOutcome::rejected("controlStarting")
                };
                let receipt = contend_after_codex_rejection(&state, &request, expected).await;
                assert!(rex.typed().is_empty());
                assert_eq!(state.interject.pending_count("s"), usize::from(allow_hook));
                if allow_hook {
                    assert_eq!(receipt.status, "hookQueued");
                    assert_eq!(receipt.transport, Some(Transport::Lossless));
                } else {
                    assert_eq!(receipt.status, "rejected");
                    assert_eq!(receipt.reason.as_deref(), Some("controlStarting"));
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn standalone_codex_tries_no_wake_rex_before_the_lossless_hook() {
            for answer in [submitted(), Outcome::NotSent(Reason::Draft)] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let mut request = working_request(&state, AgentKind::Codex);
                request.allow_wake = false;
                let rex = fake::install(Some(Script::new(answer)));
                let chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
                let target = messenger_for(&state, &record(&state, "s"), &chat).unwrap();
                assert_eq!(
                    plan_send_dry_run_with(&target, &request.sender, "s", Some("active"), &chat)
                        .await,
                    Ok(Transport::Rex)
                );
                let outcome = deliver(&state, &request, &chat).await;
                assert_eq!(rex.typed().len(), 1);
                assert_eq!(rex.typed()[0].mode, DeliveryMode::WorkingSteerNoWake);
                assert_eq!(rex.typed()[0].entered, answer == submitted());
                if answer == submitted() {
                    assert_eq!(
                        outcome,
                        DeliveryOutcome::NativeQueued {
                            woke: false,
                            tier: RexTerminal,
                            transport: "rexTerminal",
                        }
                    );
                    assert_eq!(state.interject.pending_count("s"), 0);
                } else {
                    assert_eq!(
                        outcome,
                        DeliveryOutcome::HookQueued {
                            tier: LosslessHook,
                            pending: 1
                        }
                    );
                }
            }
        }

        #[tokio::test]
        async fn no_wake_rex_fallback_rejects_a_turn_replaced_before_typing_or_enter() {
            check_rex_turn_replaced(Some("active"), Some("replacement")).await;
            check_rex_turn_replaced(None, None).await;
        }

        async fn check_rex_turn_replaced(first: Option<&str>, second: Option<&'static str>) {
            for while_typing in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let kind = AgentKind::Codex;
                in_rex(&state, kind, "s", REX_PID);
                turn_starts(&state, kind, "s", first);
                assert_eq!(record(&state, "s")["turnGen"], 1);
                let mut request =
                    MessageRequest::new(kind, "s", Sender::human("console"), "hi", vec![]);
                request.allow_wake = false;
                let rex = fake::install(None);
                let mut chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
                chat.pause_codex = Some(tokio::sync::Notify::new());
                let mut send = Box::pin(deliver(&state, &request, &chat));
                assert!(futures_util::poll!(&mut send).is_pending());
                let replace_turn = {
                    let state = state.clone();
                    move || {
                        state
                            .agents
                            .apply_event(kind, LifecycleEvent::TurnEnd, "s", None, None, 0);
                        turn_starts(&state, kind, "s", second);
                    }
                };
                let script = Script::new(submitted());
                if while_typing {
                    rex.script(script.while_typing(replace_turn));
                } else {
                    replace_turn();
                    rex.script(script);
                }
                chat.pause_codex.as_ref().unwrap().notify_one();
                assert_eq!(send.await, DeliveryOutcome::rejected("notWorking"));
                let live = record(&state, "s");
                assert_eq!(live["activeTurnId"].as_str(), second);
                assert_eq!(live["turnGen"], 2);
                assert_eq!(rex.typed().len(), usize::from(while_typing));
                assert!(rex.typed().iter().all(|call| !call.entered));
                assert_eq!(state.interject.pending_count("s"), 0);
            }
        }

        #[tokio::test]
        async fn no_wake_native_state_change_never_reaches_rex_or_a_hook() {
            for kind in [AgentKind::Grok, AgentKind::Codex] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let mut request = working_request(&state, kind);
                request.allow_wake = false;
                let rex = fake::install(Some(Script::new(submitted())));
                let chat = Chat::native(NativeDelivery::NotSent("stateChanged"));
                for _ in 0..2 {
                    assert_eq!(
                        deliver(&state, &request, &chat).await,
                        DeliveryOutcome::rejected("notWorking")
                    );
                }
                assert_eq!(chat.calls.lock().unwrap().len(), 1);
                assert!(rex.typed().is_empty());
                assert_eq!(state.interject.pending_count("s"), 0);
            }
        }

        #[tokio::test]
        async fn no_wake_steer_stops_before_enter_when_the_turn_ends_while_typing() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let kind = AgentKind::Claude;
            let mut request = working_request(&state, kind);
            request.allow_wake = false;
            let rex = fake::install(Some(Script::new(submitted()).while_typing({
                let state = state.clone();
                move || {
                    state
                        .agents
                        .apply_event(kind, LifecycleEvent::TurnEnd, "s", None, None, 0);
                }
            })));
            assert_eq!(
                deliver(&state, &request, &no_app_chat()).await,
                DeliveryOutcome::rejected("notWorking")
            );
            assert_eq!(rex.typed()[0].mode, DeliveryMode::WorkingSteerNoWake);
            assert!(!rex.typed()[0].entered);
            assert_eq!(state.interject.pending_count("s"), 0);
        }

        #[tokio::test]
        async fn a_steer_stops_before_submission_if_the_session_ends_or_needs_an_answer() {
            for waiting in [true, false] {
                for allow_wake in [true, false] {
                    let dir = tempfile::tempdir().unwrap();
                    let state = state(dir.path());
                    let kind = AgentKind::Claude;
                    let mut request = working_request(&state, kind);
                    request.allow_wake = allow_wake;
                    let rex = fake::install(Some(Script::new(submitted()).while_typing({
                        let state = state.clone();
                        move || {
                            if waiting {
                                let task = serde_json::from_value(json!({
                                    "message":{"text":"Question","files":[]},
                                    "questions":[{"message":"Continue?", "predefinedOptions":[]}],
                                    "isMarkdown":true, "source":"Claude", "lang":"en", "project":"/tmp/project",
                                    "agentKind":"claude", "agentSessionId":"s"
                                })).unwrap();
                                state.registry.create(task, None);
                            } else {
                                state.agents.apply_event(kind, LifecycleEvent::SessionEnd, "s", None, None, 0);
                            }
                        }
                    })));
                    let outcome = deliver(&state, &request, &no_app_chat()).await;
                    assert!(!rex.typed()[0].entered);
                    if !allow_wake {
                        assert_eq!(outcome, DeliveryOutcome::rejected("notWorking"));
                        assert_eq!(state.interject.pending_count("s"), 0);
                    }
                }
            }
        }

        #[tokio::test]
        async fn an_idle_wake_stops_before_submission_if_a_question_opens_while_typing() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let kind = AgentKind::Claude;
            in_rex(&state, kind, "s", REX_PID);
            let rex = fake::install(Some(Script::new(submitted()).while_typing({
                let state = state.clone();
                move || {
                    let task = serde_json::from_value(json!({
                        "message":{"text":"Question","files":[]},
                        "questions":[{"message":"Continue?", "predefinedOptions":[]}],
                        "isMarkdown":true, "source":"Claude", "lang":"en", "project":"/tmp/project",
                        "agentKind":"claude", "agentSessionId":"s"
                    }))
                    .unwrap();
                    state.registry.create(task, None);
                }
            })));
            let sent = send_with(
                &state,
                terminal_message(kind, "m1", "s", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!(sent.status, "rejected");
            assert!(!rex.typed()[0].entered);
            assert!(state.agent_controls.awaiting_start(kind, "s").is_none());
        }

        #[test]
        fn a_connected_codex_desktop_never_offers_rex() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let _rex = fake::install(None);
            let rec = json!({
                "kind":"codex", "sessionId":"s", "state":"working",
                "pid":REX_PID, "terminal":"rex", "desktop":{"connected":true}
            });
            assert!(!messenger_for(&state, &rec, &no_app_chat()).unwrap().rex);
        }

        #[tokio::test]
        async fn native_non_submission_can_fall_back_to_rex_but_uncertainty_cannot() {
            for (answer, fallback) in [
                (AntigravitySend::NotSent, true),
                (AntigravitySend::Unknown, false),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let state = state(directory.path());
                let kind = AgentKind::Antigravity;
                in_rex(&state, kind, "ag", REX_PID);
                let chat = Chat::new(false, None).antigravity(true, Some(answer));
                let rex = fake::install(Some(Script::new(submitted()).on_enter({
                    let state = state.clone();
                    move || turn_starts(&state, kind, "ag", None)
                })));
                let request =
                    MessageRequest::new(kind, "ag", Sender::human("console"), "review", vec![]);
                let outcome = deliver(&state, &request, &chat).await;
                if fallback {
                    assert!(matches!(
                        outcome,
                        DeliveryOutcome::Delivered {
                            transport: "rexTerminal",
                            ..
                        }
                    ));
                } else {
                    assert!(matches!(
                        outcome,
                        DeliveryOutcome::Unknown {
                            transport: "antigravityApp",
                            ..
                        }
                    ));
                }
                assert_eq!(deliver(&state, &request, &chat).await, outcome);
                assert_eq!(chat.antigravity_sent().len(), 1);
                assert_eq!(rex.typed().len(), usize::from(fallback));
            }
        }

        #[tokio::test]
        async fn the_files_of_a_message_are_named_in_the_text_that_is_typed() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            in_rex(&state, AgentKind::Claude, "cl", REX_PID);
            let rex = fake::install(Some(Script::new(Outcome::NotSent(Reason::NotReady))));
            let mut with_file = terminal_message(AgentKind::Claude, "m1", "cl", "look");
            with_file.files = vec![FileAttachment {
                path: "/tmp/a.png".into(),
                name: "a.png".into(),
                size: 3,
                is_image: true,
            }];
            send_with(&state, with_file, &no_app_chat()).await;
            assert_eq!(
                rex.typed()[0].text,
                "look\n\nAttached file: a.png (/tmp/a.png)"
            );
        }

        #[tokio::test]
        async fn a_message_the_terminal_did_not_take_is_refused_for_good_in_the_callers_words() {
            for (outcome, reason) in [
                (Outcome::NotSent(Reason::Unavailable), "terminalUnavailable"),
                (Outcome::NotSent(Reason::NotReady), "terminalNotReady"),
                (Outcome::NotSent(Reason::Draft), "terminalDraft"),
                (Outcome::NotSent(Reason::RefusedText), "terminalRefusedText"),
                (Outcome::Left, "terminalLeftover"),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let state = state(directory.path());
                in_rex(&state, AgentKind::Claude, "cl", REX_PID);
                let rex = fake::install(Some(Script::new(outcome)));
                let kind = AgentKind::Claude;
                let sent = send_with(
                    &state,
                    terminal_message(kind, "m1", "cl", "hello"),
                    &no_app_chat(),
                )
                .await;
                assert_eq!(sent, InterjectResult::rejected(reason));
                // Final for its id: the stand-in has no second answer queued.
                let again = send_with(
                    &state,
                    terminal_message(kind, "m1", "cl", "hello"),
                    &no_app_chat(),
                )
                .await;
                assert_eq!(again, sent);
                assert_eq!(rex.typed().len(), 1);
                // Nothing is left waiting, so a new message is a new operation, and the console
                // says what happened in words.
                assert!(!state.agent_controls.pending(kind, "cl"));
                rex.script(Script::new(outcome));
                let answer = send_from_console_with(
                    &state,
                    ConsoleMessage {
                        kind,
                        ..console("m2", "cl", "hello")
                    },
                    &no_app_chat(),
                    Lang::En,
                )
                .await
                .unwrap();
                let expected_status = if reason == "terminalLeftover" {
                    "unknown"
                } else {
                    "rejected"
                };
                assert_eq!(answer["status"], expected_status, "{reason}");
                assert_eq!(answer["reason"], reason);
                let words = answer["message"].as_str().unwrap();
                assert!(!words.contains(reason), "{words}");
            }
        }

        #[tokio::test]
        async fn a_message_that_may_have_been_entered_is_unknown_and_is_not_claimed_by_a_later_turn(
        ) {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            in_rex(&state, AgentKind::Grok, "gk", REX_PID);
            let rex = fake::install(Some(Script::new(Outcome::Unknown)));
            let kind = AgentKind::Grok;
            let sent = send_with(
                &state,
                terminal_message(kind, "m1", "gk", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!(sent, InterjectResult::rejected("controlUnknown"));
            assert!(rex.typed()[0].entered);
            assert!(!state.agent_controls.pending(kind, "gk"));
            let mut observation = Observation::default();
            claim_turn_start(
                &state,
                kind,
                "gk",
                LifecycleEvent::TurnStart,
                &mut observation,
            );
            assert_eq!(observation.control_operation_id, None);
        }

        #[tokio::test]
        async fn a_turn_that_starts_while_the_message_is_typed_cancels_it_before_enter() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            let kind = AgentKind::Claude;
            in_rex(&state, kind, "cl", REX_PID);
            // The person pressed Enter on something of their own meanwhile.
            let rex = fake::install(Some(Script::new(submitted()).while_typing({
                let state = state.clone();
                move || turn_starts(&state, kind, "cl", None)
            })));
            let sent = send_with(
                &state,
                terminal_message(kind, "m1", "cl", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!(sent, InterjectResult::rejected("stateChanged"));
            assert!(!rex.typed()[0].entered);
            // Their turn is theirs: it was not taken for the answer to the message.
            assert_eq!(record(&state, "cl")["state"], "working");
            assert!(state.agent_controls.awaiting_start(kind, "cl").is_none());
        }

        #[tokio::test]
        async fn grok_rpc_refusal_cannot_fall_back_to_a_reused_terminal() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            in_rex(&state, AgentKind::Grok, "old", REX_PID);
            let mut chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
            chat.rotate_on_grok_send = Some(state.clone());
            let rex = fake::install(None);
            let sent = send_with(
                &state,
                terminal_message(AgentKind::Grok, "m1", "old", "hello"),
                &chat,
            )
            .await;
            assert_eq!(record(&state, "old")["state"], "ended");
            assert_eq!(sent, InterjectResult::rejected("stateChanged"));
            assert!(rex.typed().is_empty());
        }

        #[tokio::test]
        async fn a_rotated_terminal_cannot_submit_the_previous_sessions_paste() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            in_rex(&state, AgentKind::Grok, "old", REX_PID);
            let rex = fake::install(Some(Script::new(submitted()).while_typing({
                let state = state.clone();
                move || in_rex(&state, AgentKind::Grok, "new", REX_PID)
            })));
            let sent = send_with(
                &state,
                terminal_message(AgentKind::Grok, "m1", "old", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!(sent.status, "rejected");
            assert!(!rex.typed()[0].entered);
        }

        #[tokio::test]
        async fn only_the_session_that_owns_the_process_is_typed_to() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            let kind = AgentKind::Claude;
            // A new conversation in the same terminal ends the old one.
            in_rex(&state, kind, "old", REX_PID);
            in_rex(&state, kind, "new", REX_PID);
            assert_eq!(record(&state, "old")["state"], "ended");
            let rex = fake::install(None);
            // The old one keeps the process it had, and nothing is typed for it.
            let sent = send_with(
                &state,
                terminal_message(kind, "m1", "old", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!(sent, InterjectResult::rejected("idleUnsupported"));
            assert!(rex.typed().is_empty());
            rex.script(Script::new(Outcome::NotSent(Reason::NotReady)));
            let sent = send_with(
                &state,
                terminal_message(kind, "m2", "new", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!(sent, InterjectResult::rejected("terminalNotReady"));
            assert_eq!(rex.typed().len(), 1);
        }

        #[test]
        fn a_process_with_two_live_sessions_is_shared() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            state.agents.apply_event(
                AgentKind::Claude,
                LifecycleEvent::SessionStart,
                "a",
                Some(7),
                None,
                0,
            );
            state.agents.apply_event(
                AgentKind::Claude,
                LifecycleEvent::SessionStart,
                "c",
                Some(8),
                None,
                0,
            );
            state.agents.apply_event(
                AgentKind::Claude,
                LifecycleEvent::SessionStart,
                "b",
                Some(7),
                None,
                0,
            );
            // Rotating PID 7 onto "b" ends "a": "b" owns the terminal, while ended "a" shares it
            // with live "b".
            assert!(
                state
                    .agents
                    .terminal_owner(AgentKind::Claude, "a", None)
                    .unwrap()
                    .shares_process
            );
            assert!(
                !state
                    .agents
                    .terminal_owner(AgentKind::Claude, "b", None)
                    .unwrap()
                    .shares_process
            );
            assert!(
                !state
                    .agents
                    .terminal_owner(AgentKind::Claude, "c", None)
                    .unwrap()
                    .shares_process
            );
            // A multi-session host (DSH) can leave two live records on the same PID.
            state.agents.apply_event(
                AgentKind::Dsh,
                LifecycleEvent::SessionStart,
                "d",
                Some(7),
                None,
                0,
            );
            assert!(
                state
                    .agents
                    .terminal_owner(AgentKind::Claude, "b", None)
                    .unwrap()
                    .shares_process
            );
            assert!(
                state
                    .agents
                    .terminal_owner(AgentKind::Dsh, "d", None)
                    .unwrap()
                    .shares_process
            );
        }

        #[test]
        fn no_terminal_is_offered_without_rex_a_supported_agent_and_a_process() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            in_rex(&state, AgentKind::Claude, "cl", REX_PID);
            let rec = record(&state, "cl");
            // No Rex on this machine (a test never reaches a real one).
            assert!(!can_send_with(&state, &rec, &|_, _| false).ok);
            let _rex = fake::install(None);
            assert!(can_send_with(&state, &rec, &|_, _| false).ok);
            // Not the terminal of a Rex block, no process to find the block by, or a session that
            // ended (it keeps the process and the terminal it had, and nobody is there).
            for (field, value) in [
                ("terminal", json!("iterm2")),
                ("terminal", json!(null)),
                ("pid", json!(null)),
                ("state", json!("ended")),
            ] {
                let mut other = rec.clone();
                other[field] = value;
                let can = can_send_with(&state, &other, &|_, _| false);
                assert_eq!(can.reason.as_deref(), Some("idleUnsupported"), "{field}");
            }
            // An Agent whose screen nobody has read, and one that has a channel of its own.
            for kind in ["pi", "cursor"] {
                let mut other = rec.clone();
                other["kind"] = json!(kind);
                assert!(!can_send_with(&state, &other, &|_, _| false).ok, "{kind}");
            }
        }

        #[test]
        fn the_console_offers_its_composer_for_an_idle_session_in_a_rex_terminal() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            in_rex(&state, AgentKind::Grok, "gk", REX_PID);
            let flagged = |state: &Arc<ServerState>| {
                let mut snapshot = state.agents.snapshot();
                mark_messageable(state, &mut snapshot, &|_, _| false);
                snapshot[0]["canMessage"] == true
            };
            assert!(!flagged(&state));
            let _rex = fake::install(None);
            assert!(flagged(&state));
        }

        #[tokio::test]
        async fn antigravity_steers_during_work_and_wakes_when_parked() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            let kind = AgentKind::Antigravity;
            in_rex(&state, kind, "ag", REX_PID);
            state.agents.apply_event(
                kind,
                LifecycleEvent::TurnStart,
                "ag",
                Some(REX_PID),
                None,
                0,
            );
            let rex = fake::install(Some(Script::new(submitted())));
            let sent = send_with(
                &state,
                terminal_message(kind, "m1", "ag", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!((sent.status, sent.pending), ("queued", 0));
            assert_eq!(rex.typed()[0].mode, DeliveryMode::WorkingSteer);
            assert_eq!(state.interject.pending_count("ag"), 0);
            // Paused on a background command: nothing queued is read until it ends.
            state.antigravity_trees.park_for_test("ag");
            assert!(
                messenger(&state, &record(&state, "ag"), &|_, _| false)
                    .unwrap()
                    .rex
            );
            rex.script(Script::new(submitted()).on_enter({
                let state = state.clone();
                move || turn_starts(&state, AgentKind::Antigravity, "ag", None)
            }));
            let sent = send_with(
                &state,
                terminal_message(kind, "m2", "ag", "hello"),
                &no_app_chat(),
            )
            .await;
            assert_eq!(sent.status, "delivered");
            assert!(sent.started_control.is_some());
            assert_eq!(rex.typed()[1].mode, DeliveryMode::Parked);
            state.antigravity_trees.record("ag", Seen::Running);
            assert_eq!(
                effective_state(&state, &record(&state, "ag")),
                EffectiveState::Working
            );
        }

        /// A working Antigravity conversation in a Rex terminal that waits for a background
        /// command, once a terminal is installed.
        fn parked_conversation(state: &Arc<ServerState>) {
            let kind = AgentKind::Antigravity;
            in_rex(state, kind, "ag", REX_PID);
            state.agents.apply_event(
                kind,
                LifecycleEvent::TurnStart,
                "ag",
                Some(REX_PID),
                None,
                0,
            );
            state.antigravity_trees.park_for_test("ag");
        }

        #[tokio::test]
        async fn antigravity_presence_switch_blocks_rex_fallback_and_future_offers() {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let kind = AgentKind::Antigravity;
            in_rex(&state, kind, "ag", REX_PID);
            let rex = fake::install(Some(Script::new(submitted())));
            let mut chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"));
            chat.switch_after_ls = true;
            let rec = record(&state, "ag");
            assert!(messenger_for(&state, &rec, &chat).unwrap().rex);

            let request = MessageRequest::new(kind, "ag", Sender::human("console"), "wake", vec![]);
            assert_eq!(
                deliver(&state, &request, &chat).await,
                DeliveryOutcome::rejected("terminalUnavailable")
            );
            assert_eq!(chat.calls.lock().unwrap().len(), 1);
            assert!(rex.typed().is_empty());
            assert!(!messenger_for(&state, &rec, &chat).unwrap().rex);

            // A same-PID conversation switch during typing must abort before pressing Enter.
            struct ConflictFlag(std::sync::Arc<std::sync::atomic::AtomicBool>);
            impl NativeChat for ConflictFlag {
                fn available(&self, _: AgentKind, _: &str) -> bool {
                    false
                }
                fn antigravity_presence_conflict(&self, _: &str, _: u32) -> bool {
                    self.0.load(std::sync::atomic::Ordering::SeqCst)
                }
                async fn send_cursor(&self, _: &str, _: &str, _: &str) -> MessageResult {
                    unreachable!()
                }
                async fn send_antigravity(
                    &self,
                    _: &str,
                    _: &str,
                    _: Option<&str>,
                ) -> AntigravitySend {
                    unreachable!()
                }
                async fn send_dsh(
                    &self,
                    _: &str,
                    _: &str,
                    _: &str,
                    _: Option<u32>,
                ) -> crate::dsh_host::Delivery {
                    unreachable!()
                }
            }
            let dir2 = tempfile::tempdir().unwrap();
            let state2 = super::super::test_state(dir2.path());
            in_rex(&state2, kind, "ag2", REX_PID);
            let conflict = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            rex.script(Script::new(submitted()).while_typing({
                let conflict = conflict.clone();
                move || conflict.store(true, std::sync::atomic::Ordering::SeqCst)
            }));
            let req2 = MessageRequest::new(kind, "ag2", Sender::human("console"), "wake", vec![]);
            assert_eq!(
                deliver(&state2, &req2, &ConflictFlag(conflict)).await,
                DeliveryOutcome::rejected("terminalNotReady")
            );
            assert_eq!(rex.typed().len(), 1);
            assert!(!rex.typed()[0].entered);
        }

        #[tokio::test]
        async fn competing_idle_turn_stops_initial_reservation_or_ls_fallback() {
            for before_reservation in [true, false] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                let kind = AgentKind::Antigravity;
                in_rex(&state, kind, "ag", REX_PID);
                let rex = fake::install(Some(Script::new(submitted())));
                let mut chat = Chat::native(NativeDelivery::NotSent("nativeUnavailable"))
                    .antigravity(true, None);
                if before_reservation {
                    chat.turn_on_ls_lookup = Some(state.clone());
                } else {
                    chat.turn_on_ls_send = Some(state.clone());
                }
                let request =
                    MessageRequest::new(kind, "ag", Sender::human("console"), "wake", vec![]);
                assert_eq!(
                    deliver(&state, &request, &chat).await,
                    DeliveryOutcome::rejected("stateChanged")
                );
                let receipt = state
                    .agent_controls
                    .existing(&request.operation_id)
                    .unwrap();
                if before_reservation {
                    assert!(receipt.is_none());
                } else {
                    let receipt = receipt.unwrap();
                    assert_eq!(receipt.status, "rejected");
                    assert_eq!(receipt.reason.as_deref(), Some("stateChanged"));
                }
                assert_eq!(
                    chat.calls.lock().unwrap().len(),
                    usize::from(!before_reservation)
                );
                assert!(chat.antigravity_sent().is_empty());
                assert!(rex.typed().is_empty());
            }
        }

        #[tokio::test]
        async fn parked_antigravity_ls_turn_start_must_not_fall_back_to_rex() {
            for outcome in [
                NativeDelivery::Delivered,
                NativeDelivery::Accepted,
                NativeDelivery::Unknown,
            ] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                parked_conversation(&state);
                let rex = fake::install(Some(Script::new(submitted())));
                let mut chat = Chat::native(outcome);
                chat.turn_on_ls_send = Some(state.clone());
                let request = MessageRequest::new(
                    AgentKind::Antigravity,
                    "ag",
                    Sender::human("console"),
                    "wake up",
                    vec![],
                );
                let delivered = deliver(&state, &request, &chat).await;
                assert!(
                    matches!(
                        (outcome, &delivered),
                        (
                            NativeDelivery::Delivered,
                            DeliveryOutcome::Delivered {
                                transport: "antigravityLs",
                                started_control: None,
                                ..
                            }
                        ) | (
                            NativeDelivery::Unknown,
                            DeliveryOutcome::Unknown {
                                transport: "antigravityLs",
                                ..
                            }
                        ) | (
                            NativeDelivery::Accepted,
                            DeliveryOutcome::NativeQueued {
                                transport: "antigravityLs",
                                ..
                            }
                        )
                    ),
                    "outcome={outcome:?} delivered={delivered:?}"
                );
                assert!(
                    rex.typed().is_empty(),
                    "Rex must not double-deliver after AntigravityLs woke the parked session ({outcome:?})"
                );
            }
        }

        #[tokio::test]
        async fn only_a_definite_ls_refusal_can_reach_a_parked_terminal() {
            for (answer, fallback) in [
                (NativeDelivery::NotSent("stateChanged"), true),
                (NativeDelivery::NotSent("nativeUnavailable"), true),
                (NativeDelivery::Unknown, false),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let state = state(dir.path());
                parked_conversation(&state);
                let chat = Chat::native(answer);
                let rex = fake::install(Some(Script::new(submitted()).on_enter({
                    let state = state.clone();
                    move || turn_starts(&state, AgentKind::Antigravity, "ag", None)
                })));
                let request = MessageRequest::new(
                    AgentKind::Antigravity,
                    "ag",
                    Sender::human("console"),
                    "continue",
                    vec![],
                );
                let outcome = deliver(&state, &request, &chat).await;
                if fallback {
                    assert!(matches!(
                        outcome,
                        DeliveryOutcome::Delivered {
                            transport: "rexTerminal",
                            started_control: Some(_),
                            ..
                        }
                    ));
                    assert_eq!(rex.typed()[0].mode, DeliveryMode::Parked);
                } else {
                    assert!(matches!(
                        outcome,
                        DeliveryOutcome::Unknown {
                            transport: "antigravityLs",
                            ..
                        }
                    ));
                }
                assert_eq!(deliver(&state, &request, &chat).await, outcome);
                assert_eq!(chat.calls.lock().unwrap().len(), 1);
                assert_eq!(rex.typed().len(), usize::from(fallback));
                assert_eq!(state.interject.pending_count("ag"), 0);
            }
        }

        #[tokio::test]
        async fn the_phones_message_to_a_parked_conversation_is_typed_or_else_queued() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            let key = super::super::super::ios_agents::agent_key(AgentKind::Antigravity, "ag");
            parked_conversation(&state);
            let rex = fake::install(Some(Script::new(Outcome::NotSent(Reason::NotReady))));
            assert!(
                messenger(&state, &record(&state, "ag"), &|_, _| false)
                    .unwrap()
                    .rex
            );
            // The terminal says no: the message waits in the queue, for the next hook.
            let sent = super::super::super::ios_agents::interject(
                &state,
                "phone",
                "m1",
                &key,
                "first",
                Vec::new(),
            )
            .await;
            assert_eq!((sent.status, sent.pending), ("queued", 1));
            assert_eq!(rex.typed().len(), 1);
            assert_eq!(state.interject.pending_count("ag"), 1);
            state.interject.clear("ag");
            // The terminal takes it: nothing is queued as well.
            rex.script(Script::new(submitted()).on_enter({
                let state = state.clone();
                move || turn_starts(&state, AgentKind::Antigravity, "ag", None)
            }));
            let sent = super::super::super::ios_agents::interject(
                &state,
                "phone",
                "m2",
                &key,
                "second",
                Vec::new(),
            )
            .await;
            assert_eq!(sent.status, "delivered");
            assert!(sent.started_control.is_some());
            assert_eq!(state.interject.pending_count("ag"), 0);
            // A message left in the input box is never queued as well: it would arrive twice.
            state.antigravity_trees.park_for_test("ag");
            rex.script(Script::new(Outcome::Left));
            let sent = super::super::super::ios_agents::interject(
                &state,
                "phone",
                "m3",
                &key,
                "third",
                Vec::new(),
            )
            .await;
            assert_eq!(sent, InterjectResult::rejected("terminalLeftover"));
            assert_eq!(state.interject.pending_count("ag"), 0);
        }

        #[tokio::test]
        async fn the_console_falls_back_to_a_hook_after_a_definite_terminal_refusal() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            parked_conversation(&state);
            let rex = fake::install(Some(Script::new(Outcome::NotSent(Reason::NotReady))));
            let sent = super::super::super::subs::submit_interjection(
                &state,
                "ag",
                "first",
                vec![],
                crate::agents::messenger::QueueMode::Append,
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(sent["delivery"]["tier"], "losslessHook");
            assert_eq!(rex.typed().len(), 1);
            assert_eq!(state.interject.queued_text("ag"), "first");
        }

        #[tokio::test]
        async fn an_im_message_to_a_parked_conversation_is_queued_when_the_terminal_will_not_take_it(
        ) {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            parked_conversation(&state);
            let rex = fake::install(Some(Script::new(Outcome::NotSent(Reason::Draft))));
            let text =
                super::super::super::deliver_msg(&state, "test", "ag", "hello", Lang::En).unwrap();
            assert_eq!(text, crate::i18n::tr(Lang::En, "autoChannel.msgSubmitting"));
            until(|| state.interject.pending_count("ag") == 1).await;
            assert_eq!(rex.typed().len(), 1);
            assert!(state.interject.queued_text("ag").contains("hello"));
        }

        #[test]
        fn a_terminal_wake_preserves_the_agents_own_turn_id() {
            let directory = tempfile::tempdir().unwrap();
            let state = state(directory.path());
            for (kind, own_turn) in [
                (AgentKind::Claude, None),
                (AgentKind::Claude, Some("claude-turn")),
                (AgentKind::Codex, Some("codex-turn")),
                (AgentKind::Grok, Some("grok-turn")),
            ] {
                let id = operation_id("mac-console", &format!("m-{kind:?}-{own_turn:?}"));
                state
                    .agent_controls
                    .begin(Operation {
                        wakes: true,
                        transport: None,
                        id: id.clone(),
                        kind,
                        session_id: "s".into(),
                        phone_id: "mac-console".into(),
                        generation: None,
                        text: "hello".into(),
                        files: Vec::new(),
                        expected_result_id: None,
                        status: "queued".into(),
                        reason: None,
                        turn_id: None,
                    })
                    .unwrap();
                state
                    .agent_controls
                    .finish(&id, "dispatched", Some("ours".into()))
                    .unwrap();
                let mut observation = Observation {
                    turn_id: own_turn.map(str::to_string),
                    ..Observation::default()
                };
                claim_turn_start(
                    &state,
                    kind,
                    "s",
                    LifecycleEvent::TurnStart,
                    &mut observation,
                );
                assert_eq!(observation.control_operation_id, Some(id.clone()));
                assert_eq!(
                    observation.turn_id.as_deref(),
                    Some(own_turn.unwrap_or("ours"))
                );
                state
                    .agent_controls
                    .started(
                        kind,
                        "s",
                        observation.control_operation_id.as_deref(),
                        observation.turn_id.as_deref(),
                    )
                    .unwrap();
            }
        }
    }

    #[test]
    fn terminal_leftover_is_unknown_with_the_specific_explanation() {
        for lang in [Lang::Zh, Lang::En] {
            let receipt = console_receipt(DeliveryOutcome::rejected("terminalLeftover"), lang);
            assert_eq!(receipt["status"], "unknown");
            assert_eq!(receipt["reason"], "terminalLeftover");
            assert_eq!(
                receipt["message"],
                message_refusal("terminalLeftover", lang)
            );
        }
    }

    #[test]
    fn every_refusal_the_console_can_get_is_worded_in_both_languages() {
        for reason in [
            CHAT_NOT_LOADED,
            "nativeUnavailable",
            "idleUnsupported",
            "stateChanged",
            "resultChanged",
            "controlStarting",
            "ended",
            "notFound",
            "empty",
            "tooLong",
            "terminalUnavailable",
            "terminalNotReady",
            "terminalDraft",
            "terminalRefusedText",
            "terminalLeftover",
            "queueChanged",
            "something-new",
        ] {
            let zh = message_refusal(reason, Lang::Zh);
            let en = message_refusal(reason, Lang::En);
            assert!(!zh.is_empty() && !en.is_empty(), "{reason}");
            assert_ne!(zh, en, "{reason}");
            // Each reason has a sentence of its own: the catch-all only names the code.
            if reason.starts_with("terminal") {
                assert!(!zh.contains(reason) && !en.contains(reason), "{reason}");
            }
        }
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn observed_desktop_completion_notifies_the_supervisor_once_and_exit_cleans_up() {
        use crate::agents::collab::supervision::{NoticeKind, INBOX_TAG};
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "observed_desktop_completion_notifies_the_supervisor_once_and_exit_cleans_up",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
        let supervisor = (AgentKind::Claude, "parent".to_owned());
        let child = AgentKind::Codex;
        let sid = "desktop";
        state
            .agents
            .upsert_working(supervisor.0, &supervisor.1, None, None);
        state.agents.upsert_working(child, sid, None, None);
        state
            .agents
            .set_supervisor(child, sid, supervisor.0, &supervisor.1)
            .unwrap();
        let session = crate::codex_desktop::Session {
            connected: true,
            meta: Some(crate::codex_desktop::SessionMeta {
                id: sid.into(),
                title: "Chat".into(),
                manual_title: None,
                cwd: "/tmp/project".into(),
            }),
            state: Arc::new(json!({"turnHistory":{"kind":"canonical", "history":{
                "islands":[{"entries":[{"value":"tail"}]}],
                "entitiesByKey":{"tail":{"turnId":"turn","status":"completed","items":[]}}
            }}})),
            ..Default::default()
        };
        observe_desktop(&state, sid, &session);
        observe_desktop(&state, sid, &session);
        let notices = state.collab_supervision.notices(&supervisor);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, NoticeKind::TurnEnd);
        assert!(state.interject.has_tagged_notice(&supervisor.1, INBOX_TAG));
        apply(
            &state,
            child,
            sid,
            LifecycleEvent::SessionEnd,
            Observation::default(),
            None,
        );
        assert!(state.collab_supervision.notices(&supervisor).is_empty());
        assert!(!state.interject.has_tagged_notice(&supervisor.1, INBOX_TAG));
    }

    #[tokio::test]
    async fn desktop_turns_confirm_the_native_client_message_identity() {
        // Captured Desktop snapshots keep the submitted UUID in params.clientUserMessageId
        // and userMessage.clientId; the item's id is a different, server-generated UUID.
        for status in ["inProgress", "completed"] {
            for identity_in_params in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let state = state(directory.path());
                let id = uuid::Uuid::new_v4().to_string();
                state
                    .agent_controls
                    .begin(Operation {
                        wakes: true,
                        transport: None,
                        id: id.clone(),
                        kind: AgentKind::Codex,
                        session_id: "desktop".into(),
                        phone_id: "phone".into(),
                        generation: None,
                        text: "hello".into(),
                        files: vec![],
                        expected_result_id: None,
                        status: "queued".into(),
                        reason: None,
                        turn_id: None,
                    })
                    .unwrap();
                state.agent_controls.finish(&id, "accepted", None).unwrap();
                let mut turn = json!({"turnId":"native-turn", "status":status,
                    "items":[{"type":"userMessage", "id":"server-message", "text":"hello"}]});
                if identity_in_params {
                    turn["params"] = json!({"clientUserMessageId":id});
                } else {
                    turn["items"][0]["clientId"] = json!(id);
                }
                let session = crate::codex_desktop::Session {
                    connected: true,
                    meta: Some(crate::codex_desktop::SessionMeta {
                        id: "desktop".into(),
                        title: "Chat".into(),
                        manual_title: None,
                        cwd: "/tmp/project".into(),
                    }),
                    state: Arc::new(json!({"turnHistory":{"kind":"canonical", "history":{
                        "islands":[{"entries":[{"value":"tail"}]}], "entitiesByKey":{"tail":turn}
                    }}})),
                    ..Default::default()
                };
                // A matching message UUID in a different session cannot acknowledge this send.
                observe_desktop(&state, "other-session", &session);
                assert_eq!(
                    state.agent_controls.existing(&id).unwrap().unwrap().status,
                    "accepted"
                );
                observe_desktop(&state, "desktop", &session);
                let operation = state.agent_controls.existing(&id).unwrap().unwrap();
                assert_eq!(
                    operation.status, "started",
                    "{status}, params={identity_in_params}"
                );
                assert_eq!(
                    wire_receipt(saved_outcome(&state, &operation)).status,
                    "delivered"
                );
                assert_eq!(operation.turn_id.as_deref(), Some("native-turn"));
                assert!(!state.agent_controls.pending(AgentKind::Codex, "desktop"));
            }
        }
    }

    #[test]
    fn heartbeat_native_result_reads_this_turn_and_does_not_hide_failure() {
        for status in ["completed", "failed"] {
            let (_, observation) = desktop_observation(&json!({"turnId":"t", "status":status,
                "items":[{"type":"agentMessage", "phase":"final_answer", "text":crate::agents::codex_heartbeat::QUIET}]})).unwrap();
            let result = observation.result.unwrap();
            assert_eq!(result.notify, (status == "completed").then_some(false));
        }
        let (_, next) = desktop_observation(&json!({"turnId":"next", "status":"completed",
            "items":[{"type":"agentMessage", "text":"Ordinary completion"}]}))
        .unwrap();
        assert_eq!(next.result.unwrap().notify, None);
    }

    #[test]
    fn native_results_are_independent_of_idle_and_never_assume_success() {
        for (status, outcome) in [
            ("failed", TurnOutcome::Failed),
            ("interrupted", TurnOutcome::Interrupted),
            ("future", TurnOutcome::Unknown),
        ] {
            let (event, observation) =
                desktop_observation(&json!({"turnId":"t","status":status})).unwrap();
            assert_eq!(event, LifecycleEvent::TurnEnd);
            assert_eq!(observation.result.unwrap().outcome, outcome);
        }
        assert!(desktop_observation(&json!({"status":"completed"})).is_none());
    }
    #[test]
    fn continuation_binds_the_result_identity_and_attention_outcome() {
        let mut rec = json!({"lastTurnResult":{"id":"r", "outcome":"failed"}});
        assert!(valid_result(&rec, "r"));
        assert!(!valid_result(&rec, "old"));
        rec["lastTurnResult"]["outcome"] = json!("interrupted");
        assert!(!valid_result(&rec, "r"));
    }
    fn failed_chat(state: &Arc<ServerState>, kind: AgentKind) -> String {
        let result = TurnResult {
            notify: None,
            id: "failure".into(),
            outcome: TurnOutcome::Failed,
            source: (kind == AgentKind::Cursor).then(|| "cursorLog".into()),
            turn_id: Some("failed-turn".into()),
            at: now_ms(),
            reason: None,
            summary: None,
        };
        state.agents.apply_observed(
            kind,
            LifecycleEvent::TurnEnd,
            "chat",
            (kind == AgentKind::Antigravity).then_some(4242),
            Some("/tmp/project".into()),
            0,
            Some(&Observation {
                turn_id: Some("failed-turn".into()),
                result: Some(result),
                ..Default::default()
            }),
        );
        record(state, "chat")["lastTurnResult"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[tokio::test]
    async fn failure_instructions_reach_native_wakes_with_their_actual_receipts() {
        use AgentKind::*;
        use NativeDelivery::{Accepted, Delivered};
        for (kind, answer, transport, status) in [
            (
                Antigravity,
                Delivered,
                Transport::AntigravityLs,
                "delivered",
            ),
            (Antigravity, Accepted, Transport::AntigravityLs, "queued"),
            (Codex, Accepted, Transport::CodexCli, "queued"),
            (Grok, Delivered, Transport::GrokRpc, "delivered"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let result_id = failed_chat(&state, kind);
            let chat = Chat::native(answer);
            let request = Message {
                kind,
                expected_result_id: Some(result_id),
                continuation_instruction: Some("Resume the review"),
                ..message("click", "chat", "")
            };
            let receipt = send_with(&state, request, &chat).await;
            assert_eq!(receipt.status, status, "{kind:?} {:?}", receipt.reason);
            let op = state
                .agent_controls
                .existing(&operation_id("mac-console", "click"))
                .unwrap()
                .unwrap();
            assert_eq!(op.transport, Some(transport));
            assert_eq!(classify_attempt(&op), AttemptOutcome::Succeeded);
            let calls = chat.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(
                calls[0].1,
                format!("{CONTINUE_PROMPT}\n\nUser instruction:\nResume the review")
            );
        }
    }

    #[tokio::test]
    async fn failure_continuation_after_ttl_can_retry_a_definite_rejection_but_not_replay_a_click()
    {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let result_id = failed_chat(&state, AgentKind::Cursor);
        state
            .agents
            .retain_failure(AgentKind::Cursor, "chat", &result_id, now_ms() + 86_400_000);
        state.agents.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "chat",
            None,
            None,
            0,
        );
        let failure_message = |id| Message {
            expected_result_id: Some(result_id.clone()),
            ..message(id, "chat", "")
        };
        let unavailable = Chat::new(true, Some(MessageResult::Rejected("notFound".into())));
        let first = send_with(&state, failure_message("first-click"), &unavailable).await;
        assert_eq!(first.reason.as_deref(), Some(CHAT_NOT_LOADED));
        let ready = Chat::new(true, Some(MessageResult::Started("new-turn".into())));
        assert_eq!(
            send_with(&state, failure_message("first-click"), &ready)
                .await
                .reason
                .as_deref(),
            Some(CHAT_NOT_LOADED)
        );
        assert!(
            ready.sent().is_empty(),
            "retransmitting one click never sends again"
        );
        assert_eq!(
            send_with(&state, failure_message("second-click"), &ready)
                .await
                .status,
            "delivered"
        );
        assert_eq!(ready.sent().len(), 1);
        assert_eq!(record(&state, "chat")["state"], "working");
    }
}
