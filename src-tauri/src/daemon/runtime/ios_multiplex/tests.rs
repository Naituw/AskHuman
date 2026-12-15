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
        .cloned()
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
        state.remote.session_edit_ready("nobody"),
        Err("That Mac is not paired".to_string())
    );
    host(&state, "offline", false, true);
    assert_eq!(
        state.remote.session_edit_ready("offline"),
        Err("That Mac is offline".to_string())
    );
    host(&state, "old", true, false);
    assert!(state
        .remote
        .session_edit_ready("old")
        .unwrap_err()
        .contains("too old"));
    host(&state, "ready", true, true);
    assert_eq!(state.remote.session_edit_ready("ready"), Ok(()));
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
