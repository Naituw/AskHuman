use super::{
    agent_kind_for_im, development_popup_enabled, idle_exit_due, marks_session_working,
    pending_launch_cwd, pending_launch_matches, popup_prewarm_requested, popup_should_dispatch,
    scoped_candidates, select_im_delivery_candidates, task_workspace_options,
    update_snapshot_from_state, with_ios, InboundRegistry, PendingLaunchWatch,
};
use crate::agents::AgentKind;
use crate::config::AppConfig;
use crate::i18n::Lang;
use std::sync::Arc;
use std::sync::Mutex;

#[tokio::test]
async fn cancelled_drain_invalidates_the_only_watchdog() {
    use super::*;
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    begin_drain(&state);
    let generation = state.drain_generation.load(Ordering::SeqCst);
    begin_drain(&state);
    assert_eq!(state.drain_generation.load(Ordering::SeqCst), generation);
    cancel_drain(&state);
    assert!(!state.draining.load(Ordering::SeqCst));
    assert!(!state.drain_watch_started.load(Ordering::SeqCst));
    assert_ne!(state.drain_generation.load(Ordering::SeqCst), generation);
    tokio::task::yield_now().await;
    tokio::select! {
        biased;
        _ = state.shutdown.notified() => panic!("cancelled drain requested shutdown"),
        _ = std::future::ready(()) => {}
    }
}

#[test]
fn daemon_help_precedes_argument_validation_and_execution() {
    for word in ["help", "-h", "--help"] {
        assert_eq!(super::dispatch(&[word.into()]), 0);
    }
    for flag in ["--help", "-h"] {
        assert_eq!(super::dispatch(&["restart".into(), flag.into()]), 0);
    }
    assert_eq!(super::dispatch(&["status".into(), "--unknown".into()]), 1);
}

#[tokio::test]
async fn an_interrupted_ask_warns_before_the_empty_final_frame() {
    use crate::ipc::{read_msg, ServerMsg};
    let (client, daemon) = tokio::io::duplex(1024);
    let mut reader = tokio::io::BufReader::new(client);
    let mut writer: super::Writer = Box::new(daemon);
    super::write_ask_outcome(&mut writer, super::interrupted_ask("Channel closed")).await;
    let Some(ServerMsg::Warn { text }) = read_msg(&mut reader).await.unwrap() else {
        panic!("missing warning");
    };
    assert!(text.contains("Channel closed") && text.contains("show_last"));
    assert!(text.contains("delivered"));
    assert!(matches!(read_msg(&mut reader).await.unwrap(),
        Some(ServerMsg::Final { stdout, exit_code: 3 }) if stdout.is_empty()));
}

fn interject_task(whats_next: bool) -> crate::ipc::TaskRequest {
    serde_json::from_value(serde_json::json!({
        "message": {"text": "Question"},
        "questions": [{"message": "Question", "predefinedOptions": []}],
        "isMarkdown": false,
        "source": "test",
        "lang": "en",
        "agentKind": "claude",
        "agentSessionId": "session",
        "whatsNext": whats_next,
    }))
    .unwrap()
}

fn interject_recovery(
    dir: &std::path::Path,
    task: &crate::ipc::TaskRequest,
) -> Arc<crate::daemon::recovery::RequestContext> {
    use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};
    let id = uuid::Uuid::new_v4().to_string();
    let store = Arc::new(Store::open(&dir.join("requests.sqlite3")).unwrap());
    store
        .accept(
            &Request {
                id: id.clone(),
                task: Task::Ask(Box::new(task.clone())),
                show: None,
                created_at_ms: 123,
            },
            &Call::new(),
            "test",
        )
        .unwrap();
    RequestContext::new(store, id, false)
}

fn interject_coordinator(
    state: &Arc<super::ServerState>,
    task: &crate::ipc::TaskRequest,
    recovery: Option<Arc<crate::daemon::recovery::RequestContext>>,
) -> (
    Arc<crate::app::coordinator::Coordinator>,
    tokio::sync::mpsc::UnboundedReceiver<crate::app::RenderOutcome>,
) {
    use crate::app::coordinator::Coordinator;
    let mut request = crate::models::AskRequest::new(
        task.message.clone(),
        task.questions.clone(),
        task.is_markdown,
    );
    request.recovery = recovery;
    request.whats_next = task.whats_next;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let coordinator = Coordinator::new_ipc(
        request,
        Lang::En,
        tx,
        String::new(),
        String::new(),
        Default::default(),
        false,
    );
    if let Some(source) = super::SessionInterjections::for_task(state, task) {
        coordinator.set_interjection_source(source);
    }
    (coordinator, rx)
}

fn interject_answer() -> crate::models::ChannelResult {
    crate::models::ChannelResult {
        action: crate::models::ChannelAction::Send,
        ..crate::models::ChannelResult::cancel("popup")
    }
}

/// A card the daemon holds for the person has no caller waiting, yet ending the daemon would
/// take it off every screen. Waiting for the person is activity, and the idle wait starts again
/// once the last card has gone.
#[test]
fn a_card_waiting_for_the_person_keeps_the_daemon_from_idling_out() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    // The fixture counts one connection; nothing else asks anything of the daemon.
    state.active.store(0, Ordering::SeqCst);
    let timeout = Duration::from_secs(300);
    let long_ago = Instant::now()
        .checked_sub(Duration::from_secs(3_600))
        .expect("the machine has been up for an hour");
    let quiet_for_an_hour = || *state.last_active.lock().unwrap() = long_ago;

    quiet_for_an_hour();
    assert!(
        idle_exit_due(&state, timeout),
        "nothing asks anything of the daemon"
    );
    // Not yet: the daemon was active a moment ago.
    *state.last_active.lock().unwrap() = Instant::now();
    assert!(!idle_exit_due(&state, timeout));

    // The cards the daemon keeps: a note, a report, a todo's question, an Agent's failure.
    for key in [
        "note/original",
        "cursor-away-report/session",
        "todo-question/todo/item",
        "failure:claude:session:error",
    ] {
        let mut task = interject_task(false);
        task.native_request_id = Some(key.into());
        let (card, _outcome) = state.registry.create(task, None);
        assert!(card.held, "{key}: no caller waits for it");
        assert_eq!(state.registry.active_count(), 0, "{key}");

        quiet_for_an_hour();
        assert!(
            !idle_exit_due(&state, timeout),
            "{key}: the card waits for the person"
        );

        state.registry.remove(&card.request_id);
        assert!(
            !idle_exit_due(&state, timeout),
            "{key}: the idle wait starts once the card has gone"
        );
        quiet_for_an_hour();
        assert!(idle_exit_due(&state, timeout), "{key}");
    }
}

const ROOT_SESSION: &str = "00000000-0000-4000-8000-000000000001";

fn enqueue_audited_message(state: &super::ServerState, kind: AgentKind, text: &str) {
    use crate::agents::messenger::{MessageRequest, Sender};
    state.agents.upsert_working(kind, ROOT_SESSION, None, None);
    let mut request = MessageRequest::new(kind, ROOT_SESSION, Sender::human("test"), text, vec![]);
    request.operation_id = "op-1".into();
    state.interject.enqueue(&request).unwrap();
    let entry = serde_json::from_value(serde_json::json!({
        "id":request.operation_id,"at":1,"fromLabel":"test","toKind":kind.as_str(),
        "toSessionId":ROOT_SESSION,"action":"send","summary":"review this",
        "outcome":"accepted","transport":"losslessHook"
    }))
    .unwrap();
    state.collab_audit.append(entry).unwrap();
}

async fn send_agent_event(
    state: &Arc<super::ServerState>,
    event: serde_json::Value,
) -> Option<crate::ipc::InterjectAction> {
    use crate::ipc::{ClientMsg, ServerMsg};
    use tokio::io::{AsyncWriteExt, BufReader};
    let (mut hook, daemon) = tokio::io::duplex(64 * 1024);
    let (read, write) = tokio::io::split(daemon);
    let mut reader: super::Reader = Box::new(BufReader::new(read));
    let mut writer: super::Writer = Box::new(write);
    let event: ClientMsg = serde_json::from_value(event).unwrap();
    crate::ipc::write_msg(&mut hook, &event).await.unwrap();
    hook.shutdown().await.unwrap();
    assert!(matches!(
        super::control_loop(&mut reader, &mut writer, state).await,
        super::Control::Closed
    ));
    drop((reader, writer));
    match crate::ipc::read_msg(&mut BufReader::new(hook))
        .await
        .unwrap()
    {
        Some(ServerMsg::InterjectDecision { action, .. }) => Some(action),
        None => None,
        _ => panic!("expected interject decision"),
    }
}

#[tokio::test]
async fn antigravity_stop_drain_only_consumes_root_messages_and_preserves_tree_state() {
    use crate::agents::collab::supervision::INBOX_TAG;
    use crate::ipc::InterjectAction;
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Antigravity, "root", None, None);
    assert!(state.agents.force_idle("root"));
    state.antigravity_trees.link("root", "child");
    state.antigravity_trees.park_for_test("root");
    state
        .antigravity_trees
        .record("child", super::antigravity_tree::Seen::Final);
    state
        .interject
        .upsert_tagged_notice("root", INBOX_TAG, "inbox");
    for (sid, expected) in [
        ("root", InterjectAction::Message),
        ("child", InterjectAction::None),
    ] {
        state.interject.append(sid, "review this", vec![], None);
        let action = send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"antigravity","event":"activity","session_id":sid,
                "interject_poll":true,"stop_drain":true
            }),
        )
        .await;
        assert_eq!(action, Some(expected));
    }
    assert!(state.interject.has_tagged_notice("root", INBOX_TAG));
    assert_eq!(state.interject.pending_count("root"), 0);
    assert_eq!(state.interject.pending_count("child"), 1);
    assert!(!state.agents.session_working(AgentKind::Antigravity, "root"));
    assert!(state.antigravity_trees.is_paused("root"));
    assert!(!state.antigravity_trees.has_running_descendants("root"));
}

#[tokio::test]
async fn daemon_interject_poll_ignores_subagent_observation_and_leaves_queue_intact() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    enqueue_audited_message(&state, AgentKind::Codex, "review this");
    let action = send_agent_event(
        &state,
        serde_json::json!({
            "type":"agentEvent","agent":"codex","event":"activity","session_id":ROOT_SESSION,
            "interject_poll":true,"observation":{"subagent":true}
        }),
    )
    .await;
    assert_eq!(action, Some(crate::ipc::InterjectAction::None));
    assert_eq!(state.interject.pending_count(ROOT_SESSION), 1);
}

#[tokio::test]
async fn daemon_blocks_unflagged_v7_codex_subagent_poll_and_session_end() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    enqueue_audited_message(&state, AgentKind::Codex, "review this");
    let child = dir
        .path()
        .join("rollout-2026-12-26T10-00-00-00000000-0000-4000-8000-000000000002.jsonl");
    for (event, poll) in [("activity", true), ("session-end", false)] {
        let action = send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"codex","event":event,"session_id":ROOT_SESSION,
                "interject_poll":poll,"transcript_path":child
            }),
        )
        .await;
        assert_eq!(action, poll.then_some(crate::ipc::InterjectAction::None));
        assert!(state.agents.session_working(AgentKind::Codex, ROOT_SESSION));
        assert_eq!(state.interject.pending_count(ROOT_SESSION), 1);
    }
}

fn assert_consumption(state: &super::ServerState, kind: AgentKind, hook: Option<&str>) {
    use crate::agents::collab::ActivityKind;
    let recent = state.activity_timeline.recent(kind, ROOT_SESSION, 20);
    let consumed: Vec<_> = recent
        .iter()
        .filter(|entry| entry.kind == ActivityKind::Message && entry.name == "consumed")
        .collect();
    let rows = state.collab_audit.query(Some(ROOT_SESSION), 10).unwrap();
    let row = rows.iter().find(|row| row.id == "op-1").unwrap();
    assert_eq!(row.consumed_hook_event.as_deref(), hook);
    if let Some(hook) = hook {
        assert_eq!(consumed.len(), 1, "{recent:?}");
        assert!(consumed[0].brief.contains(hook));
        assert!(consumed[0].brief.contains(ROOT_SESSION));
        assert_eq!(row.consumed_at, Some(consumed[0].at));
        assert_eq!(row.consumed_thread_id.as_deref(), Some(ROOT_SESSION));
    } else {
        assert!(consumed.is_empty(), "{recent:?}");
        assert_eq!(row.consumed_at, None);
        assert_eq!(row.consumed_thread_id, None);
    }
}

#[tokio::test]
async fn lossless_hook_consumption_records_timeline_and_backfills_audit() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    enqueue_audited_message(&state, AgentKind::Codex, "review this");
    let action = send_agent_event(
        &state,
        serde_json::json!({
            "type":"agentEvent","agent":"codex","event":"activity","session_id":ROOT_SESSION,
            "interject_poll":true,
            "observation":{"hookEventName":"PostToolUse","consumerThreadId":ROOT_SESSION}
        }),
    )
    .await;
    assert_eq!(action, Some(crate::ipc::InterjectAction::Message));
    assert_consumption(&state, AgentKind::Codex, Some("PostToolUse"));
}

#[tokio::test]
async fn grok_split_records_consumption_only_after_the_final_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    let text = "x".repeat(crate::prompts::GROK_HOOK_CONTEXT_CHARS + 1);
    enqueue_audited_message(&state, AgentKind::Grok, &text);
    for pending in [1, 0] {
        let action = send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"grok","event":"activity","session_id":ROOT_SESSION,
                "interject_poll":true,"observation":{"hookEventName":"PostToolUse"}
            }),
        )
        .await;
        assert_eq!(action, Some(crate::ipc::InterjectAction::Message));
        assert_eq!(state.interject.pending_count(ROOT_SESSION), pending);
        assert_consumption(
            &state,
            AgentKind::Grok,
            (pending == 0).then_some("PostToolUse"),
        );
    }
}

#[tokio::test]
async fn legacy_antigravity_poll_infers_pre_invocation_hook_name() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    enqueue_audited_message(&state, AgentKind::Antigravity, "review this");
    let action = send_agent_event(
        &state,
        serde_json::json!({
            "type":"agentEvent","agent":"antigravity","event":"turn-start",
            "session_id":ROOT_SESSION,"interject_poll":true
        }),
    )
    .await;
    assert_eq!(action, Some(crate::ipc::InterjectAction::Message));
    assert_consumption(&state, AgentKind::Antigravity, Some("PreInvocation"));
}

#[tokio::test]
async fn complete_claimed_records_ask_answer_timeline_and_backfills_audit() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    enqueue_audited_message(&state, AgentKind::Claude, "review this");
    let mut task = interject_task(false);
    task.agent_session_id = Some(ROOT_SESSION.into());
    let source = super::SessionInterjections::for_task(&state, &task).unwrap();
    let (id, _) = source.snapshot(None).pop().unwrap();
    assert_consumption(&state, AgentKind::Claude, None);
    source.complete_claimed(&[id]);
    assert_consumption(&state, AgentKind::Claude, Some("AskHumanAnswer"));
}

#[tokio::test]
async fn resumed_session_gets_one_reminder_only_on_a_live_tool_hook() {
    use crate::daemon::away::{AskFacts, AwayOp, GlobalMode, Verdict};
    use crate::ipc::InterjectAction;
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Codex, "session", None, None);
    let set =
        |mode| super::away_ops::apply_away_op(&state, &AwayOp::SetGlobal { mode, note: None });
    set(GlobalMode::Mute);
    let facts = AskFacts {
        session_key: Some("sid:session"),
        whats_next: false,
        is_async: false,
        escalate: false,
        escalation_reason: None,
        lang: crate::i18n::Lang::En,
        todo_offer: None,
    };
    assert!(matches!(
        state.away.judge(&facts, super::now_ms()),
        Verdict::Reply(_)
    ));
    set(GlobalMode::Off);
    assert_eq!(state.interject.pending_count("session"), 0);
    let poll = |stop| {
        send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"codex","event":"activity","session_id":"session",
                "interject_poll":true,"stop_drain":stop,
            }),
        )
    };
    assert_eq!(poll(true).await, Some(InterjectAction::None));
    set(GlobalMode::Mute);
    assert_eq!(poll(false).await, Some(InterjectAction::None));
    set(GlobalMode::Off);
    assert_eq!(poll(false).await, Some(InterjectAction::Message));
    assert_eq!(poll(false).await, Some(InterjectAction::None));
}

#[tokio::test]
async fn a_budgeted_hook_defers_the_reminder_through_another_pause() {
    use crate::daemon::away::{AwayOp, GlobalMode, SessionSetting};
    use crate::ipc::InterjectAction;
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Grok, "session", None, None);
    for setting in [SessionSetting::Mute, SessionSetting::Follow] {
        state.away.apply(
            &AwayOp::Session {
                session_key: "sid:session".into(),
                setting,
                note: None,
            },
            super::now_ms(),
        );
    }
    state.interject.submit(
        "session",
        &"a".repeat(crate::prompts::GROK_HOOK_CONTEXT_CHARS),
        vec![],
    );
    let poll = || {
        send_agent_event(
            &state,
            serde_json::json!({
                "type":"agentEvent","agent":"grok","event":"activity","session_id":"session","interject_poll": true
            }),
        )
    };
    assert_eq!(poll().await, Some(InterjectAction::Message));
    assert!(!state
        .interject
        .has_tagged_notice("session", super::away_ops::RESUME_TAG));
    state.away.apply(
        &AwayOp::SetGlobal {
            mode: GlobalMode::Mute,
            note: None,
        },
        super::now_ms(),
    );
    assert_eq!(poll().await, Some(InterjectAction::Message));
    assert_eq!(poll().await, Some(InterjectAction::None));
    state.away.apply(
        &AwayOp::SetGlobal {
            mode: GlobalMode::Off,
            note: None,
        },
        super::now_ms(),
    );
    assert_eq!(poll().await, Some(InterjectAction::Message));
    assert_eq!(poll().await, Some(InterjectAction::None));
}

#[tokio::test]
async fn codex_stop_drains_a_desktop_send_and_leaves_an_unmute_notice_for_tools() {
    use crate::agents::messenger::{MessageRequest, Sender};
    use crate::ipc::{ClientMsg, InterjectAction, ServerMsg};
    use tokio::io::{AsyncWriteExt, BufReader};
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Codex, "session", None, None);
    let notice = MessageRequest::new(
        AgentKind::Codex,
        "session",
        Sender::SystemNotice {
            code: "unmute".into(),
        },
        "unmuted",
        vec![],
    );
    state.interject.enqueue(&notice).unwrap();
    let result = super::agent_control::desktop_operation(
        &state,
        crate::codex_desktop::Operation::Send {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: "session".into(),
            text: "review this".into(),
            files: vec![],
        },
    )
    .await
    .unwrap();
    assert_eq!(result["delivery"]["tier"], "losslessHook");
    for (stop, action, expected) in [
        (true, InterjectAction::Message, "review this"),
        (true, InterjectAction::None, ""),
        (false, InterjectAction::Message, "unmuted"),
    ] {
        let (mut hook, daemon) = tokio::io::duplex(8192);
        let (read, write) = tokio::io::split(daemon);
        let mut reader: super::Reader = Box::new(BufReader::new(read));
        let mut writer: super::Writer = Box::new(write);
        let event: ClientMsg = serde_json::from_value(serde_json::json!({
            "type":"agentEvent","agent":"codex","event":"activity","session_id":"session",
            "interject_poll":true,"stop_drain":stop,
        }))
        .unwrap();
        crate::ipc::write_msg(&mut hook, &event).await.unwrap();
        hook.shutdown().await.unwrap();
        assert!(matches!(
            super::control_loop(&mut reader, &mut writer, &state).await,
            super::Control::Closed
        ));
        drop(writer);
        let Some(ServerMsg::InterjectDecision {
            action: actual,
            text,
            ..
        }) = crate::ipc::read_msg(&mut BufReader::new(hook))
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!((actual, text.as_str()), (action, expected));
    }
    assert_eq!(state.interject.pending_count("session"), 0);
}

#[tokio::test]
async fn an_answer_claim_excludes_only_its_own_messages_from_hook_polls() {
    use crate::agents::interject::PollOutcome;
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Claude, "session", None, None);
    let source = super::SessionInterjections::for_task(&state, &interject_task(false)).unwrap();
    state.interject.append("session", "first", vec![], None);
    let (id, entry) = source.snapshot(None).pop().unwrap();
    assert_eq!(entry.message, "first");
    assert!(matches!(state.interject.poll("session"), PollOutcome::None));
    state.interject.append("session", "second", vec![], None);
    assert_eq!(
        super::subs::agents_snapshot_for_gui(&state)[0]["pendingInterjectCount"],
        1
    );
    let PollOutcome::Message { delivery, .. } = state.interject.poll("session") else {
        panic!()
    };
    assert_eq!(delivery.text, "second");
    source.complete_claimed(&[id]);
    assert_eq!(state.interject.pending_count("session"), 0);
}

#[test]
fn recoverable_asks_and_whats_next_deliver_interjections_and_receipts() {
    async fn check(whats_next: bool) {
        let dir = tempfile::tempdir().unwrap();
        let state = super::test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "session", None, None);
        state
            .interject
            .append("session", "queued text", Vec::new(), Some("ios:test"));
        state.interject.persist();
        assert_eq!(
            super::subs::agents_snapshot_for_gui(&state)[0]["pendingInterject"],
            true
        );
        let (tx, mut updates) = tokio::sync::mpsc::unbounded_channel();
        state.agent_subs.lock().unwrap().push(tx);

        let task = interject_task(whats_next);
        let context = interject_recovery(dir.path(), &task);
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
        assert!(coordinator.try_submit(interject_answer()));
        let saved = context
            .store
            .request(&context.id)
            .unwrap()
            .unwrap()
            .decision
            .unwrap();
        assert_eq!(
            saved["answer"]["interjections"][0]["message"],
            "queued text"
        );
        assert_eq!(saved["interjection_ids"].as_array().unwrap().len(), 1);
        assert_eq!(
            rx.recv().await.unwrap().stdout,
            "[user_interjection]\nqueued text"
        );
        assert_eq!(state.interject.pending_count("session"), 0);
        let restored = super::test_state(dir.path());
        assert_eq!(restored.interject.pending_count("session"), 0);
        let super::ServerMsg::AgentsState { agents, .. } = updates.try_recv().unwrap() else {
            panic!("expected an agent snapshot");
        };
        assert_eq!(agents[0]["pendingInterject"], false);
        assert_eq!(agents[0]["pendingInterjectCount"], 0);
        assert_eq!(
            *state.interject_receipt_trace.lock().unwrap(),
            vec![("session".to_string(), vec!["ios:test".to_string()])]
        );
    }

    // The initial snapshot and the async finalizer both filter sessions by the Dev target.
    let _env = crate::development::testkit::process_env_lock();
    for whats_next in [false, true] {
        super::block_on(check(whats_next));
    }
}

#[tokio::test]
async fn agent_note_interjection_stays_queued_for_ask_user_question() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .interject
        .append("session", "follow up", Vec::new(), None);
    let mut task = interject_task(false);
    let ordinary = super::ask_dedup::coalesce_fingerprint(&task);
    for takeover in [true, false] {
        task.ask_user_question = takeover;
        assert_eq!(
            super::ask_dedup::coalesce_fingerprint(&task) == ordinary,
            !takeover
        );
        let context = interject_recovery(dir.path(), &task);
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context));
        assert!(coordinator.try_submit(interject_answer()));
        assert_eq!(
            rx.recv().await.unwrap().stdout.contains("follow up"),
            !takeover
        );
        assert_eq!(
            state.interject.pending_count("session"),
            usize::from(takeover)
        );
    }
}

#[tokio::test]
async fn with_notes_off_an_answer_does_not_carry_queued_messages() {
    // docs/specs/agent-notes.md D24: off is the behavior from before answers carried them.
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .interject
        .append("session", "queued text", Vec::new(), None);
    assert!(super::SessionInterjections::for_task(&state, &interject_task(false)).is_some());

    state.config.lock().unwrap().experimental.agent_notes = false;
    for whats_next in [false, true] {
        let task = interject_task(whats_next);
        assert!(super::SessionInterjections::for_task(&state, &task).is_none());
        let context = interject_recovery(dir.path(), &task);
        let (coordinator, mut rx) = interject_coordinator(&state, &task, Some(context.clone()));
        assert!(coordinator.try_submit(interject_answer()));
        let stdout = rx.recv().await.unwrap().stdout;
        assert!(!stdout.contains("[user_interjection]"), "{stdout}");
        assert!(!stdout.contains("queued text"), "{stdout}");
        // Still queued, for the hook that delivers it at the Agent's next tool call.
        assert_eq!(state.interject.pending_count("session"), 1);
        let saved = context
            .store
            .request(&context.id)
            .unwrap()
            .unwrap()
            .decision
            .unwrap();
        assert!(saved["answer"].get("interjections").is_none());
    }
    assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stopped_native_legacy_and_cancelled_requests_do_not_consume_interjections() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    state
        .interject
        .append("session", "queued text", Vec::new(), None);
    let entries = state.interject.snapshot("session");
    for excluded in ["stop", "native", "legacy", "cancel"] {
        let mut task = interject_task(false);
        task.stop_confirmation = excluded == "stop";
        task.native_request_id = (excluded == "native").then(|| "native".into());
        let recovery = (excluded != "legacy").then(|| interject_recovery(dir.path(), &task));
        let (coordinator, mut rx) = interject_coordinator(&state, &task, recovery.clone());
        let answer = if excluded == "cancel" {
            crate::models::ChannelResult::cancel("popup")
        } else {
            interject_answer()
        };
        assert!(coordinator.try_submit(answer));
        assert!(!rx
            .recv()
            .await
            .unwrap()
            .stdout
            .contains("[user_interjection]"));
        assert_eq!(state.interject.snapshot("session"), entries);
        if let Some(context) = recovery {
            let saved = context
                .store
                .request(&context.id)
                .unwrap()
                .unwrap()
                .decision
                .unwrap();
            assert!(saved["answer"].get("interjections").is_none());
        }
    }
    assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
}

#[tokio::test]
async fn replay_after_interjection_decision_save_removes_only_saved_ids() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("interject.json"),
        r#"{"sessions":{"session":["before crash"]}}"#,
    )
    .unwrap();
    let state = super::test_state(dir.path());
    let task = interject_task(false);
    let context = interject_recovery(dir.path(), &task);
    let (ids, interjections): (Vec<_>, Vec<_>) =
        state.interject.snapshot("session").into_iter().unzip();
    let answer = crate::models::ChannelResult {
        interjections,
        ..interject_answer()
    };
    // Stop at the same durable boundary as a crash before queue removal.
    assert!(context
        .store
        .decide(
            &context.id,
            &serde_json::json!({
                "answer": answer,
                "directive": null,
                "interjection_ids": ids,
            })
        )
        .unwrap());
    drop(state);

    let restored = super::test_state(dir.path());
    restored
        .interject
        .append("session", "after restart", Vec::new(), None);
    let (coordinator, mut rx) = interject_coordinator(&restored, &task, Some(context));
    assert!(coordinator.restore_answer().unwrap());
    assert_eq!(
        rx.recv().await.unwrap().stdout,
        "[user_interjection]\nbefore crash"
    );
    assert!(!coordinator.restore_answer().unwrap());
    assert_eq!(restored.interject.queued_text("session"), "after restart");
    let from_disk = super::test_state(dir.path());
    assert_eq!(from_disk.interject.queued_text("session"), "after restart");
}

#[test]
fn the_update_prompt_skips_a_dismissed_version_but_not_a_newer_one() {
    use crate::update::state::UpdateState;
    // Far above any real release, so "newer than this build" holds whatever the crate version is.
    let mut state = UpdateState {
        latest_version: "99.0.0".into(),
        ..Default::default()
    };
    assert!(update_snapshot_from_state(&state).available);

    state.dismissed_versions = vec!["99.0.0".into()];
    let dismissed = update_snapshot_from_state(&state);
    assert!(
        !dismissed.available,
        "a dismissed version is not prompted for"
    );
    assert_eq!(dismissed.latest_version, "99.0.0", "Settings still sees it");

    state.latest_version = "99.0.1".into();
    assert!(
        update_snapshot_from_state(&state).available,
        "the next release prompts again"
    );
    // A release that is not newer than this build never prompts, dismissed or not.
    state.latest_version = "0.0.1".into();
    assert!(!update_snapshot_from_state(&state).available);
}

/// `Status` lists the live IM connections. It used to queue behind the lock a router connect
/// held, so one hung Slack handshake after a live update made the whole daemon look dead. The
/// iOS gateway is built the same way and gets the same guarantee.
#[tokio::test]
async fn status_is_answered_while_a_channel_is_still_connecting() {
    use crate::ipc::{ClientMsg, ServerMsg};
    let dir = tempfile::tempdir().unwrap();
    let state = super::test_state(dir.path());
    // Connects that never finish: every attempt is held for the whole test.
    let connecting = (
        state.dd_router.begin_connect().await,
        state.fs_router.begin_connect().await,
        state.tg_router.begin_connect().await,
        state.sl_router.begin_connect().await,
        state.ios.begin_connect().await,
    );
    // Everything else that must never wait for a connect is a plain synchronous read, or an
    // invalidation, so none of it can queue either.
    assert!(super::ios_gateway(&state).is_none());
    assert!(super::active_im_connections(&state).is_empty());
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        super::stop_ios_gateway(&state),
    )
    .await
    .expect("shutdown does not wait for a gateway that is still being built");

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (server_read, server_write) = tokio::io::split(server);
    let mut reader: super::Reader = Box::new(tokio::io::BufReader::new(server_read));
    let mut writer: super::Writer = Box::new(server_write);
    let (client_read, mut client_write) = tokio::io::split(client);
    let mut client_read = tokio::io::BufReader::new(client_read);

    let serving = super::control_loop(&mut reader, &mut writer, &state);
    let asking = async {
        crate::ipc::write_msg(&mut client_write, &ClientMsg::Status)
            .await
            .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            crate::ipc::read_msg::<_, ServerMsg>(&mut client_read),
        )
        .await
    };
    let reply = tokio::select! {
        _ = serving => panic!("the control loop ended without answering"),
        reply = asking => reply,
    };

    match reply {
        Ok(Ok(Some(ServerMsg::Status(info)))) => assert!(info.im_connections.is_empty()),
        other => panic!("Status was not answered while a channel connected: {other:?}"),
    }
    drop(connecting);
}

#[test]
fn explicit_channel_testing_never_succeeds_through_a_local_popup() {
    use crate::development::{
        build::BuildInfo,
        verification::{Delivery, VerificationInfo},
    };
    let root = std::path::PathBuf::from("/fixture");
    let mut info = VerificationInfo {
        id: "fixture".into(),
        worktree: root.clone(),
        delivery: Delivery::Channels,
        relay: false,
        local_popup: false,
        test_profile: None,
        diagnostics: None,
        build: BuildInfo {
            version: 1,
            worktree: root.clone(),
            binary: root.join("AskHuman"),
            source_fingerprint: "s".into(),
            binary_fingerprint: "b".into(),
            git_commit: None,
            created_at_ms: 0,
        },
    };
    let config = AppConfig::default();
    assert!(development_popup_enabled(&config, None, true));
    assert!(!development_popup_enabled(&config, Some(&info), true));
    info.delivery = Delivery::Local;
    assert!(development_popup_enabled(&config, Some(&info), true));
    assert!(!development_popup_enabled(&config, Some(&info), false));
    // On the formal daemon (`relay: true`), a relayed Dev ask must never open a second popup.
    info.relay = true;
    info.local_popup = true;
    assert!(!development_popup_enabled(&config, Some(&info), true));
    info.relay = false;
    info.local_popup = false;
    info.delivery = Delivery::LocalOnly;
    assert!(development_popup_enabled(&config, Some(&info), true));
    let mut no_popup = AppConfig::default();
    no_popup.channels.popup.enabled = false;
    assert!(!development_popup_enabled(&no_popup, Some(&info), true));
    info.delivery = Delivery::Local;
    assert!(!development_popup_enabled(&no_popup, Some(&info), true));
    info.delivery = Delivery::Remote;
    assert!(!development_popup_enabled(&config, Some(&info), true));
}

#[test]
fn a_failure_card_never_reads_as_its_agent_working_again() {
    // With "send on demand" every ordinary question registers its Agent as working ...
    assert!(marks_session_working(true, false, None));
    assert!(marks_session_working(true, false, Some("a-tool-call-id")));
    assert!(!marks_session_working(false, false, None));
    assert!(
        !marks_session_working(true, true, None),
        "an MCP call never registers"
    );
    // ... but the daemon's own cards and their feedback do not: they belong to a session that
    // has just failed, and the card withdraws itself as soon as that session is not idle.
    let card = crate::agents::failure::card_id(AgentKind::Cursor, "session", "result");
    assert!(!marks_session_working(true, false, Some(&card)));
    let feedback = crate::agents::failure::feedback_id("result");
    assert!(!marks_session_working(true, false, Some(&feedback)));
}

#[test]
fn an_owned_note_never_registers_its_agent_as_working() {
    for id in ["note/x", "cursor-away-report/x"] {
        assert!(!marks_session_working(true, false, Some(id)));
    }
}

#[test]
fn an_environment_conversation_is_adopted_only_when_a_hook_registered_it() {
    use super::antigravity_session_from_candidate as adopt;
    use crate::agents::registry::AgentRegistry;
    const LIVE: &str = "3f1c2a9e-8d4b-4a7e-9c1d-5b6e7f8a9b0c";
    const INHERITED: &str = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";
    let agents = AgentRegistry::new();
    agents.upsert_working(
        AgentKind::Antigravity,
        LIVE,
        None,
        Some("/work/project".into()),
    );
    let kind = Some("antigravity");

    assert_eq!(
        adopt(kind, None, Some(LIVE), &agents).as_deref(),
        Some(LIVE)
    );
    // A conversation the hooks never saw (an inherited variable, a hook-less install) is not
    // a session: the call keeps its family alone.
    assert_eq!(adopt(kind, None, Some(INHERITED), &agents), None);
    assert_eq!(adopt(kind, None, None, &agents), None);
    // The same id registered for another family says nothing about this one.
    let other = AgentRegistry::new();
    other.upsert_working(AgentKind::Codex, LIVE, None, None);
    assert_eq!(adopt(kind, None, Some(LIVE), &other), None);
    assert_eq!(adopt(Some("codex"), None, Some(LIVE), &agents), None);
    assert_eq!(adopt(None, None, Some(LIVE), &agents), None);
    // A session the caller already has authority for is never replaced by a candidate.
    assert_eq!(adopt(kind, Some(INHERITED), Some(LIVE), &agents), None);
}

#[test]
fn popup_delivery_requires_channel_and_display() {
    let mut config = AppConfig::default();
    assert!(popup_should_dispatch(&config, true));
    assert!(!popup_should_dispatch(&config, false));

    config.channels.popup.enabled = false;
    assert!(!popup_should_dispatch(&config, true));
    assert!(!popup_should_dispatch(&config, false));
}

#[test]
fn popup_prewarm_requires_popup_channel() {
    let mut config = AppConfig::default();
    assert!(popup_prewarm_requested(&config));

    config.channels.popup.enabled = false;
    assert!(!popup_prewarm_requested(&config));

    config.channels.popup.enabled = true;
    config.general.popup_prewarm = false;
    assert!(!popup_prewarm_requested(&config));
}

#[test]
fn im_delivery_falls_back_only_when_popup_cannot_receive() {
    let available = ["dingding", "feishu", "telegram", "slack"];
    let none = Vec::<String>::new();

    assert_eq!(
        select_im_delivery_candidates(false, &available, Some("popup"), &none, true),
        available
    );
    assert!(select_im_delivery_candidates(true, &available, Some("popup"), &none, true).is_empty());
    assert_eq!(
        select_im_delivery_candidates(true, &available, Some("popup"), &none, false),
        available
    );
    assert_eq!(
        select_im_delivery_candidates(true, &available, None, &none, false),
        available
    );
    assert_eq!(
        select_im_delivery_candidates(true, &available, Some("disabled-channel"), &none, false,),
        available
    );
}

#[test]
fn im_delivery_prefers_valid_active_and_watch_candidates() {
    let available = ["dingding", "feishu", "telegram", "slack"];
    assert_eq!(
        select_im_delivery_candidates(true, &available, Some("feishu"), &[], false),
        vec!["feishu"]
    );
    assert_eq!(
        select_im_delivery_candidates(
            true,
            &available,
            Some("popup"),
            &["slack".to_string()],
            false,
        ),
        vec!["slack"]
    );
    assert_eq!(
        select_im_delivery_candidates(
            true,
            &available,
            Some("feishu"),
            &["slack".to_string()],
            false,
        ),
        vec!["feishu", "slack"]
    );
}

#[test]
fn ios_is_a_candidate_whenever_it_can_deliver_whatever_the_slot_says() {
    let available = ["dingding", "feishu"];
    // On-demand sending on, the slot on the local popup: IMs are excluded, iOS is not.
    let none = select_im_delivery_candidates(true, &available, Some("popup"), &[], true);
    assert!(none.is_empty());
    assert_eq!(with_ios(none, true), vec!["ios"]);
    // The slot on an IM, or on-demand sending off: iOS comes after the IM candidates.
    assert_eq!(
        with_ios(
            select_im_delivery_candidates(true, &available, Some("feishu"), &[], true),
            true
        ),
        vec!["feishu", "ios"]
    );
    assert_eq!(
        with_ios(
            select_im_delivery_candidates(false, &available, Some("popup"), &[], true),
            true
        ),
        vec!["dingding", "feishu", "ios"]
    );
    // The "Popup unavailable" fallback still only widens the IM choice.
    assert_eq!(
        with_ios(
            select_im_delivery_candidates(true, &available, Some("popup"), &[], false),
            true
        ),
        vec!["dingding", "feishu", "ios"]
    );
    // No phone to deliver to (or the channel is off): no iOS candidate; no duplicates either.
    assert!(with_ios(Vec::new(), false).is_empty());
    assert_eq!(with_ios(vec!["ios"], true), vec!["ios"]);
}

#[test]
fn a_scoped_request_reaches_only_its_channel_when_that_channel_can_deliver() {
    let available = ["dingding", "feishu", "telegram"];
    assert_eq!(scoped_candidates("feishu", &available), vec!["feishu"]);
    assert_eq!(scoped_candidates("dingding", &available), vec!["dingding"]);
    // A channel that is off or incomplete is not available, so there is nothing to deliver to
    // (the request then fails with "no channel" instead of reaching a different channel).
    assert!(scoped_candidates("slack", &available).is_empty());
    assert!(scoped_candidates("feishu", &[]).is_empty());
    // iOS is never part of a scoped request, and an unknown id matches nothing.
    assert!(scoped_candidates("ios", &available).is_empty());
    assert!(scoped_candidates("", &available).is_empty());
}

#[tokio::test]
async fn im_agent_resolution_uses_known_kind_without_waiting() {
    let (_tx, rx) = tokio::sync::oneshot::channel();
    assert_eq!(
        agent_kind_for_im(Some(AgentKind::Claude), true, Some(rx)).await,
        Some(AgentKind::Claude)
    );
}

#[tokio::test]
async fn im_agent_resolution_accepts_async_mcp_result() {
    let (tx, rx) = tokio::sync::oneshot::channel();
    tx.send(Some(AgentKind::Codex)).unwrap();
    assert_eq!(
        agent_kind_for_im(None, true, Some(rx)).await,
        Some(AgentKind::Codex)
    );
}

#[tokio::test]
async fn non_mcp_request_does_not_wait_for_agent_resolution() {
    let (_tx, rx) = tokio::sync::oneshot::channel();
    assert_eq!(agent_kind_for_im(None, false, Some(rx)).await, None);
}

#[test]
fn inbound_claim_is_exclusive() {
    let reg = InboundRegistry::default();
    let a = reg.claim("feishu").expect("first claim succeeds");
    assert!(
        reg.claim("feishu").is_none(),
        "a second claim is blocked while the first is held"
    );
    reg.release("feishu", &a);
    assert!(
        reg.claim("feishu").is_some(),
        "the channel can be re-claimed once the owner releases it"
    );
}

#[test]
fn inbound_release_is_identity_safe() {
    // Config change scenario: taking the old stop releases the claim, a new listener reclaims,
    // then the old task exits later and tries to release. Release must match by identity so
    // the new listener's claim is never removed (otherwise it would spawn a duplicate).
    let reg = InboundRegistry::default();
    let old = reg.claim("feishu").expect("old listener claims");
    let taken = reg
        .take("feishu")
        .expect("config change takes current stop");
    assert!(Arc::ptr_eq(&old, &taken));
    let new = reg
        .claim("feishu")
        .expect("new listener re-claims after take");
    reg.release("feishu", &old); // Late release from the old task
    assert!(
        reg.claim("feishu").is_none(),
        "the new listener's claim must survive a stale release from the old task"
    );
    reg.release("feishu", &new);
    assert!(reg.claim("feishu").is_some());
}

#[test]
fn pending_launch_matches_id_or_prompt_hash_but_requires_kind_and_cwd() {
    let item = PendingLaunchWatch {
        id: "launch-1".into(),
        channel: Some("feishu".into()),
        ios: None,
        kind: AgentKind::Codex,
        cwd: "/tmp/project".into(),
        task_sha256: "hash-1".into(),
        source_session_id: None,
        min_session_seq: 0,
        created_at: 1,
    };
    assert!(pending_launch_matches(
        &item,
        AgentKind::Codex,
        Some("/tmp/project"),
        Some("launch-1"),
        None
    ));
    assert!(pending_launch_matches(
        &item,
        AgentKind::Codex,
        Some("/tmp/project"),
        None,
        Some("hash-1")
    ));
    assert!(!pending_launch_matches(
        &item,
        AgentKind::Claude,
        Some("/tmp/project"),
        Some("launch-1"),
        None
    ));
    assert!(!pending_launch_matches(
        &item,
        AgentKind::Codex,
        Some("/tmp/other"),
        Some("launch-1"),
        None
    ));
}

#[test]
fn a_waiting_task_names_the_folder_of_its_launch_id() {
    let pending = Mutex::new(vec![PendingLaunchWatch {
        id: "launch-1".into(),
        channel: None,
        ios: None,
        kind: AgentKind::Antigravity,
        cwd: "/tmp/project".into(),
        task_sha256: "hash-1".into(),
        source_session_id: None,
        min_session_seq: 0,
        created_at: 1,
    }]);
    assert_eq!(
        pending_launch_cwd(&pending, AgentKind::Antigravity, "launch-1").as_deref(),
        Some("/tmp/project")
    );
    assert_eq!(
        pending_launch_cwd(&pending, AgentKind::Antigravity, "launch-2"),
        None
    );
    assert_eq!(
        pending_launch_cwd(&pending, AgentKind::Codex, "launch-1"),
        None
    );
}

/// An `agy` outside a trusted workspace reports no directory at all; the launch id alone is
/// still unique, the prompt hash alone is not.
#[test]
fn pending_launch_pairs_by_id_when_the_agent_reports_no_directory() {
    let item = PendingLaunchWatch {
        id: "launch-1".into(),
        channel: None,
        ios: None,
        kind: AgentKind::Antigravity,
        cwd: "/tmp/project".into(),
        task_sha256: "hash-1".into(),
        source_session_id: None,
        min_session_seq: 0,
        created_at: 1,
    };
    assert!(pending_launch_matches(
        &item,
        AgentKind::Antigravity,
        None,
        Some("launch-1"),
        None
    ));
    assert!(!pending_launch_matches(
        &item,
        AgentKind::Antigravity,
        None,
        Some("launch-2"),
        Some("hash-1")
    ));
    assert!(!pending_launch_matches(
        &item,
        AgentKind::Antigravity,
        None,
        None,
        Some("hash-1")
    ));
    assert!(!pending_launch_matches(
        &item,
        AgentKind::Codex,
        None,
        Some("launch-1"),
        None
    ));
}

#[test]
fn workspace_picker_starts_with_five_and_show_more() {
    let workspaces = (0..7)
        .map(|index| crate::agents::workspaces::Workspace {
            path: format!("/tmp/project-{index}"),
            label: format!("project-{index}"),
            last_used_at: 7 - index,
            agents: vec![],
            pinned: false,
            hidden: false,
        })
        .collect::<Vec<_>>();
    let compact = task_workspace_options(workspaces.clone(), true, Lang::Zh);
    assert_eq!(compact.len(), 6);
    assert_eq!(compact.last().unwrap().id, crate::select::MORE_OPTION_ID);
    let expanded = task_workspace_options(workspaces, false, Lang::Zh);
    assert_eq!(expanded.len(), 7);
    assert!(!expanded
        .iter()
        .any(|option| option.id == crate::select::MORE_OPTION_ID));
}

#[cfg(unix)]
#[test]
fn cleanup_temp_dirs_ignores_symlinks_and_removes_real_expired_dirs() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let victim = root.path().join("victim");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("keep.txt"), b"important").unwrap();

    // Symlinked base directory must never be traversed or deleted.
    let sym_base = root.path().join("sym-base");
    symlink(&victim, &sym_base).unwrap();
    super::cleanup_temp_dirs_in(&sym_base, std::time::Duration::ZERO);
    assert!(victim.join("keep.txt").exists());

    // Real base with one symlinked child and one real child.
    let real_base = root.path().join("real-base");
    let real_child = real_base.join("expired");
    std::fs::create_dir_all(&real_child).unwrap();
    std::fs::write(real_child.join("old.tmp"), b"x").unwrap();
    let sym_child = real_base.join("sym-child");
    symlink(&victim, &sym_child).unwrap();

    super::cleanup_temp_dirs_in(&real_base, std::time::Duration::ZERO);
    assert!(
        !real_child.exists(),
        "real expired directory should be removed"
    );
    assert!(
        victim.join("keep.txt").exists(),
        "symlink target must remain intact"
    );
    assert!(std::fs::symlink_metadata(&sym_child).is_ok());
}

// Publishing a title also persists the agent registry under the resolved target.
fn with_title_files(dir: &std::path::Path, test: impl FnOnce()) {
    let _env = crate::development::testkit::process_env_lock();
    let _pinned = crate::development::testkit::pin_isolated_target(dir);
    crate::agents::session_titles::with_test_file(&dir.join("session-titles.json"), test);
}

#[test]
fn set_session_title_enforces_ownership_updates_registry_and_pushes_to_open_popup() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let state = super::test_state(dir.path());

    with_title_files(dir.path(), || {
        // 1. Antigravity candidate without an active session is rejected.
        let skipped = rt.block_on(super::handle_set_session_title(
            &state,
            "antigravity",
            "",
            Some("00000000-0000-0000-0000-000000000001"),
            None,
            Some("Should be ignored"),
            None,
            false,
        ));
        assert_eq!(skipped, "skipped: no active session matched");
        assert_eq!(
            crate::agents::session_titles::get(
                AgentKind::Antigravity,
                "00000000-0000-0000-0000-000000000001",
            ),
            None
        );

        // 2. Register an active Antigravity session and an in-flight popup request for it.
        let sid = "00000000-0000-0000-0000-000000000001";
        state.agents.apply_event(
            AgentKind::Antigravity,
            crate::agents::LifecycleEvent::TurnStart,
            sid,
            None,
            Some("/repo/demo".into()),
            100,
        );
        let task: crate::ipc::TaskRequest = serde_json::from_value(serde_json::json!({
            "message": {"text": "Continue?"},
            "questions": [{"message": "Proceed?", "options": []}],
            "isMarkdown": true,
            "project": "/repo/demo",
            "source": "Antigravity",
            "lang": "en",
            "agentKind": "antigravity",
            "agentSessionId": sid
        }))
        .unwrap();
        let (entry, _rx) = state.registry.create(task, None);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        *entry.gui.lock().unwrap() = Some(tx);

        let updated = rt.block_on(super::handle_set_session_title(
            &state,
            "antigravity",
            "",
            Some(sid),
            None,
            Some("Task Two: Verify Title"),
            None,
            false,
        ));
        assert!(updated.starts_with("updated antigravity:00000000: Task Two: Verify Title"));
        assert!(dir.path().join("agents.json").is_file());
        assert_eq!(
            state
                .agents
                .cached_session_title(AgentKind::Antigravity, sid)
                .as_deref(),
            Some("Task Two: Verify Title")
        );
        match rx
            .try_recv()
            .expect("popup should receive live title update")
        {
            crate::ipc::ServerMsg::PopupSessionTitle { request_id, title } => {
                assert_eq!(request_id, entry.request_id);
                assert_eq!(title, "Task Two: Verify Title");
            }
            other => panic!("unexpected popup msg: {other:?}"),
        }

        // 3. Clearing removes the explicit title from store and registry.
        let cleared = rt.block_on(super::handle_set_session_title(
            &state,
            "antigravity",
            "",
            Some(sid),
            None,
            None,
            None,
            false,
        ));
        assert_eq!(cleared, "cleared antigravity:00000000");
        assert_eq!(
            crate::agents::session_titles::get(AgentKind::Antigravity, sid),
            None
        );
    });
}

/// Lets the native writes the handler started run to their end: the stand-in writer answers
/// at once, so a few turns of the (single-threaded) test runtime finish them.
fn settle(rt: &tokio::runtime::Runtime) {
    rt.block_on(async {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    });
}

fn native_recording(
    outcome: crate::agents::native_title::Outcome,
) -> Arc<crate::agents::native_title::Recording> {
    let recording = Arc::new(crate::agents::native_title::Recording::default());
    *recording.outcome.lock().unwrap() = outcome;
    recording
}

#[test]
fn a_title_is_written_into_the_agent_once_and_a_changed_title_is_written_again() {
    use crate::agents::native_title::Outcome;
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let recording = native_recording(Outcome::Written);
    let state = super::test_state_with_native(dir.path(), recording.clone());
    let sid = "cursor-native-1";
    state.agents.apply_event(
        AgentKind::Cursor,
        crate::agents::LifecycleEvent::TurnStart,
        sid,
        None,
        Some("/repo".into()),
        100,
    );

    with_title_files(dir.path(), || {
        let set = |title: &str| {
            let reply = rt.block_on(super::handle_set_session_title(
                &state,
                "cursor",
                sid,
                None,
                None,
                Some(title),
                None,
                false,
            ));
            settle(&rt);
            reply
        };

        let reply = set("Task 1");
        assert!(reply.ends_with("(native write started)"), "{reply}");
        {
            let requests = recording.requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].kind, AgentKind::Cursor);
            assert_eq!(requests[0].session_id, sid);
            assert_eq!(requests[0].title, "Task 1");
        }
        let entry = crate::agents::session_titles::get_entry(AgentKind::Cursor, sid).unwrap();
        assert_eq!(entry.native_synced_title.as_deref(), Some("Task 1"));

        // The Agent shows this title already: there is nothing more to write.
        let reply = set("Task 1");
        assert!(!reply.contains("native"), "{reply}");
        assert_eq!(recording.requests.lock().unwrap().len(), 1);

        // A changed title is a new write.
        let reply = set("Task 2");
        assert!(reply.ends_with("(native write started)"), "{reply}");
        assert_eq!(recording.requests.lock().unwrap().len(), 2);
        let entry = crate::agents::session_titles::get_entry(AgentKind::Cursor, sid).unwrap();
        assert_eq!(entry.native_synced_title.as_deref(), Some("Task 2"));

        // Clearing withdraws what may still wait for the Agent.
        rt.block_on(super::handle_set_session_title(
            &state, "cursor", sid, None, None, None, None, false,
        ));
        assert_eq!(
            *recording.withdrawn.lock().unwrap(),
            vec![(AgentKind::Cursor, sid.to_string())]
        );
    });
}

#[test]
fn a_title_is_not_written_into_an_agent_that_has_no_channel_or_when_the_switches_are_off() {
    use crate::agents::native_title::Outcome;
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let recording = native_recording(Outcome::Written);
    let state = super::test_state_with_native(dir.path(), recording.clone());
    for kind in [AgentKind::Cursor, AgentKind::Grok, AgentKind::Pi] {
        state.agents.apply_event(
            kind,
            crate::agents::LifecycleEvent::TurnStart,
            "s1",
            None,
            Some("/repo".into()),
            100,
        );
    }

    with_title_files(dir.path(), || {
        let set = |agent: &str, title: &str| {
            let reply = rt.block_on(super::handle_set_session_title(
                &state,
                agent,
                "s1",
                None,
                None,
                Some(title),
                None,
                false,
            ));
            settle(&rt);
            reply
        };

        // Antigravity is written by the command itself.
        assert!(!set("antigravity", "Anything").contains("native"));
        assert!(recording.requests.lock().unwrap().is_empty());

        // The native switch and the master switch each hold the write back.
        state.config.lock().unwrap().session_title.sync_native = false;
        assert!(!set("cursor", "Held back").contains("native"));
        assert!(!set("pi", "Held back").contains("native"));
        state.config.lock().unwrap().session_title.sync_native = true;
        state.config.lock().unwrap().session_title.enabled = Some(false);
        assert!(!set("cursor", "Held back too").contains("native"));
        assert!(recording.requests.lock().unwrap().is_empty());

        state.config.lock().unwrap().session_title.enabled = Some(true);
        assert!(set("cursor", "Now allowed").ends_with("(native write started)"));
        assert_eq!(recording.requests.lock().unwrap().len(), 1);
    });
}

#[test]
fn a_dsh_title_is_written_through_the_host_that_reported_the_session() {
    use crate::agents::native_title::Outcome;
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let recording = native_recording(Outcome::Written);
    let state = super::test_state_with_native(dir.path(), recording.clone());
    let sid = "dsh-native-1";
    state.agents.apply_event(
        AgentKind::Dsh,
        crate::agents::LifecycleEvent::TurnStart,
        sid,
        Some(4242),
        Some("/repo".into()),
        100,
    );

    with_title_files(dir.path(), || {
        let set = |title: &str| {
            let reply = rt.block_on(super::handle_set_session_title(
                &state,
                "dsh",
                sid,
                None,
                None,
                Some(title),
                None,
                false,
            ));
            settle(&rt);
            reply
        };

        let reply = set("Task 1");
        assert!(reply.ends_with("(native write started)"), "{reply}");
        {
            let requests = recording.requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].kind, AgentKind::Dsh);
            assert_eq!(requests[0].session_id, sid);
            assert_eq!(requests[0].title, "Task 1");
            // The host that reported the session is the first one asked to take the title.
            assert_eq!(requests[0].host_pid, Some(4242));
        }
        let entry = crate::agents::session_titles::get_entry(AgentKind::Dsh, sid).unwrap();
        assert_eq!(entry.native_synced_title.as_deref(), Some("Task 1"));

        // The session shows this title already: there is nothing more to write.
        assert!(!set("Task 1").contains("native"));
        assert_eq!(recording.requests.lock().unwrap().len(), 1);

        // The switch of the Agent's own interface holds the write back.
        state.config.lock().unwrap().session_title.sync_native = false;
        assert!(!set("Task 2").contains("native"));
        assert_eq!(recording.requests.lock().unwrap().len(), 1);
    });
}

#[test]
fn only_a_title_the_agent_took_counts_as_shown_there() {
    use crate::agents::native_title::Outcome;
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let recording = native_recording(Outcome::Queued);
    let state = super::test_state_with_native(dir.path(), recording.clone());
    let sid = "claude-native-1";
    state.agents.apply_event(
        AgentKind::Claude,
        crate::agents::LifecycleEvent::TurnStart,
        sid,
        None,
        Some("/repo".into()),
        100,
    );

    with_title_files(dir.path(), || {
        for (round, outcome) in [
            Outcome::Queued,
            Outcome::Skipped("the app is closed".into()),
            Outcome::Failed("boom".into()),
        ]
        .into_iter()
        .enumerate()
        {
            *recording.outcome.lock().unwrap() = outcome;
            let reply = rt.block_on(super::handle_set_session_title(
                &state,
                "claude",
                sid,
                None,
                None,
                Some("Task 1"),
                None,
                false,
            ));
            settle(&rt);
            // Not shown yet, so the same title is offered to the Agent again.
            assert!(reply.ends_with("(native write started)"), "{reply}");
            assert_eq!(recording.requests.lock().unwrap().len(), round + 1);
            let entry = crate::agents::session_titles::get_entry(AgentKind::Claude, sid).unwrap();
            assert_eq!(entry.native_synced_title, None);
        }
    });
}

#[test]
fn antigravity_title_publication_preserves_a_manual_name_without_claiming_it() {
    use crate::agents::{
        native_title::Outcome, session_titles, title, title_sync::NativeTitleResult,
    };
    use NativeTitleResult::{AntigravityApplied, AntigravityProtected};
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let writer = native_recording(Outcome::Written);
    let state = super::test_state_with_native(dir.path(), writer.clone());
    let kind = AgentKind::Antigravity;
    let sid = "antigravity-protection";
    let set = |agent, name, result: NativeTitleResult| {
        let report = NativeTitleResult::from_event(result.event());
        assert_eq!(report, Some(result));
        rt.block_on(super::handle_set_session_title(
            &state,
            agent,
            sid,
            None,
            None,
            Some(name),
            report,
            false,
        ))
    };
    session_titles::with_test_file(&dir.path().join("titles.json"), || {
        assert!(set("claude", "Wrong", AntigravityApplied).starts_with("skipped:"));
        assert!(set("antigravity", "First", AntigravityApplied).contains("confirmed"));
        let entry = session_titles::get_entry(kind, sid).unwrap();
        assert_eq!(entry.native_synced_title.as_deref(), Some("First"));
        assert!(set("antigravity", "By hand", AntigravityProtected).contains("kept"));
        assert!(session_titles::get_entry(kind, sid).is_none());
        assert!(session_titles::entries_snapshot().is_empty());
        let resolved =
            title::resolve_popup_title_tiered(kind, sid, None, &Default::default()).unwrap();
        assert_eq!(resolved.title, "By hand");
        assert_eq!(resolved.tier, title::TitleTier::ManualNative);
        assert!(writer.requests.lock().unwrap().is_empty());
        assert!(session_titles::clear(kind, sid));
        assert!(session_titles::antigravity_manual_title(sid).is_none());
    });
}

#[test]
fn claude_titles_follow_agent_changes_but_yield_to_manual_names_before_and_after_queueing() {
    use crate::agents::{native_title::Outcome, session_paths, session_titles, LifecycleEvent};
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let writer = native_recording(Outcome::Queued);
    let state = super::test_state_with_native(dir.path(), writer.clone());
    let kind = AgentKind::Claude;
    let sid = "claude-title-protection";
    let path = dir.path().join(format!("{sid}.jsonl"));
    let rename = |name: &str| {
        std::fs::write(
            &path,
            serde_json::json!({"type":"custom-title", "customTitle":name}).to_string(),
        )
        .unwrap();
    };
    rename("Long-running project");
    session_paths::register(kind, sid, &path.to_string_lossy(), None).unwrap();
    state
        .agents
        .apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 100);
    let set = |name| {
        let reply = rt.block_on(super::handle_set_session_title(
            &state,
            "claude",
            sid,
            None,
            None,
            Some(name),
            None,
            false,
        ));
        settle(&rt);
        reply
    };
    with_title_files(dir.path(), || {
        let protected = set("First task");
        assert!(protected.contains("Stop automatic naming"));
        assert_eq!(set("Long-running project"), protected);
        assert!(session_titles::get_entry(kind, sid).is_none());
        assert_eq!(
            state.agents.cached_session_title(kind, sid).as_deref(),
            Some("Long-running project")
        );
        assert!(writer.requests.lock().unwrap().is_empty());

        std::fs::write(&path, r#"{"type":"ai-title","aiTitle":"Generated"}"#).unwrap();
        assert!(set("First task").contains("native write started"));
        rename("First task");
        assert!(!set("First task").contains("native write started"));
        for name in ["Next task", "Latest task"] {
            assert!(set(name).contains("native write started"));
            let entry = session_titles::get_entry(kind, sid).unwrap();
            assert_eq!(entry.title, name);
            assert_eq!(entry.native_synced_title.as_deref(), Some("First task"));
        }
        rename("Personal name");
        assert_eq!(set("Another task"), protected);
        assert!(session_titles::get_entry(kind, sid).is_none());
        assert_eq!(
            state.agents.cached_session_title(kind, sid).as_deref(),
            Some("Personal name")
        );
        assert_eq!(writer.requests.lock().unwrap().len(), 3);
        assert_eq!(writer.withdrawn.lock().unwrap().len(), 3);
    });
}

#[test]
fn codex_desktop_title_waits_for_the_owner_and_preserves_its_manual_refusal() {
    use crate::agents::{native_title::Outcome, session_titles, title_sync::CodexTitleResult};
    let dir = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state_5.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE threads(id TEXT, title TEXT, name TEXT, archived INTEGER, source TEXT, originator TEXT);
        INSERT INTO threads VALUES ('desktop', 'Request', 'Generated', 0, 'vscode', 'Codex Desktop'),
        ('cli', 'Request', NULL, 0, 'cli', 'codex_cli_rs');").unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let writer = native_recording(Outcome::Written);
    let state = super::test_state_with_native(dir.path(), writer.clone());
    state.config.lock().unwrap().codex_desktop.codex_home =
        dir.path().to_string_lossy().into_owned();
    let store = dir.path().join("titles.json");
    let propose = |supports_result: bool| {
        rt.block_on(async {
            let mut request = serde_json::json!({
                "type": "agentEvent", "agent": "codex", "session_id": "desktop",
                "event": "set-title", "title": "Task"
            });
            // A long-lived MCP from before codexResult only sends the original fields.
            if supports_result {
                request["mcp_codex_result"] = true.into();
            }
            let mut reader: super::Reader = Box::new(std::io::Cursor::new(format!("{request}\n")));
            let (response, server) = tokio::io::duplex(4096);
            let mut writer: super::Writer = Box::new(server);
            super::control_loop(&mut reader, &mut writer, &state).await;
            drop(writer);
            let mut response = tokio::io::BufReader::new(response);
            match crate::ipc::read_msg(&mut response).await.unwrap() {
                Some(crate::ipc::ServerMsg::Final { stdout, .. }) => stdout,
                other => panic!("expected a title handoff, got {other:?}"),
            }
        })
    };
    let set = |sid: &str, title: &str, result: Option<CodexTitleResult>| {
        let reply = rt.block_on(super::handle_set_session_title(
            &state,
            "codex",
            sid,
            None,
            None,
            Some(title),
            result.map(super::NativeTitleResult::Codex),
            false,
        ));
        settle(&rt);
        reply
    };
    session_titles::with_test_file(&store, || {
        let entry = || session_titles::get_entry(AgentKind::Codex, "desktop");
        let legacy = propose(false);
        assert!(legacy.contains("mcp__codex_app__set_thread_title"));
        assert!(legacy.contains("AskHuman agents title --codex-"));
        assert!(!legacy.contains("set_session_title"));
        let current = propose(true);
        assert!(current.contains("set_session_title with codexResult"));
        assert!(!current.contains("agents title"));
        assert!(entry().is_none());
        assert!(set("desktop", "Task", Some(CodexTitleResult::Applied)).starts_with("skipped:"));
        db.execute_batch("UPDATE threads SET name='Task' WHERE id='desktop'")
            .unwrap();
        assert!(set("desktop", "Task", Some(CodexTitleResult::Applied)).contains("confirmed"));
        assert_eq!(
            entry().unwrap().native_synced_title.as_deref(),
            Some("Task")
        );
        assert!(set("desktop", "Task", None).starts_with("unchanged"));
        assert!(set("desktop", "New task", None).contains("mcp__codex_app__set_thread_title"));
        assert_eq!(entry().unwrap().title, "Task");
        db.execute_batch("UPDATE threads SET name='My name' WHERE id='desktop'")
            .unwrap();
        let stop = set("desktop", "New task", Some(CodexTitleResult::Protected));
        assert!(stop.contains("Do not call set_session_title"));
        assert!(entry().is_none());
        assert!(session_titles::entries_snapshot().is_empty());
        assert_eq!(set("desktop", "Later", None), stop);
        assert_eq!(
            set("desktop", "Later", Some(CodexTitleResult::Unavailable)),
            stop
        );
        assert!(writer.requests.lock().unwrap().is_empty());

        assert!(set("cli", "CLI task", None).contains("native write started"));
        session_titles::clear(AgentKind::Codex, "desktop");
        assert!(
            set("desktop", "Older app", Some(CodexTitleResult::Unavailable))
                .contains("native write started")
        );
        state.config.lock().unwrap().session_title.sync_native = false;
        assert!(set("desktop", "Local only", None).starts_with("updated"));
        assert_eq!(entry().unwrap().title, "Local only");
        assert_eq!(writer.requests.lock().unwrap().len(), 2);
    });
}

#[test]
fn codex_last_writer_wins_across_explicit_title_and_sqlite_manual_rename() {
    let dir = tempfile::tempdir().unwrap();
    let codex_home = dir.path().join("codex");
    std::fs::create_dir_all(&codex_home).unwrap();
    let db = rusqlite::Connection::open(codex_home.join("state_5.sqlite")).unwrap();
    db.execute(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, name TEXT, cwd TEXT NOT NULL)",
        [],
    )
    .unwrap();
    let sid = "codex-session-lww";
    db.execute(
        "INSERT INTO threads (id, title, name, cwd) VALUES (?1, 'First prompt', NULL, '/repo')",
        [sid],
    )
    .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let state = super::test_state(dir.path());
    state.config.lock().unwrap().codex_desktop.codex_home =
        codex_home.to_string_lossy().into_owned();
    state.agents.apply_event(
        AgentKind::Codex,
        crate::agents::LifecycleEvent::TurnStart,
        sid,
        None,
        Some("/repo".into()),
        100,
    );

    with_title_files(dir.path(), || {
        let codex_cfg = state.config.lock().unwrap().codex_desktop.clone();

        // 1. Agent sets explicit title while threads.name is NULL -> baseline is None.
        let res = rt.block_on(super::handle_set_session_title(
            &state,
            "codex",
            sid,
            None,
            None,
            Some("Task 1"),
            None,
            false,
        ));
        assert!(res.contains("Task 1"));
        let entry = crate::agents::session_titles::get_entry(AgentKind::Codex, sid).unwrap();
        assert_eq!(entry.title, "Task 1");
        assert_eq!(entry.baseline_native_title, None);

        // 2. Async Codex auto-generated threads.title must NOT supersede Task 1.
        db.execute(
            "UPDATE threads SET title = 'Auto generated summary' WHERE id = ?1",
            [sid],
        )
        .unwrap();
        assert!(state
            .agents
            .reconcile_explicit_titles(&codex_cfg)
            .is_empty());
        assert_eq!(
            state
                .agents
                .cached_session_title(AgentKind::Codex, sid)
                .as_deref(),
            Some("Task 1")
        );

        // 3. User manually renames in Codex (threads.name) -> supersedes Task 1 and clears store.
        db.execute(
            "UPDATE threads SET name = 'My Manual Title' WHERE id = ?1",
            [sid],
        )
        .unwrap();
        let superseded = state.agents.reconcile_explicit_titles(&codex_cfg);
        assert_eq!(
            superseded,
            vec![(AgentKind::Codex, sid.into(), "My Manual Title".into())]
        );
        assert_eq!(
            crate::agents::session_titles::get_entry(AgentKind::Codex, sid),
            None
        );
        assert_eq!(
            state
                .agents
                .cached_session_title(AgentKind::Codex, sid)
                .as_deref(),
            Some("My Manual Title")
        );

        // 4. Agent switches to Task 2 -> snapshots baseline = Some("My Manual Title").
        let res = rt.block_on(super::handle_set_session_title(
            &state,
            "codex",
            sid,
            None,
            None,
            Some("Task 2"),
            None,
            false,
        ));
        assert!(res.contains("Task 2"));
        let entry = crate::agents::session_titles::get_entry(AgentKind::Codex, sid).unwrap();
        assert_eq!(entry.title, "Task 2");
        assert_eq!(
            entry.baseline_native_title.as_deref(),
            Some("My Manual Title")
        );
        // Unchanged manual title must NOT override Task 2.
        assert!(state
            .agents
            .reconcile_explicit_titles(&codex_cfg)
            .is_empty());

        // 5. User renames a second time -> supersedes Task 2.
        db.execute(
            "UPDATE threads SET name = 'My Second Manual Title' WHERE id = ?1",
            [sid],
        )
        .unwrap();
        let superseded = state.agents.reconcile_explicit_titles(&codex_cfg);
        assert_eq!(
            superseded,
            vec![(
                AgentKind::Codex,
                sid.into(),
                "My Second Manual Title".into()
            )]
        );
    });
}
