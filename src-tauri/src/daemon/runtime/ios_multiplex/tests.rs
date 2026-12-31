//! Which desktop operation hears the answer, or the failure, of a task request to another Mac.
use super::*;

fn new_state(directory: &std::path::Path) -> Arc<ServerState> {
    super::super::test_state(directory)
}

fn expect(state: &ServerState, host: &str, key: &str, op_id: &str, generation: u64) {
    state
        .remote
        .inner
        .lock()
        .unwrap()
        .expect_task(host, key, op_id.to_owned(), generation);
}

fn waiting(state: &ServerState, host: &str, key: &str) -> Option<(String, u64)> {
    state
        .remote
        .inner
        .lock()
        .unwrap()
        .task
        .get(&(host.to_owned(), key.to_owned()))
        .map(|(op_id, generation, _)| (op_id.clone(), *generation))
}

#[tokio::test]
async fn options_replies_match_their_request_or_the_latest_legacy_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    let mut events = state.remote.events.subscribe();
    let reply = |body| {
        RemoteBridge::reply(
            &state,
            RemoteReply {
                origin: "mac",
                message_type: wire::t::TASK_OPTIONS,
                body: &body,
            },
        )
    };
    let mut result = || {
        let DesktopEvent::TargetTaskResult {
            op_id, generation, ..
        } = events.try_recv().unwrap()
        else {
            panic!("expected task result");
        };
        (op_id, generation)
    };
    expect(&state, "mac", "task.options/", "read", 1);
    expect(&state, "mac", "task.options/r2", "refresh", 2);
    reply(json!({"reqId":"unknown"}));
    reply(json!({"reqId":"r2"}));
    assert_eq!(result(), ("refresh".into(), 2));

    expect(&state, "other", "task.options/r9", "other", 9);
    expect(&state, "mac", "task.options/r4", "earlier-high-gen", 5);
    expect(&state, "mac", "task.options/r3", "reopened-gen-1", 1);
    // An older Mac omitting reqId matches by daemon insertion order, so a reopened form whose
    // frontend generation reset to 1 still beats an abandoned higher-generation waiter.
    reply(json!({}));
    assert_eq!(result(), ("reopened-gen-1".into(), 1));
    reply(json!({}));
    assert_eq!(result(), ("earlier-high-gen".into(), 5));
    assert_eq!(
        waiting(&state, "mac", "task.options/"),
        Some(("read".into(), 1))
    );
    assert_eq!(
        waiting(&state, "other", "task.options/r9"),
        Some(("other".into(), 9))
    );

    // Abandoned options waiters for one host are evicted by daemon insertion order, never by
    // frontend generation, so a newly opened form (generation 1) is never immediately evicted.
    for n in 10..=20u64 {
        expect(
            &state,
            "mac",
            &format!("task.options/r{n}"),
            &format!("op-{n}"),
            n,
        );
    }
    expect(&state, "mac", "task.options/reopened", "reopened-op", 1);
    assert_eq!(waiting(&state, "mac", "task.options/"), None);
    assert_eq!(waiting(&state, "mac", "task.options/r10"), None);
    assert_eq!(
        waiting(&state, "mac", "task.options/reopened"),
        Some(("reopened-op".into(), 1))
    );
}

fn launched(client_msg_id: &str) -> serde_json::Value {
    json!({"clientMsgId": client_msg_id, "stage": "launched", "agentKey": "claude:session"})
}

#[tokio::test]
async fn a_failed_task_request_is_reported_to_the_operation_that_asked() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    let mut events = state.remote.events.subscribe();
    expect(&state, "mac", "msg-1", "op-1", 7);
    expect(&state, "mac", "msg-2", "op-2", 7);

    error(&state, "mac", "msg-1", "timeout");

    match events.try_recv().unwrap() {
        DesktopEvent::OperationError {
            host_id,
            op_id,
            error,
        } => assert_eq!(
            (host_id.as_str(), op_id.as_str(), error.as_str()),
            ("mac", "op-1", "timeout")
        ),
        other => panic!("unexpected event {other:?}"),
    }
    assert_eq!(waiting(&state, "mac", "msg-1"), None, "no answer is coming");
    assert_eq!(
        waiting(&state, "mac", "msg-2"),
        Some(("op-2".into(), 7)),
        "the other requests keep waiting"
    );
    assert!(events.try_recv().is_err(), "nobody else is told");
}

#[tokio::test]
async fn a_failure_nobody_waits_for_keeps_the_id_it_came_with() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    let mut events = state.remote.events.subscribe();
    expect(&state, "mac", "msg", "op", 1);

    // Another host, and an id no task request was made under.
    error(&state, "other", "msg", "timeout");
    error(&state, "mac", "unrelated", "bad_request");

    for (host, op) in [("other", "msg"), ("mac", "unrelated")] {
        match events.try_recv().unwrap() {
            DesktopEvent::OperationError { host_id, op_id, .. } => {
                assert_eq!((host_id.as_str(), op_id.as_str()), (host, op))
            }
            other => panic!("unexpected event {other:?}"),
        }
    }
    assert_eq!(waiting(&state, "mac", "msg"), Some(("op".into(), 1)));
}

#[tokio::test]
async fn a_retry_takes_over_the_key_of_the_request_that_gave_up() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    let mut events = state.remote.events.subscribe();
    expect(&state, "mac", "msg", "first", 3);
    expect(&state, "mac", "msg", "second", 4);
    assert_eq!(waiting(&state, "mac", "msg"), Some(("second".into(), 4)));

    // The first one failing to leave must not take the retry's place away.
    state
        .remote
        .inner
        .lock()
        .unwrap()
        .forget_task("mac", "msg", "first");
    assert_eq!(waiting(&state, "mac", "msg"), Some(("second".into(), 4)));

    // The answer of the one durable create goes to whoever asks now.
    RemoteBridge::reply(
        &state,
        RemoteReply {
            origin: "mac",
            message_type: wire::t::TASK_STATUS,
            body: &launched("msg"),
        },
    );
    match events.try_recv().unwrap() {
        DesktopEvent::TargetTaskResult {
            host_id,
            op_id,
            generation,
            body,
        } => {
            assert_eq!(
                (host_id.as_str(), op_id.as_str(), generation),
                ("mac", "second", 4)
            );
            assert_eq!(body["agentKey"], "claude:session");
        }
        other => panic!("unexpected event {other:?}"),
    }
    assert_eq!(waiting(&state, "mac", "msg"), None);
}

#[tokio::test]
async fn a_request_that_never_left_is_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    expect(&state, "mac", "msg", "op", 1);

    state
        .remote
        .inner
        .lock()
        .unwrap()
        .forget_task("mac", "msg", "op");

    assert_eq!(waiting(&state, "mac", "msg"), None);
}

#[tokio::test]
async fn unpairing_a_mac_ends_the_waiting_of_its_task_requests_only() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    expect(&state, "gone", "msg", "op-gone", 1);
    expect(&state, "gone", "task.options/", "op-options", 1);
    expect(&state, "kept", "msg", "op-kept", 1);

    RemoteBridge::unpaired(&state, "gone");

    assert_eq!(waiting(&state, "gone", "msg"), None);
    assert_eq!(waiting(&state, "gone", "task.options/"), None);
    assert_eq!(waiting(&state, "kept", "msg"), Some(("op-kept".into(), 1)));
}

fn edit_result(id: &str) -> wire::SessionEditResult {
    wire::SessionEditResult {
        client_msg_id: id.into(),
        agent_key: "claude:s1".into(),
        op: wire::SessionEditOp::SetMark,
        ok: true,
        error: None,
        mark: None,
        title: None,
    }
}

fn host(state: &ServerState, id: &str, online: bool, session_marks: bool) {
    let caps: wire::Caps = serde_json::from_value(json!({
        "newTask": true, "interject": true, "watch": true, "todos": true, "answerTodos": true, "away": true,
        "sessionMarks": session_marks,
    }))
    .unwrap();
    let mut inner = state.remote.inner.lock().unwrap();
    let host = inner.hosts.entry(id.to_owned()).or_default();
    host.online = online;
    host.caps = Some(caps);
}

#[tokio::test]
async fn an_edit_can_be_sent_to_a_mac_that_is_online_and_takes_session_edits() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    assert_eq!(
        state.remote.session_edit_ready("nobody", Lang::En),
        Err("That device is not paired".to_string())
    );
    host(&state, "offline", false, true);
    assert_eq!(
        state.remote.session_edit_ready("offline", Lang::En),
        Err("That device is offline".to_string())
    );
    assert_eq!(
        state.remote.session_edit_ready("offline", Lang::Zh),
        Err("那台设备已离线".to_string())
    );
    host(&state, "old", true, false);
    assert!(state
        .remote
        .session_edit_ready("old", Lang::En)
        .unwrap_err()
        .contains("Update AskHuman"));
    host(&state, "ready", true, true);
    assert_eq!(state.remote.session_edit_ready("ready", Lang::En), Ok(()));
}

#[tokio::test]
async fn the_answer_of_a_mac_reaches_the_edit_that_waits_for_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    let mut first = state.remote.expect_session_edit("mac", "m1");
    let mut second = state.remote.expect_session_edit("mac", "m2");
    let mut elsewhere = state.remote.expect_session_edit("other", "m1");

    state.remote.session_edit_result("mac", &edit_result("m1"));
    assert_eq!(first.try_recv().unwrap(), edit_result("m1"));
    assert!(
        second.try_recv().is_err() && elsewhere.try_recv().is_err(),
        "only the edit that was answered, on the Mac that answered, hears it"
    );

    // A second answer to the same edit, and an answer nobody waits for, are dropped.
    state.remote.session_edit_result("mac", &edit_result("m1"));
    state
        .remote
        .session_edit_result("mac", &edit_result("unknown"));

    state.remote.forget_session_edit("mac", "m2");
    state.remote.session_edit_result("mac", &edit_result("m2"));
    assert!(second.try_recv().is_err());
}

#[tokio::test]
async fn unpairing_a_mac_ends_the_waiting_of_the_edits_sent_to_it_only() {
    let dir = tempfile::tempdir().unwrap();
    let state = new_state(dir.path());
    let mut gone = state.remote.expect_session_edit("gone", "m1");
    let mut kept = state.remote.expect_session_edit("kept", "m1");

    RemoteBridge::unpaired(&state, "gone");

    assert!(
        matches!(
            gone.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ),
        "nothing will answer it"
    );
    assert!(matches!(
        kept.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
}

type DesktopStream = ipc::MessageReader<tokio::io::BufReader<tokio::io::DuplexStream>>;

async fn next_event(stream: &mut DesktopStream) -> DesktopEvent {
    let Some(ServerMsg::DesktopV7(event)) =
        tokio::time::timeout(Duration::from_secs(5), stream.read::<ServerMsg>())
            .await
            .expect("timed out waiting for desktop event")
            .unwrap()
    else {
        panic!("expected desktop event");
    };
    *event
}

async fn open_stream(state: &Arc<ServerState>) -> (DesktopStream, tokio::task::JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(8192);
    let (read, write) = tokio::io::split(server);
    let state = state.clone();
    let task = tokio::spawn(async move {
        // The direct offline error acknowledges subscription before any broadcasts.
        let first = DesktopOp::TargetUploadCancel {
            target_host: "offline".into(),
            upload_id: "unused".into(),
        };
        desktop_connection(
            &state,
            first,
            Box::new(tokio::io::BufReader::new(read)),
            Box::new(write),
        )
        .await;
    });
    let mut stream = ipc::MessageReader::new(tokio::io::BufReader::new(client));
    assert!(
        matches!(next_event(&mut stream).await, DesktopEvent::OperationError { host_id, .. } if host_id == "offline")
    );
    (stream, task)
}

#[tokio::test(start_paused = true)]
async fn form_retry_survives_disposal_and_receives_one_terminal_launch() {
    for timed_out in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let state = new_state(dir.path());
        let (mut agents, parent) = open_stream(&state).await;
        let (form, first) = open_stream(&state).await;
        expect(&state, "mac", "msg", "first", 1);
        expect(&state, "mac", "task.options/old", "options", 1);
        expect(&state, "mac", "skills-id", "skills", 1);
        drop(form);
        first.await.unwrap();
        if timed_out {
            error(&state, "mac", "msg", "timeout");
            assert!(
                matches!(next_event(&mut agents).await, DesktopEvent::OperationError { op_id, error, .. } if op_id == "first" && error == "timeout")
            );
            assert_eq!(waiting(&state, "mac", "msg"), None);
        }
        let (mut retry, second) = open_stream(&state).await;
        expect(&state, "mac", "msg", "retry", 2);
        state
            .remote
            .inner
            .lock()
            .unwrap()
            .forget_task("mac", "msg", "first");
        let reply = |message_type, body| {
            RemoteBridge::reply(
                &state,
                RemoteReply {
                    origin: "mac",
                    message_type,
                    body: &body,
                },
            )
        };
        let options = if timed_out {
            json!({"reqId":"old"})
        } else {
            json!({})
        };
        for (kind, body, op) in [
            (wire::t::TASK_OPTIONS, options, "options"),
            (wire::t::TASK_SKILLS, json!({"reqId":"skills-id"}), "skills"),
        ] {
            reply(kind, body);
            for stream in [&mut agents, &mut retry] {
                assert!(
                    matches!(next_event(stream).await, DesktopEvent::TargetTaskResult { op_id, generation: 1, .. } if op_id == op)
                );
            }
        }
        for stage in ["accepted", "launching", "launched"] {
            reply(
                wire::t::TASK_STATUS,
                json!({"clientMsgId":"msg","stage":stage}),
            );
            assert_eq!(waiting(&state, "mac", "msg"), Some(("retry".into(), 2)));
            for stream in [&mut agents, &mut retry] {
                assert!(
                    matches!(next_event(stream).await, DesktopEvent::TargetTaskResult { op_id, generation: 2, body, .. } if op_id == "retry" && body["stage"] == stage && body.get("agentKey").is_none())
                );
            }
        }
        reply(wire::t::TASK_STATUS, launched("msg"));
        assert_eq!(waiting(&state, "mac", "msg"), None);
        reply(wire::t::TASK_STATUS, launched("msg"));
        // A marker behind the duplicate proves neither stream received a second launch.
        error(&state, "mac", "marker", "done");
        for mut stream in [agents, retry] {
            assert!(
                matches!(next_event(&mut stream).await, DesktopEvent::TargetTaskResult { op_id, generation: 2, body, .. } if op_id == "retry" && body == launched("msg"))
            );
            assert!(
                matches!(next_event(&mut stream).await, DesktopEvent::OperationError { op_id, .. } if op_id == "marker")
            );
        }
        parent.await.unwrap();
        second.await.unwrap();
        assert!(state.remote.inner.lock().unwrap().task.is_empty());
    }
}
