use super::super::live_update::Runtime;
use super::*;
use crate::agents::interject::PollOutcome;
use crate::ipc;
#[cfg(unix)]
use crate::ipc::ServerMsg;
const PARENT: AgentKind = AgentKind::Claude;
const CHILD: AgentKind = AgentKind::Pi;
const SID: &str = "supervisor-123";

fn fixture(dir: &std::path::Path) -> Arc<ServerState> {
    supervised_fixture(dir, PARENT)
}

fn supervised_fixture(dir: &std::path::Path, parent: AgentKind) -> Arc<ServerState> {
    let state = super::super::test_state(dir);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.channels.popup.enabled = false;
        cfg.agent_collaboration.enabled = Some(true);
    }
    state.draining.store(false, Ordering::SeqCst);
    state.agents.upsert_working(parent, SID, None, None);
    for id in ["first", "second"] {
        state.agents.upsert_working(CHILD, id, None, None);
        state.agents.set_supervisor(CHILD, id, parent, SID).unwrap();
    }
    state
}

#[tokio::test]
async fn silent_sessions_are_visible_but_cannot_be_adopted() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let child = (CHILD, "silent".to_owned());
    state.agents.upsert_working(CHILD, &child.1, None, None);
    state.agents.set_silent(CHILD, &child.1, true);
    let snapshot = state.agents.snapshot();
    let row = snapshot
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["sessionId"] == "silent")
        .unwrap();
    assert_eq!(status(&state, row)["silent"], true);
    assert_eq!(
        gui_adopt_session(&state, CHILD, &child.1, PARENT, SID)["code"],
        "silentSession"
    );
    let cfg = state.config.lock().unwrap().clone();
    assert_eq!(
        adopt(&state, &cfg, &caller(), child).await.unwrap()["code"],
        "silentSession"
    );
    assert_eq!(state.agents.supervisor_of(CHILD, "silent"), None);
}

fn caller() -> VerifiedCaller {
    VerifiedCaller::Agent {
        kind: PARENT,
        session_id: SID.into(),
        title: None,
    }
}

fn task(id: &str, next: bool) -> TaskRequest {
    serde_json::from_value(json!({
        "agentKind":"pi", "agentSessionId":id, "source":"test", "lang":"en",
        "fromMcp":true, "recordHistory":false, "isMarkdown":false, "whatsNext":next,
        "message":{"text":"Details"}, "questions":[{"message":"Choose", "predefinedOptions":["Red","Blue","End"]}]
    })).unwrap()
}

fn submit(state: &Arc<ServerState>, task: TaskRequest) -> RegisteredAsk {
    let (entry, rx, supervised) = register_ask(state, task, None, None, None, false).unwrap();
    if supervised {
        announce_request(state, &entry, false);
        assert!(entry.coordinator.has_channel("supervisor"));
        assert!(!entry.coordinator.has_channel("popup"));
        assert!(!entry.human_dispatched.load(Ordering::SeqCst));
    }
    (entry, rx, supervised)
}

fn answer(state: &Arc<ServerState>, id: &str, mut data: Value) -> Value {
    data["action"] = json!("reply");
    data["requestId"] = json!(id);
    reply(state, &caller(), serde_json::from_value(data).unwrap())
}

fn assert_closed(state: &Arc<ServerState>, id: &str, reason: &str) {
    let result = answer(state, id, json!({"message":"late"}));
    assert_eq!(result["ok"], false);
    assert_eq!(result["code"], "requestClosed", "{result}");
    assert_eq!(result["reason"], reason);
}

#[cfg(unix)]
fn end_session(state: &Arc<ServerState>, kind: AgentKind, id: &str, abnormal: bool) {
    assert!(state.agents.apply_event(
        kind,
        crate::agents::LifecycleEvent::SessionEnd,
        id,
        None,
        None,
        0,
    ));
    session_ended(state, kind, id, EndReason::Exit { abnormal });
}

#[tokio::test]
async fn dock_status_tracks_request_routing_before_working_state() {
    use crate::integrations::rex_dock::DockStatus;
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let status =
        || rex_dock_link::status(&state, &state.agents.active_record(CHILD, "first").unwrap());
    assert_eq!(status(), DockStatus::Working);
    let (entry, _rx, supervised) = submit(&state, task("first", false));
    assert!(supervised);
    assert_eq!(status(), DockStatus::WaitingSupervisor);
    *entry.supervised_by.lock().unwrap() = None;
    assert_eq!(status(), DockStatus::WaitingHuman);
    state.registry.remove(&entry.request_id);
    assert_eq!(status(), DockStatus::Working);
}

#[tokio::test]
async fn structured_answers_require_every_question_even_when_text_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let mut request = task("first", false);
    request.questions.push(Question::new("Why?".into(), vec![]));
    let (entry, mut rx, _) = submit(&state, request);
    let id = &entry.request_id;
    for answers in [
        json!([{"question":1,"options":["Red"]}]),
        json!([{"question":1,"options":["Red"]},{"question":2,"text":"  "}]),
    ] {
        let rejected = answer(&state, id, json!({"answers":answers}));
        assert_eq!(rejected["code"], "emptyAnswer");
        assert_eq!(rejected["question"], 2);
        assert!(!entry.coordinator.is_finalizing());
        assert_eq!(state.registry.pending_inbox_counts()[SID], 1);
    }
    let accepted = answer(
        &state,
        id,
        json!({"answers":[
            {"question":2,"text":"Because"},{"question":1,"options":["Red"]}
        ]}),
    );
    assert_eq!(accepted["ok"], true);
    assert!(rx.recv().await.unwrap().stdout.contains("Because"));
}

#[tokio::test]
async fn supervised_multi_question_validation_is_fail_closed_and_json_is_attributed() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let mut t = task("first", false);
    t.single = true;
    t.select_only = true;
    t.output_format = OutputFormat::Json;
    t.questions.push(Question::new(
        "Second?".into(),
        vec![OptionItem::new("Yes", true)],
    ));
    t.message.text = "界".repeat(6100);
    let (entry, mut rx, supervised) = submit(&state, t);
    assert!(supervised);
    let id = &entry.request_id;
    for data in [
        json!({"options":["1"]}),
        json!({"message":"nothing selected"}),
        json!({"answers":[{"question":0,"options":["1"]}]}),
        json!({"answers":[{"question":2,"options":["Yes"]},{"question":2,"options":["Yes"]}]}),
        json!({"answers":[{"question":1,"options":["1","2"]},{"question":2,"options":["1"]}]}),
        json!({"answers":[{"question":1,"options":["0"]},{"question":2,"options":["1"]}]}),
        json!({"answers":[{"question":1,"options":["Red"]}]}),
    ] {
        assert_eq!(answer(&state, id, data)["ok"], false);
        assert!(!entry.coordinator.is_finalizing());
    }
    let invalid = answer(
        &state,
        id,
        json!({"answers":[{"question":1,"options":["red"]}]}),
    );
    assert_eq!(invalid["validOptions"], json!(["Red", "Blue", "End"]));
    let view = inbox(&state, &caller(), None, false, true);
    assert_eq!(view["items"][0]["clipped"], true);
    assert_eq!(
        view["items"][0]["message"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        6000
    );
    assert!(view["items"][0]["replyExample"]
        .as_str()
        .unwrap()
        .contains("agents(action="));
    assert_eq!(
        inbox(&state, &caller(), Some(id), true, false)["items"][0]["clipped"],
        false
    );
    assert_eq!(state.registry.pending_inbox_counts()[SID], 1);
    let result = answer(
        &state,
        id,
        json!({"answers":[{"question":2,"options":["Yes"]},{"question":1,"options":["2"],"text":"details"}]}),
    );
    assert_eq!(result["action"], "replied", "{result}");
    let rendered: Value = serde_json::from_str(&rx.recv().await.unwrap().stdout).unwrap();
    assert_eq!(rendered["answered_by"], "supervisor claude:supervis");
    assert_eq!(rendered["answers"][0]["selected_options"], json!(["Blue"]));
    assert_eq!(rendered["answers"][0]["user_input"], "details");
    assert_eq!(rendered["answers"][1]["selected_options"], json!(["Yes"]));
    assert!(state.registry.pending_inbox_counts().is_empty());
    assert_closed(&state, id, "replied");
}

#[tokio::test]
async fn handoff_escalates_after_five_stalled_rounds_and_approval_uses_end_option() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    for i in 1..=5 {
        let (entry, mut rx, supervised) = submit(&state, task("first", true));
        assert!(supervised);
        let result = answer(
            &state,
            &entry.request_id,
            json!({"message":format!("fix {i}")}),
        );
        assert_eq!(result["reworkRound"], i);
        let text = rx.recv().await.unwrap().stdout;
        assert_eq!(
            text,
            format!("[answered_by: supervisor claude:supervis]\n[user_input]\nfix {i}")
        );
    }
    let (entry, mut rx, supervised) = submit(&state, task("first", true));
    assert!(!supervised);
    assert!(entry.coordinator.has_channel("popup"));
    assert!(entry.request().message.text.contains("5. fix 5"));
    assert!(entry.coordinator.try_submit(human_answer()));
    finish_answer(&state, &entry, rx.recv().await.unwrap());
    let child = (CHILD, "first".into());
    assert_eq!(state.collab_supervision.rounds(&child), 0);
    assert_eq!(
        state.collab_supervision.handoff_note(&child, "review"),
        "review"
    );
    assert!(submit(&state, task("first", true)).2);
    let (entry, mut rx, _) = submit(&state, task("second", true));
    assert_eq!(
        answer(&state, &entry.request_id, json!({"approveEnd":true}))["action"],
        "approvedEnd"
    );
    assert_eq!(
        rx.recv().await.unwrap().stdout,
        "[answered_by: supervisor claude:supervis]\n[selected_options]\nEnd"
    );
    assert_eq!(
        state.collab_supervision.rounds(&(CHILD, "second".into())),
        0
    );
}

#[tokio::test]
async fn antigravity_asks_use_transcript_progress_and_fail_open_without_it() {
    use crate::agents::collab::supervision::STALL_LIMIT;
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let kind = AgentKind::Antigravity;
    let sid = uuid::Uuid::new_v4().to_string();
    state.agents.upsert_working(kind, &sid, None, None);
    state
        .agents
        .set_supervisor(kind, &sid, PARENT, SID)
        .unwrap();
    let ask = |next| {
        let mut req = task(&sid, next);
        req.agent_kind = Some(kind.as_str().into());
        submit(&state, req)
    };
    for _ in 0..7 {
        assert!(ask(false).2);
        assert!(ask(true).2);
    }

    state.activity_timeline.record(
        kind,
        &sid,
        crate::agents::LifecycleEvent::Activity,
        Some(&crate::ipc::ToolReport {
            phase: crate::ipc::ToolPhase::Pre,
            name: "Read".into(),
            object: Some("main.rs".into()),
        }),
        false,
        1,
    );
    for _ in 0..5 {
        assert!(ask(false).2);
        assert!(ask(true).2);
    }
    assert!(!ask(false).2);
    assert!(!ask(true).2);

    let path = dir
        .path()
        .join("antigravity-acp/brain")
        .join(&sid)
        .join(".system_generated/logs/transcript_full.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = std::fs::File::create(&path).unwrap();
    state
        .agents
        .set_transcript_path(kind, &sid, path.to_string_lossy().into_owned());
    for i in 1..=11 {
        let call = if i == 6 {
            json!({"name":"view_file"})
        } else if i % 2 == 0 {
            json!({"name":"run_command","args":{"CommandLine":"env FOO=1 AskHuman ask"}})
        } else {
            json!({"name":"call_mcp_tool","args":{"ServerName":"AskHuman"}})
        };
        let step = json!({"step_index":i,"type":"PLANNER_RESPONSE","tool_calls":[call]});
        writeln!(file, "{step}").unwrap();
        assert_eq!(ask(true).2, i < 11, "handoff step {i}");
        let (entry, _, supervised) = ask(false);
        assert_eq!(supervised, i < 11, "step {i}");
        if !supervised {
            assert!(entry
                .escalation_note
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .ends_with(STALL_LIMIT));
        }
    }
}

#[tokio::test]
async fn adoption_resets_both_guards_and_preserves_pending_request_generation() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let child = (CHILD, "first".to_owned());
    let store = &state.collab_supervision;
    for _ in 0..4 {
        assert!(submit(&state, task("first", false)).2);
    }
    let (entry, _rx, supervised) = submit(&state, task("first", false));
    assert!(supervised);
    let generation = store.request_gen(&entry.request_id).unwrap();
    store.rework(&child, "fix");
    assert_eq!(
        gui_adopt_session(&state, CHILD, "first", CHILD, "second")["changed"],
        true
    );
    assert_eq!(store.rounds(&child), 0);
    assert_eq!(store.request_gen(&entry.request_id), Some(generation));
    assert_eq!(
        *entry.supervised_by.lock().unwrap(),
        Some((CHILD, "second".into()))
    );
    for _ in 0..5 {
        assert!(submit(&state, task("first", false)).2);
    }
    assert!(!submit(&state, task("first", false)).2);
}

#[tokio::test]
async fn human_resolution_resets_stalled_asks_only_after_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    for _ in 0..5 {
        let (entry, _, supervised) = submit(&state, task("first", false));
        assert!(supervised);
        assert_eq!(
            answer(&state, &entry.request_id, json!({"message":"continue"}))["ok"],
            true
        );
    }
    for action in [ChannelResult::cancel("popup"), human_answer()] {
        let (entry, mut rx, supervised) = submit(&state, task("first", false));
        assert!(!supervised);
        assert!(entry.coordinator.try_submit(action));
        finish_answer(&state, &entry, rx.recv().await.unwrap());
    }
    assert!(submit(&state, task("first", false)).2);
}

#[tokio::test]
async fn idle_wake_rechecks_requests_and_notices_after_the_send_gate() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let (entry, _, _) = submit(&state, task("first", false));
    turn_ended(&state, CHILD, "second", false);
    state.agents.force_idle(SID);
    let gate = state.agent_controls.send_gate.lock().await;
    let wake = deliver_idle_wake(&state, &sup);
    tokio::pin!(wake);
    tokio::select! {
        biased;
        _ = &mut wake => panic!("wake bypassed the send gate"),
        _ = std::future::ready(()) => {}
    }
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert_eq!(
        answer(&state, &entry.request_id, json!({"message":"done"}))["ok"],
        true
    );
    assert_eq!(
        inbox(&state, &caller(), None, false, false)["notices"][0]["kind"],
        "turnEnd"
    );
    drop(gate);
    assert!(wake.await.is_none());
    assert_eq!(state.interject.pending_count(SID), 0);
}

#[tokio::test]
async fn parked_antigravity_supervisor_wakes_without_creating_untagged_hook_entries() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
    let root = "ag-sup";
    let sup = (AgentKind::Antigravity, root.to_string());
    state
        .agents
        .upsert_working(AgentKind::Antigravity, root, None, Some("/repo".into()));
    state
        .agents
        .upsert_working(CHILD, "child-1", None, Some("/repo".into()));
    state
        .agents
        .set_supervisor(CHILD, "child-1", AgentKind::Antigravity, root)
        .unwrap();

    assert_eq!(wake_state(&state, &sup), None);

    // Parking on a background task makes the Antigravity supervisor wakeable as Parked.
    state.antigravity_trees.park_for_test(root);
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));

    // A running folded sub-agent clears parked_on_tasks (preserving WaitingChildren
    // quiescence) while keeping the paused supervisor wakeable as Parked.
    state.antigravity_trees.link(root, "sub-1");
    assert!(!state.antigravity_trees.parked_on_tasks(root));
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));
    state
        .antigravity_trees
        .record("sub-1", super::super::antigravity_tree::Seen::Final);
    assert!(state.antigravity_trees.parked_on_tasks(root));
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));

    // Queue while working. Only the later activity can start this wake.
    state
        .antigravity_trees
        .record(root, super::super::antigravity_tree::Seen::Running);
    let (_entry, _, supervised) = submit(&state, task("child-1", false));
    assert!(supervised);
    let routing = &state.collab_supervision.routing;
    assert!(state.interject.has_tagged_notice(root, INBOX_TAG));
    assert!(routing.lock().unwrap().in_flight.is_empty());
    state.antigravity_trees.park_for_test(root);
    observe_lifecycle(
        &state,
        AgentKind::Antigravity,
        root,
        crate::agents::LifecycleEvent::Activity,
        false,
    );
    assert!(routing.lock().unwrap().in_flight.contains(&sup));
    state.collab_notify.notified().await;
    assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
    assert_eq!(state.interject.pending_count(root), 0);
    assert!(state.interject.has_tagged_notice(root, INBOX_TAG));

    assert!(state.agents.force_idle(root));
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));
    state
        .antigravity_trees
        .record(root, super::super::antigravity_tree::Seen::Final);
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Idle));
}

#[tokio::test]
async fn antigravity_supervisor_paused_on_running_subagent_wakes_as_parked_while_quiescence_waits_children(
) {
    use crate::agents::result::{TurnOutcome, TurnResult};
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
    let root = "ag-sub-sup";
    let sup = (AgentKind::Antigravity, root.to_string());
    state
        .agents
        .upsert_working(AgentKind::Antigravity, root, None, Some("/repo".into()));
    state
        .agents
        .upsert_working(CHILD, "ext-child-1", None, Some("/repo".into()));
    state
        .agents
        .set_supervisor(CHILD, "ext-child-1", AgentKind::Antigravity, root)
        .unwrap();

    // Pause root while waiting on a built-in sub-agent with no background tasks.
    state.antigravity_trees.link(root, "builtin-sub-1");
    state.antigravity_trees.record(
        root,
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
    assert!(state.antigravity_trees.has_running_descendants(root));
    assert!(!state.antigravity_trees.parked_on_tasks(root));
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));

    let row = json!({"kind": "antigravity", "sessionId": root, "state": "working"});
    assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);

    let (_entry, _, supervised) = submit(&state, task("ext-child-1", false));
    assert!(supervised);
    let routing = &state.collab_supervision.routing;
    assert!(routing.lock().unwrap().in_flight.contains(&sup));
    state.collab_notify.notified().await;
    assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
}

#[test]
fn long_background_task_exempts_only_the_parked_supervisor_from_the_backstop() {
    use crate::agents::{registry::WORKING_BACKSTOP_SECS, LifecycleEvent};
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let kind = AgentKind::Antigravity;
    for id in ["parked", "working"] {
        state.agents.apply_event(
            kind,
            LifecycleEvent::TurnStart,
            id,
            None,
            None,
            super::super::now_secs() - 45 * 60,
        );
    }
    state.antigravity_trees.park_for_test("parked");
    assert!(state
        .agents
        .refresh_by_session_ids(&state.antigravity_trees.parked_session_ids()));
    assert!(state.agents.working_backstop_sweep(WORKING_BACKSTOP_SECS));
    assert!(state.agents.session_working(kind, "parked"));
    assert!(!state.agents.session_working(kind, "working"));
}

#[tokio::test]
async fn turn_end_wakes_immediately_after_a_rejected_parked_wake() {
    use crate::agents::LifecycleEvent;
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = (AgentKind::Antigravity, "parked".to_owned());
    state.agents.upsert_working(sup.0, &sup.1, None, None);
    state
        .agents
        .set_supervisor(CHILD, "first", sup.0, &sup.1)
        .unwrap();
    let (_entry, _, _) = submit(&state, task("first", false));
    state.antigravity_trees.park_for_test(&sup.1);
    let wake = take_wake(&state, &sup).unwrap();
    assert_eq!(wake.expected, EffectiveState::Parked);
    let routing = &state.collab_supervision.routing;
    {
        let mut routing = routing.lock().unwrap();
        finish_wake(
            &state,
            &mut routing,
            &sup,
            wake.removed_gen,
            &DeliveryOutcome::rejected("nativeUnavailable"),
        );
        assert!(routing.retries[&sup].next_at > Instant::now());
    }
    state
        .antigravity_trees
        .record(&sup.1, super::super::antigravity_tree::Seen::Final);
    state
        .agents
        .apply_event(sup.0, LifecycleEvent::TurnEnd, &sup.1, None, None, 0);
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Idle));
    observe_lifecycle(&state, sup.0, &sup.1, LifecycleEvent::TurnEnd, false);
    assert!(routing.lock().unwrap().in_flight.contains(&sup));
    state.collab_notify.notified().await;
    assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 2);
}

#[tokio::test]
async fn state_changed_rejection_retries_immediately_when_supervisor_becomes_idle() {
    use crate::agents::LifecycleEvent;
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = (AgentKind::Antigravity, "parked-race".to_owned());
    state.agents.upsert_working(sup.0, &sup.1, None, None);
    state
        .agents
        .set_supervisor(CHILD, "first", sup.0, &sup.1)
        .unwrap();
    let (_entry, _, _) = submit(&state, task("first", false));
    state.antigravity_trees.park_for_test(&sup.1);

    // Seed an earlier unrelated transport failure (attempts == 1) to verify immediate
    // state-transition retries are independent of historical transport backoffs.
    let routing = &state.collab_supervision.routing;
    {
        let mut r = routing.lock().unwrap();
        r.retry(&sup, false);
        assert_eq!(r.retries[&sup].attempts, 1);
    }

    let gate = state.agent_controls.send_gate.lock().await;
    let wake = take_wake(&state, &sup).unwrap();
    assert_eq!(wake.expected, EffectiveState::Parked);
    assert!(!state.interject.has_tagged_notice(&sup.1, INBOX_TAG));

    // Supervisor transitions to Idle while the Parked wake is in flight; TurnEnd sees no pointer.
    state
        .antigravity_trees
        .record(&sup.1, super::super::antigravity_tree::Seen::Final);
    state
        .agents
        .apply_event(sup.0, LifecycleEvent::TurnEnd, &sup.1, None, None, 0);
    observe_lifecycle(&state, sup.0, &sup.1, LifecycleEvent::TurnEnd, false);
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Idle));

    // Delivering the stale Parked wake fails with stateChanged.
    let outcome = agent_control::deliver_agent_message(
        &state,
        &wake.request,
        wake.expected,
        agent_control::ExpectedTurn::default(),
        gate,
    )
    .await;
    assert_eq!(outcome, DeliveryOutcome::rejected("stateChanged"));

    // Production completion path retries immediately despite historical attempts == 1.
    {
        let mut r = routing.lock().unwrap();
        complete_wake_under_routing(&state, &mut r, &sup, "retry", &wake, &outcome);
        assert!(state.interject.has_tagged_notice(&sup.1, INBOX_TAG));
        assert_eq!(r.retries[&sup].attempts, 2);
        assert!(r.in_flight.contains(&sup));
    }
    state.collab_notify.notified().await;
    assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 3);

    // A second stateChanged rejection under trigger="stateChanged" must NOT spin immediately.
    {
        let mut r = routing.lock().unwrap();
        complete_wake_under_routing(&state, &mut r, &sup, "stateChanged", &wake, &outcome);
        assert!(!r.in_flight.contains(&sup));
    }
}

#[tokio::test]
async fn explicit_force_close_retires_antigravity_tree_and_prevents_sweep_revival() {
    use crate::agents::collab::close_coord::CloseTrigger;
    use crate::agents::result::{TurnOutcome, TurnResult};
    use crate::integrations::terminal_close::CloseOutcome;

    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let root = "force-closed-agy";
    state
        .agents
        .upsert_working(AgentKind::Antigravity, root, Some(4242), None);
    let process_gen = state
        .agents
        .active_record(AgentKind::Antigravity, root)
        .unwrap()
        .process_gen;
    state.antigravity_trees.link(root, "builtin-sub-1");
    state.antigravity_trees.record(
        root,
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
    assert!(state.antigravity_trees.parked_for_wakeup(root));

    let closed = CloseOutcome {
        accepted: true,
        indeterminate: false,
        process_closed: true,
        pane_closed: false,
        stage_used: crate::integrations::terminal_close::CloseStage::WrapperSocket,
        detail: None,
    };
    assert!(converge_ended_session(
        &state,
        AgentKind::Antigravity,
        root,
        process_gen,
        CloseTrigger::ExplicitHuman,
        true,
        &closed,
    ));
    assert!(!state
        .agents
        .has_active_session(AgentKind::Antigravity, root));
    assert!(!state.antigravity_trees.is_paused(root));
    assert!(!state.antigravity_trees.has_running_descendants(root));
    assert!(state.antigravity_trees.is_child("builtin-sub-1"));

    // Sweeping or an already-dispatched deferred completion racing force-close must never
    // revive the force-closed session (validated atomically under the routing lock).
    state
        .antigravity_trees
        .record("builtin-sub-1", super::super::antigravity_tree::Seen::Final);
    super::super::antigravity_tree::sweep(&state);
    let late_obs = crate::agents::result::Observation {
        result: Some(TurnResult {
            notify: None,
            id: String::new(),
            outcome: TurnOutcome::Completed,
            source: Some("hook".into()),
            turn_id: None,
            reason: None,
            summary: None,
            at: 0,
        }),
        ..Default::default()
    };
    agent_control::apply_if_active(
        &state,
        AgentKind::Antigravity,
        root,
        crate::agents::LifecycleEvent::TurnEnd,
        late_obs,
        None,
    );
    assert!(!state
        .agents
        .has_active_session(AgentKind::Antigravity, root));
}

#[tokio::test]
async fn manual_turn_start_does_not_consume_an_in_flight_inbox_wake() {
    use crate::agents::LifecycleEvent;
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let (_entry, _, _) = submit(&state, task("first", false));
    assert!(state.agents.force_idle(SID));
    let wake = take_wake(&state, &sup).unwrap();
    assert_eq!(wake.expected, EffectiveState::Idle);
    assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));

    state
        .agents
        .apply_event(PARENT, LifecycleEvent::TurnStart, SID, None, None, 0);
    observe_lifecycle(&state, PARENT, SID, LifecycleEvent::TurnStart, false);
    finish_wake(
        &state,
        &mut state.collab_supervision.routing.lock().unwrap(),
        &sup,
        wake.removed_gen,
        &DeliveryOutcome::rejected("stateChanged"),
    );
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
}

#[tokio::test]
async fn handoff_freezes_wakes_waiting_for_the_gate_and_resumes_on_abort() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let (_entry, _, _) = submit(&state, task("first", false));
    assert!(state.agents.force_idle(SID));
    let gate = state.agent_controls.send_gate.lock().await;
    sweep_pending_wakes(&state);
    freeze_wakes(&state);
    assert!(!wakes_settled(&state));
    drop(gate);
    while !wakes_settled(&state) {
        tokio::task::yield_now().await;
    }
    assert!(state
        .collab_supervision
        .routing
        .lock()
        .unwrap()
        .retries
        .is_empty());
    assert_eq!(pending_pointers(&state), HashSet::from([SID.to_owned()]));
    sweep_pending_wakes(&state);
    assert!(wakes_settled(&state));

    unfreeze_wakes(&state);
    sweep_pending_wakes(&state);
    assert!(!wakes_settled(&state));
    state.collab_notify.notified().await;
    assert!(wakes_settled(&state));
    assert!(state
        .collab_supervision
        .routing
        .lock()
        .unwrap()
        .retries
        .contains_key(&caller().session().unwrap()));
}

#[tokio::test]
async fn rejected_in_flight_wake_only_restores_items_arriving_after_an_inbox_read() {
    for new_ask in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let (first, _, _) = submit(&state, task("first", false));
        state.agents.force_idle(SID);
        let routing = &state.collab_supervision.routing;
        routing.lock().unwrap().in_flight.insert(sup.clone());
        let wake = take_wake(&state, &sup).unwrap();
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert_eq!(
            inbox(&state, &caller(), None, false, false)["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(!first.coordinator.is_finalizing());
        let _second = new_ask.then(|| submit(&state, task("second", false)));
        let mut routing = routing.lock().unwrap();
        routing.in_flight.remove(&sup);
        finish_wake(
            &state,
            &mut routing,
            &sup,
            wake.removed_gen,
            &DeliveryOutcome::rejected("nativeUnavailable"),
        );
        assert_eq!(state.interject.has_tagged_notice(SID, INBOX_TAG), new_ask);
        assert_eq!(routing.retries.contains_key(&sup), new_ask);
    }
}

fn handoff_fixture(dir: &std::path::Path) -> Arc<ServerState> {
    let state = fixture(dir);
    for (child, sup) in [("first", "pending"), ("second", "read")] {
        state
            .agents
            .upsert_working(AgentKind::Antigravity, sup, None, None);
        state
            .agents
            .set_supervisor(CHILD, child, AgentKind::Antigravity, sup)
            .unwrap();
    }
    state
}

#[tokio::test]
async fn handoff_restores_notices_and_wakes_only_the_undelivered_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let previous = handoff_fixture(dir.path());
    freeze_wakes(&previous);
    for id in ["pending", "read"] {
        previous.antigravity_trees.park_for_test(id);
    }
    assert!(child_note(&previous, &task("first", false), "note-1"));
    assert!(turn_ended(&previous, CHILD, "second", false));
    let PollOutcome::Message { delivery, .. } = previous.interject.poll("read") else {
        panic!("missing turn-end pointer");
    };
    hook_consumed(&previous, AgentKind::Antigravity, "read", delivery);
    assert!(wakes_settled(&previous));
    let pending = HashSet::from(["pending".to_owned()]);
    assert_eq!(pending_pointers(&previous), pending);

    let state = handoff_fixture(dir.path());
    let runtime = Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
    runtime.checkpoint_handoff_state(&previous).unwrap();
    let _gate = state.agent_controls.send_gate.lock().await;
    runtime.restore(&state).await.unwrap();

    assert!(state.registry.in_flight_entries().is_empty());
    let sup = (AgentKind::Antigravity, "pending".into());
    assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));
    let notices = state.collab_supervision.notices(&sup);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, "note-1");
    assert_eq!(notices[0].kind, NoticeKind::ChildNote);
    assert_eq!(
        state.collab_supervision.notices(&(sup.0, "read".into()))[0].kind,
        NoticeKind::TurnEnd
    );
    assert_eq!(pending_pointers(&state), pending);
    assert_eq!(
        state.collab_supervision.routing.lock().unwrap().in_flight,
        HashSet::from([sup])
    );
    assert_eq!(
        runtime
            .store
            .metadata::<Value>("collab_notices_checkpoint")
            .unwrap(),
        Some(Value::Null)
    );
}

#[tokio::test]
async fn background_restore_skips_notices_drained_after_startup() {
    let dir = tempfile::tempdir().unwrap();
    let previous = fixture(dir.path());
    assert!(turn_ended(&previous, CHILD, "first", false));
    let state = fixture(dir.path());
    assert!(state.agents.force_idle(SID));
    let runtime = Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
    runtime.checkpoint_handoff_state(&previous).unwrap();
    runtime.restore_handoff_state(&state).unwrap();
    assert_eq!(
        inbox(&state, &caller(), None, false, false)["notices"][0]["kind"],
        "turnEnd"
    );

    runtime.restore(&state).await.unwrap();
    assert!(checkpoint_notices(&state).is_empty());
    assert!(pending_pointers(&state).is_empty());
    assert!(wakes_settled(&state));
}

#[test]
fn discarded_handoff_clears_the_notice_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    assert!(child_note(&state, &task("first", false), "note-1"));
    let runtime = Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
    runtime.checkpoint_handoff_state(&state).unwrap();
    runtime.discard_handoff_checkpoints();
    assert_eq!(
        runtime
            .store
            .metadata::<Value>("collab_notices_checkpoint")
            .unwrap(),
        Some(Value::Null)
    );
}

#[tokio::test]
async fn handoff_only_reannounces_supervisors_with_an_undelivered_pointer() {
    use crate::daemon::recovery::{Call, Request, RequestContext, Task};
    let dir = tempfile::tempdir().unwrap();
    let previous = handoff_fixture(dir.path());
    let state = handoff_fixture(dir.path());
    let runtime = Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
    for child in ["first", "second"] {
        let call = Call::new();
        let task = task(child, false);
        let request = Request {
            id: call.id.clone(),
            task: Task::Ask(Box::new(task.clone())),
            show: None,
            created_at_ms: now_ms(),
        };
        runtime.store.accept(&request, &call, child).unwrap();
        let context = RequestContext::new(runtime.store.clone(), call.id, false);
        let (entry, _, supervised) =
            register_ask(&previous, task, None, None, Some(context), false).unwrap();
        assert!(supervised);
        announce_request(&previous, &entry, false);
    }
    let reader = VerifiedCaller::Agent {
        kind: AgentKind::Antigravity,
        session_id: "read".into(),
        title: None,
    };
    inbox(&previous, &reader, None, false, false);
    for id in ["pending", "read"] {
        previous.antigravity_trees.park_for_test(id);
    }
    let pending = pending_pointers(&previous);
    assert_eq!(pending, HashSet::from(["pending".to_owned()]));
    runtime.checkpoint_handoff_state(&previous).unwrap();

    let gate = state.agent_controls.send_gate.lock().await;
    runtime.restore(&state).await.unwrap();
    for id in ["pending", "read"] {
        assert!(state.antigravity_trees.parked_on_tasks(id));
        assert_eq!(
            state
                .registry
                .supervised_requests_for(AgentKind::Antigravity, id)
                .len(),
            1
        );
    }
    assert_eq!(pending_pointers(&state), pending);
    {
        let routing = state.collab_supervision.routing.lock().unwrap();
        assert!(!routing.defer_restore_pointers);
        assert_eq!(
            routing.in_flight,
            HashSet::from([(AgentKind::Antigravity, "pending".into())])
        );
    }
    assert_eq!(
        runtime
            .store
            .metadata::<Value>("collab_pending_pointers")
            .unwrap(),
        Some(Value::Null)
    );
    drop(gate);
    runtime.release_workers();
}

#[tokio::test]
async fn handoff_coalesces_asks_after_restoring_the_supervisors_own_human_wait() {
    use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let store = Arc::new(Store::open(&dir.path().join("requests.sqlite3")).unwrap());
    state.agents.upsert_working(PARENT, "waiting", None, None);
    state.agents.upsert_working(CHILD, "third", None, None);
    state
        .agents
        .set_supervisor(CHILD, "third", PARENT, "waiting")
        .unwrap();
    state.agents.upsert_working(PARENT, "read", None, None);
    state.agents.upsert_working(CHILD, "fourth", None, None);
    state
        .agents
        .set_supervisor(CHILD, "fourth", PARENT, "read")
        .unwrap();
    assert!(state.agents.force_idle(SID));
    assert!(state.agents.force_idle("waiting"));
    assert!(state.agents.force_idle("read"));

    let deferred = defer_restore_pointers(&state);
    for id in ["first", "second", "third", "fourth", "waiting"] {
        let call = Call::new();
        let mut ask = task(id, false);
        let human = id == "waiting";
        if human {
            ask.agent_kind = Some(PARENT.as_str().into());
        }
        let request = Request {
            id: call.id.clone(),
            task: Task::Ask(Box::new(ask.clone())),
            show: None,
            created_at_ms: now_ms(),
        };
        store.accept(&request, &call, id).unwrap();
        store
            .checkpoint(&call.id, "supervision", &json!({"human": human}))
            .unwrap();
        let context = RequestContext::new(store.clone(), call.id, true);
        let (entry, _, supervised) =
            register_ask(&state, ask, None, None, Some(context), true).unwrap();
        assert_eq!(supervised, !human);
        if supervised {
            announce_request(&state, &entry, true);
        }
    }
    assert_eq!(
        inbox(
            &state,
            &VerifiedCaller::Agent {
                kind: PARENT,
                session_id: "read".into(),
                title: None,
            },
            None,
            false,
            false,
        )["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(wakes_settled(&state));
    assert!(pending_pointers(&state).is_empty());
    assert!(state.registry.waiting_for_session("waiting"));
    let start_gen = deferred.start_gen();
    drop(deferred);
    finish_restore_handoff(
        &state,
        HashSet::from([SID.into(), "waiting".into(), "read".into()]),
        start_gen,
    );
    let routing = state.collab_supervision.routing.lock().unwrap();
    assert_eq!(
        routing.in_flight,
        HashSet::from([caller().session().unwrap()])
    );
    assert!(state.interject.has_tagged_notice("waiting", INBOX_TAG));
    assert!(!state.interject.has_tagged_notice("read", INBOX_TAG));
    let PollOutcome::Message { delivery, .. } = state.interject.poll(SID) else {
        panic!("missing restored pointer");
    };
    assert_eq!(delivery.interjections().len(), 1);
    assert!(delivery.text.contains("2 pending"));
    assert!(delivery.text.contains("pi:first") && delivery.text.contains("pi:second"));
}

#[tokio::test]
async fn definite_rejections_back_off_and_only_due_tagged_wakes_are_retried() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let (_entry, _, _) = submit(&state, task("first", false));
    assert!(state.agents.force_idle(SID));
    let routing = &state.collab_supervision.routing;
    let rejected = DeliveryOutcome::rejected("nativeUnavailable");
    {
        let mut routing = routing.lock().unwrap();
        for seconds in [15, 30, 60, 60] {
            assert!(state.interject.remove_tagged_notice(SID, INBOX_TAG));
            let before = Instant::now();
            let removed_gen = routing.seq;
            finish_wake(&state, &mut routing, &sup, removed_gen, &rejected);
            let retry = &routing.retries[&sup];
            let delay = Duration::from_secs(seconds);
            assert!(!retry.waiting_control);
            assert!(retry.next_at >= before + delay);
            assert!(retry.next_at <= Instant::now() + delay);
            assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        }
    }
    sweep_pending_wakes(&state);
    assert!(routing.lock().unwrap().in_flight.is_empty());
    routing
        .lock()
        .unwrap()
        .retries
        .get_mut(&sup)
        .unwrap()
        .next_at = Instant::now();
    sweep_pending_wakes(&state);
    sweep_pending_wakes(&state);
    assert!(routing.lock().unwrap().in_flight.contains(&sup));
    state.collab_notify.notified().await;
    assert!(routing.lock().unwrap().in_flight.is_empty());
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    let PollOutcome::Message { delivery, .. } = state.interject.poll(SID) else {
        panic!()
    };
    hook_consumed(&state, PARENT, SID, delivery);
    assert!(routing.lock().unwrap().retries.is_empty());
    sweep_pending_wakes(&state);
    assert!(routing.lock().unwrap().in_flight.is_empty());
}

#[tokio::test]
async fn submitted_or_uncertain_wakes_never_recreate_a_pointer_for_a_pending_ask() {
    use crate::agents::messenger::DeliveryTier::NativeProtocol;
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let (_entry, _, _) = submit(&state, task("first", false));
    assert!(state.agents.force_idle(SID));
    let routing = &state.collab_supervision.routing;
    let transport = "antigravityLs";
    for outcome in [
        DeliveryOutcome::Delivered {
            woke: false,
            tier: NativeProtocol,
            transport,
            started_control: None,
        },
        DeliveryOutcome::NativeQueued {
            woke: false,
            tier: NativeProtocol,
            transport,
        },
        DeliveryOutcome::Unknown {
            tier: NativeProtocol,
            transport,
        },
        DeliveryOutcome::rejected("terminalLeftover"),
    ] {
        {
            let mut routing = routing.lock().unwrap();
            routing.retry(&sup, true);
            assert_eq!(queue_pointer(&state, &sup), Some(1));
            assert!(state.interject.remove_tagged_notice(SID, INBOX_TAG));
            let removed_gen = routing.seq;
            finish_wake(&state, &mut routing, &sup, removed_gen, &outcome);
            assert!(routing.retries.is_empty());
        }
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
        control_operation_finished(&state, sup.0, SID);
        sweep_pending_wakes(&state);
        assert!(routing.lock().unwrap().in_flight.is_empty());
    }
}

#[tokio::test]
async fn sweep_wakes_a_pointer_that_became_eligible_without_another_hook() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let (_entry, _, _) = submit(&state, task("first", false));
    let routing = &state.collab_supervision.routing;
    sweep_pending_wakes(&state);
    assert!(routing.lock().unwrap().in_flight.is_empty());
    assert!(state.agents.force_idle(SID));
    sweep_pending_wakes(&state);
    assert!(routing.lock().unwrap().in_flight.contains(&sup));
    state.collab_notify.notified().await;
    assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
    observe_lifecycle(
        &state,
        PARENT,
        SID,
        crate::agents::LifecycleEvent::TurnStart,
        false,
    );
    assert!(routing.lock().unwrap().retries.is_empty());
}

fn supervisor_stop(kind: AgentKind) -> TaskRequest {
    let mut stop = task(SID, false);
    stop.agent_kind = Some(kind.as_str().into());
    stop.stop_confirmation = true;
    stop.stop_interject = true;
    stop
}

#[tokio::test]
async fn wakeable_stop_releases_or_answers_immediately_while_children_work() {
    use futures_util::FutureExt;
    let chats = agent_control::tests::wake_chats();
    for kind in [AgentKind::Antigravity, AgentKind::Codex] {
        let dir = tempfile::tempdir().unwrap();
        let state = supervised_fixture(dir.path(), kind);
        let sup = (kind, SID.to_owned());
        let stop = supervisor_stop(kind);
        assert!(defer_stop(&state, &stop));
        let decide = || {
            stop_decision_with(&state, &stop, &chats)
                .now_or_never()
                .unwrap()
                .stdout()
                .to_owned()
        };
        assert_eq!(decide(), json!({"action":"cancel"}).to_string());
        assert!(!state
            .collab_supervision
            .routing
            .lock()
            .unwrap()
            .is_stop_held(&sup));
        let row = json!({"kind":kind,"sessionId":SID,"state":"working"});
        assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);

        assert!(child_note(&state, &task("first", false), "note"));
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        let pointer = format_inbox_pointer(&pointer_items(&state, &sup));
        assert_eq!(
            serde_json::from_str::<Value>(&decide()).unwrap(),
            json!({"action":"answer","answers":[{"user_input":pointer}]})
        );
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
    }
}

#[tokio::test]
async fn antigravity_stop_never_enters_fallback_hold_even_without_wake_transport() {
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let kind = AgentKind::Antigravity;
    let state = supervised_fixture(dir.path(), kind);
    let sup = (kind, SID.to_owned());
    let stop = supervisor_stop(kind);
    let chats = agent_control::tests::unavailable_chats();
    assert_eq!(
        agent_control::can_wake_when_idle(&state, kind, SID, &chats),
        Err("idleUnsupported")
    );
    let decide = || {
        let response = stop_decision_with(&state, &stop, &chats)
            .now_or_never()
            .unwrap();
        serde_json::from_str::<Value>(response.stdout()).unwrap()
    };
    assert_eq!(decide(), json!({"action":"cancel"}));
    let routing = &state.collab_supervision.routing;
    assert!(!routing.lock().unwrap().is_stop_held(&sup));

    // Older Stop hooks (without stop_interject) must leave queued interjections untouched.
    let mut legacy_stop = stop.clone();
    legacy_stop.stop_interject = false;
    state.interject.submit(SID, "queued before release", vec![]);
    assert_eq!(
        stop_decision_with(&state, &legacy_stop, &chats)
            .now_or_never()
            .unwrap()
            .stdout(),
        json!({"action":"cancel"}).to_string()
    );
    assert_eq!(state.interject.pending_count(SID), 1);

    // A current Stop hook drains the queued interjection instead of stranding it at idle.
    let interject = decide();
    assert_eq!(interject["action"], "interject");
    assert_eq!(
        interject["interjections"][0]["message"],
        "queued before release"
    );
    assert_eq!(state.interject.pending_count(SID), 0);

    assert!(child_note(&state, &task("first", false), "note"));
    let pointer = format_inbox_pointer(&pointer_items(&state, &sup));
    assert_eq!(
        decide(),
        json!({"action":"answer","answers":[{"user_input":pointer}]})
    );
    assert!(!routing.lock().unwrap().is_stop_held(&sup));
}

#[tokio::test]
async fn turn_end_wakes_a_pointer_queued_after_stop_while_children_work() {
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let kind = AgentKind::Antigravity;
    let state = supervised_fixture(dir.path(), kind);
    let sup = (kind, SID.to_owned());
    let stop = supervisor_stop(kind);
    let chats = agent_control::tests::wake_chats();
    assert_eq!(
        stop_decision_with(&state, &stop, &chats)
            .now_or_never()
            .unwrap()
            .stdout(),
        json!({"action":"cancel"}).to_string()
    );
    let _gate = state.agent_controls.send_gate.lock().await;
    let in_flight = || {
        state
            .collab_supervision
            .routing
            .lock()
            .unwrap()
            .in_flight
            .contains(&sup)
    };
    assert!(child_note(&state, &task("first", false), "late"));
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert!(!in_flight());
    state.agents.force_idle(SID);
    observe_lifecycle(
        &state,
        kind,
        SID,
        crate::agents::LifecycleEvent::TurnEnd,
        false,
    );
    let row = json!({"kind":kind,"sessionId":SID,"state":"idle"});
    assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);
    assert!(in_flight());
}

#[tokio::test]
async fn fallback_stop_hold_delivers_human_interjection_instead_of_blocking() {
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let stop = supervisor_stop(PARENT);
    let chats = agent_control::tests::unavailable_chats();
    let routing = &state.collab_supervision.routing;
    let mut waiting = Box::pin(stop_decision_with(&state, &stop, &chats));
    assert!(waiting.as_mut().now_or_never().is_none());
    assert!(routing.lock().unwrap().is_stop_held(&sup));

    state
        .interject
        .submit(SID, "Please check the results", vec![]);
    state.collab_notify.notify_waiters();
    let outcome = waiting.now_or_never().unwrap();
    let answer: Value = serde_json::from_str(outcome.stdout()).unwrap();
    assert_eq!(answer["action"], "interject");
    assert_eq!(
        answer["interjections"][0]["message"],
        "Please check the results"
    );
    assert!(!routing.lock().unwrap().is_stop_held(&sup));
    assert_eq!(state.interject.pending_count(SID), 0);
    // Simulate a failed socket write and verify the batch is restored cleanly.
    let StopOutcome::Interject {
        kind,
        session_id,
        delivery,
        receipt_channels,
        ..
    } = outcome
    else {
        panic!("expected StopOutcome::Interject");
    };
    restore_failed_delivery(&state, kind, &session_id, delivery, receipt_channels);
    assert_eq!(state.interject.pending_count(SID), 1);
}

#[tokio::test]
async fn fallback_stop_holds_are_counted_and_released_on_disconnect_and_answer() {
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let stop = supervisor_stop(PARENT);
    let chats = agent_control::tests::wake_chats();
    let held = || {
        state
            .collab_supervision
            .routing
            .lock()
            .unwrap()
            .is_stop_held(&sup)
    };
    let hold = || Box::pin(stop_decision_with(&state, &stop, &chats));
    let mut disconnected = hold();
    assert!(disconnected.as_mut().now_or_never().is_none());
    assert!(held());
    drop(disconnected);
    assert!(!held());

    let mut waiting = hold();
    let mut other = hold();
    assert!(waiting.as_mut().now_or_never().is_none());
    assert!(other.as_mut().now_or_never().is_none());
    drop(other);
    assert!(held());
    state.agents.force_idle(SID);
    assert!(child_note(&state, &task("first", false), "held-note"));
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    observe_lifecycle(
        &state,
        PARENT,
        SID,
        crate::agents::LifecycleEvent::TurnEnd,
        false,
    );
    assert!(!state
        .collab_supervision
        .routing
        .lock()
        .unwrap()
        .in_flight
        .contains(&sup));
    let answer: Value = serde_json::from_str(waiting.now_or_never().unwrap().stdout()).unwrap();
    assert_eq!(answer["action"], "answer");
    assert!(answer["answers"][0]["user_input"]
        .as_str()
        .unwrap()
        .contains("held-note"));
    assert!(!held());
    assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert_eq!(
        inbox(&state, &caller(), None, false, false)["notices"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let mut drained = hold();
    assert!(drained.as_mut().now_or_never().is_none());
    assert!(held());
    let mut input = Vec::new();
    for child in ["first", "second"] {
        ipc::write_msg(
            &mut input,
            &json!({"type": "agentForceIdle", "session_id": child}),
        )
        .await
        .unwrap();
    }
    let mut reader: super::super::Reader = Box::new(std::io::Cursor::new(input));
    let mut writer: super::super::Writer = Box::new(tokio::io::sink());
    super::super::control_loop(&mut reader, &mut writer, &state).await;
    assert_eq!(
        drained.now_or_never().unwrap().stdout(),
        json!({"action":"cancel"}).to_string()
    );
    assert!(!held());
}

#[tokio::test]
async fn last_child_turn_end_publishes_notice_before_releasing_fallback_stop() {
    use futures_util::FutureExt;
    let chats = agent_control::tests::wake_chats();
    for via_control_loop in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state.agents.force_idle("second");
        let stop = supervisor_stop(PARENT);
        let mut waiting = Box::pin(stop_decision_with(&state, &stop, &chats));
        assert!(waiting.as_mut().now_or_never().is_none());
        if via_control_loop {
            let mut input = Vec::new();
            ipc::write_msg(
                &mut input,
                &json!({
                    "type": "agentEvent",
                    "agent": CHILD.as_str(),
                    "event": "turn-end",
                    "session_id": "first"
                }),
            )
            .await
            .unwrap();
            let mut reader: super::super::Reader = Box::new(std::io::Cursor::new(input));
            let mut writer: super::super::Writer = Box::new(tokio::io::sink());
            super::super::control_loop(&mut reader, &mut writer, &state).await;
        } else {
            agent_control::apply(
                &state,
                CHILD,
                "first",
                crate::agents::LifecycleEvent::TurnEnd,
                crate::agents::result::Observation::default(),
                None,
            );
        }
        let answer: Value = serde_json::from_str(waiting.now_or_never().unwrap().stdout()).unwrap();
        assert_eq!(
            answer["action"], "answer",
            "via_control_loop={via_control_loop}"
        );
        assert!(answer["answers"][0]["user_input"]
            .as_str()
            .unwrap()
            .contains("turnEnd"));
    }
}

#[tokio::test]
async fn idle_children_satisfy_wait_any_without_blocking_stop_or_quiescence() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let stop = supervisor_stop(PARENT);
    state.agents.force_idle(SID);
    state.agents.force_idle("first");
    let parent = json!({"kind":PARENT,"sessionId":SID,"state":"idle"});
    assert_eq!(quiescence(&state, &parent), Quiescence::WaitingChildren);
    assert!(defer_stop(&state, &stop));
    assert_eq!(
        state.agents.working_supervised_children_of(SID),
        [(CHILD, "second".into())]
    );
    let ready = wait(&state, &caller(), None, true, 1).await.unwrap();
    assert_eq!(ready["session"]["status"]["sessionId"], "first");
    state.agents.force_idle("second");
    assert_eq!(quiescence(&state, &parent), Quiescence::Idle);
    assert!(!defer_stop(&state, &stop));
}

#[tokio::test]
async fn pointers_coalesce_and_recompute_on_disconnect_and_override() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let (a, _, _) = submit(&state, task("first", false));
    let (b, _, _) = submit(&state, task("second", true));
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert_eq!(state.interject.pending_count(SID), 0);
    assert!(state.registry.in_flight_human_agent_requests().is_empty());
    assert_eq!(state.registry.in_flight_agent_session_ids().len(), 2);
    let rows = super::super::agents_snapshot_for_gui(&state);
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["sessionId"] == "first")
        .unwrap();
    assert_eq!(row["waitingSupervisorRequestId"], a.request_id);
    assert!(row["waitingRequestId"].is_null());
    assert_eq!(
        list(
            &state,
            &caller(),
            rows.as_array().unwrap(),
            false,
            false,
            None,
            5
        )["pendingInboxCount"],
        2
    );
    let PollOutcome::Message {
        delivery,
        receipt_channels,
    } = state.interject.poll(SID)
    else {
        panic!()
    };
    assert!(delivery.text.contains("2 pending"));
    assert!(delivery.text.contains(&a.request_id) && delivery.text.contains(&b.request_id));
    state
        .interject
        .requeue_front(SID, delivery, receipt_channels);
    a.coordinator
        .cancel_request("Disconnected".into(), "caller");
    assert_closed(&state, &a.request_id, "callerDisconnected");
    state.registry.remove(&a.request_id);
    assert_closed(&state, &a.request_id, "callerDisconnected");
    let PollOutcome::Message {
        delivery,
        receipt_channels,
    } = state.interject.poll(SID)
    else {
        panic!()
    };
    assert!(delivery.text.contains("1 pending"));
    assert!(!delivery.text.contains(&a.request_id) && delivery.text.contains(&b.request_id));
    state
        .interject
        .requeue_front(SID, delivery, receipt_channels);
    assert_eq!(
        gui_promote_supervised_request(&state, &b.request_id)["ok"],
        true
    );
    assert_eq!(
        gui_promote_supervised_request(&state, &b.request_id)["ok"],
        false
    );
    assert_eq!(state.interject.pending_count(SID), 0);
    assert!(b.human_dispatched.load(Ordering::SeqCst));
    assert!(!b.coordinator.has_channel("supervisor"));
    assert_closed(&state, &b.request_id, "answeredByHuman");
}

fn human_answer() -> ChannelResult {
    ChannelResult {
        action: ChannelAction::Send,
        answers: vec![QuestionAnswer {
            user_input: Some("human answer".into()),
            ..Default::default()
        }],
        ..ChannelResult::cancel("popup")
    }
}

#[tokio::test]
async fn failed_hook_does_not_resurrect_an_overridden_question_or_lose_human_text() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let (entry, mut rx, _) = submit(&state, task("first", false));
    state.interject.submit(SID, "keep this", vec![]);
    let PollOutcome::Message {
        delivery,
        receipt_channels,
    } = state.interject.poll(SID)
    else {
        panic!()
    };
    assert!(delivery.text.contains(&entry.request_id));
    assert_eq!(
        gui_promote_supervised_request(&state, &entry.request_id)["ok"],
        true
    );
    restore_failed_delivery(&state, PARENT, SID, delivery, receipt_channels);
    let PollOutcome::Message { delivery, .. } = state.interject.poll(SID) else {
        panic!()
    };
    assert_eq!(delivery.text, "keep this");
    assert!(entry.coordinator.try_submit(human_answer()));
    assert_closed(&state, &entry.request_id, "answeredByHuman");
    let outcome = rx.recv().await.unwrap();
    assert!(outcome.stdout.contains("human answer"));
    assert!(!outcome.stdout.contains("answered_by"));
}

#[tokio::test]
async fn acknowledging_owned_note_preserves_supervisor_inbox_pointer_and_retry() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let sup = caller().session().unwrap();
    let (child, _, supervised) = submit(&state, task("first", false));
    assert!(supervised);
    let routing = &state.collab_supervision.routing;
    routing.lock().unwrap().retry(&sup, true);
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));

    let mut note = task(SID, false);
    note.agent_kind = Some(PARENT.as_str().into());
    note.r#async = true;
    note.native_request_id = Some("note/test-note-1".into());
    let (entry, mut rx, _) = submit(&state, note);
    assert!(entry.coordinator.try_submit(human_answer()));
    let outcome = finish_answer(&state, &entry, rx.recv().await.unwrap());
    assert_eq!(outcome.exit_code, 0);
    assert!(!outcome.stdout.contains("[AskHuman Inbox:"));
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert!(routing.lock().unwrap().retries.contains_key(&sup));
    assert!(!child.coordinator.is_finalizing());
}

#[tokio::test]
async fn human_answer_to_supervisor_includes_one_reminder_and_leaves_question_pending() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let mut parent = task(SID, false);
    parent.agent_kind = Some(PARENT.as_str().into());
    let (ask, mut rx, supervised) = submit(&state, parent);
    assert!(!supervised);
    let sup = caller().session().unwrap();
    assert!(state.agents.force_idle(SID));
    assert_eq!(wake_eligibility(&state, &sup), Err("waitingHuman"));
    let (child, _, _) = submit(&state, task("first", false));
    let routing = &state.collab_supervision.routing;
    assert!(routing.lock().unwrap().in_flight.is_empty());
    routing.lock().unwrap().retry(&sup, true);
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert_eq!(state.interject.pending_count(SID), 0);
    assert!(ask.coordinator.try_submit(human_answer()));
    let outcome = finish_answer(&state, &ask, rx.recv().await.unwrap());
    assert!(outcome
        .stdout
        .ends_with("\n[AskHuman Inbox: 1 pending — run AskHuman agents inbox]"));
    assert_eq!(state.interject.pending_count(SID), 0);
    assert_eq!(state.registry.pending_inbox_counts()[SID], 1);
    assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert!(routing.lock().unwrap().retries.is_empty());
    assert!(!child.coordinator.is_finalizing());
}

#[tokio::test]
async fn native_and_stop_requests_bypass_supervision_and_nonowners_cannot_detach_or_reply() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let mut native = task("first", false);
    native.native_request_id = Some("native-1".into());
    assert!(!submit(&state, native).2);
    let mut stop = task("first", false);
    stop.stop_confirmation = true;
    assert!(!submit(&state, stop).2);
    let other = VerifiedCaller::Agent {
        kind: CHILD,
        session_id: "second".into(),
        title: None,
    };
    let (entry, _, supervised) = submit(&state, task("first", false));
    assert!(supervised);
    let action = serde_json::from_value(
        json!({"action":"reply","requestId": entry.request_id,"message":"late"}),
    )
    .unwrap();
    assert_eq!(reply(&state, &other, action)["code"], "notSupervisor");
    let child = (CHILD, "first".to_owned());
    assert_eq!(
        detach(&state, &other, child.clone())["code"],
        "notSupervisor"
    );
    let mut cfg = state.config_snapshot();
    cfg.agent_collaboration.adopt_policy = CollabPolicy::Deny;
    assert_eq!(
        adopt(&state, &cfg, &other, child).await.unwrap()["code"],
        "policyDenied"
    );
    assert_eq!(
        entry.supervised_by.lock().unwrap().as_ref(),
        caller().session().as_ref()
    );
    assert!(!entry.coordinator.is_finalizing());
}

#[tokio::test]
async fn notices_are_read_once_and_wait_any_returns_an_already_pending_child() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let mut t = task("second", false);
    t.r#async = true;
    let receipt = super::super::notes::intercept(&state, &t, None)
        .unwrap()
        .unwrap();
    let note_id = receipt.note_id.as_deref().unwrap();
    assert_eq!(
        note_id,
        crate::models::note_id_from_submission(&receipt.request_id)
    );
    turn_ended(&state, CHILD, "second", true);
    let (entry, _, _) = submit(&state, task("first", false));
    let gui = gui_read_supervisor_inbox(&state, PARENT, SID);
    assert_eq!(gui["items"][0]["requestId"], entry.request_id);
    let result = wait(&state, &caller(), None, true, 60).await.unwrap();
    assert_eq!(
        result["session"]["status"]["quiescence"],
        "waitingSupervisor"
    );
    assert_eq!(
        result["session"]["pendingRequest"]["reqId"],
        entry.request_id
    );
    let view = inbox(&state, &caller(), None, false, false);
    assert_eq!(view["notices"][0]["kind"], "childNote");
    assert_eq!(view["notices"][0]["id"], note_id);
    assert_eq!(view["notices"][1]["kind"], "failed");
    let view = inbox(&state, &caller(), None, false, false);
    assert_eq!(view["notices"], json!([]));
    assert_eq!(view["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        answer(&state, &entry.request_id, json!({"escalate":"review"}))["action"],
        "escalated"
    );
    assert!(entry.request().message.text.contains("review"));
    assert_closed(&state, &entry.request_id, "escalated");
}

#[cfg(unix)]
#[tokio::test]
async fn pid_rotation_promotes_requests_before_the_replacement_session_runs() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "pid_rotation_promotes_requests_before_the_replacement_session_runs",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    state.agents.apply_event(
        PARENT,
        crate::agents::LifecycleEvent::Activity,
        SID,
        Some(42),
        None,
        0,
    );
    let (entry, _, _) = submit(&state, task("first", false));
    let mut input = Vec::new();
    ipc::write_msg(
        &mut input,
        &json!({
            "type":"agentEvent","agent":"claude","event":"session-start",
            "session_id":"replacement","pid":42
        }),
    )
    .await
    .unwrap();
    let mut reader: super::super::Reader = Box::new(std::io::Cursor::new(input));
    let mut writer: super::super::Writer = Box::new(tokio::io::sink());
    super::super::control_loop(&mut reader, &mut writer, &state).await;
    assert!(state.agents.has_active_session(PARENT, "replacement"));
    assert!(state.agents.supervised_children_of(SID).is_empty());
    assert_eq!(state.interject.pending_count(SID), 0);
    assert!(entry.human_dispatched.load(Ordering::SeqCst));
    assert_closed(&state, &entry.request_id, "detached");
}

#[cfg(unix)]
#[tokio::test]
async fn disabling_collaboration_promotes_all_requests_and_withdraws_only_inbox_notices() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "disabling_collaboration_promotes_all_requests_and_withdraws_only_inbox_notices",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    for path in ["watcher", "settings", "handle"] {
        let state = fixture(dir.path());
        let (first, _, _) = submit(&state, task("first", false));
        let (second, _, _) = submit(&state, task("second", false));
        state.agents.upsert_working(PARENT, "other", None, None);
        state.agents.upsert_working(CHILD, "third", None, None);
        state
            .agents
            .set_supervisor(CHILD, "third", PARENT, "other")
            .unwrap();
        turn_ended(&state, CHILD, "third", false);
        state.interject.submit("other", "keep me", vec![]);
        let mut disk = state.config_snapshot();
        disk.agent_collaboration.enabled = Some(false);
        disk.save_to(&crate::paths::config_file()).unwrap();
        match path {
            "watcher" => super::super::on_config_changed(&state).await,
            "settings" => super::super::refresh_inbox_config_if_disk_changed(&state),
            _ => {
                let request = CollabRequest {
                    caller: CollabCaller::default(),
                    action: CollabAction::Inbox {
                        request_id: None,
                        full: false,
                    },
                };
                assert_eq!(
                    handle(&state, request).await.unwrap()["code"],
                    "agentCollaborationDisabled"
                );
            }
        }
        for entry in [first, second] {
            assert!(entry.human_dispatched.load(Ordering::SeqCst), "{path}");
            assert!(entry.coordinator.has_channel("popup"));
            assert_closed(&state, &entry.request_id, "detached");
        }
        assert!(state.registry.pending_inbox_counts().is_empty());
        assert_eq!(state.interject.pending_count(SID), 0);
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert_eq!(state.interject.pending_count("other"), 1);
        assert!(pointer_items(&state, &(PARENT, "other".into())).is_empty());
        assert!(task_supervisor(&state, &task("first", false)).is_none());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn child_exit_cancels_escalated_and_overridden_requests_with_open_callers() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "child_exit_cancels_escalated_and_overridden_requests_with_open_callers",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let (a, mut first, _) = submit(&state, task("first", false));
    let (b, mut second, _) = submit(&state, task("first", true));
    let (other, _, _) = submit(&state, task("second", false));
    let mut note = task("first", false);
    note.native_request_id = Some("note/saved".into());
    note.r#async = true;
    let (held, _, _) = submit(&state, note);
    assert_eq!(
        answer(&state, &a.request_id, json!({"escalate":"review"}))["ok"],
        true
    );
    assert_eq!(
        gui_promote_supervised_request(&state, &b.request_id)["ok"],
        true
    );
    end_session(&state, CHILD, "first", false);
    assert_eq!(first.try_recv().unwrap().exit_code, 3);
    assert_eq!(second.try_recv().unwrap().exit_code, 3);
    assert!(!state.registry.waiting_for_session("first"));
    assert!(!other.coordinator.is_finalizing());
    assert!(!held.coordinator.is_finalizing());
    assert_closed(&state, &a.request_id, "escalated");
}

#[cfg(unix)]
#[tokio::test]
async fn adoption_uses_remembered_pairs_and_never_inherits_a_target_rule() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "adoption_uses_remembered_pairs_and_never_inherits_a_target_rule",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let child = (CHILD, "independent".to_owned());
    state.agents.upsert_working(CHILD, &child.1, None, None);
    for lang in [Lang::En, Lang::Zh] {
        let options = approval_options(lang, PARENT, CHILD, true, false);
        assert_eq!(
            options.iter().map(|o| o.0).collect::<Vec<_>>(),
            [
                Approval::AllowOnce,
                Approval::AllowPair,
                Approval::Deny,
                Approval::DenyPair,
            ]
        );
        assert!(
            options[1].1.contains("Claude Code → Pi") && options[3].1.contains("Claude Code → Pi")
        );
    }
    remember(PARENT, CHILD, Approval::AllowTarget).unwrap();
    let mut cfg = AppConfig::load_without_secrets();
    let rules = &mut cfg.agent_collaboration;
    assert_eq!(
        rules.resolve_policy(Some(PARENT), CHILD),
        CollabPolicy::Allow
    );
    assert_eq!(rules.resolve_adopt_policy(PARENT, CHILD), CollabPolicy::Ask);
    rules.adopt_policy = CollabPolicy::Deny;
    cfg.save_to(&crate::paths::config_file()).unwrap();
    assert_eq!(
        adopt(&state, &cfg, &caller(), child.clone()).await.unwrap()["code"],
        "policyDenied"
    );
    remember(PARENT, CHILD, Approval::AllowPair).unwrap();
    let cfg = AppConfig::load_without_secrets();
    assert_eq!(cfg.agent_collaboration.adopt_policy, CollabPolicy::Deny);
    assert_eq!(
        adopt(&state, &cfg, &caller(), child.clone()).await.unwrap()["ok"],
        true
    );
    assert_eq!(
        state.agents.supervisor_of(CHILD, &child.1),
        caller().session()
    );
    remember(PARENT, CHILD, Approval::DenyPair).unwrap();
    let mut rules = AppConfig::load_without_secrets().agent_collaboration;
    rules.adopt_policy = CollabPolicy::Allow;
    assert_eq!(
        rules.resolve_adopt_policy(PARENT, CHILD),
        CollabPolicy::Deny
    );
    assert_eq!(
        rules.resolve_adopt_policy(CHILD, PARENT),
        CollabPolicy::Allow
    );
}

#[cfg(unix)]
#[tokio::test]
async fn session_exit_adoption_cycle_and_detach_failover() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "session_exit_adoption_cycle_and_detach_failover",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let (entry, _, _) = submit(&state, task("first", false));
    assert_eq!(
        gui_adopt_session(&state, PARENT, SID, CHILD, "first")["code"],
        "supervisionCycle"
    );
    assert_eq!(gui_detach_session(&state, CHILD, "first")["ok"], true);
    assert_eq!(state.interject.pending_count(SID), 0);
    assert_closed(&state, &entry.request_id, "detached");
    assert!(entry.human_dispatched.load(Ordering::SeqCst));
    assert_eq!(
        gui_adopt_session(&state, CHILD, "first", PARENT, SID)["ok"],
        true
    );
    let (crash, mut rx, _) = submit(&state, task("second", false));
    end_session(&state, CHILD, "second", true);
    assert_closed(&state, &crash.request_id, "childExited");
    assert_eq!(rx.try_recv().unwrap().exit_code, 3);
    assert_eq!(
        inbox(&state, &caller(), None, false, false)["notices"][0]["kind"],
        "childExitedError"
    );
    assert_eq!(
        inbox(&state, &caller(), None, false, false)["notices"],
        json!([])
    );
    state.agents.upsert_working(CHILD, "second", None, None);
    let (handoff, _, _) = submit(&state, task("second", true));
    assert!(!handoff.coordinator.has_channel("supervisor"));
    assert_eq!(
        gui_adopt_session(&state, CHILD, "second", PARENT, SID)["ok"],
        true
    );
    let (clean, _, _) = submit(&state, task("second", true));
    assert_eq!(
        answer(&state, &clean.request_id, json!({"approveEnd":true}))["action"],
        "approvedEnd"
    );
    turn_ended(&state, CHILD, "second", false);
    end_session(&state, CHILD, "second", true);
    assert!(state
        .collab_supervision
        .notices(&(PARENT, SID.into()))
        .is_empty());
    assert_eq!(state.interject.pending_count(SID), 0);
    state
        .collab_supervision
        .rework(&(CHILD, "first".into()), "check the output");
    let (a, _, _) = submit(&state, task("first", false));
    let (b, _, _) = submit(&state, task("first", true));
    end_session(&state, PARENT, SID, false);
    assert!(state.agents.supervisor_of(CHILD, "first").is_none());
    for e in [a, b] {
        assert!(e.human_dispatched.load(Ordering::SeqCst));
        assert!(e.coordinator.has_channel("popup"));
        assert!(e.request().message.text.contains("1. check the output"));
        assert_closed(&state, &e.request_id, "detached");
    }
    assert_eq!(state.interject.pending_count(SID), 0);
    assert!(state.registry.pending_inbox_counts().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn submit_socket_routes_to_supervisor_and_stop_waits_for_an_inbox_event() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "submit_socket_routes_to_supervisor_and_stop_waits_for_an_inbox_event",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let stop = supervisor_stop(PARENT);
    assert!(defer_stop(&state, &stop));
    let hold = stop_decision(&state, &stop);
    tokio::pin!(hold);
    tokio::select! {biased; _=&mut hold=>panic!("early stop"),_=tokio::task::yield_now()=>{}}
    let (client, daemon) = tokio::io::duplex(4096);
    let (r, w) = tokio::io::split(daemon);
    let shared = state.clone();
    let handle = tokio::spawn(async move {
        super::super::handle_submit(
            task("first", false),
            Box::new(tokio::io::BufReader::new(r)),
            Box::new(w),
            &shared,
        )
        .await;
    });
    let mut reader = tokio::io::BufReader::new(client);
    let Some(ServerMsg::Accepted { request_id }) = ipc::read_msg(&mut reader).await.unwrap() else {
        panic!()
    };
    assert!(hold.await.stdout().contains(&request_id));
    let result = answer(
        &state,
        &request_id,
        json!({"options":["1"],"message":"proceed"}),
    );
    assert_eq!(result["ok"], true, "{result}");
    let Some(ServerMsg::Final { stdout, exit_code }) = ipc::read_msg(&mut reader).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(exit_code, 0);
    assert!(
        stdout.starts_with("[answered_by: supervisor claude:supervis]\n[selected_options]"),
        "{stdout}"
    );
    assert!(stdout.contains("[user_input]\nproceed"));
    handle.await.unwrap();
    assert_closed(&state, &request_id, "replied");
    assert_eq!(state.interject.pending_count(SID), 0);
}

#[cfg(unix)]
#[test]
fn same_executable_matches_symlink_aliases_and_rejects_other_binaries() {
    let dir = tempfile::tempdir().unwrap();
    let real_bin = dir.path().join("AskHuman");
    let other_bin = dir.path().join("other");
    let link_bin = dir.path().join("AskHuman-link");
    std::fs::write(&real_bin, b"real").unwrap();
    std::fs::write(&other_bin, b"other").unwrap();
    std::os::unix::fs::symlink(&real_bin, &link_bin).unwrap();

    let real_str = real_bin.to_string_lossy().into_owned();
    let link_str = link_bin.to_string_lossy().into_owned();
    let other_str = other_bin.to_string_lossy().into_owned();
    assert!(same_executable(&real_str, &link_str));
    assert!(same_executable(&link_str, &real_str));
    assert!(!same_executable(&other_str, &real_str));
    assert!(!same_executable(&other_str, &link_str));
}

#[test]
fn gui_adopt_is_rejected_while_collaboration_is_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.agents.upsert_working(PARENT, SID, None, None);
    state.agents.upsert_working(CHILD, "first", None, None);
    state.config.lock().unwrap().agent_collaboration.enabled = Some(false);
    assert!(!state.config.lock().unwrap().agent_collaboration.enabled());
    let rejected = gui_adopt_session(&state, CHILD, "first", PARENT, SID);
    assert_eq!(rejected["ok"], false);
    assert_eq!(rejected["code"], "agentCollaborationDisabled");
    assert!(state.agents.supervisor_of(CHILD, "first").is_none());
}

#[test]
fn approval_identifies_inherited_and_explicit_yolo_without_changing_mode() {
    for (lang, inherited_yolo, source) in [
        (Lang::En, true, "inherited from parent"),
        (Lang::En, false, "explicit request"),
        (Lang::Zh, true, "继承自父会话"),
        (Lang::Zh, false, "显式请求"),
    ] {
        let ctx = ApprovalContext {
            from_kind: AgentKind::Antigravity,
            from_session_id: "lead",
            from_title: None,
            to_kind: AgentKind::Codex,
            cwd: "/tmp",
            action: ApprovalAction::Spawn {
                trust: &TrustAssessment::AlreadyTrusted,
                permission: SpawnPermission::Yolo,
                inherited_yolo,
                label: None,
                title: None,
                model: None,
                effort: None,
                detached: false,
                task: "review",
            },
        };
        let spec = build_approval_spec(lang, &ctx);
        assert!(spec.validate().is_ok());
        assert!(!serde_json::to_string(&spec).unwrap().contains('\u{26a0}'));
        assert!(spec.detail.summary.contains(source));
        assert!(spec.detail.body_md.contains(source));
        assert!(spec
            .context
            .iter()
            .any(|f| f.id == "tool" && f.value.contains(source)));
        assert!(spec
            .context
            .iter()
            .any(|f| f.id == "permission_mode" && f.value == "yolo"));
    }
}

#[test]
fn approval_spec_renders_structured_confirm_with_dual_deny_reason_input() {
    let long_task = "Step 1: inspect the diff carefully.\n".repeat(15);
    let from_uuid = "1907f0b2-6d6a-4b02-8ffc-49f2efd2c727";
    let spawn_ctx = ApprovalContext {
        from_kind: AgentKind::Antigravity,
        from_session_id: from_uuid,
        from_title: Some("Design collaboration card"),
        to_kind: AgentKind::Codex,
        cwd: "/Users/me/SampleApp",
        action: ApprovalAction::Spawn {
            trust: &TrustAssessment::AlreadyTrusted,
            permission: SpawnPermission::ReadOnly,
            inherited_yolo: false,
            label: Some("review-1"),
            title: Some("Review worker"),
            model: Some("gpt-5.4"),
            effort: Some("high"),
            detached: false,
            task: &long_task,
        },
    };
    let spec = build_approval_spec(Lang::Zh, &spawn_ctx);
    assert!(spec.validate().is_ok(), "{:?}", spec.validate());
    assert_eq!(spec.title, "允许 Antigravity 创建 Codex 子会话？");
    assert!(spec
        .detail
        .summary
        .contains("Antigravity（Design collaboration card）"));
    assert!(spec.detail.body_md.contains("1907f0b2"));
    assert!(
        !spec.detail.body_md.contains(from_uuid),
        "approval body should show short id rather than raw 36-char UUID"
    );
    assert!(
        spec.detail
            .body_md
            .contains(&markdown_blockquote(&long_task, Lang::Zh))
            && !spec.detail.body_md.contains("已省略"),
        "full task should not be truncated at 240 chars"
    );
    assert_eq!(spec.choices.len(), 5);
    assert_eq!(spec.choices[0].id, "allow_once");
    assert_eq!(spec.choices[3].id, "deny");
    assert_eq!(spec.choices[4].id, "deny_pair");
    assert_eq!(
        spec.choices[3].role,
        crate::confirm::ActionRole::Destructive
    );
    assert_eq!(
        spec.choices[4].role,
        crate::confirm::ActionRole::Destructive
    );
    let input = spec.presentation.input().unwrap();
    assert_eq!(input.visible_when_action_id, "deny");
    assert_eq!(input.visible_when_action_ids, vec!["deny_pair"]);
    assert!(!input.required);

    // Adopt omits allow_target (4 choices) and warns that AskHuman prompts route to parent.
    let adopt_ctx = ApprovalContext {
        from_kind: AgentKind::Antigravity,
        from_session_id: from_uuid,
        from_title: Some("Lead session"),
        to_kind: AgentKind::Codex,
        cwd: "/Users/me/SampleApp",
        action: ApprovalAction::Adopt {
            target_title: Some("Worker session"),
            target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
        },
    };
    let adopt_spec = build_approval_spec(Lang::En, &adopt_ctx);
    assert!(adopt_spec.validate().is_ok());
    assert!(!adopt_spec.detail.body_md.contains('\u{26a0}'));
    assert_eq!(adopt_spec.choices.len(), 4);
    assert!(adopt_spec.detail.body_md.contains("01a29bb3"));
    assert!(adopt_spec
        .detail
        .body_md
        .contains("routed to **Antigravity**"));

    // Send renders attachments, full message body, and accurate idle vs ended copy (En & Zh).
    let files = vec!["diff.patch".to_owned()];
    let send_ctx = ApprovalContext {
        from_kind: AgentKind::Claude,
        from_session_id: from_uuid,
        from_title: None,
        to_kind: AgentKind::Codex,
        cwd: "/Users/me/SampleApp",
        action: ApprovalAction::Send {
            target_title: Some("Idle helper"),
            target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
            target_ended: false,
            message: "Please verify the patch.",
            attachments: &files,
        },
    };
    let send_spec = build_approval_spec(Lang::En, &send_ctx);
    assert!(send_spec.validate().is_ok());
    assert!(send_spec.title.contains("wake an idle Codex session"));
    assert!(send_spec.detail.body_md.contains("currently idle"));
    assert!(send_spec.detail.body_md.contains("diff.patch"));
    assert!(send_spec
        .detail
        .body_md
        .contains("Please verify the patch."));
    let send_zh = build_approval_spec(Lang::Zh, &send_ctx);
    assert!(send_zh.title.contains("唤醒空闲的 Codex 会话"));
    assert!(send_zh.detail.body_md.contains("当前空闲"));

    let ended_send_ctx = ApprovalContext {
        from_kind: AgentKind::Claude,
        from_session_id: from_uuid,
        from_title: None,
        to_kind: AgentKind::Codex,
        cwd: "/Users/me/SampleApp",
        action: ApprovalAction::Send {
            target_title: Some("Ended helper"),
            target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
            target_ended: true,
            message: "Please resume and check.",
            attachments: &files,
        },
    };
    let ended_en = build_approval_spec(Lang::En, &ended_send_ctx);
    assert!(ended_en.validate().is_ok());
    assert!(ended_en.title.contains("wake an ended Codex session"));
    assert!(ended_en
        .detail
        .summary
        .contains("wake an ended Codex session with a message"));
    assert!(ended_en
        .detail
        .body_md
        .contains("currently ended; sending will resume it in a new turn"));
    let ended_zh = build_approval_spec(Lang::Zh, &ended_send_ctx);
    assert!(ended_zh.validate().is_ok());
    assert!(ended_zh.title.contains("唤醒已结束的 Codex 会话"));
    assert!(ended_zh
        .detail
        .summary
        .contains("向已结束的 Codex 会话发送消息并唤醒"));
    assert!(ended_zh
        .detail
        .body_md
        .contains("当前已结束，发送后将恢复并开始新回合"));
}

#[tokio::test]
async fn dropping_in_flight_collab_confirm_cancels_and_removes_card() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let ctx = ApprovalContext {
        from_kind: AgentKind::Antigravity,
        from_session_id: "1907f0b2-6d6a-4b02-8ffc-49f2efd2c727",
        from_title: Some("Lead"),
        to_kind: AgentKind::Codex,
        cwd: "/Users/me/SampleApp",
        action: ApprovalAction::Adopt {
            target_title: Some("Child"),
            target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
        },
    };
    let spec = build_approval_spec(Lang::En, &ctx);
    let task = crate::ipc::ConfirmTask {
        development: None,
        caller_cwd: Some("/Users/me/SampleApp".into()),
        spec,
        popup_edit: None,
        source: "Agent collaboration".into(),
        lang: "en".into(),
        project: "/Users/me/SampleApp".into(),
        agent_kind: "antigravity".into(),
        agent_session_id: "1907f0b2-6d6a-4b02-8ffc-49f2efd2c727".into(),
        caller_pid: 0,
        memory: None,
    };
    let (entry, _rx) = state
        .registry
        .create_collab_confirm(task, Some("Lead".into()), None, Duration::from_secs(60))
        .unwrap();
    assert_eq!(entry.show.agent_kind.as_deref(), Some("antigravity"));
    assert_eq!(entry.show.agent_session_title.as_deref(), Some("Lead"));
    assert_eq!(state.registry.active_count(), 1);
    {
        let _guard = super::super::CollabConfirmGuard {
            state: state.clone(),
            entry: entry.clone(),
            finished: false,
        };
    }
    assert_eq!(state.registry.active_count(), 0);
    assert!(matches!(
        entry.coordinator.terminal_kind(),
        Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Cancelled)
    ));
    // A late click after caller disconnect must never succeed.
    assert!(!entry.coordinator.submit_wire(0, None, "popup").unwrap());
}

#[test]
fn denied_error_includes_trimmed_reason_only_when_present() {
    assert_eq!(
        denied_error(None),
        json!({"ok": false, "code": "policyDenied"})
    );
    assert_eq!(
        denied_error(Some("   ")),
        json!({"ok": false, "code": "policyDenied"})
    );
    assert_eq!(
        denied_error(Some("  handle directly  ")),
        json!({"ok": false, "code": "policyDenied", "reason": "handle directly"})
    );
}
#[cfg(unix)]
mod close_tests {
    use super::super::super::{
        control_loop, idle_exit_due, inbound, replacement_drain_ready, session_edit, subs, Reader,
        Writer,
    };
    use super::*;
    use crate::agents::{result::Observation, session_edit::Op, LifecycleEvent};
    use crate::integrations::terminal_placement::{ParentRexWindow, WindowLayerSnapshot};
    use crate::onboarding::testutil;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::sync::Barrier;

    macro_rules! isolated {
        ($name:ident) => {
            if !testutil::in_child() {
                return testutil::run_in_child(module_path!(), stringify!($name));
            }
        };
    }

    fn observed(outcome: TurnOutcome) -> Observation {
        serde_json::from_value(
            json!({"turnId":"round", "result":{"turnId":"round","outcome":outcome,"at":0}}),
        )
        .unwrap()
    }

    fn add_child(state: &ServerState, kind: AgentKind, id: &str, parent: &str) {
        state.agents.apply_observed(
            kind,
            LifecycleEvent::TurnStart,
            id,
            None,
            None,
            100,
            Some(&Observation {
                turn_id: Some("round".into()),
                ..Default::default()
            }),
        );
        let sup = (PARENT, parent.to_owned());
        assert!(state.agents.bind_collab_spawn(
            kind,
            id,
            Some(0),
            Some(sup.clone()),
            None,
            1,
            Some(sup),
            Some("split".into()),
            Some("rex".into()),
            false,
            SpawnPermission::AgentDefault,
            Some(LaunchProcessOwnership {
                launch_id: id.into(),
                has_wrapper: true,
                ctrl_socket_path: Some("wrapper.sock".into())
            }),
            Some(OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: "window".into(),
                block_id: id.into(),
                parent_window_id: Some("window".into()),
                parent_block_id: Some(parent.into()),
                dedicated_window: false,
                launch_id: id.into()
            })
        ));
    }

    fn completed(state: &ServerState, id: &str, parent: &str) -> AgentRecord {
        add_child(state, CHILD, id, parent);
        state.agents.approve_end(CHILD, id, 101, None).unwrap();
        let result = observed(TurnOutcome::Completed);
        assert!(
            state
                .agents
                .apply_observed(
                    CHILD,
                    LifecycleEvent::TurnEnd,
                    id,
                    None,
                    None,
                    102,
                    Some(&result)
                )
                .accepted
        );
        assert!(arm_auto_close(state, CHILD, id));
        state.agents.active_record(CHILD, id).unwrap()
    }

    async fn ipc_event(state: &Arc<ServerState>, event: ipc::ClientMsg) -> Option<ServerMsg> {
        let (mut client, daemon) = tokio::io::duplex(8192);
        let (read, write) = tokio::io::split(daemon);
        let mut reader: Reader = Box::new(BufReader::new(read));
        let mut writer: Writer = Box::new(write);
        ipc::write_msg(&mut client, &event).await.unwrap();
        client.shutdown().await.unwrap();
        control_loop(&mut reader, &mut writer, state).await;
        drop((reader, writer));
        ipc::read_msg(&mut BufReader::new(client)).await.unwrap()
    }

    const DESKTOP: &str = "10000000-0000-4000-8000-000000000045";

    fn desktop_awaiting_ttl_cleanup(
        dir: &std::path::Path,
        source: SupervisionSource,
    ) -> Arc<ServerState> {
        let state = fixture(dir);
        let kind = AgentKind::Codex;
        state
            .agents
            .apply_event(kind, LifecycleEvent::TurnStart, DESKTOP, None, None, 100);
        state.agents.set_terminal_for_test(DESKTOP, "codex-app");
        crate::codex_desktop::shared()
            .sessions
            .lock()
            .unwrap()
            .insert(
                DESKTOP.into(),
                crate::codex_desktop::Session {
                    connected: true,
                    ..Default::default()
                },
            );
        match source {
            SupervisionSource::Spawn => {
                let sup = caller().session().unwrap();
                assert!(state.agents.bind_collab_spawn(
                    kind,
                    DESKTOP,
                    Some(0),
                    Some(sup.clone()),
                    None,
                    1,
                    Some(sup),
                    None,
                    Some("codex-app".into()),
                    false,
                    SpawnPermission::AgentDefault,
                    None,
                    None
                ));
            }
            SupervisionSource::Adopt => assert!(state
                .agents
                .set_supervisor(kind, DESKTOP, PARENT, SID)
                .unwrap()),
        }
        let mut observation = observed(TurnOutcome::Failed);
        observation.result.as_mut().unwrap().reason = Some("usage limit reached".into());
        assert!(
            state
                .agents
                .apply_observed(
                    kind,
                    LifecycleEvent::TurnEnd,
                    DESKTOP,
                    None,
                    None,
                    101,
                    Some(&observation)
                )
                .accepted
        );
        assert!(turn_ended(&state, kind, DESKTOP, true));
        let notices = state.collab_supervision.drain_notices(PARENT, SID);
        assert_eq!(notices[0].kind, NoticeKind::Failed);
        let mut expired = Vec::new();
        state.agents.ttl_sweep_at(3702, vec![], &mut expired);
        assert_eq!(
            expired,
            [(kind, DESKTOP.to_owned(), EndReason::InactivityTtl)]
        );
        state
    }

    fn expired_desktop(dir: &std::path::Path, source: SupervisionSource) -> Arc<ServerState> {
        let state = desktop_awaiting_ttl_cleanup(dir, source);
        session_ended(&state, AgentKind::Codex, DESKTOP, EndReason::InactivityTtl);
        state
    }

    #[tokio::test]
    async fn issue45_review_ttl_does_not_keep_an_inactive_supervisor() {
        isolated!(issue45_review_ttl_does_not_keep_an_inactive_supervisor);
        let dir = tempfile::tempdir().unwrap();
        let state = desktop_awaiting_ttl_cleanup(dir.path(), SupervisionSource::Adopt);
        // The parent left the registry before its own cleanup could detach the child.
        assert!(state.agents.apply_event(
            PARENT,
            LifecycleEvent::SessionEnd,
            SID,
            None,
            None,
            3703
        ));
        session_ended(&state, AgentKind::Codex, DESKTOP, EndReason::InactivityTtl);
        assert_eq!(state.agents.supervisor_of(AgentKind::Codex, DESKTOP), None);
    }

    async fn wake_desktop(dir: &std::path::Path, source: SupervisionSource) -> Arc<ServerState> {
        let state = expired_desktop(dir, source);
        let sup = caller().session().unwrap();
        let kind = AgentKind::Codex;
        let notices = state.collab_supervision.notices(&sup);
        assert!(notices.is_empty(), "TTL emitted {:?}", notices[0].kind);
        for i in 0..12 {
            let id = format!("unrelated-{i}");
            state.agents.apply_event(
                CHILD,
                LifecycleEvent::SessionStart,
                &id,
                None,
                None,
                3800 + i,
            );
            state
                .agents
                .apply_event(CHILD, LifecycleEvent::SessionEnd, &id, None, None, 3900 + i);
        }
        state.agents.ttl_sweep_at(14501, vec![], &mut Vec::new());
        let snapshot = state.agents.snapshot();
        let row = resolve_target(snapshot.as_array().unwrap(), "codex:10000000").unwrap();
        assert_eq!(row["state"], "ended");
        assert_eq!(row["supervisorSessionId"], SID);
        assert_eq!(row["spawnedByCollab"], source == SupervisionSource::Spawn);
        assert_eq!(
            row["parentSessionId"].as_str(),
            (source == SupervisionSource::Spawn).then_some(SID)
        );
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
        let action = CollabAction::Send {
            target: DESKTOP.into(),
            message: "continue".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: true,
            dry_run: false,
        };
        let caller = caller();
        let sent = crate::codex_desktop::with_test_queue(
            DESKTOP,
            send_with(&state, &cfg, &caller, row, action, agent_control::LiveChats),
        )
        .await
        .unwrap();
        assert_eq!(sent["delivery"]["status"], "nativeQueued", "{sent}");
        agent_control::apply(
            &state,
            kind,
            DESKTOP,
            LifecycleEvent::TurnStart,
            Observation {
                turn_id: Some("resumed".into()),
                ..Default::default()
            },
            None,
        );
        assert_eq!(
            state
                .agents
                .active_record(kind, DESKTOP)
                .unwrap()
                .supervision_source,
            Some(source)
        );
        state
    }

    #[tokio::test]
    async fn issue45_review_revived_child_crash_notifies_original_supervisor() {
        isolated!(issue45_review_revived_child_crash_notifies_original_supervisor);
        let dir = tempfile::tempdir().unwrap();
        let state = wake_desktop(dir.path(), SupervisionSource::Adopt).await;
        end_session(&state, AgentKind::Codex, DESKTOP, true);
        let notices = state
            .collab_supervision
            .notices(&caller().session().unwrap());
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, NoticeKind::ChildExitedError);
        assert_eq!(state.agents.supervisor_of(AgentKind::Codex, DESKTOP), None);
    }

    async fn resume_desktop(source: SupervisionSource) {
        let dir = tempfile::tempdir().unwrap();
        let state = wake_desktop(dir.path(), source).await;
        let kind = AgentKind::Codex;
        let sup = caller().session().unwrap();
        for next in [false, true] {
            let mut request = task(DESKTOP, next);
            request.agent_kind = Some("codex".into());
            let (entry, mut rx, supervised) = submit(&state, request);
            assert!(supervised);
            assert_eq!(
                state.registry.supervised_requests_for(PARENT, SID)[0].request_id,
                entry.request_id
            );
            assert_eq!(
                answer(&state, &entry.request_id, json!({"message":"continue"}))["ok"],
                true
            );
            let result = rx.recv().await.unwrap();
            assert!(result
                .stdout
                .contains("answered_by: supervisor claude:supervis"));
            finish_answer(&state, &entry, result);
        }
        let done = serde_json::from_value(
            json!({"turnId":"resumed","result":{"turnId":"resumed","outcome":"completed"}}),
        )
        .unwrap();
        agent_control::apply(&state, kind, DESKTOP, LifecycleEvent::TurnEnd, done, None);
        let notices = state.collab_supervision.notices(&sup);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, NoticeKind::TurnEnd);
    }

    #[tokio::test]
    async fn issue45_spawned_desktop_keeps_supervision_on_four_hour_resume() {
        isolated!(issue45_spawned_desktop_keeps_supervision_on_four_hour_resume);
        resume_desktop(SupervisionSource::Spawn).await;
    }

    #[tokio::test]
    async fn issue45_adopted_desktop_keeps_supervision_on_four_hour_resume() {
        isolated!(issue45_adopted_desktop_keeps_supervision_on_four_hour_resume);
        resume_desktop(SupervisionSource::Adopt).await;
    }

    #[tokio::test]
    async fn issue45_unavailable_ttl_drops_supervision_without_inventing_a_crash() {
        isolated!(issue45_unavailable_ttl_drops_supervision_without_inventing_a_crash);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let kind = AgentKind::Codex;
        let id = "unloaded";
        state.agents.apply_observed(
            kind,
            LifecycleEvent::TurnEnd,
            id,
            None,
            None,
            100,
            Some(&observed(TurnOutcome::Failed)),
        );
        state.agents.set_supervisor(kind, id, PARENT, SID).unwrap();
        let mut expired = Vec::new();
        state.agents.ttl_sweep_at(3701, vec![], &mut expired);
        assert_eq!(expired, [(kind, id.to_owned(), EndReason::InactivityTtl)]);
        for (kind, id, reason) in expired {
            session_ended(&state, kind, &id, reason);
        }
        let snapshot = state.agents.snapshot();
        let row = resolve_target(snapshot.as_array().unwrap(), id).unwrap();
        assert_eq!(row["state"], "ended");
        assert!(row["supervisorSessionId"].is_null());
        assert!(state
            .collab_supervision
            .notices(&caller().session().unwrap())
            .is_empty());
    }

    #[tokio::test]
    async fn issue45_dormant_adoption_ends_on_detach_or_supervisor_exit() {
        isolated!(issue45_dormant_adoption_ends_on_detach_or_supervisor_exit);
        let dir = tempfile::tempdir().unwrap();
        for detach_child in [true, false] {
            let state = expired_desktop(dir.path(), SupervisionSource::Adopt);
            if detach_child {
                assert_eq!(
                    detach(&state, &caller(), (AgentKind::Codex, DESKTOP.into()))["ok"],
                    true
                );
            } else {
                end_session(&state, PARENT, SID, false);
            }
            state
                .agents
                .upsert_working(AgentKind::Codex, DESKTOP, None, None);
            assert!(state
                .agents
                .supervisor_of(AgentKind::Codex, DESKTOP)
                .is_none());
        }
    }

    #[tokio::test]
    async fn issue45_confirmed_exit_and_approved_rex_close_clear_supervision() {
        isolated!(issue45_confirmed_exit_and_approved_rex_close_clear_supervision);
        let dir = tempfile::tempdir().unwrap();
        for (id, working) in [("normal", false), ("crash", true)] {
            let state = fixture(dir.path());
            let dead = std::process::Command::new("/usr/bin/true").spawn().unwrap();
            let pid = dead.id();
            dead.wait_with_output().unwrap();
            state.agents.apply_event(
                AgentKind::Codex,
                if working {
                    LifecycleEvent::TurnStart
                } else {
                    LifecycleEvent::SessionStart
                },
                id,
                Some(pid),
                None,
                100,
            );
            state
                .agents
                .set_supervisor(AgentKind::Codex, id, PARENT, SID)
                .unwrap();
            let mut ended = Vec::new();
            state.agents.poll_liveness(&mut ended);
            assert_eq!(
                ended,
                [(
                    AgentKind::Codex,
                    id.into(),
                    EndReason::Exit { abnormal: working }
                )]
            );
            for (kind, id, reason) in ended {
                session_ended(&state, kind, &id, reason);
            }
            let notices = state
                .collab_supervision
                .notices(&caller().session().unwrap());
            assert_eq!(
                notices.iter().map(|n| n.kind).collect::<Vec<_>>(),
                if working {
                    vec![NoticeKind::ChildExitedError]
                } else {
                    vec![]
                }
            );
            state
                .agents
                .upsert_working(AgentKind::Codex, id, None, None);
            assert!(state.agents.supervisor_of(AgentKind::Codex, id).is_none());
        }
        let state = fixture(dir.path());
        let child = completed(&state, "approved", SID);
        turn_ended(&state, CHILD, "approved", false);
        assert!(converge_ended_session(
            &state,
            CHILD,
            "approved",
            child.process_gen,
            CloseTrigger::AutoGrace,
            false,
            &success()
        ));
        assert_eq!(
            state
                .collab_supervision
                .notices(&caller().session().unwrap())[0]
                .kind,
            NoticeKind::TurnEnd
        );
        state.agents.upsert_working(CHILD, "approved", None, None);
        assert!(state.agents.supervisor_of(CHILD, "approved").is_none());
    }

    #[tokio::test]
    async fn unauthenticated_ipc_cannot_adopt_a_session() {
        isolated!(unauthenticated_ipc_cannot_adopt_a_session);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state.agents.upsert_working(CHILD, "target", None, None);
        let op = Op::AdoptSession {
            target_agent: CHILD,
            target_session_id: "target".into(),
            supervisor_agent: PARENT,
            supervisor_session_id: SID.into(),
        };
        let Some(ServerMsg::SessionEdit { result: Ok(result) }) =
            ipc_event(&state, ipc::ClientMsg::SessionEdit { op: op.clone() }).await
        else {
            panic!("missing session edit response");
        };
        assert_eq!(result["code"], "unauthenticatedCaller");
        assert_eq!(state.agents.supervisor_of(CHILD, "target"), None);
        assert_eq!(session_edit::handle(&state, op).await.unwrap()["ok"], true);
    }

    #[tokio::test]
    async fn late_end_reply_cannot_approve_a_new_turn_or_process() {
        isolated!(late_end_reply_cannot_approve_a_new_turn_or_process);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for (id, event, pid) in [
            ("first", LifecycleEvent::TurnStart, 42),
            ("second", LifecycleEvent::SessionStart, 43),
        ] {
            if event == LifecycleEvent::SessionStart {
                state.agents.touch_activity(CHILD, id, Some(41));
            }
            let (entry, mut rx, supervised) = submit(&state, task(id, true));
            assert!(supervised);
            let request = &entry.request_id;
            let before = state.agents.active_record(CHILD, id).unwrap();
            assert_eq!(
                state.collab_supervision.request_gen(request),
                Some((before.process_gen, before.turn_gen))
            );
            assert!(state
                .agents
                .apply_event(CHILD, event, id, Some(pid), None, 0));
            let result = answer(&state, request, json!({"approveEnd":true}));
            assert_eq!(result["action"], "replied");
            assert_eq!(result["reason"], "sessionChanged");
            assert!(rx
                .recv()
                .await
                .unwrap()
                .stdout
                .ends_with("[selected_options]\nEnd"));
            assert!(!state.agents.is_approved_end(CHILD, id));
            assert_eq!(state.collab_supervision.request_gen(request), None);
        }
    }

    #[tokio::test]
    async fn stale_session_end_preserves_revived_supervision_and_requests() {
        isolated!(stale_session_end_preserves_revived_supervision_and_requests);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let id = "first";
        let old = state.agents.process_gen_of(CHILD, id).unwrap();
        state
            .agents
            .apply_event(CHILD, LifecycleEvent::SessionEnd, id, None, None, 0);
        state.agents.upsert_working(CHILD, id, None, None);
        assert!(state.agents.process_gen_of(CHILD, id).unwrap() > old);
        state
            .agents
            .upsert_working(PARENT, "new-parent", None, None);
        state
            .agents
            .set_supervisor(CHILD, id, PARENT, "new-parent")
            .unwrap();
        let (entry, _rx, supervised) = submit(&state, task(id, true));
        assert!(supervised);

        session_ended(&state, CHILD, id, EndReason::Exit { abnormal: true });

        assert_eq!(
            state.agents.supervisor_of(CHILD, id),
            Some((PARENT, "new-parent".into()))
        );
        assert!(!entry.coordinator.is_finalizing());
        assert!(state
            .collab_supervision
            .request_gen(&entry.request_id)
            .is_some());
        assert_eq!(state.registry.pending_inbox_counts()["new-parent"], 1);
        assert!(state.interject.has_tagged_notice("new-parent", INBOX_TAG));
    }

    #[tokio::test]
    async fn natural_exit_removes_the_ended_wrappers_token() {
        isolated!(natural_exit_removes_the_ended_wrappers_token);
        testutil::throwaway_home();
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        add_child(&state, CHILD, "wrapped", SID);
        launch_ctrl::save_token("wrapped", &launch_ctrl::generate_token()).unwrap();
        end_session(&state, CHILD, "wrapped", false);
        assert!(launch_ctrl::load_token("wrapped").is_none());
    }

    #[tokio::test]
    async fn approval_survives_stop_drain_and_arms_only_on_same_turn_completion() {
        isolated!(approval_survives_stop_drain_and_arms_only_on_same_turn_completion);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        add_child(&state, CHILD, "child", SID);
        let (entry, _rx, _) = submit(&state, task("child", true));
        assert_eq!(
            answer(&state, &entry.request_id, json!({"approveEnd":true}))["action"],
            "approvedEnd"
        );
        let record = || state.agents.active_record(CHILD, "child").unwrap();
        let before = record().approved_end.unwrap();
        assert_eq!(before.due_at, None);
        let stop =
            serde_json::from_value(json!({"type":"agentEvent","agent":"pi","event":"activity",
            "session_id":"child","interject_poll":true,"stop_drain":true}))
            .unwrap();
        assert!(matches!(
            ipc_event(&state, stop).await,
            Some(ServerMsg::InterjectDecision { .. })
        ));
        assert_eq!(record().approved_end, Some(before));
        let end =
            serde_json::from_value(json!({"type":"agentEvent","agent":"pi","event":"turn-end",
            "session_id":"child","observation":observed(TurnOutcome::Completed)}))
            .unwrap();
        ipc_event(&state, end).await;
        let approval = record().approved_end.unwrap();
        assert_eq!(approval.due_at, Some(approval.completed_at.unwrap() + 600));
        assert_eq!(
            approval.completed_result_id,
            Some(record().last_turn_result.unwrap().id)
        );
        agent_control::apply(
            &state,
            CHILD,
            "child",
            LifecycleEvent::TurnStart,
            Observation::default(),
            None,
        );
        assert!(record().approved_end.is_none());

        for (kind, id) in [(AgentKind::Grok, "grok"), (AgentKind::Antigravity, "agy")] {
            add_child(&state, kind, id, SID);
            state.agents.approve_end(kind, id, 101, None).unwrap();
            let mut end = observed(TurnOutcome::Completed);
            agent_control::apply(&state, kind, id, LifecycleEvent::TurnEnd, end.clone(), None);
            let approval = || state.agents.active_record(kind, id).unwrap().approved_end;
            let first = approval().unwrap();
            assert!(first.due_at.is_some());
            if kind == AgentKind::Grok {
                end.result.as_mut().unwrap().notify = Some(true);
                agent_control::apply(&state, kind, id, LifecycleEvent::TurnEnd, end, None);
                assert_eq!(approval(), Some(first));
            } else {
                agent_control::apply(
                    &state,
                    kind,
                    id,
                    LifecycleEvent::Activity,
                    Observation::default(),
                    None,
                );
                assert_eq!(approval(), None);
            }
        }
        for (id, outcome) in [
            ("failed", TurnOutcome::Failed),
            ("interrupted", TurnOutcome::Interrupted),
        ] {
            add_child(&state, CHILD, id, SID);
            state.agents.approve_end(CHILD, id, 101, None).unwrap();
            assert!(state.agents.working_backstop_sweep(60));
            assert!(!arm_auto_close(&state, CHILD, id));
            agent_control::apply(
                &state,
                CHILD,
                id,
                LifecycleEvent::TurnEnd,
                observed(outcome),
                None,
            );
            assert!(!state.agents.is_approved_end(CHILD, id));
        }
    }

    #[tokio::test]
    async fn approval_after_completion_uses_completion_time_and_valid_deferral_is_bounded() {
        isolated!(approval_after_completion_uses_completion_time_and_valid_deferral_is_bounded);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        completed(&state, "late", SID);
        let (entry, _rx, _) = submit(&state, task("late", true));
        assert!(!state.agents.is_approved_end(CHILD, "late"));
        assert_eq!(
            answer(&state, &entry.request_id, json!({"approveEnd":true}))["action"],
            "approvedEnd"
        );
        let record = || state.agents.active_record(CHILD, "late").unwrap();
        assert_eq!(record().approved_end.unwrap().due_at, Some(702));
        for grace in [600, 30] {
            configure(&state, true, grace);
            let before = now_secs();
            let (barrier, worker) = suspend(&state, record(), ProbeVerdict::Defer("draft")).await;
            barrier.wait().await;
            assert!(!worker.await.unwrap());
            let due = record().approved_end.unwrap().due_at.unwrap();
            let delta = grace.min(60);
            assert!((before + delta..=now_secs() + delta).contains(&due));
        }
        configure(&state, true, 600);
        let (barrier, worker) = suspend(&state, record(), ProbeVerdict::AlreadyGone).await;
        barrier.wait().await;
        assert!(!worker.await.unwrap());
        assert_eq!(record().approved_end.unwrap().due_at, None);
    }

    #[tokio::test]
    async fn pressure_probe_rechecks_the_live_cap_before_committing() {
        isolated!(pressure_probe_rechecks_the_live_cap_before_committing);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = completed(&state, "child", SID);
        let set_limit = |cap| {
            state
                .config
                .lock()
                .unwrap()
                .agent_collaboration
                .max_children_per_parent = cap
        };
        set_limit(1);
        let probe = begin_auto_probe(&state, &child, CloseTrigger::PressureQuota)
            .await
            .unwrap();
        set_limit(2);
        assert!(
            !finish_auto_probe(
                &state,
                child.clone(),
                CloseTrigger::PressureQuota,
                probe,
                ProbeVerdict::Ready
            )
            .await
        );
        assert!(state
            .collab_audit
            .query(Some("child"), 10)
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn unavailable_wrapper_consumes_the_deadline_before_the_next_sweep() {
        isolated!(unavailable_wrapper_consumes_the_deadline_before_the_next_sweep);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = completed(&state, "child", SID);
        let due = || {
            state
                .agents
                .due_auto_close_candidates(true, 600, now_secs())
        };
        assert_eq!(due().len(), 1);
        // No token exists for this synthetic wrapper. Dispatch must fail without signalling a PID.
        let (barrier, worker) = suspend(&state, child.clone(), ProbeVerdict::Ready).await;
        barrier.wait().await;
        assert!(!worker.await.unwrap());
        assert!(!state.close_coord.has_dispatched());
        let current = state.agents.active_record(CHILD, "child").unwrap();
        assert_eq!(current.approved_end.unwrap().due_at, None);
        assert!(due().is_empty());
        let restored = AgentRegistry::load(&[])
            .active_record(CHILD, "child")
            .unwrap();
        assert_eq!(restored.approved_end.unwrap().due_at, None);
        assert!(begin_auto_probe(&state, &child, CloseTrigger::AutoGrace)
            .await
            .is_none());
        let history = state.collab_audit.query(Some("child"), 10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].outcome, "error");
        assert_eq!(history[0].reason.as_deref(), Some("wrapperUnavailable"));
    }

    async fn suspend(
        state: &Arc<ServerState>,
        candidate: AgentRecord,
        verdict: ProbeVerdict,
    ) -> (Arc<Barrier>, tokio::task::JoinHandle<bool>) {
        let probe = begin_auto_probe(state, &candidate, CloseTrigger::AutoGrace)
            .await
            .unwrap();
        let pause = Arc::new(Barrier::new(2));
        let gate = pause.clone();
        let shared = state.clone();
        let task = tokio::spawn(async move {
            gate.wait().await;
            gate.wait().await;
            finish_auto_probe(&shared, candidate, CloseTrigger::AutoGrace, probe, verdict).await
        });
        pause.wait().await;
        (pause, task)
    }

    #[tokio::test]
    async fn delivery_excludes_dispatch_and_cancels_a_suspended_probe() {
        isolated!(delivery_excludes_dispatch_and_cancels_a_suspended_probe);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = completed(&state, "child", SID);
        let (pause, close) = suspend(&state, child.clone(), ProbeVerdict::Defer("draft")).await;
        let delivery = state
            .close_coord
            .begin_delivery((CHILD, "child".into()))
            .unwrap();
        drop(delivery);
        pause.wait().await;
        assert!(!close.await.unwrap());
        assert_eq!(
            state
                .agents
                .active_record(CHILD, "child")
                .unwrap()
                .approved_end,
            child.approved_end
        );
        let (pause, close) = suspend(&state, child, ProbeVerdict::Ready).await;
        let request =
            MessageRequest::new(CHILD, "child", Sender::human("test"), "continue", vec![]);
        agent_control::deliver(&state, &request, &agent_control::LiveChats).await;
        pause.wait().await;
        assert!(!close.await.unwrap());
        assert!(!state.agents.is_approved_end(CHILD, "child"));
        state.agents.approve_end(PARENT, SID, 100, None).unwrap();
        let probe = state
            .close_coord
            .begin_probe((PARENT, SID.into()), 0, CloseTrigger::AutoGrace)
            .unwrap();
        inbound::deliver_msg(&state, "feishu", SID, "new work", Lang::En).unwrap();
        assert!(!probe.is_valid());
        assert!(!state.agents.is_approved_end(PARENT, SID));
        drop(probe);
        let guard = state
            .close_coord
            .reserve_direct_dispatch((PARENT, SID.into()), 0, CloseTrigger::ExplicitHuman)
            .unwrap();
        let before = state.interject.pending_count(SID);
        assert!(inbound::deliver_msg(&state, "feishu", SID, "too late", Lang::En).is_err());
        assert_eq!(state.interject.pending_count(SID), before);
        let request = MessageRequest::new(PARENT, SID, Sender::human("test"), "too late", vec![]);
        assert!(
            matches!(agent_control::deliver(&state,&request,&agent_control::LiveChats).await,
            DeliveryOutcome::Rejected{reason} if reason=="sessionClosing")
        );
        drop(guard);
    }

    fn configure(state: &ServerState, enabled: bool, grace: u64) {
        let (old, new) = {
            let mut cfg = state.config.lock().unwrap();
            let old = cfg.agent_collaboration.clone();
            cfg.agent_collaboration.enabled = Some(enabled);
            cfg.agent_collaboration.auto_close_grace_secs = grace;
            (old, cfg.agent_collaboration.clone())
        };
        reconcile_schedules(state, &old, &new);
    }

    #[tokio::test]
    async fn suspended_probe_cannot_restore_a_cancelled_deadline() {
        isolated!(suspended_probe_cannot_restore_a_cancelled_deadline);
        let dir = tempfile::tempdir().unwrap();
        for mutation in ["turn", "ask", "detach", "adopt", "disable", "zero"] {
            let state = fixture(dir.path());
            let child = completed(&state, "child", SID);
            let (pause, close) = suspend(&state, child, ProbeVerdict::Defer("focused")).await;
            match mutation {
                "turn" => agent_control::apply(
                    &state,
                    CHILD,
                    "child",
                    LifecycleEvent::TurnStart,
                    Observation::default(),
                    None,
                ),
                "ask" => {
                    let _request = submit(&state, task("child", false));
                }
                "detach" => assert_eq!(gui_detach_session(&state, CHILD, "child")["ok"], true),
                "adopt" => assert_eq!(
                    gui_adopt_session(&state, CHILD, "child", CHILD, "first")["ok"],
                    true
                ),
                "disable" => configure(&state, false, 600),
                _ => configure(&state, true, 0),
            }
            pause.wait().await;
            assert!(!close.await.unwrap());
            assert_eq!(
                state
                    .agents
                    .active_record(CHILD, "child")
                    .unwrap()
                    .approved_end
                    .and_then(|a| a.due_at),
                None,
                "{mutation}"
            );
            assert!(!state.close_coord.has_dispatched());
        }
    }

    fn success() -> CloseOutcome {
        CloseOutcome {
            accepted: true,
            indeterminate: false,
            process_closed: true,
            pane_closed: true,
            stage_used: CloseStage::WrapperSocket,
            detail: None,
        }
    }

    #[tokio::test]
    async fn probing_crashes_remain_visible_and_accepted_closes_preserve_completion() {
        isolated!(probing_crashes_remain_visible_and_accepted_closes_preserve_completion);
        let dir = tempfile::tempdir().unwrap();
        for accepted in [false, true] {
            let state = fixture(dir.path());
            let child = completed(&state, "child", SID);
            turn_ended(&state, CHILD, "child", false);
            let sup = caller().session().unwrap();
            let (pause, task) = suspend(&state, child.clone(), ProbeVerdict::Ready).await;
            if accepted {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
                let guard = state
                    .close_coord
                    .reserve_direct_dispatch(
                        (CHILD, "child".into()),
                        0,
                        CloseTrigger::PressureLayout,
                    )
                    .unwrap();
                state
                    .close_coord
                    .mark_wrapper_accepted(CHILD, "child", guard.op_id());
                agent_control::apply(
                    &state,
                    CHILD,
                    "child",
                    LifecycleEvent::SessionEnd,
                    Observation::default(),
                    None,
                );
                assert!(converge_ended_session(
                    &state,
                    CHILD,
                    "child",
                    0,
                    CloseTrigger::PressureLayout,
                    false,
                    &success()
                ));
                assert_eq!(
                    state.collab_supervision.notices(&sup)[0].kind,
                    NoticeKind::TurnEnd
                );
                drop(guard);
            } else {
                agent_control::apply(
                    &state,
                    CHILD,
                    "child",
                    LifecycleEvent::SessionEnd,
                    Observation::default(),
                    None,
                );
                pause.wait().await;
                assert!(!task.await.unwrap());
                assert_eq!(
                    state.collab_supervision.notices(&sup)[0].kind,
                    NoticeKind::ChildExitedError
                );
            }
            assert_eq!(
                state
                    .agents
                    .ended_session_ids()
                    .iter()
                    .filter(|id| *id == "child")
                    .count(),
                1
            );
        }
    }

    #[tokio::test]
    async fn committed_wrapper_close_survives_eof_and_lost_ack_is_partial() {
        isolated!(committed_wrapper_close_survives_eof_and_lost_ack_is_partial);
        for lose_ack in [false, true] {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let state = fixture(dir.path());
            let path = dir.path().join("control.sock");
            let listener = tokio::net::UnixListener::bind(&path).unwrap();
            let token = launch_ctrl::generate_token();
            launch_ctrl::save_token("launch", &token).unwrap();
            let sup = caller().session().unwrap();
            state.agents.upsert_working(CHILD, "wrap", None, None);
            assert!(state.agents.bind_collab_spawn(
                CHILD,
                "wrap",
                Some(0),
                Some(sup.clone()),
                None,
                1,
                Some(sup.clone()),
                None,
                None,
                false,
                SpawnPermission::AgentDefault,
                Some(LaunchProcessOwnership {
                    launch_id: "launch".into(),
                    has_wrapper: true,
                    ctrl_socket_path: Some(path.to_string_lossy().into_owned())
                }),
                None
            ));
            let barrier = Arc::new(Barrier::new(2));
            let gate = barrier.clone();
            let wrapper = tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(socket);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["launchId"], "launch");
                assert_eq!(request["token"], token);
                gate.wait().await;
                gate.wait().await;
                if !lose_ack {
                    stream.get_mut().write_all(b"{\"accepted\":true}\n{\"exited\":true,\"forced\":false,\"targetExited\":true}\n").await.unwrap();
                }
            });
            let shared = state.clone();
            let waiter = tokio::spawn(async move {
                gui_close_session(&shared, CHILD, "wrap", true, Some(0)).await
            });
            barrier.wait().await;
            assert!(state.close_coord.is_dispatched(CHILD, "wrap"));
            assert!(!replacement_drain_ready(&state));
            assert_eq!(gui_close_capability(&state, CHILD, "wrap")["closing"], true);
            assert_eq!(
                gui_close_session(&state, CHILD, "wrap", true, Some(0)).await["code"],
                "alreadyClosing"
            );
            waiter.abort();
            assert!(waiter.await.unwrap_err().is_cancelled());
            if lose_ack {
                agent_control::apply(
                    &state,
                    CHILD,
                    "wrap",
                    LifecycleEvent::SessionEnd,
                    Observation::default(),
                    None,
                );
            }
            let done = state.close_coord.dispatch_notify.notified();
            barrier.wait().await;
            done.await;
            wrapper.await.unwrap();
            assert!(!state.agents.has_active_session(CHILD, "wrap"));
            assert!(launch_ctrl::load_token("launch").is_none());
            let history = state.collab_audit.query(Some("wrap"), 10).unwrap();
            assert_eq!(
                history[0].outcome,
                if lose_ack { "partial" } else { "closed" }
            );
            if lose_ack {
                assert_eq!(
                    state.collab_supervision.notices(&sup)[0].kind,
                    NoticeKind::ChildExitedError
                );
            } else {
                assert!(state.collab_supervision.notices(&sup).is_empty());
            }
        }
    }

    #[tokio::test]
    async fn parent_exit_deferral_does_not_detach_a_new_supervisor() {
        isolated!(parent_exit_deferral_does_not_detach_a_new_supervisor);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        completed(&state, "child", SID);
        let (request, _rx, _) = submit(&state, task("first", false));
        state
            .agents
            .apply_event(PARENT, LifecycleEvent::SessionEnd, SID, None, None, 0);
        let mut children = {
            let mut routing = state.collab_supervision.routing.lock().unwrap();
            cleanup_children(&state, &mut routing, SID)
        };
        assert_eq!(children.len(), 1);
        assert!(request.human_dispatched.load(Ordering::SeqCst));
        assert!(state.agents.supervisor_of(CHILD, "first").is_none());
        let child = children.pop().unwrap();
        let probe = begin_auto_probe(&state, &child, CloseTrigger::ParentExit)
            .await
            .unwrap();
        let gate = Arc::new(Barrier::new(2));
        let shared = state.clone();
        let release = gate.clone();
        let worker = tokio::spawn(async move {
            release.wait().await;
            assert!(
                !finish_auto_probe(
                    &shared,
                    child.clone(),
                    CloseTrigger::ParentExit,
                    probe,
                    ProbeVerdict::Defer("focused")
                )
                .await
            );
            detach_orphan(&shared, &child);
        });
        assert_eq!(
            gui_adopt_session(&state, CHILD, "child", CHILD, "second")["ok"],
            true
        );
        gate.wait().await;
        worker.await.unwrap();
        assert_eq!(
            state.agents.supervisor_of(CHILD, "child"),
            Some((CHILD, "second".into()))
        );
        state
            .agents
            .apply_event(CHILD, LifecycleEvent::SessionEnd, "second", None, None, 0);
        let recovery = super::super::super::live_update::Runtime::open_at(
            &dir.path().join("requests.sqlite3"),
            &state.registry,
        )
        .unwrap();
        assert!(recovery.is_restoring());
        recovery.restore(&state).await.unwrap();
        assert!(!recovery.is_restoring());
        assert!(state.agents.supervisor_of(CHILD, "child").is_none());
    }

    #[tokio::test]
    async fn idle_exit_waits_for_eligible_deadlines_but_replacement_does_not() {
        isolated!(idle_exit_waits_for_eligible_deadlines_but_replacement_does_not);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = completed(&state, "child", SID);
        for id in [SID, "first", "second"] {
            state.agents.force_idle(id);
        }
        state.active.store(0, Ordering::SeqCst);
        *state.last_active.lock().unwrap() = Instant::now() - Duration::from_secs(301);
        let idle = || idle_exit_due(&state, Duration::from_secs(300));
        assert!(replacement_drain_ready(&state));
        assert!(!idle());
        configure(&state, false, 600);
        assert!(idle());
        let now = now_secs();
        configure(&state, true, 600);
        let due = || {
            state
                .agents
                .active_record(CHILD, "child")
                .unwrap()
                .approved_end
                .unwrap()
                .due_at
        };
        assert!(due().unwrap() >= now + 60);
        assert!(!idle());
        configure(&state, true, 90);
        assert_eq!(due(), Some(192));
        let mut owner = child.process_ownership.unwrap();
        owner.ctrl_socket_path = None;
        let sup = caller().session().unwrap();
        assert!(state.agents.bind_collab_spawn(
            CHILD,
            "child",
            Some(0),
            Some(sup.clone()),
            None,
            1,
            Some(sup),
            None,
            Some("rex".into()),
            false,
            SpawnPermission::AgentDefault,
            Some(owner),
            child.owned_rex_block
        ));
        assert!(idle());
        let guard = state
            .close_coord
            .reserve_direct_dispatch((CHILD, "child".into()), 0, CloseTrigger::ExplicitHuman)
            .unwrap();
        assert!(!idle());
        assert!(!replacement_drain_ready(&state));
        drop(guard);
        assert!(idle());
    }

    fn pending() -> PendingSpawn {
        PendingSpawn {
            agent: CHILD,
            permission: SpawnPermission::AgentDefault,
            cwd: "/tmp".into(),
            task_sha256: String::new(),
            min_session_seq: 0,
            armed: true,
            parent_kind: Some(PARENT),
            parent_session_id: Some(SID.into()),
            spawn_label: None,
            title: None,
            spawn_depth: 1,
            supervisor: caller().session(),
            placement_label: None,
            terminal: None,
            keep_open: false,
            process_ownership: None,
            rex: None,
            created_at: Instant::now(),
            waiting_trust: false,
            resolved_session: None,
        }
    }

    #[tokio::test]
    async fn quota_reclaims_only_after_authorization_and_reserves_concurrently() {
        isolated!(quota_reclaims_only_after_authorization_and_reserves_concurrently);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for n in 0..24 {
            completed(&state, &format!("child-{n}"), SID);
        }
        assert_eq!(state.agents.active_children_count(SID), 24);
        let mut cfg = state.config_snapshot();
        cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
        let action: CollabAction = serde_json::from_value(
            json!({"action":"spawn","agent":"pi","task":"review","cwd":dir.path()}),
        )
        .unwrap();
        assert_eq!(
            spawn(&state, &cfg, &caller(), std::process::id(), action)
                .await
                .unwrap()["code"],
            "policyDenied"
        );
        assert_eq!(state.agents.active_children_count(SID), 24);
        let barrier = Arc::new(Barrier::new(2));
        let reserve = |key: &'static str| {
            let shared = state.clone();
            let gate = barrier.clone();
            tokio::spawn(async move {
                gate.wait().await;
                reserve_with_pressure(&shared, key, &pending(), |child| {
                    std::future::ready(converge_ended_session(
                        &shared,
                        child.kind,
                        &child.session_id,
                        child.process_gen,
                        CloseTrigger::PressureQuota,
                        false,
                        &success(),
                    ))
                })
                .await
                .unwrap()
            })
        };
        let a = reserve("one");
        let b = reserve("two");
        let slots = (a.await.unwrap(), b.await.unwrap());
        assert_eq!(state.agents.active_children_count(SID), 22);
        assert_eq!(state.pending_spawns.lock().unwrap().count(SID), 2);
        drop(slots);
        assert_eq!(state.pending_spawns.lock().unwrap().count(SID), 0);
        state
            .config
            .lock()
            .unwrap()
            .agent_collaboration
            .max_children_per_parent = 20;
        let slot = reserve_with_pressure(&state, "third", &pending(), |child| {
            std::future::ready(converge_ended_session(
                &state,
                child.kind,
                &child.session_id,
                child.process_gen,
                CloseTrigger::PressureQuota,
                false,
                &success(),
            ))
        })
        .await
        .unwrap();
        assert_eq!(state.agents.active_children_count(SID), 19);
        assert!(!state.agents.has_active_session(CHILD, "child-4"));
        drop(slot);
    }

    #[tokio::test]
    async fn shared_window_pressure_only_selects_own_floating_then_oldest_tiled() {
        isolated!(shared_window_pressure_only_selects_own_floating_then_oldest_tiled);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state.agents.upsert_working(PARENT, "other", None, None);
        for (id, parent) in [
            ("a", SID),
            ("b", "other"),
            ("c", SID),
            ("d", SID),
            ("e", SID),
        ] {
            completed(&state, id, parent);
        }
        let window = ParentRexWindow {
            server: None,
            session_id: "rex".into(),
            window_id: "window".into(),
            parent_block_id: "main".into(),
        };
        let layers = WindowLayerSnapshot {
            tiled_children: vec!["a".into(), "c".into()],
            floating_children: vec!["d".into(), "b".into()],
            detached_children: vec!["e".into()],
        };
        let barrier = Arc::new(Barrier::new(2));
        let select = |parent: &'static str| {
            let state = state.clone();
            let window = window.clone();
            let layers = layers.clone();
            let barrier = barrier.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                let _guard =
                    crate::integrations::terminal_placement::rex_window_lock(&window.key())
                        .lock_owned()
                        .await;
                layout_candidates(&state, &(PARENT, parent.into()), &window, &layers)
                    .into_iter()
                    .map(|r| r.session_id)
                    .collect::<Vec<_>>()
            })
        };
        let a = select(SID);
        let b = select("other");
        assert_eq!(a.await.unwrap(), ["d", "e", "a", "c"]);
        assert_eq!(b.await.unwrap(), ["b"]);
    }

    #[tokio::test(start_paused = true)]
    async fn explicit_permissions_confirmation_generation_and_remote_boundary() {
        isolated!(explicit_permissions_confirmation_generation_and_remote_boundary);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = completed(&state, "child", SID);
        let stranger = VerifiedCaller::Agent {
            kind: CHILD,
            session_id: "first".into(),
            title: None,
        };
        for force in [false, true] {
            assert_eq!(
                explicit_close(&state, &stranger, CHILD, "child", force, None).await["code"],
                "notSupervisor"
            );
        }
        assert_eq!(
            gui_close_session(&state, CHILD, "child", true, Some(1)).await["code"],
            "sessionChanged"
        );
        let eligibility = CloseEligibility {
            record: child,
            busy: false,
        };
        assert_eq!(
            authorize_close(&caller(), &eligibility, false),
            Ok(CloseTrigger::ExplicitAgent)
        );
        assert_eq!(
            authorize_close(&VerifiedCaller::HumanScript, &eligibility, false),
            Ok(CloseTrigger::ExplicitHuman)
        );
        let _delivery = state
            .close_coord
            .begin_delivery((CHILD, "child".into()))
            .unwrap();
        for force in [false, true] {
            assert_eq!(
                gui_close_session(&state, CHILD, "child", force, Some(0)).await["code"],
                "deliveryInProgress"
            );
        }
        drop(_delivery);
        add_child(&state, CHILD, "busy", SID);
        assert_eq!(
            explicit_close(&state, &caller(), CHILD, "busy", false, None).await["code"],
            "sessionBusy"
        );
        let ask = gui_close_session(&state, CHILD, "busy", false, Some(0)).await;
        assert_eq!(ask["code"], "confirmationRequired");
        assert_eq!(ask["confirmReason"], "working");
        let busy = CloseEligibility {
            record: state.agents.active_record(CHILD, "busy").unwrap(),
            busy: true,
        };
        assert_eq!(
            authorize_close(&caller(), &busy, true),
            Ok(CloseTrigger::ExplicitAgent)
        );
        assert_eq!(
            authorize_close(&VerifiedCaller::HumanScript, &busy, true),
            Ok(CloseTrigger::ExplicitHuman)
        );
        state
            .agents
            .upsert_working(CHILD, "human", Some(std::process::id()), None);
        state.agents.force_idle("human");
        state
            .agents
            .set_supervisor(CHILD, "human", PARENT, SID)
            .unwrap();
        assert_eq!(
            explicit_close(&state, &caller(), CHILD, "human", true, None).await["code"],
            "notSpawnedByCollab"
        );
        assert_eq!(
            gui_close_session(&state, CHILD, "human", false, None).await["confirmReason"],
            "humanOwned"
        );
        {
            let _routing = state.collab_supervision.routing.lock().unwrap();
            let snapshot = subs::agents_snapshot_for_console(&state);
            let rows = snapshot.as_array().unwrap();
            let cap = |id: &str| {
                rows.iter().find(|row| row["sessionId"] == id).unwrap()["closeCapability"].clone()
            };
            assert_eq!(cap("human")["closesPane"], false);
            assert_eq!(cap("human")["confirmReason"], "humanOwned");
            assert_eq!(cap("busy")["confirmReason"], "working");
            assert_eq!(
                cap("child"),
                json!({"supported":true,"closing":false,"needsConfirmation":false,
                "closesPane":true,"processGen":0})
            );
            assert_eq!(cap("first")["supported"], false);
        }
        state
            .agents
            .upsert_working(AgentKind::Dsh, "shared", Some(std::process::id()), None);
        for (kind, id, code) in [
            (AgentKind::Dsh, "shared", "sharedHostProtected"),
            (CHILD, "human", "sharedHostProtected"),
            (CHILD, "first", "closeUnsupported"),
        ] {
            assert_eq!(
                gui_close_session(&state, kind, id, true, None).await["code"],
                code
            );
        }
        state
            .agents
            .apply_event(CHILD, LifecycleEvent::SessionEnd, "busy", None, None, 0);
        assert_eq!(
            gui_close_session(&state, CHILD, "busy", false, None).await["code"],
            "alreadyEnded"
        );
        let op = Op::CloseSession {
            agent: CHILD,
            session_id: "child".into(),
            force: false,
            expected_process_gen: Some(0),
        };
        let remote = Op::OnMac {
            host_id: "remote".into(),
            edit: Box::new(op.clone()),
        };
        assert_eq!(
            session_edit::handle(&state, remote).await.unwrap_err(),
            "remoteCloseUnsupported"
        );
        let Some(ServerMsg::SessionEdit { result: Ok(result) }) =
            ipc_event(&state, ipc::ClientMsg::SessionEdit { op }).await
        else {
            panic!()
        };
        assert_eq!(result, unauthenticated_close());
        assert!(!authenticated_close_peer(&state, std::process::id()));
        assert!(state
            .collab_audit
            .query(Some("child"), 20)
            .unwrap()
            .iter()
            .any(|e| e.reason.as_deref() == Some("notSupervisor")));
        assert!(state
            .activity_timeline
            .recent(CHILD, "child", 20)
            .iter()
            .any(|e| e.name == "close" && e.status == ActivityStatus::Error));
    }

    #[tokio::test]
    async fn force_settles_waiting_asks_and_confirmations_once() {
        isolated!(force_settles_waiting_asks_and_confirmations_once);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let (entry, mut answer_rx, _) = submit(&state, task("first", false));
        let ctx = ApprovalContext {
            from_kind: CHILD,
            from_session_id: "first",
            from_title: None,
            to_kind: PARENT,
            cwd: "/tmp",
            action: ApprovalAction::Adopt {
                target_title: None,
                target_session_id: SID,
            },
        };
        let request = ipc::ConfirmTask {
            development: None,
            caller_cwd: None,
            spec: build_approval_spec(Lang::En, &ctx),
            popup_edit: None,
            source: "test".into(),
            lang: "en".into(),
            project: "/tmp".into(),
            agent_kind: "pi".into(),
            agent_session_id: "first".into(),
            caller_pid: 0,
            memory: None,
        };
        let (confirmation, mut rx) = state
            .registry
            .create_collab_confirm(request, None, None, Duration::from_secs(60))
            .unwrap();
        assert!(!converge_ended_session(
            &state,
            CHILD,
            "first",
            1,
            CloseTrigger::ExplicitHuman,
            true,
            &success()
        ));
        assert!(state.registry.waiting_for_session("first"));
        for _ in 0..2 {
            assert!(converge_ended_session(
                &state,
                CHILD,
                "first",
                0,
                CloseTrigger::ExplicitHuman,
                true,
                &success()
            ));
        }
        assert!(!state.registry.waiting_for_session("first"));
        assert!(confirmation.coordinator.is_terminal());
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_err());
        assert_eq!(answer_rx.try_recv().unwrap().exit_code, 3);
        assert_closed(&state, &entry.request_id, "childExited");
    }

    #[tokio::test]
    async fn tree_reserves_connecting_ancestors_and_hook_first_checks_generation() {
        isolated!(tree_reserves_connecting_ancestors_and_hook_first_checks_generation);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let rows = vec![
            json!({"kind":"claude","sessionId":SID,"lastActivity":1,"state":"working"}),
            json!({"kind":"pi","sessionId":"middle","parentKind":"claude","parentSessionId":SID,
                "state":"ended","lastActivity":2,"spawnedByCollab":true}),
            json!({"kind":"pi","sessionId":"other","state":"idle","lastActivity":3}),
            json!({"kind":"pi","sessionId":"leaf","parentKind":"pi","parentSessionId":"middle",
                "state":"ended","lastActivity":4,"spawnedByCollab":true}),
        ];
        let tree = list(&state, &caller(), &rows, true, true, None, 3);
        let sessions = tree["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 3);
        assert_eq!(sessions[0]["spawnedByCollab"], false);
        assert_eq!(sessions[1]["sessionId"], "middle");
        assert_eq!(sessions[2]["sessionId"], "leaf");
        assert_eq!(sessions[2]["spawnedByCollab"], true);

        let adopted = vec![
            json!({"kind":"claude","sessionId":SID,"lastActivity":1,"state":"working"}),
            json!({"kind":"pi","sessionId":"lead","state":"idle","lastActivity":2}),
            json!({"kind":"pi","sessionId":"adopted","state":"working","lastActivity":3,
                "parentKind":"claude","parentSessionId":SID,"supervisorKind":"pi","supervisorSessionId":"lead"}),
            json!({"kind":"pi","sessionId":"leaf","state":"working","lastActivity":4,
                "silent":true,"parentKind":"pi","parentSessionId":"adopted"}),
        ];
        for all in [false, true] {
            let tree = list(&state, &caller(), &adopted, all, true, None, 3);
            let sessions = tree["sessions"].as_array().unwrap();
            assert_eq!(sessions[0]["sessionId"], "lead");
            assert_eq!(sessions[1]["sessionId"], "adopted");
            assert_eq!(sessions[2]["sessionId"], "leaf");
            for (depth, item) in sessions.iter().enumerate() {
                assert_eq!(item["depth"], depth);
            }
        }
        let mut mixed = adopted;
        mixed[1]["state"] = json!("ended");
        mixed[0]["lastActivity"] = json!(3);
        let tree = list(&state, &caller(), &mixed, false, true, None, 2);
        let sessions = tree["sessions"].as_array().unwrap();
        assert_eq!(sessions[0]["sessionId"], "adopted");
        assert_eq!(sessions[0]["depth"], 0);
        assert_eq!(sessions[1]["sessionId"], "leaf");
        assert_eq!(sessions[1]["depth"], 1);
        state.agents.upsert_working(CHILD, "hook", Some(101), None);
        state
            .pending_spawns
            .lock()
            .unwrap()
            .reserve("launch".into(), pending())
            .unwrap();
        assert!(!observe_spawn(&state, Some("launch"), CHILD, "hook", None, None, false).bound);
        state.agents.apply_event(
            CHILD,
            LifecycleEvent::SessionStart,
            "hook",
            Some(102),
            None,
            0,
        );
        let pending = state.pending_spawns.lock().unwrap();
        let entry = &pending.0["launch"];
        let (_, id, generation) = entry.resolved_session.as_ref().unwrap();
        assert!(!entry.bind(&state, id, *generation));
        assert!(
            !state
                .agents
                .active_record(CHILD, id)
                .unwrap()
                .spawned_by_collab
        );
    }

    #[tokio::test]
    async fn restored_supervision_checkpoint_preserves_original_turn_generation() {
        isolated!(restored_supervision_checkpoint_preserves_original_turn_generation);
        use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("recovery.sqlite3")).unwrap());
        let state = fixture(dir.path());
        add_child(&state, CHILD, "child", SID);
        let req = task("child", true);
        let req_id = "req-gen-1".to_string();
        store
            .accept(
                &Request {
                    id: req_id.clone(),
                    task: Task::Ask(Box::new(req.clone())),
                    show: None,
                    created_at_ms: 1,
                },
                &Call::new(),
                "task",
            )
            .unwrap();
        let ctx = RequestContext::new(store.clone(), req_id.clone(), false);
        let (entry, _rx, supervised) =
            register_ask(&state, req.clone(), None, None, Some(ctx.clone()), false).unwrap();
        assert!(supervised);
        let saved: Value = ctx.load("supervision").unwrap().unwrap();
        assert_eq!(saved["processGen"], json!(0));
        assert_eq!(saved["turnGen"], json!(1));
        drop(entry);

        // Simulate a newer turn opening before daemon restoration finishes.
        let state2 = fixture(dir.path());
        add_child(&state2, CHILD, "child", SID);
        state2.agents.apply_observed(
            CHILD,
            LifecycleEvent::TurnStart,
            "child",
            None,
            None,
            200,
            Some(&Observation {
                turn_id: Some("turn-b".into()),
                ..Default::default()
            }),
        );
        let restore_ctx = RequestContext::new(store.clone(), req_id, true);
        let (restored, _rx2, supervised2) =
            register_ask(&state2, req, None, None, Some(restore_ctx), true).unwrap();
        assert!(supervised2);
        let reply = answer(&state2, &restored.request_id, json!({"approveEnd": true}));
        assert_eq!(reply["action"], "replied");
        assert_eq!(reply["reason"], "sessionChanged");
        assert!(!state2.agents.is_approved_end(CHILD, "child"));

        // Pre-upgrade checkpoints lacking processGen/turnGen also refuse automatic approval.
        let legacy_req = task("child", true);
        let legacy_id = "req-gen-legacy".to_string();
        store
            .accept(
                &Request {
                    id: legacy_id.clone(),
                    task: Task::Ask(Box::new(legacy_req.clone())),
                    show: None,
                    created_at_ms: 2,
                },
                &Call::new(),
                "task",
            )
            .unwrap();
        let legacy_ctx = RequestContext::new(store, legacy_id, true);
        legacy_ctx
            .save("supervision", &json!({"human": false, "note": Value::Null}))
            .unwrap();
        let (legacy_entry, _rx3, legacy_sup) =
            register_ask(&state2, legacy_req, None, None, Some(legacy_ctx), true).unwrap();
        assert!(legacy_sup);
        let legacy_reply = answer(
            &state2,
            &legacy_entry.request_id,
            json!({"approveEnd": true}),
        );
        assert_eq!(legacy_reply["action"], "replied");
        assert_eq!(legacy_reply["reason"], "sessionChanged");
        assert!(!state2.agents.is_approved_end(CHILD, "child"));
    }

    #[test]
    fn windows_gui_host_authenticates_after_launcher_exits_without_weakening_scripts_or_agents() {
        let exe = "/opt/askhuman/AskHuman.exe";
        // Login launcher (wscript.exe) exited, so Toolhelp ancestry stops before root (None),
        // while kernel GetNamedPipeServerProcessId confirms this PID owns `gui-host`.
        assert!(authenticated_windows_gui_host(
            4242,
            Some(exe),
            exe,
            None,
            Some(4242)
        ));
        // An orphaned CLI script whose parent exited does not own the `gui-host` pipe.
        assert!(!authenticated_windows_gui_host(
            4242,
            Some(exe),
            exe,
            None,
            Some(9999)
        ));
        assert!(!authenticated_windows_gui_host(
            4242,
            Some(exe),
            exe,
            None,
            None
        ));
        // Any detected Agent or shared-host ancestor stays rejected even if pipe PID matches.
        assert!(!authenticated_windows_gui_host(
            4242,
            Some(exe),
            exe,
            Some(detect::CollabAncestry::Session(AgentKind::Codex, 77)),
            Some(4242)
        ));
        assert!(!authenticated_windows_gui_host(
            4242,
            Some(exe),
            exe,
            Some(detect::CollabAncestry::Shared(Some(AgentKind::Codex))),
            Some(4242)
        ));
        // Mismatched executable or zero PID stays rejected.
        assert!(!authenticated_windows_gui_host(
            4242,
            Some("/tmp/other.exe"),
            exe,
            None,
            Some(4242)
        ));
        assert!(!authenticated_windows_gui_host(
            0,
            Some(exe),
            exe,
            None,
            Some(0)
        ));
    }

    #[tokio::test]
    async fn antigravity_parked_background_wakeup_preserves_approved_end_while_user_input_revokes_it(
    ) {
        isolated!(
            antigravity_parked_background_wakeup_preserves_approved_end_while_user_input_revokes_it
        );
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let home = dirs::home_dir().unwrap();
        let agy_id = "11111111-1111-4111-8111-111111111111";
        let transcript = home
            .join(".gemini/antigravity-cli/brain")
            .join(agy_id)
            .join(".system_generated/logs/transcript_full.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(
            &transcript,
            format!(
                "{}\n{}\n",
                json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}),
                json!({"step_index":4,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE"}),
            ),
        )
        .unwrap();
        let transcript_str = transcript.display().to_string();

        // 1. Spawn Antigravity child and open turn 1 with prompt hash H1.
        add_child(&state, AgentKind::Antigravity, agy_id, SID);
        let turn_start_h1 = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-start",
            "session_id": agy_id,
            "prompt_sha256": "hash-1",
            "transcript_path": transcript_str,
        }))
        .unwrap();
        ipc_event(&state, turn_start_h1).await;
        let gen_after_start = state
            .agents
            .active_record(AgentKind::Antigravity, agy_id)
            .unwrap()
            .turn_gen;

        // 2. Child pauses on backgrounded `AskHuman --whats-next` (`Stop(fullyIdle=false)`).
        let pause = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "activity",
            "session_id": agy_id,
            "transcript_path": transcript_str,
            "observation": {
                "deferredEnd": observed(TurnOutcome::Completed).result
            },
        }))
        .unwrap();
        ipc_event(&state, pause).await;
        assert!(state.antigravity_trees.is_paused(agy_id));

        // 3. Supervisor approves end while child is parked on the backgrounded whats-next.
        let approved = state
            .agents
            .approve_end(AgentKind::Antigravity, agy_id, 101, None)
            .unwrap();
        assert_eq!(approved.turn_gen, gen_after_start);

        // 4. Child wakes up on `<SYSTEM_MESSAGE>`: Antigravity sends PreInvocation(0) ->
        //    `turn-start` with the unchanged `prompt_sha256` and SYSTEM_MESSAGE at tail.
        let wakeup = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-start",
            "session_id": agy_id,
            "prompt_sha256": "hash-1",
            "transcript_path": transcript_str,
        }))
        .unwrap();
        ipc_event(&state, wakeup).await;
        let mid = state
            .agents
            .active_record(AgentKind::Antigravity, agy_id)
            .unwrap();
        assert_eq!(mid.turn_gen, gen_after_start);
        assert!(mid.approved_end.is_some());

        // 5. Child finishes with `Stop(fullyIdle=true)` -> `due_at` is armed.
        let end = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-end",
            "session_id": agy_id,
            "transcript_path": transcript_str,
            "observation": {
                "result": {"outcome": "completed", "at": 0}
            },
        }))
        .unwrap();
        ipc_event(&state, end).await;
        let settled = state
            .agents
            .active_record(AgentKind::Antigravity, agy_id)
            .unwrap();
        assert_eq!(settled.state, AgentState::Idle);
        let armed = settled
            .approved_end
            .expect("approved_end should survive background wakeup and arm due_at");
        assert_eq!(armed.turn_gen, gen_after_start);
        assert_eq!(armed.due_at, Some(armed.completed_at.unwrap() + 600));

        // 6. A fresh USER_INPUT while paused (even repeating the exact same prompt hash)
        //    must still start a new turn and revoke approved_end.
        let agy_id2 = "22222222-2222-4222-8222-222222222222";
        let transcript2 = home
            .join(".gemini/antigravity-cli/brain")
            .join(agy_id2)
            .join(".system_generated/logs/transcript_full.jsonl");
        std::fs::create_dir_all(transcript2.parent().unwrap()).unwrap();
        std::fs::write(
            &transcript2,
            format!(
                "{}\n",
                json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}),
            ),
        )
        .unwrap();
        let transcript2_str = transcript2.display().to_string();
        add_child(&state, AgentKind::Antigravity, agy_id2, SID);
        let start2 = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-start",
            "session_id": agy_id2,
            "prompt_sha256": "hash-same",
            "transcript_path": transcript2_str,
        }))
        .unwrap();
        ipc_event(&state, start2).await;
        let pause2 = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "activity",
            "session_id": agy_id2,
            "transcript_path": transcript2_str,
            "observation": {
                "deferredEnd": observed(TurnOutcome::Completed).result
            },
        }))
        .unwrap();
        ipc_event(&state, pause2).await;
        state
            .agents
            .approve_end(AgentKind::Antigravity, agy_id2, 201, None)
            .unwrap();
        // Same prompt hash, but transcript tail is a real USER_INPUT step.
        let human_turn = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-start",
            "session_id": agy_id2,
            "prompt_sha256": "hash-same",
            "transcript_path": transcript2_str,
        }))
        .unwrap();
        ipc_event(&state, human_turn).await;
        assert!(state
            .agents
            .active_record(AgentKind::Antigravity, agy_id2)
            .unwrap()
            .approved_end
            .is_none());
    }

    #[tokio::test]
    async fn antigravity_in_flight_askhuman_survives_task_stale_and_arms_auto_close() {
        isolated!(antigravity_in_flight_askhuman_survives_task_stale_and_arms_auto_close);
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let home = dirs::home_dir().unwrap();
        let agy_id = "33333333-3333-4333-8333-333333333333";
        let orphan_id = "44444444-4444-4444-8444-444444444444";
        let transcript = home
            .join(".gemini/antigravity-cli/brain")
            .join(agy_id)
            .join(".system_generated/logs/transcript_full.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(
            &transcript,
            format!(
                "{}\n{}\n",
                json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}),
                json!({"step_index":4,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE"}),
            ),
        )
        .unwrap();
        let transcript_str = transcript.display().to_string();

        // 1. Spawn Antigravity child and open turn 1 with prompt hash H1.
        add_child(&state, AgentKind::Antigravity, agy_id, SID);
        let turn_start = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-start",
            "session_id": agy_id,
            "prompt_sha256": "hash-overnight",
            "transcript_path": transcript_str,
        }))
        .unwrap();
        ipc_event(&state, turn_start).await;
        let gen_after_start = state
            .agents
            .active_record(AgentKind::Antigravity, agy_id)
            .unwrap()
            .turn_gen;

        // 2. Child submits a supervised `AskHuman --whats-next` and parks on `Stop(fullyIdle=false)`.
        let mut whats_next = task(agy_id, true);
        whats_next.agent_kind = Some("antigravity".into());
        let (entry, _rx, supervised) = submit(&state, whats_next);
        assert!(supervised);
        let pause = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "activity",
            "session_id": agy_id,
            "transcript_path": transcript_str,
            "observation": {
                "deferredEnd": observed(TurnOutcome::Completed).result
            },
        }))
        .unwrap();
        ipc_event(&state, pause).await;
        state.antigravity_trees.park_for_test(agy_id);
        state.antigravity_trees.park_for_test(orphan_id);
        assert!(state.antigravity_trees.is_paused(agy_id));
        assert!(state.antigravity_trees.is_paused(orphan_id));

        // 3. Simulate > TASK_STALE (2h) waiting overnight while daemon keepalive ticks run.
        //    Also verify an ended independent session whose request stays registered does NOT
        //    keep refreshing its paused tree state.
        let ended_id = "55555555-5555-4555-8555-555555555555";
        state
            .agents
            .upsert_working(AgentKind::Antigravity, ended_id, None, None);
        let mut ended_task = task(ended_id, false);
        ended_task.agent_kind = Some("antigravity".into());
        let (ended_entry, _ended_rx, ended_sup) = submit(&state, ended_task);
        assert!(!ended_sup);
        state.antigravity_trees.park_for_test(ended_id);
        let ended_evt = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "session-end",
            "session_id": ended_id,
        }))
        .unwrap();
        ipc_event(&state, ended_evt).await;
        assert!(!state
            .agents
            .has_active_session(AgentKind::Antigravity, ended_id));

        let stale = crate::daemon::server_impl::antigravity_tree::TASK_STALE_FOR_TEST;
        state
            .antigravity_trees
            .age_for_test(stale - Duration::from_secs(10));
        crate::daemon::server_impl::refresh_in_flight_keepalive(&state);
        state
            .antigravity_trees
            .age_for_test(Duration::from_secs(20));
        crate::daemon::server_impl::antigravity_tree::sweep(&state);

        // In-flight AskHuman keeps active paused + parked tasks alive; orphan and ended expire.
        assert!(
            state.antigravity_trees.is_paused(agy_id),
            "in-flight AskHuman must keep Antigravity paused state alive past TASK_STALE"
        );
        assert!(state.antigravity_trees.parked_on_tasks(agy_id));
        assert!(
            !state.antigravity_trees.is_paused(orphan_id),
            "orphaned paused state without an in-flight request must expire after TASK_STALE"
        );
        assert!(!state.antigravity_trees.parked_on_tasks(orphan_id));
        assert!(
            !state.antigravity_trees.is_paused(ended_id),
            "ended session paused state must expire even if an independent request remains"
        );
        state.registry.remove(&ended_entry.request_id);

        // 4. Supervisor approves end via reply, and request bookkeeping removes the entry.
        let replied = answer(&state, &entry.request_id, json!({"approveEnd": true}));
        assert_eq!(replied["ok"], true, "{replied}");
        assert!(entry.coordinator.is_finalizing());
        state.registry.remove(&entry.request_id);
        assert!(!state
            .registry
            .in_flight_agent_session_ids()
            .contains(&agy_id.to_string()));

        // 5. Child wakes on `<SYSTEM_MESSAGE>`: PreInvocation(0) must keep turn_gen and approved_end.
        let wakeup = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-start",
            "session_id": agy_id,
            "prompt_sha256": "hash-overnight",
            "transcript_path": transcript_str,
        }))
        .unwrap();
        ipc_event(&state, wakeup).await;
        let mid = state
            .agents
            .active_record(AgentKind::Antigravity, agy_id)
            .unwrap();
        assert_eq!(mid.turn_gen, gen_after_start);
        assert!(mid.approved_end.is_some());

        // 6. Final `Stop(fullyIdle=true)` arms `due_at`.
        let end = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "antigravity",
            "event": "turn-end",
            "session_id": agy_id,
            "transcript_path": transcript_str,
            "observation": {
                "result": {"outcome": "completed", "at": 0}
            },
        }))
        .unwrap();
        ipc_event(&state, end).await;
        let settled = state
            .agents
            .active_record(AgentKind::Antigravity, agy_id)
            .unwrap();
        assert_eq!(settled.state, AgentState::Idle);
        let armed = settled
            .approved_end
            .expect("approved_end must survive >TASK_STALE wait and arm due_at");
        assert_eq!(armed.turn_gen, gen_after_start);
        assert_eq!(armed.due_at, Some(armed.completed_at.unwrap() + 600));
    }

    #[tokio::test]
    async fn codex_shared_app_server_stale_launch_id_binds_new_spawn_without_poisoning_others() {
        isolated!(codex_shared_app_server_stale_launch_id_binds_new_spawn_without_poisoning_others);
        use crate::agents::detect::PidResolution;
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let shared_pid = 99_001;
        let stale_launch = "11111111-1111-4111-8111-111111111111";
        let fresh_launch = "22222222-2222-4222-8222-222222222222";
        let wt_a = dir.path().join("wt-codex-a");
        std::fs::create_dir_all(&wt_a).unwrap();
        let wt_a_canon = std::fs::canonicalize(&wt_a)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let task = "Fix shared Codex app-server launch binding";
        let task_sha = format!("{:x}", Sha256::digest(task.as_bytes()));

        // Earlier Codex launch already claimed `stale_launch`.
        state.agents.upsert_working(
            AgentKind::Codex,
            "old-child",
            None,
            Some(wt_a_canon.clone()),
        );
        assert!(state.agents.set_launch_id("old-child", stale_launch));

        // Reserve then arm a fresh Codex collab spawn in `wt_a`.
        let rex_block = OwnedRexBlock {
            server: None,
            session_id: "rex".into(),
            window_id: "win-1".into(),
            block_id: "block-fresh".into(),
            parent_window_id: Some("win-1".into()),
            parent_block_id: Some("master".into()),
            dedicated_window: false,
            launch_id: fresh_launch.into(),
        };
        let entry = PendingSpawn {
            agent: AgentKind::Codex,
            permission: SpawnPermission::AgentDefault,
            cwd: wt_a_canon.clone(),
            task_sha256: task_sha.clone(),
            min_session_seq: state.agents.next_seq(),
            armed: false,
            parent_kind: Some(PARENT),
            parent_session_id: Some(SID.into()),
            spawn_label: Some("codex-track".into()),
            title: None,
            spawn_depth: 1,
            supervisor: Some((PARENT, SID.into())),
            placement_label: Some("Rex · split".into()),
            terminal: Some("rex".into()),
            keep_open: false,
            process_ownership: Some(LaunchProcessOwnership {
                launch_id: fresh_launch.into(),
                has_wrapper: true,
                ctrl_socket_path: None,
            }),
            rex: Some(rex_block),
            created_at: Instant::now(),
            waiting_trust: false,
            resolved_session: None,
        };
        state
            .pending_spawns
            .lock()
            .unwrap()
            .reserve("audit-key".into(), entry)
            .unwrap();

        // Before `arm()`, an un-armed reservation must not be matched by content hash.
        state.agents.cache_pid_resolution_for_test(
            "premature-child",
            shared_pid,
            PidResolution::SharedHost,
        );
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": "premature-child",
                "hint_pid": shared_pid,
                "cwd": wt_a_canon,
                "launch_id": stale_launch,
                "prompt_sha256": task_sha,
            }))
            .unwrap(),
        )
        .await;
        assert!(
            !state
                .agents
                .active_record(AgentKind::Codex, "premature-child")
                .unwrap()
                .spawned_by_collab
        );

        state
            .pending_spawns
            .lock()
            .unwrap()
            .arm("audit-key", fresh_launch)
            .unwrap();

        // A dedicated (non-SharedHost) session without LAUNCH_ID_ENV must not hijack the
        // armed spawn by prompt hash alone.
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": "dedicated-unrelated",
                "pid": 4242,
                "cwd": wt_a_canon,
                "prompt_sha256": task_sha,
            }))
            .unwrap(),
        )
        .await;
        assert!(
            !state
                .agents
                .active_record(AgentKind::Codex, "dedicated-unrelated")
                .unwrap()
                .spawned_by_collab
        );

        // Shared app-server fires SessionStart and UserPromptSubmit carrying stale_launch.
        state.agents.cache_pid_resolution_for_test(
            "fresh-codex-child",
            shared_pid,
            PidResolution::SharedHost,
        );
        let session_start = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "codex",
            "event": "session-start",
            "session_id": "fresh-codex-child",
            "hint_pid": shared_pid,
            "cwd": wt_a_canon,
            "launch_id": stale_launch,
        }))
        .unwrap();
        ipc_event(&state, session_start).await;

        let turn_start = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "codex",
            "event": "turn-start",
            "session_id": "fresh-codex-child",
            "hint_pid": shared_pid,
            "cwd": wt_a_canon,
            "launch_id": stale_launch,
            "prompt_sha256": task_sha,
        }))
        .unwrap();
        ipc_event(&state, turn_start).await;

        let child = state
            .agents
            .active_record(AgentKind::Codex, "fresh-codex-child")
            .expect("fresh codex child registered");
        assert!(child.spawned_by_collab);
        assert_eq!(child.parent_session_id.as_deref(), Some(SID));
        assert_eq!(child.supervisor_session_id.as_deref(), Some(SID));
        assert_eq!(child.spawn_label.as_deref(), Some("codex-track"));
        assert_eq!(child.spawn_depth, Some(1));
        assert_eq!(child.placement_label.as_deref(), Some("Rex · split"));
        assert_eq!(child.launch_id.as_deref(), Some(fresh_launch));
        assert_eq!(child.terminal.as_deref(), Some("rex"));

        // A later ordinary user session on the same shared app-server inherits stale_launch
        // and must stay completely unbound and unpoisoned.
        state.agents.cache_pid_resolution_for_test(
            "ordinary-user-codex",
            shared_pid,
            PidResolution::SharedHost,
        );
        let user_turn = serde_json::from_value(json!({
            "type": "agentEvent",
            "agent": "codex",
            "event": "turn-start",
            "session_id": "ordinary-user-codex",
            "hint_pid": shared_pid,
            "cwd": wt_a_canon,
            "launch_id": stale_launch,
            "prompt_sha256": format!("{:x}", Sha256::digest(b"unrelated user question")),
        }))
        .unwrap();
        ipc_event(&state, user_turn).await;

        let user = state
            .agents
            .active_record(AgentKind::Codex, "ordinary-user-codex")
            .expect("ordinary user codex registered");
        assert!(!user.spawned_by_collab);
        assert_eq!(user.parent_session_id, None);
        assert_eq!(user.supervisor_session_id, None);
        assert_eq!(user.launch_id, None);
    }

    #[tokio::test]
    async fn codex_shared_app_server_isolates_concurrent_spawns_and_ordinary_sessions() {
        isolated!(codex_shared_app_server_isolates_concurrent_spawns_and_ordinary_sessions);
        use crate::agents::detect::PidResolution;
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let shared_pid = 99_100;
        let stale_launch = "aaaaaaaa-1111-4111-8111-111111111111";
        let launch_a = "bbbbbbbb-2222-4222-8222-222222222222";
        let launch_b = "cccccccc-3333-4333-8333-333333333333";
        let launch_x = "dddddddd-4444-4444-8444-444444444444";
        let launch_y = "eeeeeeee-5555-4555-8555-555555555555";
        let launch_trust = "ffffffff-6666-4666-8666-666666666666";

        let wt_a = dir.path().join("wt-a");
        let wt_b = dir.path().join("wt-b");
        let wt_same = dir.path().join("wt-same");
        for path in [&wt_a, &wt_b, &wt_same] {
            std::fs::create_dir_all(path).unwrap();
        }
        let canon = |p: &std::path::Path| {
            std::fs::canonicalize(p)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        let wt_a = canon(&wt_a);
        let wt_b = canon(&wt_b);
        let wt_same = canon(&wt_same);
        let hash = |s: &str| format!("{:x}", Sha256::digest(s.as_bytes()));

        // Pre-existing ordinary session in wt_a started BEFORE any pending spawn.
        state.agents.cache_pid_resolution_for_test(
            "preexisting-user",
            shared_pid,
            PidResolution::SharedHost,
        );
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "session-start",
                "session_id": "preexisting-user",
                "hint_pid": shared_pid,
                "cwd": wt_a,
                "launch_id": stale_launch,
            }))
            .unwrap(),
        )
        .await;

        // Arm two concurrent spawns in different worktrees with the EXACT SAME prompt,
        // plus two concurrent spawns in the SAME worktree with different prompts,
        // plus one pending spawn waiting at a trust prompt.
        let arm_codex = |id: &str, cwd: &str, label: &str, task: &str, terminal: &str| {
            let rex = (terminal == "rex").then(|| OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: "win".into(),
                block_id: format!("blk-{label}"),
                parent_window_id: Some("win".into()),
                parent_block_id: Some("master".into()),
                dedicated_window: false,
                launch_id: id.into(),
            });
            let entry = PendingSpawn {
                agent: AgentKind::Codex,
                permission: SpawnPermission::AgentDefault,
                cwd: cwd.into(),
                task_sha256: hash(task),
                min_session_seq: state.agents.next_seq(),
                armed: true,
                parent_kind: Some(PARENT),
                parent_session_id: Some(SID.into()),
                spawn_label: Some(label.into()),
                title: None,
                spawn_depth: 1,
                supervisor: Some((PARENT, SID.into())),
                placement_label: Some(format!("{terminal} · split")),
                terminal: Some(terminal.into()),
                keep_open: false,
                process_ownership: None,
                rex,
                created_at: Instant::now(),
                waiting_trust: false,
                resolved_session: None,
            };
            state
                .pending_spawns
                .lock()
                .unwrap()
                .reserve(id.into(), entry)
                .unwrap();
        };

        arm_codex(launch_a, &wt_a, "worker-a", "shared task text", "rex");
        arm_codex(launch_b, &wt_b, "worker-b", "shared task text", "rex");
        arm_codex(launch_x, &wt_same, "worker-x", "task X", "apple-terminal");
        arm_codex(launch_y, &wt_same, "worker-y", "task Y", "rex");
        arm_codex(launch_trust, &wt_a, "trust-child", "gated task", "rex");

        // 1. Pre-existing user session submitting the exact same prompt in wt_a must NOT
        //    hijack launch_a (seq < min_session_seq) and must not be poisoned by stale_launch.
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": "preexisting-user",
                "hint_pid": shared_pid,
                "cwd": wt_a,
                "launch_id": stale_launch,
                "prompt_sha256": hash("shared task text"),
            }))
            .unwrap(),
        )
        .await;
        let pre = state
            .agents
            .active_record(AgentKind::Codex, "preexisting-user")
            .unwrap();
        assert!(!pre.spawned_by_collab);
        assert_eq!(pre.launch_id, None);

        // 2. Brand-new ordinary user session in wt_a even carrying `launch_trust` via the
        //    shared app-server env must NOT hijack `launch_trust` on SessionStart or with an
        //    unrelated prompt on TurnStart.
        state.agents.cache_pid_resolution_for_test(
            "new-ordinary-user",
            shared_pid,
            PidResolution::SharedHost,
        );
        for (event, prompt) in [
            ("session-start", None),
            ("turn-start", Some(hash("ordinary user prompt"))),
        ] {
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": event,
                    "session_id": "new-ordinary-user",
                    "hint_pid": shared_pid,
                    "cwd": wt_a,
                    "launch_id": launch_trust,
                    "prompt_sha256": prompt,
                }))
                .unwrap(),
            )
            .await;
        }
        let ordinary = state
            .agents
            .active_record(AgentKind::Codex, "new-ordinary-user")
            .unwrap();
        assert!(!ordinary.spawned_by_collab);
        assert_eq!(ordinary.parent_session_id, None);
        assert_eq!(ordinary.launch_id, None);

        // 3. Concurrent spawns arrive out of order: worker-b (stale env), worker-a (no env),
        //    worker-y (stale env), worker-x (no env), and trust-child (after user confirmed).
        let fire = |sid: &str, cwd: &str, env_launch: Option<&str>, task: &str| {
            state
                .agents
                .cache_pid_resolution_for_test(sid, shared_pid, PidResolution::SharedHost);
            let s_start = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "session-start",
                "session_id": sid,
                "hint_pid": shared_pid,
                "cwd": cwd,
                "launch_id": env_launch,
            }))
            .unwrap();
            let t_start = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": sid,
                "hint_pid": shared_pid,
                "cwd": cwd,
                "launch_id": env_launch,
                "prompt_sha256": hash(task),
            }))
            .unwrap();
            (s_start, t_start)
        };

        for (sid, cwd, env_launch, task) in [
            (
                "child-b",
                wt_b.as_str(),
                Some(stale_launch),
                "shared task text",
            ),
            ("child-a", wt_a.as_str(), None, "shared task text"),
            ("child-y", wt_same.as_str(), Some(stale_launch), "task Y"),
            ("child-x", wt_same.as_str(), None, "task X"),
            (
                "child-trust",
                wt_a.as_str(),
                Some(stale_launch),
                "gated task",
            ),
        ] {
            let (s_start, t_start) = fire(sid, cwd, env_launch, task);
            ipc_event(&state, s_start).await;
            // Must not bind or inherit stale launch_id on SessionStart under SharedHost.
            let mid = state.agents.active_record(AgentKind::Codex, sid).unwrap();
            assert!(!mid.spawned_by_collab, "{sid} bound prematurely");
            assert_eq!(mid.launch_id, None, "{sid} poisoned on SessionStart");
            ipc_event(&state, t_start).await;
        }

        for (sid, expected_launch, expected_label, expected_terminal) in [
            ("child-a", launch_a, "worker-a", "rex"),
            ("child-b", launch_b, "worker-b", "rex"),
            ("child-x", launch_x, "worker-x", "apple-terminal"),
            ("child-y", launch_y, "worker-y", "rex"),
            ("child-trust", launch_trust, "trust-child", "rex"),
        ] {
            let rec = state.agents.active_record(AgentKind::Codex, sid).unwrap();
            assert!(rec.spawned_by_collab, "{sid}");
            assert_eq!(rec.parent_session_id.as_deref(), Some(SID), "{sid}");
            assert_eq!(rec.supervisor_session_id.as_deref(), Some(SID), "{sid}");
            assert_eq!(rec.spawn_label.as_deref(), Some(expected_label), "{sid}");
            assert_eq!(rec.launch_id.as_deref(), Some(expected_launch), "{sid}");
            assert_eq!(rec.terminal.as_deref(), Some(expected_terminal), "{sid}");
        }
        assert_eq!(
            wait_for_spawn(&state, launch_a).await.as_deref(),
            Some("child-a")
        );
        assert_eq!(
            wait_for_spawn(&state, launch_b).await.as_deref(),
            Some("child-b")
        );
    }

    #[tokio::test]
    async fn codex_shared_app_server_handles_fast_hook_before_placement_and_pending_launch() {
        isolated!(codex_shared_app_server_handles_fast_hook_before_placement_and_pending_launch);
        use crate::agents::detect::PidResolution;
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let shared_pid = 99_200;
        let stale_launch = "11111111-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let fast_launch = "22222222-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let task_launch = "33333333-cccc-4ccc-8ccc-cccccccccccc";
        let wt = std::fs::canonicalize(dir.path())
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let fast_task = "fast child before placement returns";
        let fast_sha = format!("{:x}", Sha256::digest(fast_task.as_bytes()));

        // Order B: PendingSpawn armed before placement_label/terminal/rex arrive.
        let pending = PendingSpawn {
            agent: AgentKind::Codex,
            permission: SpawnPermission::AgentDefault,
            cwd: wt.clone(),
            task_sha256: fast_sha.clone(),
            min_session_seq: state.agents.next_seq(),
            armed: true,
            parent_kind: Some(PARENT),
            parent_session_id: Some(SID.into()),
            spawn_label: Some("fast".into()),
            title: None,
            spawn_depth: 1,
            supervisor: Some((PARENT, SID.into())),
            placement_label: None,
            terminal: None,
            keep_open: false,
            process_ownership: None,
            rex: None,
            created_at: Instant::now(),
            waiting_trust: false,
            resolved_session: None,
        };
        state
            .pending_spawns
            .lock()
            .unwrap()
            .reserve(fast_launch.into(), pending)
            .unwrap();

        state.agents.cache_pid_resolution_for_test(
            "fast-child",
            shared_pid,
            PidResolution::SharedHost,
        );
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": "fast-child",
                "hint_pid": shared_pid,
                "cwd": wt,
                "launch_id": stale_launch,
                "prompt_sha256": fast_sha,
            }))
            .unwrap(),
        )
        .await;

        // Even before placement returns, launch_id is bound to fast_launch (never stale_launch).
        let mid = state
            .agents
            .active_record(AgentKind::Codex, "fast-child")
            .unwrap();
        assert_eq!(mid.launch_id.as_deref(), Some(fast_launch));
        assert!(!mid.spawned_by_collab);

        // Fast child finishes its turn before terminal placement completes.
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-end",
                "session_id": "fast-child",
                "hint_pid": shared_pid,
                "cwd": wt,
                "launch_id": stale_launch,
            }))
            .unwrap(),
        )
        .await;

        // Now terminal placement finishes and binds the resolved session, publishing the
        // completion notice that arrived before supervision was attached.
        {
            let mut routing = state.collab_supervision.routing.lock().unwrap();
            let mut pending = state.pending_spawns.lock().unwrap();
            let p = pending.0.get_mut(fast_launch).unwrap();
            p.placement_label = Some("Rex · dock".into());
            p.terminal = Some("rex".into());
            p.rex = Some(OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: "win".into(),
                block_id: "blk-fast".into(),
                parent_window_id: Some("win".into()),
                parent_block_id: Some("master".into()),
                dedicated_window: false,
                launch_id: fast_launch.into(),
            });
            let (kind, sid, generation) = p.resolved_session.clone().unwrap();
            assert!(p.bind(&state, &sid, generation));
            drop(pending);
            replay_settled_turn_end_under_routing(&state, &mut routing, kind, &sid);
        }
        let bound = state
            .agents
            .active_record(AgentKind::Codex, "fast-child")
            .unwrap();
        assert!(bound.spawned_by_collab);
        assert_eq!(bound.parent_session_id.as_deref(), Some(SID));
        assert_eq!(bound.placement_label.as_deref(), Some("Rex · dock"));
        assert_eq!(bound.terminal.as_deref(), Some("rex"));
        assert_eq!(bound.launch_id.as_deref(), Some(fast_launch));
        let notices = state.collab_supervision.notices(&(PARENT, SID.into()));
        assert!(
            notices.iter().any(|n| n.child_session_id == "fast-child"),
            "expected missed TurnEnd notice after Order B placement"
        );

        // Non-collab PendingLaunchWatch under SharedHost also recovers the true launch_id
        // via (Codex, cwd, prompt_sha256) without adopting stale_launch.
        let standalone_task = "standalone task from new task window";
        let standalone_sha = format!("{:x}", Sha256::digest(standalone_task.as_bytes()));
        let pre_watch_sid = "preexisting-before-watch";
        state.agents.cache_pid_resolution_for_test(
            pre_watch_sid,
            shared_pid,
            PidResolution::SharedHost,
        );
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "session-start",
                "session_id": pre_watch_sid,
                "hint_pid": shared_pid,
                "cwd": wt,
            }))
            .unwrap(),
        )
        .await;

        let min_watch_seq = state.agents.next_seq();
        state.pending_launches.lock().unwrap().push(
            crate::daemon::server_impl::PendingLaunchWatch {
                id: task_launch.into(),
                channel: None,
                ios: None,
                kind: AgentKind::Codex,
                cwd: wt.clone(),
                task_sha256: standalone_sha.clone(),
                source_session_id: None,
                min_session_seq: min_watch_seq,
                created_at: now_secs(),
            },
        );

        // A pre-existing session submitting the same prompt must not steal the new watch.
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": pre_watch_sid,
                "hint_pid": shared_pid,
                "cwd": wt,
                "launch_id": stale_launch,
                "prompt_sha256": standalone_sha,
            }))
            .unwrap(),
        )
        .await;
        assert_eq!(
            state
                .agents
                .active_record(AgentKind::Codex, pre_watch_sid)
                .unwrap()
                .launch_id,
            None
        );

        state.agents.cache_pid_resolution_for_test(
            "standalone-codex",
            shared_pid,
            PidResolution::SharedHost,
        );
        ipc_event(
            &state,
            serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": "standalone-codex",
                "hint_pid": shared_pid,
                "cwd": wt,
                "launch_id": stale_launch,
                "prompt_sha256": standalone_sha,
            }))
            .unwrap(),
        )
        .await;
        let standalone = state
            .agents
            .active_record(AgentKind::Codex, "standalone-codex")
            .unwrap();
        assert_eq!(standalone.launch_id.as_deref(), Some(task_launch));
        assert!(!standalone.spawned_by_collab);
    }
}

fn permission_confirm_task(
    agent_kind: &str,
    session_id: &str,
    tool: &str,
    summary: &str,
    permission_mode: &str,
) -> crate::ipc::ConfirmTask {
    use crate::confirm::ActionRole;
    use crate::models::{
        ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmFieldKind, ConfirmPresentation,
        ConfirmSpec,
    };
    let field = |id: &str, value: &str| ConfirmField {
        id: id.into(),
        label: id.into(),
        value: value.into(),
        kind: ConfirmFieldKind::Text,
    };
    crate::ipc::ConfirmTask {
        development: None,
        caller_cwd: Some("/tmp/proj".into()),
        spec: ConfirmSpec {
            title: format!("Allow {tool}?"),
            context: vec![
                field("agent", agent_kind),
                field("project", "SampleApp"),
                field("workspace", "/tmp/proj"),
                field("tool", tool),
                field("permission_mode", permission_mode),
                field("created_at", "12:00:00"),
            ],
            detail: ConfirmDetail {
                summary: summary.into(),
                body_md: String::new(),
            },
            choices: vec![
                ConfirmChoice {
                    id: "allow".into(),
                    label: "Allow".into(),
                    description: String::new(),
                    role: ActionRole::Primary,
                    variant: None,
                },
                ConfirmChoice {
                    id: "deny".into(),
                    label: "Deny".into(),
                    description: String::new(),
                    role: ActionRole::Destructive,
                    variant: None,
                },
            ],
            presentation: ConfirmPresentation::SingleSelectSubmit {
                input: None,
                submit_label: "Submit".into(),
                default_action_id: None,
            },
            dismiss_action_id: "deny".into(),
        },
        popup_edit: None,
        source: "Permission".into(),
        lang: "en".into(),
        project: "/tmp/proj".into(),
        agent_kind: agent_kind.into(),
        agent_session_id: session_id.into(),
        caller_pid: 0,
        memory: None,
    }
}

#[tokio::test]
async fn pending_human_approvals_surface_live_without_waking_or_mixing_gui() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    // Register a Claude child supervised by SID and an unrelated Claude session.
    state
        .agents
        .upsert_working(AgentKind::Claude, "child-a", None, None);
    state
        .agents
        .set_supervisor(AgentKind::Claude, "child-a", PARENT, SID)
        .unwrap();
    state
        .agents
        .upsert_working(AgentKind::Claude, "unrelated", None, None);

    let (perm, _rx1) = state
        .registry
        .create_confirm(
            permission_confirm_task("claude", "child-a", "Bash", "Run cargo test", "default"),
            Some("child-a".into()),
        )
        .unwrap();
    let (collab_confirm, _rx2) = state
        .registry
        .create_collab_confirm(
            permission_confirm_task("pi", "first", "Spawn child", "Spawn codex", "default"),
            None,
            Some("first".into()),
            Duration::from_secs(60),
        )
        .unwrap();
    let (trust_confirm, _rx3) = state
        .registry
        .create_collab_confirm(
            permission_confirm_task(
                "pi",
                "second",
                "Workspace trust",
                "Trust /tmp/proj",
                crate::integrations::workspace_trust::WORKSPACE_TRUST_PERMISSION_MODE,
            ),
            None,
            Some("second".into()),
            Duration::from_secs(60),
        )
        .unwrap();
    let (_other_perm, _rx4) = state
        .registry
        .create_confirm(
            permission_confirm_task("claude", "unrelated", "Bash", "Private cmd", "default"),
            Some("unrelated".into()),
        )
        .unwrap();

    // Confirm entries must never wake an idle supervisor or enqueue inbox notices/pointers.
    assert!(state
        .collab_supervision
        .notices(&(PARENT, SID.into()))
        .is_empty());
    assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
    assert!(
        gui_read_supervisor_inbox(&state, PARENT, SID)["items"]
            .as_array()
            .unwrap()
            .is_empty(),
        "ConfirmEntry must never be mixed into Desktop gui_read_supervisor_inbox"
    );

    let snapshot = state.agents.snapshot();
    let rows = snapshot.as_array().unwrap();
    let listed = list(&state, &caller(), rows, false, false, None, 50);
    let sessions = listed["sessions"].as_array().unwrap();
    let child_a_row = sessions
        .iter()
        .find(|s| s["sessionId"] == "child-a")
        .unwrap();
    assert_eq!(child_a_row["quiescence"], "waitingHuman");
    assert_eq!(child_a_row["pendingApproval"]["reqId"], perm.request_id);
    assert_eq!(child_a_row["pendingApproval"]["kind"], "permission");
    assert_eq!(child_a_row["pendingApproval"]["tool"], "Bash");
    assert_eq!(child_a_row["pendingApproval"]["summary"], "Run cargo test");
    let first_row = sessions.iter().find(|s| s["sessionId"] == "first").unwrap();
    assert_eq!(first_row["pendingApproval"]["kind"], "collab");
    let second_row = sessions
        .iter()
        .find(|s| s["sessionId"] == "second")
        .unwrap();
    assert_eq!(second_row["pendingApproval"]["kind"], "workspaceTrust");
    let unrelated_row = sessions
        .iter()
        .find(|s| s["sessionId"] == "unrelated")
        .unwrap();
    assert!(
        unrelated_row.get("pendingApproval").is_none(),
        "Agent list should not expose pendingApproval for unsupervised sessions"
    );

    // HumanScript sees pendingApproval for all visible confirms in list.
    let human_listed = list(
        &state,
        &VerifiedCaller::HumanScript,
        rows,
        false,
        false,
        None,
        50,
    );
    let human_unrelated = human_listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == "unrelated")
        .unwrap();
    assert!(human_unrelated["pendingApproval"].is_object());

    // `agents read` surfaces pendingApproval live.
    let raw_child_a = rows.iter().find(|r| r["sessionId"] == "child-a").unwrap();
    let read_view = read(&state, rows, raw_child_a, None, None, false)
        .await
        .unwrap();
    assert_eq!(read_view["status"]["quiescence"], "waitingHuman");
    assert_eq!(read_view["pendingApproval"]["reqId"], perm.request_id);
    assert_eq!(read_view["pendingApproval"]["kind"], "permission");
    assert_eq!(read_view["pendingApproval"]["tool"], "Bash");

    // `agents inbox` surfaces read-only pendingHumanApprovals separately from items & notices.
    let view = inbox(&state, &caller(), None, false, false);
    assert_eq!(view["items"], json!([]));
    assert_eq!(view["notices"], json!([]));
    let approvals = view["pendingHumanApprovals"].as_array().unwrap();
    assert_eq!(approvals.len(), 3);
    assert_eq!(approvals[0]["reqId"], perm.request_id);
    assert_eq!(approvals[0]["kind"], "permission");
    assert_eq!(approvals[0]["tool"], "Bash");
    assert_eq!(approvals[0]["childKind"], "claude");
    assert_eq!(approvals[0]["childSessionId"], "child-a");
    assert!(approvals[0]["childRef"].is_string());
    assert_eq!(approvals[1]["reqId"], collab_confirm.request_id);
    assert_eq!(approvals[1]["kind"], "collab");
    assert_eq!(approvals[2]["reqId"], trust_confirm.request_id);
    assert_eq!(approvals[2]["kind"], "workspaceTrust");

    // Calling `agents reply` on any live visible ConfirmEntry fails explicitly.
    for confirm_id in [
        &perm.request_id,
        &collab_confirm.request_id,
        &trust_confirm.request_id,
    ] {
        let refused = answer(&state, confirm_id, json!({"message": "approve"}));
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["code"], "permissionApprovalHumanOnly");
        assert_eq!(refused["requestId"], *confirm_id);
    }
    assert!(!perm.coordinator.is_terminal());

    // Removing the confirms clears visibility immediately with zero stale notices.
    state.registry.remove_confirm(&perm.request_id);
    state.registry.remove_confirm(&collab_confirm.request_id);
    state.registry.remove_confirm(&trust_confirm.request_id);
    let after_inbox = inbox(&state, &caller(), None, false, false);
    assert_eq!(after_inbox["pendingHumanApprovals"], json!([]));
    assert_eq!(after_inbox["notices"], json!([]));
    let after_read = read(&state, rows, raw_child_a, None, None, false)
        .await
        .unwrap();
    assert!(after_read.get("pendingApproval").is_none());
    assert_eq!(after_read["status"]["quiescence"], "working");
}

#[tokio::test]
async fn pairing_and_dev_relay_confirms_are_excluded_from_supervisor_visibility() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Claude, "child-dev", None, None);
    state
        .agents
        .set_supervisor(AgentKind::Claude, "child-dev", PARENT, SID)
        .unwrap();

    let mut dev_task =
        permission_confirm_task("claude", "child-dev", "Bash", "Dev relay", "default");
    dev_task.development = Some(Box::new(
        crate::development::verification::VerificationInfo {
            id: "dev-1".into(),
            worktree: std::path::PathBuf::from("/tmp/wt"),
            build: crate::development::build::BuildInfo {
                version: 1,
                worktree: std::path::PathBuf::from("/tmp/wt"),
                binary: std::path::PathBuf::from("/tmp/wt/AskHuman"),
                source_fingerprint: "src".into(),
                binary_fingerprint: "bin".into(),
                git_commit: None,
                created_at_ms: 0,
            },
            delivery: crate::development::verification::Delivery::Local,
            relay: true,
            local_popup: false,
            test_profile: None,
            diagnostics: None,
        },
    ));
    let (dev_entry, _rx1) = state.registry.create_confirm(dev_task, None).unwrap();

    let claim = crate::ios::gateway::MacPairingRequest {
        ticket_id: "pair-1".into(),
        claim_id: "claim-1".into(),
        mac_id: "mac-1".into(),
        mac_name: "PeerMac".into(),
        sas: "654321".into(),
        expires_at_ms: (crate::perf::now_ms() as i64) + 60_000,
    };
    let (pair_entry, _rx2) = state
        .registry
        .pairing_approval(&claim, "en")
        .unwrap()
        .unwrap();

    let snapshot = state.agents.snapshot();
    let rows = snapshot.as_array().unwrap();
    let listed = list(&state, &caller(), rows, false, false, None, 50);
    let row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == "child-dev")
        .unwrap();
    assert!(row.get("pendingApproval").is_none());
    let read_view = read(
        &state,
        rows,
        rows.iter().find(|r| r["sessionId"] == "child-dev").unwrap(),
        None,
        None,
        false,
    )
    .await
    .unwrap();
    assert!(read_view.get("pendingApproval").is_none());
    let inbox_view = inbox(&state, &caller(), None, false, false);
    assert_eq!(inbox_view["pendingHumanApprovals"], json!([]));

    // Pairing and dev relay confirms must not leak via permissionApprovalHumanOnly.
    assert_eq!(
        answer(&state, &dev_entry.request_id, json!({"message": "ok"}))["code"],
        "notSupervisor"
    );
    assert_eq!(
        answer(&state, &pair_entry.request_id, json!({"message": "ok"}))["code"],
        "notSupervisor"
    );
}

#[tokio::test]
async fn wait_target_edge_triggers_on_unseen_confirm_and_blocks_without_busy_spin() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Claude, "child-w", None, None);
    state
        .agents
        .set_supervisor(AgentKind::Claude, "child-w", PARENT, SID)
        .unwrap();

    let (c1, _rx1) = state
        .registry
        .create_confirm(
            permission_confirm_task("claude", "child-w", "Bash", "Run step 1", "default"),
            Some("child-w".into()),
        )
        .unwrap();

    // 1. First wait on unseen confirm wakes immediately with structured waitingHuman payload.
    let first_wait = wait(&state, &caller(), Some("claude:child-w".into()), false, 5)
        .await
        .unwrap();
    assert_eq!(first_wait["ok"], true);
    assert_eq!(first_wait["timedOut"], false);
    assert_eq!(first_wait["status"], "waitingHuman");
    assert_eq!(first_wait["waitingReason"], "humanApproval");
    assert_eq!(first_wait["pendingApproval"]["reqId"], c1.request_id);
    assert_eq!(
        first_wait["session"]["pendingApproval"]["reqId"],
        c1.request_id
    );

    // 2. Second wait on the same already-seen confirm must NOT return immediately; it wakes
    //    only when a new confirm arrives.
    let state2 = state.clone();
    let second_task = tokio::spawn(async move {
        wait(&state2, &caller(), Some("claude:child-w".into()), false, 5)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !second_task.is_finished(),
        "second wait must not busy-spin on an already-seen confirm"
    );

    state.registry.remove_confirm(&c1.request_id);
    let (c2, _rx2) = state
        .registry
        .create_confirm(
            permission_confirm_task("claude", "child-w", "Write", "Write file", "default"),
            Some("child-w".into()),
        )
        .unwrap();
    state.collab_notify.notify_waiters();

    let second_wait = tokio::time::timeout(Duration::from_secs(2), second_task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second_wait["timedOut"], false);
    assert_eq!(second_wait["status"], "waitingHuman");
    assert_eq!(second_wait["waitingReason"], "humanApproval");
    assert_eq!(second_wait["pendingApproval"]["reqId"], c2.request_id);

    // 3. Third wait on already-seen c2 blocks until c2 resolves and child settles to Idle.
    let state3 = state.clone();
    let third_task = tokio::spawn(async move {
        wait(&state3, &caller(), Some("claude:child-w".into()), false, 5)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(!third_task.is_finished());

    state.registry.remove_confirm(&c2.request_id);
    state.collab_notify.notify_waiters();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !third_task.is_finished(),
        "resolving confirm while child is still Working must keep waiting"
    );

    assert!(state.agents.force_idle("child-w"));
    state.collab_notify.notify_waiters();
    let third_wait = tokio::time::timeout(Duration::from_secs(2), third_task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(third_wait["timedOut"], false);
    assert_eq!(third_wait["session"]["status"]["quiescence"], "idle");
    assert!(third_wait.get("pendingApproval").is_none());

    // 4. Timeout while blocked on an already-seen confirm returns current snapshot + approval.
    state
        .agents
        .upsert_working(AgentKind::Claude, "child-w", None, None);
    let (c3, _rx3) = state
        .registry
        .create_confirm(
            permission_confirm_task("claude", "child-w", "Bash", "Slow approval", "default"),
            Some("child-w".into()),
        )
        .unwrap();
    let initial_c3 = wait(&state, &caller(), Some("claude:child-w".into()), false, 5)
        .await
        .unwrap();
    assert_eq!(initial_c3["timedOut"], false);
    let timed = wait(&state, &caller(), Some("claude:child-w".into()), false, 1)
        .await
        .unwrap();
    assert_eq!(timed["timedOut"], true);
    assert_eq!(timed["status"], "waitingHuman");
    assert_eq!(timed["waitingReason"], "humanApproval");
    assert_eq!(timed["pendingApproval"]["reqId"], c3.request_id);
    assert_eq!(timed["session"]["pendingApproval"]["reqId"], c3.request_id);
}

#[tokio::test]
async fn wait_any_tracks_waiting_human_prioritizes_supervised_requests_and_avoids_busy_spin() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    // Both children ("first" and "second") are blocked on confirms; "first" also gets an
    // actionable supervised request so we verify priority ordering.
    let (c1, _rx1) = state
        .registry
        .create_collab_confirm(
            permission_confirm_task("pi", "first", "Spawn", "Spawn sub", "default"),
            None,
            Some("first".into()),
            Duration::from_secs(60),
        )
        .unwrap();
    let (c2, _rx2) = state
        .registry
        .create_collab_confirm(
            permission_confirm_task("pi", "second", "Spawn", "Spawn sub 2", "default"),
            None,
            Some("second".into()),
            Duration::from_secs(60),
        )
        .unwrap();
    let (sup_req, _ask_rx, supervised) = submit(&state, task("first", false));
    assert!(supervised);

    // 1. Actionable supervised request wins over unseen confirms without marking confirms seen.
    let w1 = wait(&state, &caller(), None, true, 5).await.unwrap();
    assert_eq!(w1["session"]["status"]["quiescence"], "waitingSupervisor");
    assert_eq!(w1["session"]["pendingRequest"]["reqId"], sup_req.request_id);

    assert_eq!(
        answer(&state, &sup_req.request_id, json!({"options": ["1"]}))["ok"],
        true
    );
    state.registry.remove(&sup_req.request_id);

    // 2. Next two wait --any calls surface unseen confirms c1 then c2 in seq order.
    let w2 = wait(&state, &caller(), None, true, 5).await.unwrap();
    assert_eq!(w2["timedOut"], false);
    assert_eq!(w2["status"], "waitingHuman");
    assert_eq!(w2["waitingReason"], "humanApproval");
    assert_eq!(w2["pendingApproval"]["reqId"], c1.request_id);

    let w3 = wait(&state, &caller(), None, true, 5).await.unwrap();
    assert_eq!(w3["timedOut"], false);
    assert_eq!(w3["status"], "waitingHuman");
    assert_eq!(w3["waitingReason"], "humanApproval");
    assert_eq!(w3["pendingApproval"]["reqId"], c2.request_id);

    // 3. When ALL children are WaitingHuman on already-seen confirms, wait --any must NOT
    //    falsely return noActiveSessions and must NOT busy-spin.
    let state_all_waiting = state.clone();
    let waiting_all = tokio::spawn(async move {
        wait(&state_all_waiting, &caller(), None, true, 5)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !waiting_all.is_finished(),
        "wait --any must block instead of returning noActiveSessions or busy-spinning"
    );

    // Resolve c2 so "second" goes back to Working, then settle "second" to Idle while "first"
    // stays blocked on already-seen c1.
    state.registry.remove_confirm(&c2.request_id);
    state.collab_notify.notify_waiters();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(
        !waiting_all.is_finished(),
        "wait --any must keep waiting while second is Working and first is on already-seen c1"
    );

    assert!(state.agents.force_idle("second"));
    state.collab_notify.notify_waiters();
    let settled = tokio::time::timeout(Duration::from_secs(2), waiting_all)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled["ok"], true);
    assert_eq!(settled["timedOut"], false);
    assert_eq!(settled["session"]["status"]["sessionId"], "second");
    assert_eq!(settled["session"]["status"]["quiescence"], "idle");
}

#[cfg(unix)]
#[tokio::test]
async fn confirm_caller_eof_and_early_write_failure_notify_collab_waiters() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "confirm_caller_eof_and_early_write_failure_notify_collab_waiters",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());

    // 1. Early write failure (client closes read half before ConfirmAccepted can be written).
    {
        let (_client_write, server_read) = tokio::io::duplex(256);
        let (server_write, client_read) = tokio::io::duplex(256);
        drop(client_read);
        let notified = state.collab_notify.notified();
        tokio::pin!(notified);
        let confirm =
            permission_confirm_task("claude", "child-eof", "Bash", "Write fail", "default");
        super::super::handle_submit_confirm(
            confirm,
            Box::new(tokio::io::BufReader::new(server_read)),
            Box::new(server_write),
            &state,
        )
        .await;
        tokio::time::timeout(Duration::from_secs(1), notified)
            .await
            .expect("early ConfirmAccepted write failure must notify collab_notify");
        assert!(state.registry.in_flight_confirm_entries().is_empty());
    }

    // 2. Caller EOF after ConfirmAccepted was written and confirm is live.
    if super::super::has_display() {
        state.config.lock().unwrap().channels.popup.enabled = true;
        let lease = state.popup_inbox.lock().unwrap().start().unwrap();
        let (tx, _popup_rx) = tokio::sync::mpsc::unbounded_channel();
        state
            .popup_inbox
            .lock()
            .unwrap()
            .connect(&lease.token, tx)
            .unwrap();

        let (client_write, server_read) = tokio::io::duplex(256);
        let (server_write, mut client_read) = tokio::io::duplex(4096);
        let state_bg = state.clone();
        let confirm =
            permission_confirm_task("claude", "child-eof", "Bash", "EOF confirm", "default");
        let handler = tokio::spawn(async move {
            super::super::handle_submit_confirm(
                confirm,
                Box::new(tokio::io::BufReader::new(server_read)),
                Box::new(server_write),
                &state_bg,
            )
            .await;
        });
        // Wait until ConfirmAccepted arrives on the client reader so the confirm is live.
        let mut client_buf = tokio::io::BufReader::new(&mut client_read);
        let msg: crate::ipc::ServerMsg = ipc::read_msg(&mut client_buf).await.unwrap().unwrap();
        assert!(matches!(msg, crate::ipc::ServerMsg::ConfirmAccepted { .. }));
        assert_eq!(state.registry.in_flight_confirm_entries().len(), 1);

        let notified = state.collab_notify.notified();
        tokio::pin!(notified);
        // Dropping the client write half triggers caller EOF on the daemon handler.
        drop(client_write);
        tokio::time::timeout(Duration::from_secs(1), notified)
            .await
            .expect("caller EOF on ConfirmEntry must notify collab_notify");
        tokio::time::timeout(Duration::from_secs(1), handler)
            .await
            .unwrap()
            .unwrap();
        assert!(state.registry.in_flight_confirm_entries().is_empty());
    }
}

#[tokio::test]
async fn wait_skips_terminal_confirms_and_supervisors_never_evict_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    // Add a second independent supervisor (sup_b) with its own child.
    state
        .agents
        .upsert_working(AgentKind::Codex, "sup-b", None, None);
    state
        .agents
        .upsert_working(AgentKind::Claude, "child-b", None, None);
    state
        .agents
        .set_supervisor(AgentKind::Claude, "child-b", AgentKind::Codex, "sup-b")
        .unwrap();
    let caller_b = VerifiedCaller::Agent {
        kind: AgentKind::Codex,
        session_id: "sup-b".into(),
        title: None,
    };

    let (cb, _rx_b) = state
        .registry
        .create_confirm(
            permission_confirm_task("claude", "child-b", "Bash", "Run B", "default"),
            Some("child-b".into()),
        )
        .unwrap();
    let w_b = wait(&state, &caller_b, Some("claude:child-b".into()), false, 5)
        .await
        .unwrap();
    assert_eq!(w_b["pendingApproval"]["reqId"], cb.request_id);

    // Concurrent activity on supervisor A (creating/observing/removing confirms) must never
    // evict supervisor B's seen confirmation.
    let (ca1, _rx_a1) = state
        .registry
        .create_collab_confirm(
            permission_confirm_task("pi", "first", "Spawn", "Spawn 1", "default"),
            None,
            Some("first".into()),
            Duration::from_secs(60),
        )
        .unwrap();
    let w_a1 = wait(&state, &caller(), Some("pi:first".into()), false, 5)
        .await
        .unwrap();
    assert_eq!(w_a1["pendingApproval"]["reqId"], ca1.request_id);

    // A second concurrent confirm ca2 while ca1 is STILL open wakes wait with top-level
    // pendingApproval pointing to the newly triggering ca2.
    let (ca2, _rx_a2) = state
        .registry
        .create_collab_confirm(
            permission_confirm_task("pi", "first", "Spawn", "Spawn 2", "default"),
            None,
            Some("first".into()),
            Duration::from_secs(60),
        )
        .unwrap();
    let w_a2 = wait(&state, &caller(), Some("pi:first".into()), false, 5)
        .await
        .unwrap();
    assert_eq!(w_a2["timedOut"], false);
    assert_eq!(w_a2["pendingApproval"]["reqId"], ca2.request_id);
    assert_eq!(w_a2["session"]["pendingApproval"]["reqId"], ca1.request_id);

    // Supervisor B waiting again on child-b must NOT false-wake after supervisor A's waits.
    let state_b = state.clone();
    let caller_b2 = VerifiedCaller::Agent {
        kind: AgentKind::Codex,
        session_id: "sup-b".into(),
        title: None,
    };
    let wait_b_again = tokio::spawn(async move {
        wait(
            &state_b,
            &caller_b2,
            Some("claude:child-b".into()),
            false,
            5,
        )
        .await
        .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !wait_b_again.is_finished(),
        "supervisor A must not evict supervisor B's seen confirms"
    );
    wait_b_again.abort();

    // A confirm that becomes terminal before being removed from confirm_by_id must NOT wake
    // wait as an unseen humanApproval.
    let (ct, _rx_t) = state
        .registry
        .create_collab_confirm(
            permission_confirm_task("pi", "second", "Spawn", "Already cancelled", "default"),
            None,
            Some("second".into()),
            Duration::from_secs(60),
        )
        .unwrap();
    ct.coordinator.cancel();
    assert!(ct.coordinator.is_terminal());
    let state_t = state.clone();
    let wait_terminal = tokio::spawn(async move {
        wait(&state_t, &caller(), Some("pi:second".into()), false, 5)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !wait_terminal.is_finished(),
        "terminal confirm must not spuriously wake wait"
    );
    assert!(state.agents.force_idle("second"));
    state.collab_notify.notify_waiters();
    let settled = tokio::time::timeout(Duration::from_secs(2), wait_terminal)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled["session"]["status"]["quiescence"], "idle");
    assert!(settled.get("pendingApproval").is_none());
}

#[tokio::test]
async fn all_seven_daemon_owned_native_request_ids_bypass_supervision() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    for native_id in [
        "note/test-note-1",
        "cursor-away-report/report-1",
        "failure:pi:first:r1",
        "failure-control:r1",
        "todo-question/todo-1/item-1",
        "cursor-max:check-1",
        "setup-probe:popup:nonce-1",
        "dev-relay:dev-1",
    ] {
        for ask_user_question in [false, true] {
            let mut t = task("first", false);
            t.native_request_id = Some(native_id.into());
            t.ask_user_question = ask_user_question;
            assert!(
                task_supervisor(&state, &t).is_none(),
                "daemon-owned native_request_id {native_id} (ask_user_question={ask_user_question}) must bypass supervision"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_question_adapters_route_to_supervisor_with_pure_payloads_and_clean_escalation() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "native_question_adapters_route_to_supervisor_with_pure_payloads_and_clean_escalation",
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    for (kind, sid) in [
        (AgentKind::Claude, "claude-child"),
        (AgentKind::Dsh, "dsh-child"),
        (AgentKind::Codex, "codex-child"),
    ] {
        state.agents.upsert_working(kind, sid, None, None);
        state.agents.set_supervisor(kind, sid, PARENT, SID).unwrap();
    }

    // 1. Claude AskUserQuestion (bare label match with " · ").
    let mut claude_q = task("claude-child", false);
    claude_q.agent_kind = Some("claude".into());
    claude_q.record_history = true;
    claude_q.message.text.clear();
    claude_q.output_format = OutputFormat::Json;
    claude_q.ask_user_question = true;
    claude_q.native_request_id = None;
    claude_q.questions = vec![Question::new(
        "Framework · Which framework?".into(),
        vec![
            OptionItem::new("React · Widest ecosystem", false),
            OptionItem::new("Vue · Progressive", false),
        ],
    )];
    let (entry, mut rx, supervised) = submit(&state, claude_q);
    assert!(supervised);
    assert_eq!(
        answer(&state, &entry.request_id, json!({"options": ["React"]}))["ok"],
        true
    );
    let out = rx.recv().await.unwrap();
    let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        parsed["answers"][0]["selected_options"],
        json!(["React · Widest ecosystem"])
    );
    assert_eq!(parsed["answered_by"], "supervisor claude:supervis");

    // 2. DSH ask_user_question (bare label match).
    let mut dsh_q = task("dsh-child", false);
    dsh_q.agent_kind = Some("dsh".into());
    dsh_q.record_history = true;
    dsh_q.message.text.clear();
    dsh_q.output_format = OutputFormat::Json;
    dsh_q.ask_user_question = true;
    dsh_q.native_request_id = None;
    dsh_q.questions = vec![Question::new(
        "Mode?".into(),
        vec![
            OptionItem::new("Fast · Quick checks", false),
            OptionItem::new("Full · Exhaustive", false),
        ],
    )];
    let (dsh_entry, mut dsh_rx, dsh_sup) = submit(&state, dsh_q);
    assert!(dsh_sup);
    assert_eq!(
        answer(&state, &dsh_entry.request_id, json!({"options": ["Full"]}))["ok"],
        true
    );
    let dsh_out: Value = serde_json::from_str(&dsh_rx.recv().await.unwrap().stdout).unwrap();
    assert_eq!(
        dsh_out["answers"][0]["selected_options"],
        json!(["Full · Exhaustive"])
    );

    // 3. Codex Desktop requestUserInput (carries native_request_id + ask_user_question=true,
    //    multi-question with " — " delimiter, verified against bare label matching & escalation).
    let mut codex_q = task("codex-child", false);
    codex_q.agent_kind = Some("codex".into());
    codex_q.record_history = true;
    codex_q.message.text.clear();
    codex_q.output_format = OutputFormat::Json;
    codex_q.single = true;
    codex_q.ask_user_question = true;
    codex_q.native_request_id = Some("Desktop:42".into());
    codex_q.questions = vec![
        Question::new(
            "Target?".into(),
            vec![
                OptionItem::new("Local — Run on this Mac", false),
                OptionItem::new("Remote — Run on CI · linux", false),
            ],
        ),
        Question::new(
            "Mode?".into(),
            vec![
                OptionItem::new("DryRun — Preview only", false),
                OptionItem::new("Apply — Execute changes", false),
            ],
        ),
    ];
    let (codex_entry, mut codex_rx, codex_sup) = submit(&state, codex_q.clone());
    assert!(codex_sup);

    // Unstructured plain text on multi-question native prompt must fail closed.
    let rejected = answer(
        &state,
        &codex_entry.request_id,
        json!({"message": "Run Remote and Apply"}),
    );
    assert_eq!(rejected["ok"], false);
    assert_eq!(rejected["code"], "invalidAnswerShape");
    assert!(!codex_entry.coordinator.is_finalizing());

    // Partial structured reply covering only Q1 must fail closed.
    let partial = answer(
        &state,
        &codex_entry.request_id,
        json!({"answers": [{"question": 1, "options": ["Remote"]}]}),
    );
    assert_eq!(partial["ok"], false);
    assert_eq!(partial["code"], "emptyAnswer");
    assert_eq!(partial["question"], 2);
    assert!(!codex_entry.coordinator.is_finalizing());

    // Complete structured reply using bare labels (including a description with " · ") succeeds.
    let ok = answer(
        &state,
        &codex_entry.request_id,
        json!({
            "answers": [
                {"question": 1, "options": ["Remote"]},
                {"question": 2, "options": ["Apply"]}
            ]
        }),
    );
    assert_eq!(ok["ok"], true, "{ok}");
    let codex_out: Value = serde_json::from_str(&codex_rx.recv().await.unwrap().stdout).unwrap();
    assert_eq!(
        codex_out["answers"][0]["selected_options"],
        json!(["Remote — Run on CI · linux"])
    );
    assert_eq!(
        codex_out["answers"][1]["selected_options"],
        json!(["Apply — Execute changes"])
    );

    // Escalation on an empty-body native question must have no trailing blank lines.
    let (esc_entry, _esc_rx, esc_sup) = submit(&state, codex_q.clone());
    assert!(esc_sup);
    let esc = answer(
        &state,
        &esc_entry.request_id,
        json!({"escalate": "Need human sign-off"}),
    );
    assert_eq!(esc["ok"], true);
    assert_eq!(esc["action"], "escalated");
    assert!(
        !esc_entry.request().message.text.ends_with("\n\n"),
        "empty-body escalation must not leave trailing blank lines: {:?}",
        esc_entry.request().message.text
    );
    assert!(esc_entry
        .request()
        .message
        .text
        .ends_with("Need human sign-off"));

    // Simulating a direct human answer in Codex Desktop (caller EOF) cancels and cleans inbox.
    let (client_write, server_read) = tokio::io::duplex(256);
    let (server_write, mut client_read) = tokio::io::duplex(4096);
    let state_bg = state.clone();
    let codex_eof_task = codex_q.clone();
    let handler = tokio::spawn(async move {
        super::super::handle_submit(
            codex_eof_task,
            Box::new(tokio::io::BufReader::new(server_read)),
            Box::new(server_write),
            &state_bg,
        )
        .await;
    });
    let mut client_buf = tokio::io::BufReader::new(&mut client_read);
    let accepted: crate::ipc::ServerMsg = ipc::read_msg(&mut client_buf).await.unwrap().unwrap();
    let req_id = match accepted {
        crate::ipc::ServerMsg::Accepted { request_id } => request_id,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert_eq!(state.registry.supervised_requests_for(PARENT, SID).len(), 1);
    drop(client_write);
    tokio::time::timeout(Duration::from_secs(2), handler)
        .await
        .unwrap()
        .unwrap();
    assert!(state
        .registry
        .supervised_requests_for(PARENT, SID)
        .is_empty());
    assert_closed(&state, &req_id, "callerDisconnected");
}

#[tokio::test]
async fn ambiguous_bare_option_label_fails_closed_while_single_question_allows_text() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Claude, "claude-ambig", None, None);
    state
        .agents
        .set_supervisor(AgentKind::Claude, "claude-ambig", PARENT, SID)
        .unwrap();

    // Empty/whitespace prefixes before " · " or " — " must not match empty tokens.
    assert_eq!(bare_option_label(" · desc"), None);
    assert_eq!(bare_option_label("   — desc"), None);
    assert_eq!(bare_option_label("Alpha · desc"), Some("Alpha"));

    let mut q = task("claude-ambig", false);
    q.agent_kind = Some("claude".into());
    q.message.text.clear();
    q.output_format = OutputFormat::Json;
    q.ask_user_question = true;
    q.questions = vec![Question::new(
        "Choose?".into(),
        vec![
            OptionItem::new("Same · First variant", false),
            OptionItem::new("Same · Second variant", false),
            OptionItem::new(" · Leading dot", false),
            OptionItem::new("   — Leading dash", false),
            OptionItem::new("Unique · Only one", false),
        ],
    )];
    let (entry, mut rx, supervised) = submit(&state, q);
    assert!(supervised);

    // Two options share the bare label "Same" -> must fail closed with invalidOption.
    let ambig = answer(&state, &entry.request_id, json!({"options": ["Same"]}));
    assert_eq!(ambig["ok"], false);
    assert_eq!(ambig["code"], "invalidOption");
    assert!(!entry.coordinator.is_finalizing());

    // Blank option tokens must never match leading-delimiter options.
    for blank in ["", "   "] {
        let empty_opt = answer(&state, &entry.request_id, json!({"options": [blank]}));
        assert_eq!(empty_opt["ok"], false);
        assert_eq!(empty_opt["code"], "invalidOption");
        assert!(!entry.coordinator.is_finalizing());
    }

    // Single-question native prompt still permits free-text reply.
    let ok = answer(
        &state,
        &entry.request_id,
        json!({"message": "Custom choice"}),
    );
    assert_eq!(ok["ok"], true);
    let out: Value = serde_json::from_str(&rx.recv().await.unwrap().stdout).unwrap();
    assert_eq!(out["answers"][0]["user_input"], "Custom choice");

    // Non-native multi-question AskHuman ask still allows plain text as before.
    let mut normal_multi = task("first", false);
    normal_multi.ask_user_question = false;
    normal_multi.questions = vec![
        Question::new("Q1?".into(), vec![]),
        Question::new("Q2?".into(), vec![]),
    ];
    let (normal_entry, _normal_rx, normal_sup) = submit(&state, normal_multi);
    assert!(normal_sup);
    assert_eq!(
        answer(
            &state,
            &normal_entry.request_id,
            json!({"message": "Do both"})
        )["ok"],
        true
    );
}

#[cfg(unix)]
#[tokio::test]
async fn global_pause_mute_all_routes_supervised_native_question_and_passes_through_unsupervised() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        return testutil::run_in_child(
            module_path!(),
            "global_pause_mute_all_routes_supervised_native_question_and_passes_through_unsupervised",
        );
    }
    use crate::daemon::away::{AwayOp, GlobalMode};
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Claude, "sup-claude", None, None);
    state
        .agents
        .set_supervisor(AgentKind::Claude, "sup-claude", PARENT, SID)
        .unwrap();
    state
        .agents
        .upsert_working(AgentKind::Claude, "free-claude", None, None);

    // Enable computer-wide Pause (mute_all).
    state.away.apply(
        &AwayOp::SetGlobal {
            mode: GlobalMode::Mute,
            note: None,
        },
        now_ms(),
    );
    assert!(state
        .away
        .snapshot()
        .global
        .as_ref()
        .is_some_and(|g| g.mute_all));

    let make_native = |sid: &str| {
        let mut t = task(sid, false);
        t.agent_kind = Some("claude".into());
        t.record_history = true;
        t.message.text.clear();
        t.output_format = OutputFormat::Json;
        t.ask_user_question = true;
        t.native_request_id = None;
        t.questions = vec![Question::new(
            "Pick?".into(),
            vec![OptionItem::new("Yes · Proceed", false)],
        )];
        t
    };

    // 1. Unsupervised session under mute_all returns clean passthrough without denying or
    //    incrementing away reply counters.
    let (_cw, sr) = tokio::io::duplex(256);
    let (sw, mut cr) = tokio::io::duplex(4096);
    super::super::handle_submit(
        make_native("free-claude"),
        Box::new(tokio::io::BufReader::new(sr)),
        Box::new(sw),
        &state,
    )
    .await;
    let mut buf = tokio::io::BufReader::new(&mut cr);
    let msg1: crate::ipc::ServerMsg = ipc::read_msg(&mut buf).await.unwrap().unwrap();
    assert!(matches!(msg1, crate::ipc::ServerMsg::Accepted { .. }));
    let msg2: crate::ipc::ServerMsg = ipc::read_msg(&mut buf).await.unwrap().unwrap();
    let crate::ipc::ServerMsg::Final { stdout, exit_code } = msg2 else {
        panic!("expected Final, got {msg2:?}");
    };
    assert_eq!(exit_code, 0);
    let parsed: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["action"], "passthrough");
    assert_eq!(parsed["channel"], "mute");
    assert_eq!(state.away.snapshot().global.as_ref().unwrap().replies, 0);

    // 2. Supervised child under mute_all STILL routes directly to its active supervisor!
    let (cw2, sr2) = tokio::io::duplex(256);
    let (sw2, mut cr2) = tokio::io::duplex(4096);
    let state_bg = state.clone();
    let handle_sup = tokio::spawn(async move {
        super::super::handle_submit(
            make_native("sup-claude"),
            Box::new(tokio::io::BufReader::new(sr2)),
            Box::new(sw2),
            &state_bg,
        )
        .await;
    });
    let mut buf2 = tokio::io::BufReader::new(&mut cr2);
    let accepted: crate::ipc::ServerMsg = ipc::read_msg(&mut buf2).await.unwrap().unwrap();
    let req_id = match accepted {
        crate::ipc::ServerMsg::Accepted { request_id } => request_id,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert_eq!(state.registry.supervised_requests_for(PARENT, SID).len(), 1);
    assert_eq!(
        answer(&state, &req_id, json!({"options": ["Yes"]}))["ok"],
        true
    );
    let final_msg: crate::ipc::ServerMsg = ipc::read_msg(&mut buf2).await.unwrap().unwrap();
    let crate::ipc::ServerMsg::Final { stdout, exit_code } = final_msg else {
        panic!("expected Final, got {final_msg:?}");
    };
    assert_eq!(exit_code, 0);
    let sup_reply: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(sup_reply["action"], "answer");
    assert_eq!(
        sup_reply["answers"][0]["selected_options"],
        json!(["Yes · Proceed"])
    );
    drop(cw2);
    handle_sup.await.unwrap();

    // 3. Unsupervised session under Away Mode (not muted) still gets away auto_reply.
    state.away.apply(
        &AwayOp::SetGlobal {
            mode: GlobalMode::Away,
            note: Some("Back soon".into()),
        },
        now_ms(),
    );
    let (_cw3, sr3) = tokio::io::duplex(256);
    let (sw3, mut cr3) = tokio::io::duplex(4096);
    super::super::handle_submit(
        make_native("free-claude"),
        Box::new(tokio::io::BufReader::new(sr3)),
        Box::new(sw3),
        &state,
    )
    .await;
    let mut buf3 = tokio::io::BufReader::new(&mut cr3);
    let _ = ipc::read_msg::<_, crate::ipc::ServerMsg>(&mut buf3)
        .await
        .unwrap();
    let away_msg: crate::ipc::ServerMsg = ipc::read_msg(&mut buf3).await.unwrap().unwrap();
    let crate::ipc::ServerMsg::Final { stdout, exit_code } = away_msg else {
        panic!("expected Final, got {away_msg:?}");
    };
    assert_eq!(exit_code, 0);
    let away_reply: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(away_reply["action"], "auto_reply");
    assert_eq!(away_reply["channel"], "away");
}

#[tokio::test]
async fn nested_supervisor_native_question_answer_preserves_pending_inbox_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    // Child "first" has a pending supervised request for SID -> SID has an INBOX_TAG pointer.
    let (_child_req, _child_rx, supervised) = submit(&state, task("first", false));
    assert!(supervised);
    assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));

    // SID itself answers a native AskUserQuestion: finish_answer must NOT swallow its pointer.
    let mut sup_native = task(SID, false);
    sup_native.agent_kind = Some(PARENT.as_str().into());
    sup_native.output_format = OutputFormat::Json;
    sup_native.ask_user_question = true;
    let (entry, mut rx, _) = submit(&state, sup_native);
    assert!(entry.coordinator.try_submit(human_answer()));
    let outcome = finish_answer(&state, &entry, rx.recv().await.unwrap());
    assert_eq!(outcome.exit_code, 0);
    assert!(
        !outcome.stdout.contains("[AskHuman Inbox:"),
        "native question JSON must not carry inbox reminder text"
    );
    assert!(
        state.interject.has_tagged_notice(SID, INBOX_TAG),
        "answering a native question must not consume the session's pending inbox pointer"
    );
}
