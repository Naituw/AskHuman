//! A durable note releases its caller before the user acknowledges the card.

use super::agent_control::{LiveChats, NativeChat};
use super::*;
use crate::agents::interject::InterjectReply;
use crate::agents::messenger::{
    AgentMessenger, DeliveryOutcome, EffectiveState, MessageRequest, Sender,
};
use crate::daemon::recovery::{RequestContext, Task};
use crate::history::{NoteDelivery, NoteReply};
use crate::models::ReplyMode;
use anyhow::{Context, Result};

const PREFIX: &str = "note/";

/// Both owned prefixes bypass lifecycle updates. Presentation still uses the stored async flag.
pub(in crate::daemon) fn is_note(id: Option<&str>) -> bool {
    id.is_some_and(|id| id.starts_with(PREFIX)) || is_away_report(id)
}

/// A note saved as an Agent's away report keeps the report's own identity prefix, so a report stored
/// before the popup could mark it is marked as soon as it is presented again.
pub(in crate::daemon) fn is_away_report(id: Option<&str>) -> bool {
    id.is_some_and(|id| id.starts_with(super::cursor_reports::PREFIX))
}

fn is_submission(task: &TaskRequest) -> bool {
    task.r#async && task.native_request_id.is_none()
}

pub(super) struct NoteReceipt {
    pub request_id: String,
    pub note_id: Option<String>,
}

pub(super) fn saved_receipt(
    task: &TaskRequest,
    context: Option<&RequestContext>,
) -> Result<Option<NoteReceipt>> {
    let Some(context) = context.filter(|_| is_submission(task)) else {
        return Ok(None);
    };
    let Some(record) = context
        .store
        .owned_call(&format!("{PREFIX}{}", context.id))?
    else {
        return Ok(None);
    };
    // Preserve pre-upgrade pending cards (`card.note_id == None`) without inventing an ID the card
    // never stored; completed records whose task payload was cleared derive the canonical ID.
    let note_id = match record.task {
        Some(Task::Ask(card)) => card.note_id,
        Some(Task::Confirm(_)) => None,
        None => Some(crate::models::note_id_from_submission(&context.id)),
    };
    Ok(Some(NoteReceipt {
        request_id: context.id.clone(),
        note_id,
    }))
}

/// Keeps a note as an owned call before its caller is released and presents the card at once;
/// `maintain` repeats the presentation if it fails and after a restart.
/// Returns the identity the receipt carries.
pub(super) fn intercept(
    state: &Arc<ServerState>,
    task: &TaskRequest,
    context: Option<&RequestContext>,
) -> Result<Option<NoteReceipt>> {
    if !is_submission(task) {
        return Ok(None);
    }
    let id = context
        .map(|context| context.id.clone())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let note_id = crate::models::note_id_from_submission(&id);
    if collab::child_note(state, task, &note_id) {
        if let Some(key) = ask_dedup::conversation_key(task) {
            state.replay.lock().unwrap().invalidate(&key);
        }
        return Ok(Some(NoteReceipt {
            request_id: id,
            note_id: Some(note_id),
        }));
    }
    let runtime = state
        .recovery
        .as_ref()
        .context("recovery storage is unavailable")?;
    let key = format!("{PREFIX}{id}");
    let mut card = task.clone();
    card.note_id = Some(note_id.clone());
    card.native_request_id = Some(key.clone());
    card.ask_user_question = false;
    card.caller_pid = 0;
    card.agent_pid = None;
    card.perf_id.clear();
    card.perf_autodismiss = false;
    let sequence = state.registry.reserve_sequence();
    runtime
        .store
        .owned(&key, &Task::Ask(Box::new(card)), Some(sequence))?;
    // A note proves the Agent kept working after it got its last answer. An identical question after
    // it is a new one, not a retry of an interrupted call, so the answer must not be replayed.
    if let Some(conversation) = ask_dedup::conversation_key(task) {
        state.replay.lock().unwrap().invalidate(&conversation);
    }
    // The caller's submission holds the lock that presentation needs until it receives the receipt.
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(error) = super::live_update::present_owned(&state, &key).await {
            log(&format!("cannot present retained note: {error:#}"));
        }
    });
    Ok(Some(NoteReceipt {
        request_id: id,
        note_id: Some(note_id),
    }))
}

/// Returns whether the submission ended as a note receipt or storage error.
pub(super) async fn finish_receipt(
    writer: &mut Writer,
    result: Result<Option<NoteReceipt>>,
) -> bool {
    let written = match result {
        Ok(None) => return false,
        Ok(Some(receipt)) => write_receipt(writer, receipt).await,
        Err(error) => {
            log(&format!("cannot retain note: {error:#}"));
            write_failure(writer, error).await
        }
    };
    if let Err(error) = written {
        log(&format!("cannot return note result: {error}"));
    }
    true
}

async fn write_receipt(writer: &mut Writer, receipt: NoteReceipt) -> std::io::Result<()> {
    ipc::write_msg(
        writer,
        &ServerMsg::Accepted {
            request_id: receipt.request_id,
        },
    )
    .await?;
    let stdout = match receipt.note_id.as_deref() {
        Some(note_id) => crate::prompts::no_reply_message_receipt(note_id),
        None => crate::prompts::legacy_no_reply_message_receipt(),
    };
    ipc::write_msg(
        writer,
        &ServerMsg::Final {
            stdout,
            exit_code: 0,
        },
    )
    .await
}

async fn write_failure(writer: &mut Writer, error: anyhow::Error) -> std::io::Result<()> {
    ipc::write_msg(
        writer,
        &ServerMsg::Warn {
            text: format!("Cannot retain note: {error:#}"),
        },
    )
    .await?;
    ipc::write_msg(
        writer,
        &ServerMsg::Final {
            stdout: String::new(),
            exit_code: 1,
        },
    )
    .await
}

pub(super) async fn maintain(state: &Arc<ServerState>) -> Result<()> {
    super::live_update::maintain_owned_asks(state, PREFIX).await
}

/// Only the native chat lookup is cached for display. Sending probes the bridge again.
pub(super) fn reply_mode(state: &Arc<ServerState>, entry: &RequestEntry) -> ReplyMode {
    resolve_target(state, entry, |record| {
        agent_control::messenger(state, record, &agent_control::cached_chat)
    })
    .map_or(ReplyMode::Off, |target| target.mode)
}

struct Target<'a> {
    session: &'a str,
    kind: AgentKind,
    mode: ReplyMode,
}

fn target<'a>(
    state: &Arc<ServerState>,
    entry: &'a RequestEntry,
    chats: &impl NativeChat,
) -> Option<Target<'a>> {
    resolve_target(state, entry, |record| {
        agent_control::messenger_for(state, record, chats)
    })
}

fn resolve_target<'a>(
    state: &ServerState,
    entry: &'a RequestEntry,
    resolve: impl FnOnce(&serde_json::Value) -> Option<AgentMessenger>,
) -> Option<Target<'a>> {
    let session = entry.agent_session_id.as_deref()?;
    let record = state.agents.message_record(entry.agent_family(), session)?;
    let messenger = resolve(&record)?;
    let kind = messenger.kind;
    let mode = match messenger.can_send(&Sender::human(NOTE_REPLY_SENDER)) {
        Err(_) => ReplyMode::Off,
        Ok(_)
            if messenger.state == EffectiveState::Idle
                && collab::coordinating(state, kind, session) =>
        {
            ReplyMode::Interject
        }
        Ok(_) if messenger.state.wakes() => ReplyMode::Wake,
        Ok(_) => ReplyMode::Interject,
    };
    Some(Target {
        session,
        kind,
        mode,
    })
}

/// The acknowledgement records only the route actually used during this submission.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    Ack,
    Queued(NoteReply),
    Woken(NoteReply),
}

impl Route {
    pub(super) fn into_reply(self) -> Option<NoteReply> {
        match self {
            Self::Ack => None,
            Self::Queued(reply) | Self::Woken(reply) => Some(reply),
        }
    }
}

/// Validation errors keep the reply draft on the card.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reject {
    NeedsWake,
    Unavailable,
    Message(String),
}

impl Reject {
    /// The wire reason shared by both clients, including the two mode corrections.
    pub(super) fn into_reason(self) -> String {
        match self {
            Self::NeedsWake => "needsWake".into(),
            Self::Unavailable => "unavailable".into(),
            Self::Message(text) => text,
        }
    }
}

/// Route a reply before accepting the note's terminal decision.
pub(super) async fn route_reply(
    state: &Arc<ServerState>,
    entry: &RequestEntry,
    result: &ChannelResult,
    wake: bool,
) -> std::result::Result<Route, Reject> {
    route_reply_with(state, entry, result, wake, &LiveChats).await
}

// Both surfaces use the original sender key so a wake can be replayed from either surface.
const NOTE_REPLY_SENDER: &str = "popup";
const REPLY_PREFIX: &str = "note-reply/";

async fn route_reply_with(
    state: &Arc<ServerState>,
    entry: &RequestEntry,
    result: &ChannelResult,
    wake: bool,
    chats: &impl NativeChat,
) -> std::result::Result<Route, Reject> {
    let text = result
        .answers
        .iter()
        .filter_map(|answer| answer.user_input.as_deref())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut paths: Vec<_> = result
        .answers
        .iter()
        .flat_map(|answer| answer.files.clone())
        .collect();
    let images: Vec<_> = result
        .answers
        .iter()
        .flat_map(|answer| answer.images.clone())
        .collect();
    if text.is_empty() && paths.is_empty() && images.is_empty() && result.annotations.is_empty() {
        return Ok(Route::Ack);
    }

    let lang = Lang::resolve(&entry.show.lang);
    let existing = |id: &str| {
        state.agent_controls.existing(id).map_err(|error| {
            log(&format!("cannot read note delivery receipt: {error}"));
            Reject::Message(agent_control::message_unknown(lang))
        })
    };
    let base = format!("{REPLY_PREFIX}{}", entry.request_id);
    let mut message_id = base.clone();
    let mut attempt = 1;
    // Each confirmed attempt has a stable native ID across surfaces and restarts. Only a
    // definitive refusal spends that ID without delivering anything.
    let (id, prior) = loop {
        let id = agent_control::operation_id(NOTE_REPLY_SENDER, &message_id);
        let prior = existing(&id)?;
        if !prior.as_ref().is_some_and(|op| {
            op.status == "rejected" && op.reason.as_deref() != Some("terminalLeftover")
        }) {
            break (id, prior);
        }
        attempt += 1;
        message_id = format!("{base}/{attempt}");
    };
    let (kind, session) = if let Some(operation) = &prior {
        (operation.kind, operation.session_id.as_str())
    } else {
        let target = target(state, entry, chats).ok_or(Reject::Unavailable)?;
        match target.mode {
            ReplyMode::Off => return Err(Reject::Unavailable),
            ReplyMode::Wake if !wake => return Err(Reject::NeedsWake),
            _ => (target.kind, target.session),
        }
    };

    let context = match entry.request().note_id.as_deref() {
        Some(note_id) => {
            InterjectReply::for_note_id(note_id.to_owned(), result.annotations.clone())
        }
        None => InterjectReply::legacy_quote(
            Some(entry.request_id.clone()),
            &entry.request().message.text,
            result.annotations.clone(),
        ),
    };
    let attachments = if let Some(operation) = &prior {
        if !replay_attachments_match(&paths, &images, &operation.files, lang) {
            return Err(native_rejection("conflict", lang));
        }
        operation.files.clone()
    } else {
        if !images.is_empty() {
            let staging_id = format!("note-reply-{}", uuid::Uuid::new_v4());
            paths.extend(
                crate::cli::image_writer::save(&images, &staging_id, 0, lang)
                    .map_err(|error| Reject::Message(error.to_string()))?,
            );
        }
        crate::cli::file_attachment::resolve(&paths, lang).map_err(Reject::Message)?
    };
    if text.is_empty() && attachments.is_empty() && context.annotations.is_empty() {
        return Err(Reject::Message(agent_control::message_refusal(
            "empty", lang,
        )));
    }
    let mut reply = NoteReply {
        delivery: NoteDelivery::Interject,
        text,
        attachments,
        annotations: context.annotations.clone(),
    };
    let mut request = MessageRequest::new(
        kind,
        session,
        Sender::human(NOTE_REPLY_SENDER),
        &reply.text,
        reply.attachments.clone(),
    );
    request.reply_context = Some(context);
    request.operation_id = id;
    request.allow_wake = wake;
    match agent_control::deliver(state, &request, chats).await {
        DeliveryOutcome::HookQueued { .. } => Ok(Route::Queued(reply)),
        DeliveryOutcome::Delivered { woke, .. } | DeliveryOutcome::NativeQueued { woke, .. } => {
            if woke {
                reply.delivery = NoteDelivery::Wake;
                Ok(Route::Woken(reply))
            } else {
                Ok(Route::Queued(reply))
            }
        }
        DeliveryOutcome::Unknown { .. } => Err(native_rejection("controlUnknown", lang)),
        DeliveryOutcome::Rejected { reason } => {
            if let Some(error) = reason.strip_prefix("queue: ") {
                return Err(Reject::Message(
                    crate::i18n::tr(lang, "note.saveReplyFailed").replace("{error}", error),
                ));
            }
            if reason == "notWorking" {
                return Err(Reject::NeedsWake);
            }
            Err(native_rejection(&reason, lang))
        }
    }
}

fn normalized_replay_path(raw: &str) -> String {
    let expanded = crate::cli::file_attachment::expand_tilde(raw, &crate::paths::home());
    let abs = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(expanded)
    };
    if let Ok(canonical) = std::fs::canonicalize(&abs) {
        return canonical.to_string_lossy().into_owned();
    }
    // Canonicalize the nearest existing ancestor so deleted files under symlinked roots (e.g.
    // macOS /tmp or /var) still match the canonical path saved during the initial send.
    let mut tail = Vec::new();
    let mut cur = abs.as_path();
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else { break };
        if let Ok(mut canonical) = std::fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                canonical.push(part);
            }
            return canonical.to_string_lossy().into_owned();
        }
        cur = parent;
    }
    abs.to_string_lossy().into_owned()
}

fn replay_attachments_match(
    paths: &[String],
    images: &[crate::models::ImageAttachment],
    stored: &[crate::models::FileAttachment],
    lang: Lang,
) -> bool {
    if paths.len() + images.len() != stored.len() {
        return false;
    }
    let paths_match = paths
        .iter()
        .zip(&stored[..paths.len()])
        .all(|(raw, file)| normalized_replay_path(raw) == file.path);
    if !paths_match {
        return false;
    }
    images
        .iter()
        .zip(&stored[paths.len()..])
        .all(|(img, file)| {
            crate::cli::image_writer::decode_image_data(&img.data, lang)
                .ok()
                .filter(|decoded| file.size == decoded.len() as u64)
                .is_some_and(|decoded| {
                    std::fs::read(&file.path)
                        .ok()
                        .is_some_and(|existing| existing == decoded)
                })
        })
}

fn native_rejection(reason: &str, lang: Lang) -> Reject {
    Reject::Message(if reason == "controlUnknown" {
        agent_control::message_unknown(lang)
    } else {
        agent_control::message_refusal(reason, lang)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::LifecycleEvent;
    use crate::daemon::recovery::{Call, Event, Outcome, OwnedEffect, Request};
    use crate::models::Interjection;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    #[test]
    fn both_owned_prefixes_share_the_note_exemptions() {
        assert!(is_note(Some("note/original")));
        assert!(is_note(Some("cursor-away-report/original")));
        assert!(!is_note(Some("native:ordinary")));
        assert!(!is_note(None));
    }

    #[test]
    fn only_the_report_prefix_marks_an_away_report() {
        assert!(is_away_report(Some("cursor-away-report/original")));
        assert!(!is_away_report(Some("note/original")));
        assert!(!is_away_report(Some("native:ordinary")));
        assert!(!is_away_report(None));
    }

    #[test]
    fn a_progress_note_is_not_marked_as_an_away_report() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let note = card(&state, AgentKind::Cursor, "session");
        assert!(note.request().r#async);
        assert!(!note.request().away_report);
    }

    fn task() -> TaskRequest {
        serde_json::from_value(json!({
            "message": {
                "text": "For later",
                "files": [{"path": "/report.md", "name": "report.md", "size": 4, "isImage": false}]
            },
            "questions": [{"message": "", "predefinedOptions": ["Received"]}],
            "isMarkdown": true, "source": "Claude Code", "lang": "en",
            "async": true, "selectOnly": true, "single": true,
            "agentKind": "claude", "agentSessionId": "session", "fromMcp": true,
        }))
        .unwrap()
    }

    fn state(directory: &std::path::Path) -> Arc<ServerState> {
        let mut state = test_state(directory);
        let server = Arc::get_mut(&mut state).unwrap();
        server.recovery = Some(
            live_update::Runtime::open_at(&directory.join("requests.sqlite3"), &server.registry)
                .unwrap(),
        );
        server.config.get_mut().unwrap().channels.popup.enabled = false;
        server.draining.store(false, Ordering::SeqCst);
        state
    }

    fn question() -> TaskRequest {
        serde_json::from_value(json!({
            "message": {"text": "Which one?"},
            "questions": [{"message": "Which one?", "predefinedOptions": ["A", "B"]}],
            "isMarkdown": true, "source": "Claude Code", "lang": "en",
            "agentKind": "claude", "agentSessionId": "session", "fromMcp": true,
        }))
        .unwrap()
    }

    async fn receipt(result: Result<Option<NoteReceipt>>) -> (String, String, i32) {
        let (reader, writer) = tokio::io::duplex(1024);
        let mut writer: Writer = Box::new(writer);
        assert!(finish_receipt(&mut writer, result).await);
        let mut reader = BufReader::new(reader);
        let Some(ServerMsg::Accepted { request_id }) = ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!("expected the receipt identity");
        };
        let Some(ServerMsg::Final { stdout, exit_code }) =
            ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!("expected the note receipt");
        };
        (request_id, stdout, exit_code)
    }

    struct Chats {
        available: bool,
        result: Mutex<Option<crate::cursor_desktop::MessageResult>>,
        sent: Mutex<Vec<(String, String, String)>>,
    }

    impl Chats {
        fn new(available: bool, result: Option<crate::cursor_desktop::MessageResult>) -> Self {
            Self {
                available,
                result: Mutex::new(result),
                sent: Mutex::new(Vec::new()),
            }
        }
    }

    impl NativeChat for Chats {
        fn available(&self, kind: AgentKind, _: &str) -> bool {
            matches!(kind, AgentKind::Cursor | AgentKind::Dsh) && self.available
        }

        fn pi_host_available(&self, _: &str) -> bool {
            self.available
        }

        async fn send_pi_host(&self, command: crate::pi_host::Command) -> crate::pi_host::Delivery {
            let crate::pi_host::Command::Send {
                session_id,
                operation_id,
                text,
                mode: crate::pi_host::PiSendMode::Steer,
                ..
            } = command
            else {
                panic!("expected a Pi steer")
            };
            self.sent
                .lock()
                .unwrap()
                .push((session_id, operation_id, text));
            crate::pi_host::Delivery::Accepted
        }

        async fn send_cursor(
            &self,
            session: &str,
            id: &str,
            text: &str,
        ) -> crate::cursor_desktop::MessageResult {
            self.sent
                .lock()
                .unwrap()
                .push((session.into(), id.into(), text.into()));
            self.result
                .lock()
                .unwrap()
                .take()
                .expect("expected at most one native send")
        }

        async fn send_antigravity(
            &self,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> agent_control::AntigravitySend {
            panic!("unexpected Antigravity send")
        }

        async fn send_dsh(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: Option<u32>,
        ) -> crate::dsh_host::Delivery {
            panic!("unexpected DeepSeek Harness send")
        }
    }

    fn card(state: &Arc<ServerState>, kind: AgentKind, session: &str) -> Arc<RequestEntry> {
        let mut note = task();
        note.note_id = Some("note-01020304".into());
        note.agent_kind = Some(kind.as_str().into());
        note.agent_session_id = Some(session.into());
        note.native_request_id = Some("note/test".into());
        state.registry.create(note, None).0
    }

    fn event(state: &ServerState, kind: AgentKind, event: LifecycleEvent, session: &str) {
        state
            .agents
            .apply_event(kind, event, session, None, None, 0);
    }

    fn answer(text: Option<&str>) -> ChannelResult {
        ChannelResult {
            action: ChannelAction::Send,
            answers: vec![crate::models::QuestionAnswer {
                selected_options: vec!["Received".into()],
                user_input: text.map(str::to_owned),
                ..Default::default()
            }],
            ..ChannelResult::cancel("popup")
        }
    }

    #[test]
    fn note_mode_follows_work_waiting_and_native_availability() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let claude = AgentKind::Claude;
        let cursor = AgentKind::Cursor;
        let note = card(&state, claude, "claude");
        assert_eq!(reply_mode(&state, &note), ReplyMode::Off);
        event(&state, claude, LifecycleEvent::SessionStart, "claude");
        event(&state, claude, LifecycleEvent::TurnStart, "claude");
        assert_eq!(reply_mode(&state, &note), ReplyMode::Interject);
        event(&state, claude, LifecycleEvent::TurnEnd, "claude");
        assert_eq!(reply_mode(&state, &note), ReplyMode::Off);

        let mut ask = task();
        ask.r#async = false;
        ask.agent_session_id = Some("claude".into());
        let (blocking, _) = state.registry.create(ask, None);
        assert_eq!(reply_mode(&state, &note), ReplyMode::Interject);
        state.registry.remove(&blocking.request_id);
        assert_eq!(reply_mode(&state, &note), ReplyMode::Off);

        let note = card(&state, cursor, "cursor");
        event(&state, cursor, LifecycleEvent::SessionStart, "cursor");
        event(&state, cursor, LifecycleEvent::TurnEnd, "cursor");
        for lifecycle in [LifecycleEvent::TurnEnd, LifecycleEvent::SessionEnd] {
            event(&state, cursor, lifecycle, "cursor");
            assert_eq!(
                target(&state, &note, &Chats::new(true, None)).unwrap().mode,
                ReplyMode::Wake
            );
            assert_eq!(
                target(&state, &note, &Chats::new(false, None))
                    .unwrap()
                    .mode,
                ReplyMode::Off
            );
        }
        let note = card(&state, AgentKind::Grok, "grok");
        event(&state, AgentKind::Grok, LifecycleEvent::TurnStart, "grok");
        assert_eq!(reply_mode(&state, &note), ReplyMode::Interject);
    }

    #[tokio::test]
    async fn show_publishes_the_cached_mode_before_refresh_and_sending_checks_the_live_chat() {
        use std::task::{Context, Wake, Waker};

        // Observe the sender exactly when Show enters the channel, before a refresh can overtake it.
        struct OnShow(Arc<RequestEntry>);
        impl Wake for OnShow {
            fn wake(self: Arc<Self>) {
                assert!(self.0.gui_note_mode.try_lock().is_err());
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "cached-note-chat";
        let note = card(&state, AgentKind::Cursor, sid);
        event(&state, AgentKind::Cursor, LifecycleEvent::SessionStart, sid);
        agent_control::tests::cache_cursor_chat(sid);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let waker = Waker::from(Arc::new(OnShow(note.clone())));
        assert!(rx.poll_recv(&mut Context::from_waker(&waker)).is_pending());
        inbox::show_entry(&InteractionEntry::Ask(note.clone()), &tx, &state);
        let ServerMsg::Show(show) = rx.try_recv().unwrap() else {
            panic!("missing note")
        };
        assert_eq!(
            show.interaction.ask().unwrap().reply_mode,
            Some(ReplyMode::Wake)
        );
        assert_eq!(
            route_reply(&state, &note, &answer(Some("continue")), false).await,
            Err(Reject::Unavailable)
        );
    }

    #[tokio::test]
    async fn focus_from_a_replaced_popup_cannot_consume_the_current_note_update() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let kind = AgentKind::Claude;
        let note = card(&state, kind, "reconnected");
        let (old, mut stale) = tokio::sync::mpsc::unbounded_channel();
        let (current, mut live) = tokio::sync::mpsc::unbounded_channel();
        let entry = InteractionEntry::Ask(note.clone());
        inbox::show_entry(&entry, &old, &state);
        inbox::show_entry(&entry, &current, &state);
        assert!(matches!(stale.try_recv(), Ok(ServerMsg::Show(_))));
        assert!(matches!(live.try_recv(), Ok(ServerMsg::Show(_))));
        event(&state, kind, LifecycleEvent::TurnStart, "reconnected");
        inbox::refresh_note_mode(&state, &note, &old);
        inbox::refresh_note_modes(&state);
        assert!(matches!(
            live.try_recv(),
            Ok(ServerMsg::AgentResolved {
                reply_mode: Some(ReplyMode::Interject),
                ..
            })
        ));
        assert!(stale.try_recv().is_err());
    }

    fn idle_parent(state: &Arc<ServerState>, kind: AgentKind) -> Arc<RequestEntry> {
        state.agents.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            "parent",
            Some(4242),
            None,
            0,
        );
        state.agents.set_terminal_for_test("parent", "rex");
        card(state, kind, "parent")
    }

    #[test]
    fn idle_note_targets_coordinate_across_agent_families_only_while_work_is_pending() {
        let _rex = crate::integrations::rex_terminal::fake::install(None);
        let chats = Chats::new(true, None);
        for kind in AgentKind::ALL {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let note = idle_parent(&state, kind);
            let mode = || target(&state, &note, &chats).unwrap().mode;
            assert_eq!(mode(), ReplyMode::Wake, "{kind:?}");
            event(&state, AgentKind::Pi, LifecycleEvent::TurnStart, "child");
            assert_eq!(mode(), ReplyMode::Wake);
            state
                .agents
                .set_supervisor(AgentKind::Pi, "child", kind, "parent")
                .unwrap();
            assert_eq!(mode(), ReplyMode::Interject, "{kind:?}");
            event(&state, AgentKind::Pi, LifecycleEvent::TurnEnd, "child");
            assert_eq!(mode(), ReplyMode::Wake);
            event(&state, AgentKind::Grok, LifecycleEvent::TurnStart, "worker");
            state
                .agents
                .set_supervisor(AgentKind::Grok, "worker", AgentKind::Pi, "child")
                .unwrap();
            assert_eq!(mode(), ReplyMode::Interject);
            event(&state, AgentKind::Grok, LifecycleEvent::TurnEnd, "worker");
            assert_eq!(mode(), ReplyMode::Wake);
            let (pending, _) = state.registry.create(question(), None);
            *pending.supervised_by.lock().unwrap() = Some((kind, "parent".into()));
            assert_eq!(mode(), ReplyMode::Interject);
            state.registry.remove(&pending.request_id);
            assert_eq!(mode(), ReplyMode::Wake);
        }
    }

    #[tokio::test]
    async fn coordinating_note_uses_idle_transport_and_rechecks_children_at_the_send_gate() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.closing.store(true, Ordering::SeqCst);
        let kind = AgentKind::Cursor;
        let note = card(&state, kind, "parent");
        event(&state, kind, LifecycleEvent::SessionStart, "parent");
        event(
            &state,
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "child",
        );
        state
            .agents
            .set_supervisor(AgentKind::Claude, "child", kind, "parent")
            .unwrap();
        let chats = Chats::new(
            true,
            Some(crate::cursor_desktop::MessageResult::Started("turn".into())),
        );
        let reply = answer(Some("continue"));
        let send = || route_reply_with(&state, &note, &reply, false, &chats);
        let gate = state.agent_controls.send_gate.lock().await;
        let mut sending = Box::pin(send());
        assert!(futures_util::poll!(&mut sending).is_pending());
        event(&state, AgentKind::Claude, LifecycleEvent::TurnEnd, "child");
        drop(gate);
        assert_eq!(sending.await, Err(Reject::NeedsWake));
        assert!(chats.sent.lock().unwrap().is_empty());

        event(
            &state,
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "child",
        );
        assert!(matches!(send().await, Ok(Route::Woken(_))));
        assert_eq!(chats.sent.lock().unwrap().len(), 1);
        assert_eq!(state.interject.pending_count("parent"), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn open_notes_follow_turns_supervision_and_folded_descendants_without_refocus() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "open_notes_follow_turns_supervision_and_folded_descendants_without_refocus",
            );
        }
        use crate::models::ReplyMode::{Interject, Wake};
        let _rex = crate::integrations::rex_terminal::fake::install(None);
        for kind in [AgentKind::Claude, AgentKind::Antigravity] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
            collab::freeze_wakes(&state);
            let note = idle_parent(&state, kind);
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            inbox::show_entry(&InteractionEntry::Ask(note.clone()), &tx, &state);
            let ServerMsg::Show(show) = rx.try_recv().unwrap() else {
                panic!("missing note")
            };
            assert_eq!(show.interaction.ask().unwrap().reply_mode, Some(Wake));
            let mut expect = |mode| {
                let ServerMsg::AgentResolved {
                    request_id,
                    reply_mode,
                    ..
                } = rx.try_recv().unwrap()
                else {
                    panic!("missing mode")
                };
                assert_eq!(request_id.as_ref(), Some(&note.request_id));
                assert_eq!(reply_mode, Some(mode));
            };
            let apply = |kind, sid: &str, event| {
                agent_control::apply(&state, kind, sid, event, Default::default(), None)
            };
            apply(kind, "parent", LifecycleEvent::TurnStart);
            expect(Interject);
            broadcast_agents_state(&state);
            apply(kind, "parent", LifecycleEvent::TurnEnd);
            expect(Wake);
            event(&state, AgentKind::Pi, LifecycleEvent::TurnStart, "child");
            state
                .agents
                .set_supervisor(AgentKind::Pi, "child", kind, "parent")
                .unwrap();
            broadcast_agents_state(&state);
            expect(Interject);
            // An unread TurnEnd notice reports completed work, not a pending question.
            apply(AgentKind::Pi, "child", LifecycleEvent::TurnEnd);
            let notices = state.collab_supervision.notices(&(kind, "parent".into()));
            assert_eq!(
                notices[0].kind,
                crate::agents::collab::supervision::NoticeKind::TurnEnd
            );
            expect(Wake);
            assert_eq!(reply_mode(&state, &note), Wake);
            assert_eq!(
                route_reply(&state, &note, &answer(Some("continue")), false).await,
                Err(Reject::NeedsWake)
            );
            apply(AgentKind::Pi, "child", LifecycleEvent::TurnStart);
            expect(Interject);
            collab::gui_detach_session(&state, AgentKind::Pi, "child");
            expect(Wake);
            if kind == AgentKind::Antigravity {
                state.antigravity_trees.link("parent", "folded");
                for (event, expected) in [
                    (LifecycleEvent::TurnStart, Interject),
                    (LifecycleEvent::TurnEnd, Wake),
                ] {
                    let folded = antigravity_tree::record(&state, "folded", event, None).unwrap();
                    antigravity_tree::follow_up(&state, "folded", folded).await;
                    expect(expected);
                }
            }
        }
    }

    #[tokio::test]
    async fn note_routes_ack_queue_and_both_wake_confirmation_races() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let chats = Chats::new(true, None);
        let kind = AgentKind::Cursor;
        let note = card(&state, kind, "session");
        assert_eq!(
            route_reply_with(&state, &note, &answer(Some(" \t ")), false, &chats).await,
            Ok(Route::Ack)
        );
        assert_eq!(
            route_reply_with(&state, &note, &answer(Some("reply")), true, &chats).await,
            Err(Reject::Unavailable)
        );
        event(&state, kind, LifecycleEvent::SessionStart, "session");
        event(&state, kind, LifecycleEvent::TurnEnd, "session");
        assert_eq!(
            route_reply_with(&state, &note, &answer(Some("reply")), false, &chats).await,
            Err(Reject::NeedsWake)
        );
        assert_eq!(state.interject.pending_count("session"), 0);

        event(&state, kind, LifecycleEvent::TurnStart, "session");
        let mut annotated = answer(None);
        annotated
            .annotations
            .push(crate::annotations::UserAnnotation {
                quote: " before\n now ".into(),
                note: " why? ".into(),
            });
        let Route::Queued(reply) = route_reply_with(&state, &note, &annotated, true, &chats)
            .await
            .unwrap()
        else {
            panic!("working Agent should receive a queued reply");
        };
        assert_eq!(reply.delivery, NoteDelivery::Interject);
        assert!(reply.text.is_empty());
        assert_eq!(reply.annotations[0].quote, "before now");
        let entries = state.interject.snapshot("session");
        assert_eq!(entries[0].1.note_id.as_deref(), Some("note-01020304"));
        assert_eq!(entries[0].1.in_reply_to, None);
        assert_eq!(entries[0].1.annotations, reply.annotations);
        assert!(chats.sent.lock().unwrap().is_empty());
        let stored: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("interject.json")).unwrap(),
        )
        .unwrap();
        let saved = &stored["replies"]["session"][0];
        assert_eq!(saved["note_id"], "note-01020304");
        assert_eq!(saved["in_reply_to"], "");
        assert!(!stored.to_string().contains("For later"));
    }

    #[tokio::test]
    async fn pre_upgrade_note_replies_keep_the_original_quote() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let mut legacy = task();
        legacy.native_request_id = Some("note/legacy".into());
        let (entry, _) = state.registry.create(legacy, None);
        event(
            &state,
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "session",
        );
        assert!(matches!(
            route_reply(&state, &entry, &answer(Some("reply")), false).await,
            Ok(Route::Queued(_))
        ));
        let entries = state.interject.snapshot("session");
        assert_eq!(entries[0].1.note_id, None);
        assert_eq!(entries[0].1.in_reply_to.as_deref(), Some("For later"));

        // Recovering a pre-upgrade pending card without `note_id` must replay the legacy receipt
        // rather than inventing an ID the stored card does not carry.
        let recovery_dir = tempfile::tempdir().unwrap();
        let runtime_state = self::state(recovery_dir.path());
        let store = runtime_state.recovery.as_ref().unwrap().store.clone();
        let mut legacy_card = task();
        legacy_card.native_request_id = Some("note/pre-upgrade".into());
        store
            .owned("note/pre-upgrade", &Task::Ask(Box::new(legacy_card)), None)
            .unwrap();
        let ctx = RequestContext::new(store, "pre-upgrade".into(), true);
        let (_, stdout, code) = receipt(saved_receipt(&task(), Some(&ctx))).await;
        assert_eq!(code, 0);
        assert_eq!(stdout, crate::prompts::legacy_no_reply_message_receipt());
        assert!(!stdout.contains("note_id:"));
    }

    #[tokio::test]
    async fn native_steer_replays_as_an_interjection_after_the_session_goes_idle() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.closing.store(true, Ordering::SeqCst);
        let kind = AgentKind::Pi;
        let note = card(&state, kind, "session");
        event(&state, kind, LifecycleEvent::TurnStart, "session");
        let chats = Chats::new(true, None);
        let answer = answer(Some("follow up"));
        let sent = route_reply_with(&state, &note, &answer, false, &chats)
            .await
            .unwrap();
        let Route::Queued(reply) = &sent else {
            panic!("expected a steer")
        };
        assert_eq!(reply.delivery, NoteDelivery::Interject);
        event(&state, kind, LifecycleEvent::TurnEnd, "session");
        assert_eq!(
            route_reply_with(&state, &note, &answer, false, &chats)
                .await
                .unwrap(),
            sent
        );
        assert_eq!(chats.sent.lock().unwrap().len(), 1);
        assert_eq!(state.interject.pending_count("session"), 0);
    }

    #[tokio::test]
    async fn a_confirmed_wake_reuses_the_native_receipt_and_the_hook_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        // The control store goes to the fixture; suppress mutation of the live Agent store.
        state.closing.store(true, Ordering::SeqCst);
        let kind = AgentKind::Cursor;
        let note = card(&state, kind, "session");
        event(&state, kind, LifecycleEvent::SessionStart, "session");
        event(&state, kind, LifecycleEvent::TurnEnd, "session");
        let chats = Chats::new(
            true,
            Some(crate::cursor_desktop::MessageResult::Started("next".into())),
        );
        let mut answer = answer(Some(" follow up "));
        let file = dir.path().join("answer.txt");
        std::fs::write(&file, "proof").unwrap();
        answer.answers[0].files.push(file.to_string_lossy().into());
        answer.answers[0]
            .images
            .push(crate::models::ImageAttachment {
                data: "data:image/png;base64,AAECAw==".into(),
                media_type: "image/png".into(),
                filename: Some("shot.png".into()),
            });
        let sent = route_reply_with(&state, &note, &answer, true, &chats)
            .await
            .unwrap();
        let Route::Woken(reply) = &sent else {
            panic!("expected native delivery")
        };
        assert_eq!(reply.delivery, NoteDelivery::Wake);
        assert_eq!(reply.attachments.len(), 2);
        std::fs::remove_file(&file).unwrap();
        event(&state, kind, LifecycleEvent::TurnStart, "session");
        assert_eq!(
            route_reply_with(&state, &note, &answer, false, &chats)
                .await
                .unwrap(),
            sent
        );
        let conflict = Err(Reject::Message(
            "An earlier send for this message is already recorded. Check the original session before sending again."
                .into(),
        ));
        let mut changed_image = answer.clone();
        changed_image.answers[0].images[0].data = "data:image/png;base64,BAUGBw==".into();
        assert_eq!(
            route_reply_with(&state, &note, &changed_image, false, &chats).await,
            conflict
        );
        let changed = dir.path().join("changed.txt");
        std::fs::write(&changed, "proof").unwrap();
        answer.answers[0].files[0] = changed.to_string_lossy().into();
        assert_eq!(
            route_reply_with(&state, &note, &answer, false, &chats).await,
            conflict
        );
        assert!(state.interject.snapshot("session").is_empty());
        let calls = chats.sent.lock().unwrap();
        let [(session, id, message)] = calls.as_slice() else {
            panic!("expected one native send")
        };
        assert_eq!(session, "session");
        assert_eq!(
            id,
            &agent_control::operation_id("popup", &format!("note-reply/{}", note.request_id))
        );
        let block = crate::prompts::interjection_entry_body(&Interjection {
            non_human: false,
            note_id: Some("note-01020304".into()),
            in_reply_to: None,
            message: "follow up".into(),
            annotations: Vec::new(),
            attachments: reply.attachments.clone(),
        });
        assert!(message.starts_with("<note_reply note_id=\"note-01020304\">\nfollow up\n\n"));
        assert_eq!(message, &block);
    }

    #[tokio::test]
    async fn agent_note_wake_after_a_refusal_gets_one_new_native_attempt() {
        use crate::cursor_desktop::MessageResult;
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.closing.store(true, Ordering::SeqCst);
        let kind = AgentKind::Cursor;
        let note = card(&state, kind, "session");
        event(&state, kind, LifecycleEvent::SessionStart, "session");
        event(&state, kind, LifecycleEvent::TurnEnd, "session");
        let answer = answer(Some("follow up"));
        let refused = Chats::new(true, Some(MessageResult::Rejected("notFound".into())));
        assert!(route_reply_with(&state, &note, &answer, true, &refused)
            .await
            .is_err());
        let reopened = Chats::new(true, Some(MessageResult::Started("next".into())));
        let delivered = route_reply_with(&state, &note, &answer, true, &reopened)
            .await
            .unwrap();
        assert!(matches!(delivered, Route::Woken(_)));
        let restarted = test_state(dir.path());
        assert_eq!(
            route_reply_with(&restarted, &note, &answer, true, &reopened)
                .await
                .unwrap(),
            delivered
        );
        let calls = reopened.sent.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_ne!(refused.sent.lock().unwrap()[0].1, calls[0].1);
    }

    #[test]
    fn agent_note_legacy_cursor_report_leaves_idle_reply_mode_at_wake() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let kind = AgentKind::Cursor;
        event(&state, kind, LifecycleEvent::SessionStart, "session");
        event(&state, kind, LifecycleEvent::TurnEnd, "session");
        let legacy: TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "Unread report"}, "questions": [],
            "isMarkdown": true, "source": "Cursor", "lang": "en",
            "nativeRequestId": "cursor-away-report/one", "agentKind": "cursor",
            "agentSessionId": "session"
        }))
        .unwrap();
        state.registry.create(legacy, None);
        let note = card(&state, kind, "session");
        assert_eq!(
            target(&state, &note, &Chats::new(true, None)).unwrap().mode,
            ReplyMode::Wake
        );
        assert!(state.registry.in_flight_agent_requests().is_empty());
    }

    #[tokio::test]
    async fn agent_note_queue_failure_uses_the_request_language() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        std::fs::create_dir(dir.path().join("interject.json")).unwrap();
        event(
            &state,
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "session",
        );
        for (lang, prefix) in [("zh", "无法保存留言回复"), ("en", "Cannot save note reply")]
        {
            let mut note = task();
            note.lang = lang.into();
            note.native_request_id = Some("note/test".into());
            let (entry, _) = state.registry.create(note, None);
            let reason = route_reply(&state, &entry, &answer(Some("follow up")), false)
                .await
                .unwrap_err()
                .into_reason();
            assert!(reason.starts_with(prefix), "{reason}");
        }
    }

    #[tokio::test]
    async fn wake_refusals_and_unknown_delivery_keep_the_card_pending() {
        use crate::cursor_desktop::MessageResult;
        for (native, expected, refused) in [
            (
                MessageResult::Rejected("nativeUnavailable".into()),
                agent_control::message_refusal("nativeUnavailable", Lang::En),
                true,
            ),
            (
                MessageResult::Unknown,
                agent_control::message_unknown(Lang::En),
                false,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let kind = AgentKind::Cursor;
            let note = card(&state, kind, "session");
            event(&state, kind, LifecycleEvent::SessionStart, "session");
            event(&state, kind, LifecycleEvent::TurnEnd, "session");
            let chats = Chats::new(true, Some(native));
            assert_eq!(
                route_reply_with(&state, &note, &answer(Some("reply")), true, &chats).await,
                Err(Reject::Message(expected.clone()))
            );
            assert!(!note.coordinator.is_finalizing());
            assert_eq!(state.interject.pending_count("session"), 0);
            event(&state, kind, LifecycleEvent::TurnStart, "session");
            let retry =
                route_reply_with(&state, &note, &answer(Some("reply")), false, &chats).await;
            if refused {
                assert!(matches!(retry, Ok(Route::Queued(_))));
            } else {
                assert_eq!(retry, Err(Reject::Message(expected)));
            }
            assert_eq!(chats.sent.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn restart_recovers_the_same_receipt_and_recreates_the_pending_note_card() {
        let directory = tempfile::tempdir().unwrap();
        let task = task();
        let wire_task = Box::new(task.clone());
        assert_eq!(serde_json::to_value(&wire_task).unwrap()["async"], true);
        let call = Call::new();
        let original = Request {
            id: call.id.clone(),
            task: Task::Ask(wire_task),
            show: None,
            created_at_ms: now_ms(),
        };
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&original.task).unwrap())
        );
        let note_id = crate::models::note_id_from_submission(&original.id);
        let first_receipt = {
            let state = state(directory.path());
            let store = state.recovery.as_ref().unwrap().store.clone();
            store.accept(&original, &call, &hash).unwrap();
            let context = RequestContext::new(store.clone(), original.id.clone(), false);
            assert!(saved_receipt(&task, Some(&context)).unwrap().is_none());
            let outcome = receipt(intercept(&state, &task, Some(&context))).await;
            assert_eq!(
                outcome,
                (
                    original.id.clone(),
                    crate::prompts::no_reply_message_receipt(&note_id),
                    0
                )
            );
            assert!(outcome
                .1
                .starts_with("[no_reply_message_delivered]\nnote_id: note-"));
            assert_eq!(store.owned_records(PREFIX).unwrap().len(), 1);
            outcome
        };

        let state = state(directory.path());
        let runtime = state.recovery.as_ref().unwrap();
        let context = RequestContext::new(runtime.store.clone(), original.id.clone(), true);
        assert_eq!(
            receipt(saved_receipt(&task, Some(&context))).await,
            first_receipt
        );
        let saved = runtime.store.request(&original.id).unwrap().unwrap();
        let Task::Ask(saved_original) = saved.request.task else {
            panic!("expected a saved note submission");
        };
        assert!(saved_original.r#async);
        assert!(saved_original.native_request_id.is_none());
        runtime.restore(&state).await.unwrap();
        let mut events = runtime.submit(&call, original.task, &state).await.unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            events.wait_for(|event| matches!(event, Some(Event::Final { .. }))),
        )
        .await
        .unwrap()
        .unwrap();
        let Some(Event::Final {
            outcome: Outcome::Ask(outcome),
        }) = result.as_ref()
        else {
            panic!("expected the recovered CLI receipt");
        };
        assert_eq!(outcome.stdout, first_receipt.1);
        assert_eq!(outcome.exit_code, 0);

        for event in [LifecycleEvent::SessionStart, LifecycleEvent::TurnEnd] {
            state
                .agents
                .apply_event(AgentKind::Claude, event, "session", None, None, 10);
        }
        let before = state.agents.snapshot()[0]["lastActivity"].clone();
        let records = runtime.store.owned_records(PREFIX).unwrap();
        let [(key, owned)] = records.as_slice() else {
            panic!("expected one durable note");
        };
        assert!(owned.effect == OwnedEffect::Waiting);
        let (question, _) = state.registry.create(question(), None);
        assert!(question.seq > owned.sequence.unwrap());
        state.registry.remove(&question.request_id);
        assert_eq!(*key, format!("{PREFIX}{}", original.id));
        let Some(Task::Ask(card)) = &owned.task else {
            panic!("expected the durable note card");
        };
        assert_eq!(card.note_id.as_ref(), Some(&note_id));
        assert!(card.r#async);
        assert!(is_note(card.native_request_id.as_deref()));
        assert!(!marks_session_working(
            true,
            false,
            card.native_request_id.as_deref()
        ));
        assert!(intercept(&state, card, None).unwrap().is_none());
        maintain(&state).await.unwrap();
        let saved = runtime.store.request(&owned.call.id).unwrap().unwrap();
        let show = saved.request.show.unwrap();
        assert_eq!(Some(show.sequence), owned.sequence);
        assert_eq!(show.kind, ipc::PopupRequestKind::Ask);
        let wire = serde_json::to_value(&show.interaction).unwrap();
        let ask = show.interaction.ask().unwrap();
        assert_eq!(wire["request"]["async"], true);
        assert_eq!(ask.note_id.as_ref(), Some(&note_id));
        assert!(ask.r#async && ask.single && ask.select_only);
        assert!(ask.questions[0].message.is_empty());
        assert_eq!(ask.questions[0].predefined_options[0].text, "Received");
        assert_eq!(ask.message.files[0].path, "/report.md");
        assert_eq!(state.agents.snapshot()[0]["lastActivity"], before);
        assert!(!state.registry.waiting_for_session("session"));
    }

    #[tokio::test]
    async fn a_note_presented_after_the_question_keeps_its_earlier_sequence() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        let runtime = state.recovery.as_ref().unwrap();
        runtime.restore(&state).await.unwrap();
        let gate = runtime.close_admission().await;
        let (id, _, _) = receipt(intercept(&state, &task(), None)).await;
        let owned = runtime
            .store
            .owned_call(&format!("{PREFIX}{id}"))
            .unwrap()
            .unwrap();
        let (question, _waiter) = state.registry.create(question(), None);
        drop(gate);

        // The worker notifies Watch after saving the show. No maintenance loop runs in this test.
        tokio::time::timeout(Duration::from_secs(5), state.watch.notify.notified())
            .await
            .expect("eager note presentation");
        let saved = runtime.store.request(&owned.call.id).unwrap().unwrap();
        let sequence = saved.request.show.unwrap().sequence;
        assert_eq!(owned.sequence, Some(sequence));
        assert!(sequence < question.seq);
    }

    fn replayable(fingerprint: &str) -> ask_dedup::ReplayEntry {
        ask_dedup::ReplayEntry {
            fingerprint: fingerprint.into(),
            outcome: crate::app::RenderOutcome {
                stdout: "answer".into(),
                stderr: None,
                exit_code: 0,
                whats_next_handoff_approved: false,
            },
            request_id: "answered".into(),
            finished_at: Instant::now(),
        }
    }

    fn replays(state: &Arc<ServerState>, key: &str, fingerprint: &str) -> bool {
        let mut replay = state.replay.lock().unwrap();
        replay.get_fresh(key, fingerprint, Instant::now()).is_some()
    }

    #[tokio::test]
    async fn a_note_retires_the_replayable_answer_of_its_conversation_only() {
        let directory = tempfile::tempdir().unwrap();
        let state = state(directory.path());
        state
            .recovery
            .as_ref()
            .unwrap()
            .restore(&state)
            .await
            .unwrap();
        let ask = question();
        let key = ask_dedup::session_key(&ask).unwrap();
        let fingerprint = ask_dedup::fingerprint(&ask);
        {
            let mut replay = state.replay.lock().unwrap();
            replay.put(&key, replayable(&fingerprint));
            replay.put("sid:other", replayable(&fingerprint));
        }
        // Without a note in between the same ask is a retry of an interrupted call.
        assert!(replays(&state, &key, &fingerprint));

        receipt(intercept(&state, &task(), None)).await;

        assert!(!replays(&state, &key, &fingerprint));
        assert!(replays(&state, "sid:other", &fingerprint));
    }

    #[tokio::test]
    async fn a_note_that_was_not_kept_leaves_the_replayable_answer() {
        let directory = tempfile::tempdir().unwrap();
        let state = test_state(directory.path());
        let ask = question();
        let key = ask_dedup::session_key(&ask).unwrap();
        let fingerprint = ask_dedup::fingerprint(&ask);
        state
            .replay
            .lock()
            .unwrap()
            .put(&key, replayable(&fingerprint));

        assert!(intercept(&state, &task(), None).is_err());

        assert!(replays(&state, &key, &fingerprint));
    }

    #[tokio::test]
    async fn unavailable_storage_returns_an_error_without_a_delivery_receipt() {
        let directory = tempfile::tempdir().unwrap();
        let state = test_state(directory.path());
        let (reader, writer) = tokio::io::duplex(1024);
        let mut writer: Writer = Box::new(writer);
        assert!(finish_receipt(&mut writer, intercept(&state, &task(), None)).await);
        let mut reader = BufReader::new(reader);
        let Some(ServerMsg::Warn { text }) = ipc::read_msg(&mut reader).await.unwrap() else {
            panic!("expected a storage error");
        };
        assert!(text.contains("recovery storage is unavailable"));
        let Some(ServerMsg::Final { stdout, exit_code }) =
            ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!("expected an error result");
        };
        assert!(stdout.is_empty());
        assert_eq!(exit_code, 1);
    }
}
