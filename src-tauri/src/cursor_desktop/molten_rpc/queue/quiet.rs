//! The desktop host supports suppressWakeups only on the session-wide RPC.
//! Observe a complete turn from this client, then narrow the operation to
//! running native shells. Never fall back to a signal or a per-work abort.

use super::{
    call_json_on, owned, MoltenEndpoint, Phase, RpcFailure, Sender, State, Stream,
    DEFAULT_RPC_TIMEOUT,
};
use futures_util::{stream::FuturesUnordered, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Instant,
};
use tokio::sync::watch;

// SendMessage and the desktop watcher run in the same AskHuman daemon. A
// session can switch back to unfiltered UI sends, so match the receipt by turn.
static FILTERED: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(in crate::cursor_desktop::molten_rpc) fn note_filtered(
    session: &str,
    single_turn: bool,
    reply: &Value,
) {
    if single_turn {
        if let Some(id) = reply["turnId"].as_str().filter(|s| !s.is_empty()) {
            FILTERED
                .lock()
                .unwrap()
                .insert(session.to_owned(), id.to_owned());
        }
    }
}

fn take_filtered(session: &str, turn: &str) -> bool {
    let mut filtered = FILTERED.lock().unwrap();
    if filtered.get(session).is_some_and(|id| id == turn) {
        filtered.remove(session);
        true
    } else {
        false
    }
}

fn completed(outcome: &Value) -> bool {
    outcome == "AGENT_HOST_TURN_OUTCOME_COMPLETED" || outcome == 1
}

fn idle(session: &Value, id: &str) -> bool {
    session["sessionId"] == id
        && (session["status"] == "AGENT_HOST_SESSION_STATUS_IDLE" || session["status"] == 1)
        && completed(&session["lastTurnOutcome"])
        && session["runningTurnId"].is_null()
        && (session.get("queuedTurnIds").is_none()
            || session["queuedTurnIds"]
                .as_array()
                .is_some_and(Vec::is_empty))
        && session["parent"].is_null()
        && session["sideChat"].is_null()
        && session["cloud"].is_null()
        && session["managerSessionId"].is_null()
}

fn timestamp(value: &Value) -> Option<u64> {
    // Connect JSON normally encodes 64-bit integers as decimal strings.
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| *n > 0)
}

fn only_running_shells(snapshot: &Value, settled_at: u64) -> bool {
    snapshot["work"].as_array().is_some_and(|items| {
        !items.is_empty()
            && items.iter().all(|item| {
                (item["kind"] == "AGENT_HOST_BACKGROUND_WORK_KIND_SHELL" || item["kind"] == 1)
                    && (item["state"] == "AGENT_HOST_BACKGROUND_WORK_STATE_RUNNING"
                        || item["state"] == 1)
                    && item["hasAbort"] == true
                    && timestamp(&item["metadata"]["startTimeMs"])
                        .is_some_and(|start| start <= settled_at)
            })
    })
}

async fn eligible(
    mut sender: Sender,
    endpoint: &MoltenEndpoint,
    id: &str,
    settled_at: u64,
) -> anyhow::Result<bool> {
    if owned(endpoint, id.to_owned()).await?.is_none() {
        return Ok(false);
    }
    // Read exactly one full snapshot, including subagents. Drop this short
    // subscription before checking the session again on the same connection.
    let snapshot: Value = {
        let mut work = Stream::open(
            &mut sender,
            "WatchSessionBackgroundWork",
            &json!({"sessionId":id}),
        )
        .await?;
        work.next().await?
    };
    if !only_running_shells(&snapshot["snapshot"], settled_at) {
        return Ok(false);
    }
    let sessions = rpc(
        &mut sender,
        "ListSessions",
        json!({"sessionId":id,"allWorkspaces":true,"limit":1}),
    )
    .await?;
    Ok(idle(&sessions["sessions"][0], id))
}

async fn rpc(sender: &mut Sender, method: &str, payload: Value) -> anyhow::Result<Value> {
    match call_json_on(
        sender,
        method,
        &payload,
        Instant::now() + DEFAULT_RPC_TIMEOUT,
    )
    .await
    {
        Ok(value) => Ok(value),
        Err(RpcFailure::Rejected { code, .. }) if code == "not_found" => Ok(Value::Null),
        Err(_) => anyhow::bail!("{method} unavailable"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Turn {
    session_id: String,
    started: Option<Value>,
    settled: Option<Value>,
}

#[derive(Default)]
struct Turns(HashMap<String, String>);

impl Turns {
    fn observe(&mut self, turn: Turn) -> Option<(String, String, u64)> {
        let id = turn.session_id;
        if let Some(start) = turn.started {
            self.0.insert(id, start["turnId"].as_str()?.to_owned());
            return None;
        }
        let end = turn.settled?;
        let tid = end["turnId"].as_str().filter(|s| !s.is_empty())?;
        let filtered = take_filtered(&id, tid);
        if self.0.get(&id)?.as_str() != tid {
            return None;
        }
        let settled = timestamp(&end["settledAtMs"]);
        if let Some(at) = settled.filter(|_| !filtered && completed(&end["outcome"])) {
            Some((id, tid.to_owned(), at))
        } else {
            self.0.remove(&id);
            None
        }
    }

    fn claim(&mut self, id: &str, tid: &str) -> bool {
        if self.0.get(id).map(String::as_str) != Some(tid) {
            return false;
        }
        self.0.remove(id);
        true
    }
}

#[derive(Deserialize)]
struct Event {
    ready: Option<Value>,
    turn: Option<Turn>,
}

pub(super) async fn watch_turns(
    mut sender: Sender,
    endpoint: &MoltenEndpoint,
    tx: &watch::Sender<State>,
) -> anyhow::Result<()> {
    let info = rpc(
        &mut sender,
        "GetDaemonInfo",
        json!({
            "expectedApiSchemaRevision":"1","desiredLocalLoopEnabled":false,"allowNewerSchema":true
        }),
    )
    .await?;
    anyhow::ensure!(
        info["capabilities"].as_array().is_some_and(|caps| caps
            .iter()
            .any(|c| c == "agent_host_abort_without_wakeup.v1")),
        "silent abort unsupported"
    );
    let mut turns = Stream::open(
        &mut sender,
        "WatchTurns",
        &json!({"clientInstanceId":endpoint.client_instance_id}),
    )
    .await?;
    let ready: Event = tokio::time::timeout(DEFAULT_RPC_TIMEOUT, turns.next()).await??;
    anyhow::ensure!(ready.ready.is_some(), "missing turn watch readiness");
    tx.send_modify(|s| s.turns = Phase::Live);
    let mut current = Turns::default();
    let mut checks = FuturesUnordered::new();
    loop {
        // Drain new starts before dispatching any destructive request. A
        // disconnect also drops every pending check instead of replaying it.
        tokio::select! {
            biased;
            event = turns.next::<Event>() => {
                let Some((id, tid, settled_at)) = event?.turn.and_then(|turn| current.observe(turn)) else {
                    continue;
                };
                let client = sender.clone();
                checks.push(async move {
                    let result = tokio::time::timeout(DEFAULT_RPC_TIMEOUT, eligible(client, endpoint, &id, settled_at)).await;
                    (id, tid, result)
                });
            }
            Some((id, tid, result)) = checks.next(), if !checks.is_empty() => {
                if !current.claim(&id, &tid) {
                    continue;
                }
                let Ok(Ok(can_stop)) = result else {
                    tx.send_modify(|s| s.turns = Phase::Unavailable);
                    continue;
                };
                if can_stop {
                    // This RPC has no turn-id precondition. Keep the last
                    // idle check immediately adjacent to the dispatch.
                    let reply = rpc(&mut sender, "AbortAllBackgroundWork", json!({
                        "sessionId":id, "kind":"AGENT_HOST_BACKGROUND_WORK_KIND_SHELL",
                        "state":"AGENT_HOST_BACKGROUND_WORK_STATE_RUNNING", "suppressWakeups":true
                    })).await?;
                    if let Some(n) = reply["abortedCount"].as_u64().filter(|n| *n > 0) {
                        eprintln!("[askhuman-daemon] Cursor quietly stopped {n} background shell(s)");
                    }
                }
                if tx.borrow().turns != Phase::Live {
                    tx.send_modify(|s| s.turns = Phase::Live);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(tid: &str) -> Turn {
        Turn {
            session_id: "test-turns".into(),
            started: Some(json!({"turnId":tid})),
            settled: None,
        }
    }

    fn ended(tid: &str, outcome: Value) -> Turn {
        Turn {
            session_id: "test-turns".into(),
            started: None,
            settled: Some(json!({
                "turnId":tid,"outcome":outcome,"settledAtMs":"2000"
            })),
        }
    }

    #[test]
    fn requires_matching_start_and_normal_end_then_claims_once() {
        let mut turns = Turns::default();
        assert!(turns.observe(ended("late", json!(1))).is_none());
        for outcome in [
            json!(2),
            json!(3),
            json!("AGENT_HOST_TURN_OUTCOME_INTERRUPTED"),
            json!(null),
        ] {
            turns.observe(started("t"));
            assert!(turns.observe(ended("t", outcome)).is_none());
            assert!(!turns.claim("test-turns", "t"));
        }
        turns.observe(started("manual"));
        assert!(turns.observe(ended("stale", json!(1))).is_none());
        assert_eq!(
            turns.observe(ended("manual", json!("AGENT_HOST_TURN_OUTCOME_COMPLETED"))),
            Some(("test-turns".into(), "manual".into(), 2000))
        );
        assert!(turns.claim("test-turns", "manual"));
        assert!(!turns.claim("test-turns", "manual"));
    }

    #[test]
    fn filtered_turn_is_preserved_and_a_new_start_invalidates_a_pending_check() {
        let mut turns = Turns::default();
        note_filtered("test-turns", true, &json!({"turnId":"protected"}));
        turns.observe(started("protected"));
        assert!(turns.observe(ended("protected", json!(1))).is_none());
        turns.observe(started("manual"));
        assert!(turns.observe(ended("manual", json!(1))).is_some());
        turns.observe(started("next"));
        assert!(!turns.claim("test-turns", "manual"));
        assert!(turns.observe(ended("next", json!(1))).is_some());
    }

    #[test]
    fn requires_fresh_idle_root_session_without_a_follow_up() {
        let row = json!({"sessionId":"s","status":1,"lastTurnOutcome":1});
        assert!(idle(&row, "s"));
        assert!(!idle(&row, "other"));
        for (key, value) in [
            ("status", json!(2)),
            ("status", json!(3)),
            ("status", json!(null)),
            ("lastTurnOutcome", json!(2)),
            ("lastTurnOutcome", json!(null)),
            ("runningTurnId", json!("next")),
            ("queuedTurnIds", json!(["next"])),
            ("parent", json!({})),
            ("sideChat", json!({})),
            ("cloud", json!({})),
            ("managerSessionId", json!("parent")),
        ] {
            let mut session = row.clone();
            session[key] = value;
            assert!(!idle(&session, "s"), "{key}");
        }
    }

    #[test]
    fn refuses_subagents_queued_work_unknowns_and_shells_started_after_settlement() {
        let shell = json!({"kind":1, "state":1,"hasAbort":true,"metadata":{"startTimeMs":"1000"}});
        assert!(only_running_shells(&json!({"work":[shell,shell]}), 2000));
        assert!(!only_running_shells(&json!({"work":[]}), 2000));
        for (key, value) in [
            ("kind", json!(2)),
            ("kind", json!(99)),
            ("state", json!(2)),
            ("hasAbort", json!(false)),
            ("metadata", json!({})),
            ("metadata", json!({"startTimeMs":"2001"})),
        ] {
            let mut other = shell.clone();
            other[key] = value;
            assert!(
                !only_running_shells(&json!({"work":[shell,other]}), 2000),
                "{key}"
            );
        }
    }
}
