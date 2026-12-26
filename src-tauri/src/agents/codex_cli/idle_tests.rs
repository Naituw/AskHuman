use super::*;
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use tempfile::TempDir;
use tokio::net::UnixListener;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

const BODY: &str = "Continue\n\n下一步";
const SID: &str = "cli";
const OPERATION: &str = "00000000-0000-4000-8000-000000000001";
type Step = (&'static str, Value);

async fn inspect_threads(homes: &[PathBuf], ids: &[String]) -> HashMap<String, ThreadState> {
    let mut result = HashMap::new();
    super::inspect_threads(
        homes,
        ids,
        |_| (),
        |sid, (), status, _| {
            result.insert(sid.to_owned(), status);
        },
    )
    .await;
    result
}

async fn submit_idle(
    homes: &[PathBuf],
    sid: &str,
    input_id: &str,
    body: &str,
    mut still_allowed: impl FnMut() -> Result<(), SubmitOutcome>,
) -> Result<Confirmation, SubmitOutcome> {
    super::submit_idle(
        homes,
        sid,
        input_id,
        body,
        |_| (),
        |(), state, _| {
            if state == ThreadState::Idle {
                still_allowed()?;
            }
            Ok(())
        },
        |(), text| Ok(text.to_owned()),
    )
    .await
}

fn loaded() -> Step {
    (
        "thread/loaded/list",
        json!({"data":[SID], "nextCursor":null}),
    )
}

fn metadata() -> Step {
    (
        "thread/read",
        json!({"thread":{
            "id":SID, "originator":"codex-tui", "source":"vscode", "status":{"type":"idle"}
        }}),
    )
}

fn previous() -> Step {
    (
        "thread/turns/list",
        json!({"data":[{"id":"previous","status":"completed"}]}),
    )
}

fn submitted() -> Step {
    (
        "turn/start",
        json!({"turn":{"id":"new","status":"inProgress"}}),
    )
}

fn history(items: Value) -> Step {
    (
        "thread/turns/list",
        json!({"data":[{
            "id":"new","status":"inProgress","itemsView":"full","items":items
        }]}),
    )
}

fn ours() -> Value {
    json!({"type":"userMessage","clientId":"$input","content":[{"type":"text","text":BODY}]})
}

/// Replay precisely one exchange. Any extra requests (including a retry) fail the test.
fn fixture(steps: Vec<Step>) -> (TempDir, JoinHandle<()>) {
    fixture_with_pause(steps, None)
}

#[cfg(target_os = "macos")]
pub(crate) fn paused_unload_fixture(
    ids: &[&str],
    barrier: std::sync::Arc<tokio::sync::Barrier>,
) -> (TempDir, JoinHandle<()>) {
    let mut steps = vec![("thread/loaded/list", json!({"data":ids,"nextCursor":null}))];
    for sid in ids {
        let mut step = metadata();
        step.1["thread"]["id"] = json!(sid);
        step.1["thread"]["status"]["type"] = json!("notLoaded");
        steps.push(step);
    }
    // Pause the sibling read in a batch, or enumeration for a direct command.
    let pause = if ids.len() == 1 {
        "thread/loaded/list"
    } else {
        "sibling"
    };
    fixture_with_pause(steps, Some((pause, barrier)))
}

fn fixture_with_pause(
    steps: Vec<Step>,
    pause: Option<(&'static str, std::sync::Arc<tokio::sync::Barrier>)>,
) -> (TempDir, JoinHandle<()>) {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let control = home.path().join("app-server-control");
    std::fs::create_dir(&control).unwrap();
    let server = UnixListener::bind(control.join("app-server-control.sock")).unwrap();
    let handle = tokio::spawn(async move {
        let (socket, _) = server.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
        let mut input = Value::Null;
        let mut steer_operation = Value::Null;
        let mut cursor = Value::Null;
        let mut steps = std::collections::VecDeque::<Step>::from(steps);
        steps.push_front(("initialized", Value::Null));
        steps.push_front(("initialize", json!({"userAgent":"codex/0.177.4"})));
        while let Some((method, mut result)) = steps.pop_front() {
            if method == "reconnect" {
                assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
                let (socket, _) = server.accept().await.unwrap();
                ws = tokio_tungstenite::accept_async(socket).await.unwrap();
                steer_operation = result;
                steps.push_front(("initialized", Value::Null));
                steps.push_front(("initialize", json!({"userAgent":"codex/0.177.4"})));
                continue;
            }
            let frame = ws.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            let params = &request["params"];
            match method {
                "initialized" => continue,
                "initialize" => (),
                "thread/loaded/list" => {
                    assert_eq!(params["cursor"], cursor);
                    cursor = result["nextCursor"].clone();
                }
                "thread/read" => {
                    if result.is_null() {
                        return;
                    }
                    let expected = if pause.is_some() {
                        result["thread"]["id"].as_str().unwrap()
                    } else {
                        SID
                    };
                    assert_eq!(params, &json!({"threadId":expected,"includeTurns":false}));
                }
                "thread/turns/list" => {
                    assert_eq!(params["threadId"], SID);
                    assert_eq!(params["sortDirection"], "desc");
                    if result.is_null() {
                        return;
                    }
                    assert_eq!(params["limit"], 1);
                    if input.is_null() {
                        assert_eq!(params["itemsView"], "notLoaded");
                    } else {
                        assert_eq!(params["itemsView"], "full");
                        if let Some(items) = result["data"][0]["items"].as_array_mut() {
                            for item in items {
                                if item["clientId"] == "$input" {
                                    item["clientId"] = input.clone();
                                }
                            }
                        }
                    }
                }
                "turn/steer" => {
                    assert!(input.is_null());
                    assert!(steer_operation.is_string());
                    assert_eq!(
                        params,
                        &json!({
                            "threadId":SID, "clientUserMessageId":steer_operation, "expectedTurnId":"new",
                            "input":[{"type":"text","text":BODY,"text_elements":[]}]
                        })
                    );
                    if result.is_null() {
                        return;
                    }
                }
                "turn/start" => {
                    assert!(input.is_null());
                    input = params["clientUserMessageId"].clone();
                    uuid::Uuid::parse_str(input.as_str().unwrap()).unwrap();
                    assert_eq!(
                        params,
                        &json!({
                            "threadId":SID, "clientUserMessageId":input,
                            "input":[{"type":"text","text":BODY,"text_elements":[]}]
                        })
                    );
                    if result.is_null() {
                        return;
                    }
                }
                other => panic!("unexpected method {other}"),
            }
            if let Some((target, sync)) = &pause {
                let steer_history = *target == "steer-history"
                    && method == "thread/turns/list"
                    && steer_operation.is_string();
                if method == *target
                    || steer_history
                    || (method == "thread/read" && params["threadId"] == *target)
                {
                    sync.wait().await;
                    sync.wait().await;
                }
            }
            let response = if result.get("error").is_some() {
                json!({"id":request["id"],"error":result["error"]})
            } else {
                json!({"id":request["id"],"result":result})
            };
            ws.send(Message::Text(response.to_string().into()))
                .await
                .unwrap();
        }
        assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
    });
    (home, handle)
}

#[cfg(target_os = "macos")]
pub(crate) fn idle_target_fixture() -> (TempDir, JoinHandle<()>, &'static str, &'static str) {
    let (dir, server) = fixture(vec![
        loaded(),
        metadata(),
        previous(),
        submitted(),
        history(json!([ours()])),
    ]);
    (dir, server, SID, BODY)
}

#[cfg(target_os = "macos")]
pub(crate) fn running_target_fixture(
    pause: Option<std::sync::Arc<tokio::sync::Barrier>>,
) -> (TempDir, JoinHandle<()>, &'static str) {
    let (dir, server) = fixture_with_pause(
        vec![loaded(), metadata(), history(json!([]))],
        pause.map(|barrier| ("thread/turns/list", barrier)),
    );
    (dir, server, SID)
}

#[cfg(target_os = "macos")]
pub(crate) fn steer_target_fixture(
    operation: &str,
    reply: Option<Value>,
    pause: Option<std::sync::Arc<tokio::sync::Barrier>>,
) -> (TempDir, JoinHandle<()>, &'static str, &'static str) {
    let mut target = metadata();
    target.1["thread"]["status"] = json!({"type":"active","activeFlags":[]});
    let mut steps = vec![
        loaded(),
        target,
        history(json!([])),
        ("reconnect", json!(operation)),
        history(json!([])),
    ];
    // No reply means no write is allowed. A null reply simulates a lost acknowledgement.
    if let Some(reply) = reply {
        steps.push(("turn/steer", reply));
    }
    let (dir, server) = fixture_with_pause(steps, pause.map(|barrier| ("steer-history", barrier)));
    (dir, server, SID, BODY)
}

#[cfg(target_os = "macos")]
pub(crate) fn active_target_fixture() -> (TempDir, JoinHandle<()>, &'static str) {
    let mut target = metadata();
    target.1["thread"]["status"]["type"] = json!("active");
    target.1["thread"]["canAcceptDirectInput"] = json!(false);
    let (dir, server) = fixture(vec![loaded(), target]);
    (dir, server, SID)
}

#[cfg(target_os = "macos")]
pub(crate) fn missing_target_fixture(explicit: bool) -> (TempDir, JoinHandle<()>, &'static str) {
    let steps = if explicit {
        let mut target = metadata();
        target.1["thread"]["status"]["type"] = json!("notLoaded");
        vec![loaded(), target]
    } else {
        vec![(
            "thread/loaded/list",
            json!({"data":["another"],"nextCursor":null}),
        )]
    };
    let (dir, server) = fixture(steps);
    (dir, server, SID)
}

#[cfg(target_os = "macos")]
pub(crate) fn incomplete_idle_fixture(malformed: bool) -> (TempDir, JoinHandle<()>, &'static str) {
    let history = if malformed {
        json!({"data":[{"id":"turn", "status":"invalid"}]})
    } else {
        Value::Null
    };
    let (dir, server) = fixture(vec![loaded(), metadata(), ("thread/turns/list", history)]);
    (dir, server, SID)
}

#[cfg(target_os = "macos")]
pub(crate) fn preflight_fixture() -> (TempDir, JoinHandle<()>, &'static str) {
    let (dir, server) = fixture(vec![loaded(), metadata(), previous()]);
    (dir, server, SID)
}

fn turn(items: Value) -> Value {
    history(items).1["data"][0].take()
}

struct Script<'a> {
    started: Instant,
    times: &'a mut Vec<u128>,
    turns: std::vec::IntoIter<Value>,
    delay_first: Duration,
}

impl History for Script<'_> {
    async fn latest(&mut self) -> Option<Value> {
        self.times.push(self.started.elapsed().as_millis());
        if self.times.len() == 1 && !self.delay_first.is_zero() {
            tokio::time::sleep(self.delay_first).await;
        }
        self.turns.next()
    }
}

async fn replay(turns: Vec<Value>, delay_first: Duration) -> (SubmitOutcome, Vec<u128>) {
    let started = Instant::now();
    let mut times = Vec::new();
    let script = Script {
        started,
        times: &mut times,
        turns: turns.into_iter(),
        delay_first,
    };
    let outcome = confirm_input(started, "new", "$input", script).await;
    (outcome, times)
}

#[tokio::test(start_paused = true)]
async fn only_reads_are_repeated_on_the_approved_schedule() {
    for last in [false, true] {
        let mut turns = vec![turn(json!([])); 10];
        turns[0]["id"] = json!("previous");
        turns[0]["status"] = json!("completed");
        turns[1] = turn(json!([{"type":"userMessage","clientId":"unrelated"}]));
        turns[2] = turn(json!([{"type":"userMessage","clientId":null}]));
        if last {
            turns[9] = turn(json!([ours()]));
        }
        let (outcome, times) = replay(turns, Duration::ZERO).await;
        assert_eq!(
            times,
            [0, 250, 750, 1500, 2500, 3500, 4500, 8000, 13000, 20000]
        );
        assert_eq!(
            outcome,
            if last {
                SubmitOutcome::Started
            } else {
                SubmitOutcome::Unknown
            }
        );
    }
}

#[tokio::test(start_paused = true)]
async fn slow_history_skips_missed_slots_and_confirmed_interjection_stops_reads() {
    let turns = vec![
        turn(json!([])),
        turn(json!([{"type":"userMessage","clientId":"other"},ours()])),
    ];
    let (outcome, times) = replay(turns, Duration::from_secs(2)).await;
    assert_eq!(outcome, SubmitOutcome::Interjected);
    assert_eq!(times, [0, 2500]);
}

async fn assert_invalid_history_stops_confirmation(invalid: Value) {
    // A later match must never override a malformed or ambiguous response.
    let (outcome, times) = replay(vec![invalid, turn(json!([ours()]))], Duration::ZERO).await;
    assert_eq!(outcome, SubmitOutcome::Unknown);
    assert_eq!(times, [0]);
}

#[tokio::test(start_paused = true)]
async fn a_null_turn_stops_confirmation_immediately() {
    assert_invalid_history_stops_confirmation(Value::Null).await;
}

#[tokio::test(start_paused = true)]
async fn non_array_items_stop_confirmation_immediately() {
    assert_invalid_history_stops_confirmation(turn(json!(42))).await;
}

#[tokio::test(start_paused = true)]
async fn duplicate_client_ids_stop_confirmation_immediately() {
    assert_invalid_history_stops_confirmation(turn(json!([ours(), ours()]))).await;
}

#[tokio::test(start_paused = true)]
async fn invalid_turn_status_neither_proves_delivery_nor_permits_another_read() {
    for items in [json!([ours()]), json!([])] {
        let mut invalid = turn(items);
        invalid.as_object_mut().unwrap().remove("status");
        assert_invalid_history_stops_confirmation(invalid.clone()).await;
        for status in [json!(42), Value::Null, json!("queued")] {
            invalid["status"] = status;
            assert_invalid_history_stops_confirmation(invalid.clone()).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn valid_turn_status_allows_immediate_or_delayed_input_evidence() {
    for status in ["inProgress", "completed", "failed", "interrupted"] {
        let mut proof = turn(json!([ours()]));
        proof["status"] = json!(status);
        let (outcome, times) = replay(vec![proof.clone()], Duration::ZERO).await;
        assert_eq!(outcome, SubmitOutcome::Started);
        assert_eq!(times, [0]);

        let mut pending = turn(json!([]));
        pending["status"] = json!(status);
        let (outcome, times) = replay(vec![pending, proof], Duration::ZERO).await;
        assert_eq!(outcome, SubmitOutcome::Started);
        assert_eq!(times, [0, 250]);
    }
}

#[tokio::test(start_paused = true)]
async fn malformed_turn_fields_or_items_invalidate_the_entire_read() {
    for (field, value) in [
        ("id", json!("")),
        ("id", json!(" \t")),
        ("id", json!(42)),
        ("itemsView", Value::Null),
        ("itemsView", json!("invalid")),
        ("items", Value::Null),
    ] {
        let mut invalid = turn(json!([ours()]));
        invalid[field] = value;
        assert_invalid_history_stops_confirmation(invalid).await;
    }
    for invalid in [
        Value::Null,
        json!({}),
        json!({"type":""}),
        json!({"type":"userMessage","clientId":42}),
        json!({"type":"userMessage","clientId":""}),
        json!({"type":"userMessage","clientId":" \t"}),
    ] {
        assert_invalid_history_stops_confirmation(turn(json!([ours(), invalid]))).await;
    }
}

#[tokio::test(start_paused = true)]
async fn malformed_history_stops_even_after_a_valid_pending_read() {
    let (outcome, times) = replay(
        vec![turn(json!([])), turn(json!([null])), turn(json!([ours()]))],
        Duration::ZERO,
    )
    .await;
    assert_eq!(outcome, SubmitOutcome::Unknown);
    assert_eq!(times, [0, 250]);
}

#[tokio::test]
async fn duplicate_input_ends_the_exchange_without_another_read_or_submission() {
    check(
        vec![
            loaded(),
            metadata(),
            previous(),
            submitted(),
            history(json!([ours(), ours()])),
        ],
        SubmitOutcome::Unknown,
    )
    .await;
}

#[tokio::test]
async fn identical_text_is_written_once_per_operation_and_confirmed_by_its_id() {
    let second = "00000000-0000-4000-8000-000000000002";
    let mut first_item = ours();
    first_item["clientId"] = json!(OPERATION);
    for (operation, items, expected) in [
        (OPERATION, json!([ours()]), SubmitOutcome::Started),
        (
            second,
            json!([first_item, ours()]),
            SubmitOutcome::Interjected,
        ),
    ] {
        // The fixture echoes the ID actually sent on the wire in place of $input.
        let (home, server) = fixture(vec![
            loaded(),
            metadata(),
            previous(),
            submitted(),
            history(items),
        ]);
        let pending = submit_idle(&[home.path().to_owned()], SID, operation, BODY, || Ok(()))
            .await
            .unwrap();
        assert_eq!(pending.input_id, operation);
        assert_eq!(pending.turn_id(), "new");
        let outcome = pending.confirm().await;
        server.await.unwrap();
        assert_eq!(outcome, expected);
    }
}

#[tokio::test]
async fn a_late_input_needs_one_submission_and_only_reads_after_acknowledgment() {
    let (home, server) = fixture(vec![
        loaded(),
        metadata(),
        previous(),
        submitted(),
        history(json!([])),
        history(json!([ours()])),
    ]);
    let pending = submit_idle(&[home.path().to_owned()], SID, OPERATION, BODY, || Ok(()))
        .await
        .unwrap();
    let result = pending.confirm().await;
    server.await.unwrap();
    assert_eq!(result, SubmitOutcome::Started);
}

async fn check(steps: Vec<Step>, expected: SubmitOutcome) {
    let accepted = steps.contains(&submitted());
    let (dir, server) = fixture(steps);
    let result = submit_idle(&[dir.path().to_owned()], SID, OPERATION, BODY, || Ok(())).await;
    assert_eq!(result.is_ok(), accepted);
    let outcome = match result {
        Ok(pending) => pending.confirm().await,
        Err(outcome) => outcome,
    };
    server.await.unwrap();
    assert_eq!(outcome, expected);
}

#[tokio::test]
async fn an_enabled_extra_home_can_be_the_only_owner_for_list_and_send() {
    let other = || fixture(vec![("thread/loaded/list", json!({"data":["another"]}))]);
    let (daily, primary) = other();
    let (extra, secondary) = fixture(vec![loaded(), metadata(), previous()]);
    let homes = [daily.path().to_owned(), extra.path().to_owned()];
    assert_eq!(
        inspect_threads(&homes, &[SID.to_owned()]).await,
        HashMap::from([(SID.to_owned(), ThreadState::Idle)])
    );
    primary.await.unwrap();
    secondary.await.unwrap();

    let (daily, primary) = other();
    let (extra, secondary) = fixture(vec![
        loaded(),
        metadata(),
        previous(),
        submitted(),
        history(json!([ours()])),
    ]);
    let homes = [daily.path().to_owned(), extra.path().to_owned()];
    let accepted = submit_idle(&homes, SID, OPERATION, BODY, || Ok(()))
        .await
        .unwrap();
    assert_eq!(accepted.confirm().await, SubmitOutcome::Started);
    primary.await.unwrap();
    secondary.await.unwrap();
}

#[tokio::test]
async fn working_handoff_names_the_unique_loaded_profile_even_after_a_missing_socket() {
    let offline = tempfile::tempdir_in("/tmp").unwrap();
    let (other, service) = fixture(vec![("thread/loaded/list", json!({"data":["unrelated"]}))]);
    let (owner, server) = fixture(vec![loaded(), metadata(), history(json!([]))]);
    let homes = [
        offline.path().to_owned(),
        other.path().to_owned(),
        owner.path().to_owned(),
    ];
    let mut selected = None;
    let result = super::submit_idle(
        &homes,
        SID,
        OPERATION,
        BODY,
        |home| selected = home.map(Path::to_owned),
        |(), _, _| Ok(()),
        |(), _| panic!("a running turn cannot start another idle turn"),
    )
    .await;
    service.await.unwrap();
    server.await.unwrap();
    assert!(matches!(result, Err(SubmitOutcome::Working)));
    assert_eq!(selected.as_deref(), Some(owner.path()));
}

#[tokio::test]
async fn duplicate_ownership_disqualifies_an_earlier_idle_result() {
    let (one, server) = fixture(vec![loaded()]);
    let (two, other) = fixture(vec![loaded()]);
    let homes = [one.path().to_owned(), two.path().to_owned()];
    let observed = std::cell::Cell::new(ThreadState::Idle);
    super::inspect_threads(
        &homes,
        &[SID.to_owned()],
        |_| (),
        |_, (), state, _| observed.set(state),
    )
    .await;
    server.await.unwrap();
    other.await.unwrap();
    assert_eq!(observed.get(), ThreadState::Ambiguous);
}

#[tokio::test]
async fn duplicate_loaded_ids_or_an_unreadable_service_prevent_a_start() {
    for list in [true, false] {
        for second in [
            loaded(),
            ("thread/loaded/list", json!({"data":null})),
            ("thread/loaded/list", json!({"data":[" \t"]})),
            ("thread/loaded/list", json!({"data":[],"nextCursor":" \t"})),
        ] {
            let duplicate = second == loaded();
            let (daily, primary) = fixture(vec![loaded()]);
            let (extra, secondary) = fixture(vec![second]);
            let homes = [daily.path().to_owned(), extra.path().to_owned()];
            if list {
                let observed = inspect_threads(&homes, &[SID.to_owned()]).await;
                assert_eq!(
                    observed.get(SID),
                    duplicate.then_some(&ThreadState::Ambiguous)
                );
            } else {
                assert!(matches!(
                    submit_idle(&homes, SID, OPERATION, BODY, || Ok(())).await,
                    Err(SubmitOutcome::Ambiguous)
                ));
            }
            primary.await.unwrap();
            secondary.await.unwrap();
        }
    }
}

#[tokio::test]
async fn idle_metadata_stops_working_fallback_before_history_arrives() {
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let (home, server) = fixture_with_pause(
        vec![loaded(), metadata(), previous()],
        Some(("thread/turns/list", barrier.clone())),
    );
    let observed = std::cell::Cell::new(None);
    let homes = [home.path().to_owned()];
    let ids = [SID.to_owned()];
    let check = super::inspect_threads(
        &homes,
        &ids,
        |_| (),
        |_, (), status, _| observed.set(Some(status)),
    );
    let during = async {
        barrier.wait().await;
        let before_history = observed.get();
        barrier.wait().await;
        before_history
    };
    let ((), interim) = tokio::join!(check, during);
    server.await.unwrap();
    assert_eq!(interim, Some(ThreadState::Unverified));
    assert_eq!(observed.get(), Some(ThreadState::Idle));
}

#[tokio::test]
async fn a_failed_initial_read_neither_proves_idle_nor_replaces_a_work_check() {
    for response in [
        Value::Null,
        json!({"error":{"code":-32603}}),
        json!({"thread":{}}),
    ] {
        let steps = vec![loaded(), ("thread/read", response)];
        let (home, server) = fixture(steps.clone());
        let states = inspect_threads(&[home.path().to_owned()], &[SID.to_owned()]).await;
        server.await.unwrap();
        assert!(states.is_empty());
        check(steps, SubmitOutcome::Unavailable).await;
    }
}

#[tokio::test]
async fn only_a_matching_cli_thread_can_confirm_an_unload() {
    for (field, value, expected) in [
        ("id", json!("other"), ThreadState::Mismatched),
        ("originator", json!("other"), ThreadState::Mismatched),
        ("source", json!("exec"), ThreadState::Mismatched),
        ("parentThreadId", json!("parent"), ThreadState::Mismatched),
        ("source", json!("cli"), ThreadState::Unloaded),
        ("source", json!("vscode"), ThreadState::Unloaded),
    ] {
        let mut target = metadata();
        target.1["thread"]["status"]["type"] = json!("notLoaded");
        target.1["thread"][field] = value;
        let steps = vec![loaded(), target];
        let (home, server) = fixture(steps.clone());
        let states = inspect_threads(&[home.path().to_owned()], &[SID.to_owned()]).await;
        server.await.unwrap();
        assert_eq!(states.get(SID), Some(&expected), "{field}");
        check(steps, SubmitOutcome::Unloaded).await;
    }
}

#[tokio::test]
async fn idle_without_input_permission_cannot_support_stale_work() {
    let mut denied = metadata();
    denied.1["thread"]["canAcceptDirectInput"] = json!(false);
    let (home, server) = fixture(vec![loaded(), denied]);
    let states = inspect_threads(&[home.path().to_owned()], &[SID.to_owned()]).await;
    server.await.unwrap();
    assert_eq!(states.get(SID), Some(&ThreadState::HistoryUnavailable));
}

#[tokio::test]
async fn a_live_turn_overrides_an_idle_metadata_snapshot_in_status() {
    let mut active = previous();
    active.1["data"][0]["status"] = json!("inProgress");
    let (home, server) = fixture(vec![loaded(), metadata(), active]);
    assert_eq!(
        inspect_threads(&[home.path().to_owned()], &[SID.to_owned()]).await,
        HashMap::from([(SID.to_owned(), ThreadState::Working)])
    );
    server.await.unwrap();
}

#[tokio::test]
async fn active_metadata_needs_the_exact_live_turn_for_native_steering() {
    for (turns, expected) in [
        (
            json!([{"id":"current","status":"inProgress"}]),
            Some("current"),
        ),
        (json!([]), None),
        (json!([{"id":"current","status":"completed"}]), None),
        (
            json!([{"id":"current","status":"inProgress","threadId":"other"}]),
            None,
        ),
    ] {
        let mut target = metadata();
        target.1["thread"]["status"] = json!({"type":"active","activeFlags":[]});
        let (home, server) = fixture(vec![
            loaded(),
            target,
            ("thread/turns/list", json!({"data":turns})),
        ]);
        let mut observations = Vec::new();
        let result = super::submit_idle(
            &[home.path().to_owned()],
            SID,
            OPERATION,
            BODY,
            |_| (),
            |(), state, turn_id| {
                observations.push((state, turn_id.map(str::to_owned)));
                Ok(())
            },
            |(), _| panic!("active metadata cannot authorize a start"),
        )
        .await;
        server.await.unwrap();
        if let Some(id) = expected {
            assert_eq!(observations, [(ThreadState::Working, Some(id.to_owned()))]);
        } else {
            assert!(observations.is_empty());
        }
        assert_eq!(
            result.err(),
            Some(if expected.is_some() {
                SubmitOutcome::Working
            } else {
                SubmitOutcome::Unavailable
            })
        );
    }
}

#[tokio::test]
async fn preflight_identifies_intervening_work_only_with_valid_history() {
    for (data, expected) in [
        (json!([]), SubmitOutcome::Unavailable),
        (
            json!([{"id":"current","status":"inProgress"}]),
            SubmitOutcome::Working,
        ),
    ] {
        let (home, server) = fixture(vec![
            loaded(),
            metadata(),
            ("thread/turns/list", json!({"data":data})),
        ]);
        let mut observations = Vec::new();
        let result = super::submit_idle(
            &[home.path().to_owned()],
            SID,
            OPERATION,
            BODY,
            |_| (),
            |(), status, id| {
                observations.push((status, id.map(str::to_owned)));
                Ok(())
            },
            |(), _| panic!("neither case can submit idle input"),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(result, Err(reason) if reason == expected));
        let mut states = vec![(ThreadState::Unverified, None)];
        if expected == SubmitOutcome::Working {
            states.push((ThreadState::Working, Some("current".to_owned())));
        } else {
            states.push((ThreadState::HistoryUnavailable, None));
        }
        assert_eq!(observations, states);
    }
}

#[tokio::test]
async fn an_interrupted_idle_check_has_a_terminal_observation_but_cannot_send() {
    for (history, reason) in [
        (Value::Null, SubmitOutcome::Unavailable),
        (
            json!({"data":[{"id":"previous","status":"invalid"}]}),
            SubmitOutcome::Rejected,
        ),
        (json!({"data":[]}), SubmitOutcome::Unavailable),
    ] {
        let steps = vec![loaded(), metadata(), ("thread/turns/list", history)];
        let (home, server) = fixture(steps.clone());
        let mut seen = Vec::new();
        let result = super::submit_idle(
            &[home.path().to_owned()],
            SID,
            OPERATION,
            BODY,
            |_| 7,
            |check, state, id| {
                assert!(id.is_none());
                seen.push((check, state));
                Ok(())
            },
            |_, _| panic!("incomplete history cannot authorize delivery"),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(result, Err(actual) if actual == reason));
        assert_eq!(
            seen,
            [
                (7, ThreadState::Unverified),
                (7, ThreadState::HistoryUnavailable)
            ]
        );
        let (home, server) = fixture(steps);
        let observations = inspect_threads(&[home.path().to_owned()], &[SID.to_owned()]).await;
        server.await.unwrap();
        assert_eq!(
            observations.get(SID),
            Some(&ThreadState::HistoryUnavailable)
        );
    }
}

#[tokio::test]
async fn status_pages_once_and_requires_no_terminal_or_process() {
    let (dir, server) = fixture(vec![
        (
            "thread/loaded/list",
            json!({"data":["other"],"nextCursor":"more"}),
        ),
        loaded(),
        metadata(),
        previous(),
    ]);
    let ids = [SID.to_owned(), "unloaded".to_owned(), SID.to_owned()];
    assert_eq!(
        inspect_threads(&[dir.path().to_owned()], &ids).await,
        HashMap::from([(SID.to_owned(), ThreadState::Idle)])
    );
    server.await.unwrap();
}

#[tokio::test]
async fn a_single_text_input_starts_a_new_turn_or_joins_the_local_turn() {
    let mut cli = metadata();
    cli.1["thread"]["source"] = json!("cli");
    check(
        vec![
            loaded(),
            cli,
            previous(),
            submitted(),
            history(json!([ours()])),
        ],
        SubmitOutcome::Started,
    )
    .await;
    check(
        vec![
            loaded(),
            metadata(),
            previous(),
            submitted(),
            history(json!([
                {"type":"userMessage","clientId":"local"},ours()
            ])),
        ],
        SubmitOutcome::Interjected,
    )
    .await;
}

#[tokio::test]
async fn stale_or_ineligible_threads_are_never_submitted() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    assert!(matches!(
        submit_idle(&[dir.path().to_owned()], SID, OPERATION, BODY, || Ok(())).await,
        Err(SubmitOutcome::Unavailable)
    ));
    check(
        vec![("thread/loaded/list", json!({"data":[]}))],
        SubmitOutcome::NotListed,
    )
    .await;
    for (field, value) in [
        ("id", json!("unrelated")),
        ("originator", json!("Codex Desktop")),
        ("source", json!({"subAgent":{"other":"test"}})),
        ("source", json!("exec")),
        ("parentThreadId", json!("parent")),
        ("status", json!({"type":"notLoaded"})),
    ] {
        let mut target = metadata();
        target.1["thread"][field] = value;
        check(vec![loaded(), target], SubmitOutcome::Unloaded).await;
    }
    for input in [json!(false), json!("true"), Value::Null] {
        let mut denied = metadata();
        denied.1["thread"]["canAcceptDirectInput"] = input;
        check(vec![loaded(), denied], SubmitOutcome::Rejected).await;
    }
    let mut running = previous();
    running.1["data"][0]["status"] = json!("inProgress");
    check(vec![loaded(), metadata(), running], SubmitOutcome::Working).await;
    for flags in [json!(["waitingOnApproval"]), json!(["waitingOnUserInput"])] {
        let mut target = metadata();
        target.1["thread"]["status"] = json!({"type":"active","activeFlags":flags});
        check(vec![loaded(), target], SubmitOutcome::Working).await;
    }
    for refusal in [SubmitOutcome::Rejected, SubmitOutcome::Working] {
        let (home, server) = fixture(vec![loaded(), metadata(), previous()]);
        let result = submit_idle(&[home.path().to_owned()], SID, OPERATION, BODY, || {
            Err(refusal)
        })
        .await;
        assert!(matches!(result, Err(reason) if reason == refusal));
        server.await.unwrap();
    }
}

#[tokio::test]
async fn blank_session_or_operation_ids_are_rejected_before_opening_a_profile() {
    for (sid, input_id) in [(" \t", OPERATION), (SID, ""), (SID, " \t")] {
        assert!(matches!(
            submit_idle(&[], sid, input_id, BODY, || Ok(())).await,
            Err(SubmitOutcome::Rejected)
        ));
    }
}

#[tokio::test]
async fn invalid_previous_turn_ids_prevent_submission() {
    for id in [json!(""), json!(" \t"), Value::Null, json!(42)] {
        let mut prior = previous();
        prior.1["data"][0]["id"] = id;
        check(vec![loaded(), metadata(), prior], SubmitOutcome::Rejected).await;
    }
}

#[tokio::test]
async fn invalid_acknowledgment_ids_never_produce_a_provisional_receipt() {
    for id in [json!(""), json!(" \t"), Value::Null, json!(42)] {
        let mut ack = submitted();
        ack.1["turn"]["id"] = id;
        check(
            vec![loaded(), metadata(), previous(), ack],
            SubmitOutcome::Unknown,
        )
        .await;
    }
}

#[tokio::test]
async fn never_retry_or_credit_an_unrelated_or_unproven_start() {
    let mut stale = history(json!([ours()]));
    stale.1["data"][0]["id"] = json!("unrelated");
    let mut partial = history(json!([ours()]));
    partial.1["data"][0]["itemsView"] = json!("summary");
    let mut wrong_thread = history(json!([ours()]));
    wrong_thread.1["data"][0]["threadId"] = json!("other");
    check(
        vec![loaded(), metadata(), previous(), submitted(), wrong_thread],
        SubmitOutcome::Unknown,
    )
    .await;
    for evidence in [
        history(json!([])),
        history(json!([{"type":"userMessage","clientId":"other"}])),
        history(json!([{"type":"userMessage","content":[{"type":"text","text":BODY}]}])),
        history(json!([{"type":"agentMessage","text":"prior work"},ours()])),
        history(json!([{"type":"commandExecution"},ours()])),
        stale,
        partial,
    ] {
        let (result, times) = replay(vec![evidence.1["data"][0].clone()], Duration::ZERO).await;
        assert_eq!(result, SubmitOutcome::Unknown);
        assert_eq!(times.len(), 2);
    }
    for result in [
        Value::Null,
        json!({"queuedSubmission":{"id":"q"}}),
        json!({"turn":{"id":"previous","status":"inProgress"}}),
        json!({"turn":{"id":"new","status":"inProgress","threadId":"other"}}),
        json!({"turn":{"id":"new","status":"queued"}}),
        json!({"error":{"code":-32603,"message":"internal"}}),
    ] {
        check(
            vec![loaded(), metadata(), previous(), ("turn/start", result)],
            SubmitOutcome::Unknown,
        )
        .await;
    }
    check(
        vec![
            loaded(),
            metadata(),
            previous(),
            (
                "turn/start",
                json!({"error":{"code":-32602,"message":"invalid"}}),
            ),
        ],
        SubmitOutcome::Rejected,
    )
    .await;
}
