//! Short-lived connections to the local server that already owns the requested thread.
//! This path never resumes a thread or subscribes to its app-server events.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::Instant;

use super::Connection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubmitOutcome {
    Started,
    Interjected,
    /// Already active at preflight. No input has been sent.
    Working,
    Unavailable,
    Ambiguous,
    /// No match in the loaded list. A standalone working CLI need not appear there.
    NotListed,
    Unloaded,
    Rejected,
    /// The server may have accepted this input. Never dispatch it again.
    Unknown,
}

async fn connect(home: &Path) -> Result<Connection, SubmitOutcome> {
    if !home.is_absolute() {
        return Err(SubmitOutcome::Unavailable);
    }
    Connection::connect(home, "askhuman_feishu")
        .await
        .map_err(|_| SubmitOutcome::Unavailable)
}

fn nonblank(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

/// A successful thread/read can come from storage. Check residency separately and
/// intersect it with registrations supplied by the caller for this profile only.
async fn loaded(server: &mut Connection) -> Result<HashSet<String>, SubmitOutcome> {
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let response = server
            .exchange("thread/loaded/list", json!({"cursor":cursor,"limit":100}))
            .await
            .map_err(|_| SubmitOutcome::Unavailable)?;
        let result = &response["result"];
        for value in result["data"]
            .as_array()
            .ok_or(SubmitOutcome::Unavailable)?
        {
            let id = nonblank(value).ok_or(SubmitOutcome::Unavailable)?;
            ids.insert(id.to_owned());
        }
        match &result["nextCursor"] {
            Value::Null => return Ok(ids),
            Value::String(next) if !next.trim().is_empty() && seen.insert(next.clone()) => {
                cursor = Some(next.clone());
            }
            _ => return Err(SubmitOutcome::Unavailable),
        }
    }
}

async fn require_idle(
    server: &mut Connection,
    sid: &str,
    check_steer: bool,
    observe: &mut impl FnMut(ThreadState, Option<&str>) -> Result<(), SubmitOutcome>,
) -> Result<(), SubmitOutcome> {
    let response = server
        .exchange("thread/read", json!({"threadId":sid,"includeTurns":false}))
        .await
        .map_err(|_| SubmitOutcome::Unavailable)?;
    let thread = &response["result"]["thread"];
    // A failed first read is not a lifecycle observation. The current send
    // must stop, but there is no evidence to invalidate an earlier work report.
    if response.get("error").is_some() || nonblank(&thread["id"]).is_none() {
        return Err(SubmitOutcome::Unavailable);
    }
    let mut refuse = |state, outcome| {
        observe(state, None)?;
        Err(outcome)
    };
    // Shared TUI sessions can use the vscode source. A child can inherit the
    // same originator, but its source is a nested subAgent object.
    if thread["id"] != sid
        || thread["originator"] != "codex-tui"
        || !matches!(thread["source"].as_str(), Some("cli" | "vscode"))
        || !thread["parentThreadId"].is_null()
    {
        return refuse(ThreadState::Mismatched, SubmitOutcome::Unloaded);
    }
    let accepts_input = matches!(
        thread.get("canAcceptDirectInput"),
        None | Some(Value::Bool(true))
    );
    match thread["status"]["type"].as_str() {
        Some("idle") if accepts_input => Ok(()),
        Some("active") => {
            // Status needs no turn ID. A pending approval or question can use
            // the normal hook queue, but must never receive a native steer.
            let unblocked = thread["status"]
                .get("activeFlags")
                .is_none_or(|flags| flags.as_array().is_some_and(Vec::is_empty));
            if !check_steer || !accepts_input || !unblocked {
                return refuse(ThreadState::Working, SubmitOutcome::Working);
            }
            let latest = latest_turn(server, sid, "notLoaded").await;
            let Some((id, TurnState::InProgress)) = latest.as_ref().and_then(turn_identity) else {
                // The owner was active. Inconclusive history cannot authorize this
                // write or retire a turn that may still be producing real hooks.
                return Err(SubmitOutcome::Unavailable);
            };
            observe(ThreadState::Working, Some(id))?;
            Err(SubmitOutcome::Working)
        }
        Some("notLoaded") => refuse(ThreadState::Unloaded, SubmitOutcome::Unloaded),
        Some("idle") => refuse(ThreadState::HistoryUnavailable, SubmitOutcome::Rejected),
        _ => Err(SubmitOutcome::Unavailable),
    }
}

/// Keep each loaded set on the connection which reported it. A profile
/// without a socket cannot own a loaded thread. A listed but unreadable
/// service prevents establishing exclusive ownership across profiles.
struct Profile<'a> {
    home: &'a Path,
    server: Connection,
    ids: HashSet<String>,
}

struct Profiles<'a>(Vec<Profile<'a>>);

impl<'a> Profiles<'a> {
    async fn open(homes: &'a [PathBuf]) -> Result<Self, SubmitOutcome> {
        let mut servers = Vec::new();
        let unavailable = if homes.len() > 1 {
            SubmitOutcome::Ambiguous
        } else {
            SubmitOutcome::Unavailable
        };
        for home in homes {
            if !home.is_absolute() {
                return Err(unavailable);
            }
            if !Connection::socket(home)
                .try_exists()
                .map_err(|_| unavailable)?
            {
                continue;
            }
            let mut server = connect(home).await.map_err(|_| unavailable)?;
            let ids = loaded(&mut server).await.map_err(|_| unavailable)?;
            servers.push(Profile { home, server, ids });
        }
        if servers.is_empty() {
            return Err(SubmitOutcome::Unavailable);
        }
        Ok(Self(servers))
    }

    fn owner(&self, sid: &str) -> Result<usize, SubmitOutcome> {
        let mut matches = self
            .0
            .iter()
            .enumerate()
            .filter(|(_, profile)| profile.ids.contains(sid));
        let (owner, _) = matches.next().ok_or(SubmitOutcome::NotListed)?;
        if matches.next().is_some() {
            return Err(SubmitOutcome::Ambiguous);
        }
        Ok(owner)
    }
}

/// A missing listing alone says nothing about a standalone working client.
/// Preserve explicit evidence from the service for the lifetime of its work report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadState {
    /// The owner reported idle and its last turn is still being checked.
    Unverified,
    /// The idle observation stands, but no usable history can authorize input.
    HistoryUnavailable,
    Ambiguous,
    Idle,
    Working,
    /// The service returned a different identity or a non-CLI thread.
    Mismatched,
    /// The selected service explicitly reported the original CLI thread as not loaded.
    Unloaded,
}

/// A card can overlap a text command. Order each read after enumeration
/// and publish it before waiting for any other thread on the same connection.
pub(crate) async fn inspect_threads<C: Copy>(
    homes: &[PathBuf],
    sessions: &[String],
    begin: impl Fn(&str) -> C,
    mut observe: impl FnMut(&str, C, ThreadState, Option<&str>),
) {
    if sessions.is_empty() {
        return;
    }
    let Ok(mut profiles) = Profiles::open(homes).await else {
        return;
    };
    let mut seen = HashSet::new();
    for sid in sessions {
        if !seen.insert(sid) {
            continue;
        }
        match profiles.owner(sid) {
            Ok(owner) => {
                let check = begin(sid);
                let _ = preflight(
                    &mut profiles.0[owner].server,
                    sid,
                    false,
                    |status, turn_id| {
                        observe(sid, check, status, turn_id);
                        Ok(())
                    },
                )
                .await;
            }
            Err(SubmitOutcome::Ambiguous) => observe(sid, begin(sid), ThreadState::Ambiguous, None),
            _ => {}
        }
    }
}

async fn latest_turn(server: &mut Connection, sid: &str, view: &str) -> Option<Value> {
    let mut response = server
        .exchange(
            "thread/turns/list",
            json!({"threadId":sid,"limit":1,"sortDirection":"desc","itemsView":view}),
        )
        .await
        .ok()?;
    let turns = response
        .get_mut("result")?
        .get_mut("data")?
        .as_array_mut()?;
    if turns.len() != 1 {
        return None;
    }
    turns
        .pop()
        .filter(|turn| turn.get("threadId").is_none_or(|id| id == sid))
}

enum TurnState {
    InProgress,
    Finished,
}

fn turn_identity(turn: &Value) -> Option<(&str, TurnState)> {
    let id = nonblank(&turn["id"])?;
    let state = match turn["status"].as_str()? {
        "inProgress" => TurnState::InProgress,
        "completed" | "failed" | "interrupted" => TurnState::Finished,
        _ => return None,
    };
    Some((id, state))
}

async fn preflight(
    server: &mut Connection,
    sid: &str,
    check_steer: bool,
    mut observe: impl FnMut(ThreadState, Option<&str>) -> Result<(), SubmitOutcome>,
) -> Result<String, SubmitOutcome> {
    require_idle(server, sid, check_steer, &mut observe).await?;
    // An idle TUI already contradicts stale work. Do not let a concurrent command
    // enqueue against that report while history is pending, missing or malformed.
    observe(ThreadState::Unverified, None)?;
    let previous = latest_turn(server, sid, "notLoaded").await;
    match previous.as_ref().and_then(turn_identity) {
        Some((id, TurnState::Finished)) => {
            observe(ThreadState::Idle, Some(id))?;
            Ok(id.to_owned())
        }
        Some((id, TurnState::InProgress)) => {
            // A local turn can start after the idle read but before its hooks arrive.
            observe(ThreadState::Working, Some(id))?;
            Err(SubmitOutcome::Working)
        }
        None => {
            // Finish the observation even on a disconnected or malformed read.
            // Only a valid history response could still identify a running turn.
            observe(ThreadState::HistoryUnavailable, None)?;
            Err(if previous.is_some() {
                SubmitOutcome::Rejected
            } else {
                SubmitOutcome::Unavailable
            })
        }
    }
}

/// Only an acknowledged submission can be handed off for a provisional receipt
/// and read-only confirmation. No user text is retained for replay.
pub(crate) struct Confirmation {
    history: ThreadHistory,
    turn_id: String,
    input_id: String,
    accepted: Instant,
}

/// The verifier only needs a single, thread-scoped read operation.
trait History {
    fn latest(&mut self) -> impl std::future::Future<Output = Option<Value>> + Send;
}

struct ThreadHistory {
    server: Connection,
    sid: String,
}

impl History for ThreadHistory {
    async fn latest(&mut self) -> Option<Value> {
        latest_turn(&mut self.server, &self.sid, "full").await
    }
}

impl Confirmation {
    pub(crate) fn turn_id(&self) -> &str {
        &self.turn_id
    }

    pub(crate) async fn confirm(self) -> SubmitOutcome {
        confirm_input(self.accepted, &self.turn_id, &self.input_id, self.history).await
    }
}

/// Bind the registration to this preflight, then let the caller record its
/// result and recheck permissions immediately before the only possible write.
/// The dispatcher reserves `input_id` once for this numbered Feishu command.
pub(crate) async fn submit_idle<C: Copy>(
    homes: &[PathBuf],
    sid: &str,
    input_id: &str,
    body: &str,
    begin: impl FnOnce(Option<&Path>) -> C,
    mut observe: impl FnMut(C, ThreadState, Option<&str>) -> Result<(), SubmitOutcome>,
    prepare: impl FnOnce(C, &str) -> Result<String, SubmitOutcome>,
) -> Result<Confirmation, SubmitOutcome> {
    if sid.trim().is_empty() || input_id.trim().is_empty() || body.trim().is_empty() {
        return Err(SubmitOutcome::Rejected);
    }
    let mut profiles = Profiles::open(homes).await?;
    let index = match profiles.owner(sid) {
        Err(SubmitOutcome::Ambiguous) => {
            observe(begin(None), ThreadState::Ambiguous, None)?;
            return Err(SubmitOutcome::Ambiguous);
        }
        owner => owner?,
    };
    let Profile {
        home, mut server, ..
    } = profiles.0.swap_remove(index);
    drop(profiles);
    let check = begin(Some(home));
    let previous = preflight(&mut server, sid, true, |status, turn_id| {
        observe(check, status, turn_id)
    })
    .await?;
    let body = prepare(check, body)?;
    let params = super::input_params(sid, input_id, &body, &[]);
    let Ok(response) = server.exchange("turn/start", params).await else {
        return Err(SubmitOutcome::Unknown);
    };
    if let Some(error) = response.get("error") {
        // Only explicit, pre-admission protocol errors establish non-delivery.
        return Err(match error["code"].as_i64() {
            Some(code) if super::rejected_before_admission(code) => SubmitOutcome::Rejected,
            _ => SubmitOutcome::Unknown,
        });
    }
    let submitted = &response["result"]["turn"];
    if submitted.get("threadId").is_some_and(|id| id != sid) {
        return Err(SubmitOutcome::Unknown);
    }
    let Some((turn_id, TurnState::InProgress)) = turn_identity(submitted) else {
        return Err(SubmitOutcome::Unknown);
    };
    if turn_id == previous {
        return Err(SubmitOutcome::Unknown);
    }
    Ok(Confirmation {
        history: ThreadHistory {
            server,
            sid: sid.to_owned(),
        },
        turn_id: turn_id.to_owned(),
        input_id: input_id.to_owned(),
        accepted: Instant::now(),
    })
}

// Absolute offsets from the acknowledgement. The last read still has the normal
// per-request timeout. No write is reachable from the confirmation loop.
const CHECK_MS: [u64; 10] = [0, 250, 750, 1500, 2500, 3500, 4500, 8000, 13000, 20000];

async fn confirm_input(
    accepted: Instant,
    turn_id: &str,
    input_id: &str,
    mut history: impl History,
) -> SubmitOutcome {
    for offset in CHECK_MS {
        if offset != 0 {
            let next = accepted + Duration::from_millis(offset);
            // Skip slots missed during a slow read. Never issue a burst to catch up.
            if next <= Instant::now() {
                continue;
            }
            tokio::time::sleep_until(next).await;
        }
        let Some(outcome) = history
            .latest()
            .await
            .and_then(|turn| classify_input(&turn, turn_id, input_id))
        else {
            return SubmitOutcome::Unknown;
        };
        if outcome != SubmitOutcome::Unknown {
            return outcome;
        }
    }
    SubmitOutcome::Unknown
}

/// Invalid evidence ends confirmation with None. A valid snapshot that does
/// not yet identify the input returns Some(Unknown) and permits another read.
fn classify_input(turn: &Value, turn_id: &str, input_id: &str) -> Option<SubmitOutcome> {
    let (id, _) = turn_identity(turn)?;
    let full = match turn["itemsView"].as_str()? {
        "full" => true,
        "summary" | "notLoaded" => false,
        _ => return None,
    };
    let mut position = SubmitOutcome::Started;
    let mut outcome = None;
    for item in turn["items"].as_array()? {
        let kind = nonblank(&item["type"])?;
        if kind == "userMessage" {
            let client_id = match &item["clientId"] {
                Value::Null => None,
                value => Some(nonblank(value)?),
            };
            if client_id == Some(input_id) && outcome.replace(position).is_some() {
                return None;
            }
            position = SubmitOutcome::Interjected;
        } else if position == SubmitOutcome::Started {
            // An autonomous turn can already be running without a user item.
            // The first user message alone cannot prove that it started that work.
            position = SubmitOutcome::Unknown;
        }
    }
    if id != turn_id || !full {
        return Some(SubmitOutcome::Unknown);
    }
    Some(outcome.unwrap_or(SubmitOutcome::Unknown))
}

#[cfg(test)]
#[path = "idle_tests.rs"]
mod tests;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use tests::{
    active_target_fixture, idle_target_fixture, incomplete_idle_fixture, missing_target_fixture,
    paused_unload_fixture, preflight_fixture, running_target_fixture, steer_target_fixture,
};
