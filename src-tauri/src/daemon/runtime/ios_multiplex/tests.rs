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
