//! Molten can queue a completed shell's wakeup behind a running turn. Stop is
//! asynchronous, so watch the queue while the current turn is still running.
//! For an unfiltered turn that settled normally, separately check for native
//! shells that could wake an idle session. Both watches share one connection.

use super::{
    call_json_on, connect, MoltenEndpoint, RpcFailure, Sender, DEFAULT_RPC_TIMEOUT,
    MAX_RESPONSE_BYTES, SERVICE_PREFIX,
};
use bytes::{Buf, BytesMut};
use http_body_util::{BodyExt, Full};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{collections::HashMap, os::unix::fs::MetadataExt, time::Instant};
use tokio::sync::watch;
use tokio_util::task::AbortOnDropHandle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Starting,
    Live,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct State {
    pub queue: Phase,
    pub turns: Phase,
    pub suppressed: u64,
}

impl State {
    const fn new(phase: Phase) -> Self {
        Self {
            queue: phase,
            turns: phase,
            suppressed: 0,
        }
    }
}

mod quiet;
pub(super) use quiet::note_filtered;

struct Subscription {
    endpoint: MoltenEndpoint,
    inode: u64,
    state: watch::Receiver<State>,
    _task: AbortOnDropHandle<()>,
}

#[derive(Default)]
pub(crate) struct Guard(Option<Subscription>);

impl Guard {
    /// The existing desktop lifecycle owns one subscription per live socket.
    /// Changing the setting or replacing the daemon drops the entire HTTP/2 client.
    pub(crate) fn sync(&mut self, endpoint: Option<MoltenEndpoint>) -> State {
        let Some((endpoint, inode)) = endpoint.and_then(|e| {
            let inode = std::fs::symlink_metadata(&e.socket_path).ok()?.ino();
            Some((e, inode))
        }) else {
            self.0 = None;
            return State::new(Phase::Unavailable);
        };
        if let Some(sub) = &self.0 {
            if sub.endpoint == endpoint && sub.inode == inode {
                return *sub.state.borrow();
            }
        }
        let (tx, state) = watch::channel(State::new(Phase::Starting));
        let target = endpoint.clone();
        let task = tokio::spawn(async move {
            if let Err(error) = subscribe(&target, &tx).await {
                eprintln!("[askhuman-daemon] Cursor queue: {error}");
            }
            tx.send_replace(State::new(Phase::Unavailable));
        });
        self.0 = Some(Subscription {
            endpoint,
            inode,
            state,
            _task: AbortOnDropHandle::new(task),
        });
        State::new(Phase::Starting)
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Session {
    session_id: String,
    queued_turn_ids: Vec<String>,
    queue_revision: Option<u32>,
}

#[derive(Deserialize)]
struct Change {
    session: Session,
}

#[derive(Deserialize)]
struct Snapshot {
    #[serde(default)]
    sessions: Vec<Session>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    snapshot: Option<Snapshot>,
    added: Option<Change>,
    updated: Option<Change>,
    deleted: Option<Session>,
    keepalive: Option<bool>,
}

#[derive(Default)]
struct Queues(HashMap<String, (Option<u32>, Vec<String>)>);

impl Queues {
    fn changed(&mut self, event: Event) -> Vec<String> {
        let sessions = if let Some(snapshot) = event.snapshot {
            self.0.clear();
            snapshot.sessions
        } else if let Some(change) = event.added.or(event.updated) {
            vec![change.session]
        } else {
            if let Some(session) = event.deleted {
                self.0.remove(&session.session_id);
            }
            return Vec::new();
        };
        sessions
            .into_iter()
            .filter_map(|session| {
                let id = session.session_id;
                if session.queued_turn_ids.is_empty() {
                    self.0.remove(&id);
                    return None;
                }
                let next = (session.queue_revision, session.queued_turn_ids);
                if self.0.get(&id) == Some(&next) {
                    return None;
                }
                self.0.insert(id.clone(), next);
                Some(id)
            })
            .collect()
    }
}

// allWorkspaces also sees sessions belonging to other clients. Check the
// persisted owner before inspecting a queue or acting on a completed turn.
fn desktop_owns(endpoint: &MoltenEndpoint, id: &str) -> bool {
    let Some(db) = super::find_session_sqlite_in([endpoint.daemon_root.clone()], id)
        .and_then(|path| super::open_session_sqlite_ro(&path))
    else {
        return false;
    };
    db.query_row(
        "SELECT json_extract(value, '$') FROM ItemTable WHERE key='agentHost:owningClientInstanceId'",
        [], |row| row.get::<_, String>(0)
    ).is_ok_and(|owner| owner == endpoint.client_instance_id)
}

fn shell_completion_id(turn: &Value) -> Option<&str> {
    let items = turn
        .pointer("/action/backgroundTaskCompletionAction/completions")?
        .as_array()?;
    if items.is_empty()
        || !items.iter().all(|c| {
            (c["kind"] == "BACKGROUND_TASK_KIND_SHELL" || c["kind"] == 1)
                && (c["reason"] == "BACKGROUND_TASK_COMPLETION_REASON_TASK_FINISHED"
                    || c["reason"] == 1)
        })
    {
        return None;
    }
    turn["turnId"].as_str().filter(|id| !id.is_empty())
}

async fn suppress(sender: &mut Sender, id: &str) -> Result<u64, RpcFailure> {
    let queue = call_json_on(
        sender,
        "ListQueuedTurns",
        &json!({"sessionId": id}),
        Instant::now() + DEFAULT_RPC_TIMEOUT,
    )
    .await?;
    let mut count = 0;
    for turn_id in queue["turns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(shell_completion_id)
    {
        let request = json!({
            "sessionId": id, "turnId": turn_id, "reason": "AskHuman: suppress background shell completion"
        });
        let result = call_json_on(
            sender,
            "CancelQueuedTurn",
            &request,
            Instant::now() + DEFAULT_RPC_TIMEOUT,
        )
        .await?;
        if result["cancelled"] == true {
            count += 1;
        }
    }
    Ok(count)
}

const STREAM_TYPE: &str = "application/connect+json";

struct Stream {
    body: hyper::body::Incoming,
    buffer: BytesMut,
}

impl Stream {
    async fn open(sender: &mut Sender, method: &str, payload: &Value) -> anyhow::Result<Self> {
        let body = serde_json::to_vec(payload)?;
        let mut envelope = vec![0];
        envelope.extend((body.len() as u32).to_be_bytes());
        envelope.extend(body);
        let request = http::Request::post(format!("http://localhost{SERVICE_PREFIX}/{method}"))
            .header(http::header::CONTENT_TYPE, STREAM_TYPE)
            .header("connect-protocol-version", "1")
            .body(Full::new(envelope.into()))?;
        let response =
            tokio::time::timeout(DEFAULT_RPC_TIMEOUT, sender.send_request(request)).await??;
        anyhow::ensure!(response.status().is_success(), "{method} unavailable");
        Ok(Self {
            body: response.into_body(),
            buffer: BytesMut::new(),
        })
    }

    // Connect envelopes can span HTTP/2 frames or share a frame. Keep all
    // partial input on the stream so cancelling a pending read loses no bytes.
    async fn next<T: DeserializeOwned>(&mut self) -> anyhow::Result<T> {
        loop {
            let buffer = &mut self.buffer;
            if buffer.len() >= 5 {
                let size = (&buffer[1..5]).get_u32() as usize;
                anyhow::ensure!(
                    buffer[0] == 0 && size <= MAX_RESPONSE_BYTES,
                    "watch ended or unsupported frame"
                );
                if buffer.len() >= 5 + size {
                    buffer.advance(5);
                    return Ok(serde_json::from_slice(&buffer.split_to(size))?);
                }
            }
            let Some(frame) = self.body.frame().await else {
                anyhow::bail!("watch disconnected");
            };
            if let Ok(data) = frame?.into_data() {
                buffer.extend_from_slice(&data);
            }
        }
    }
}

async fn subscribe(endpoint: &MoltenEndpoint, tx: &watch::Sender<State>) -> anyhow::Result<()> {
    let sender = connect(&endpoint.socket_path, DEFAULT_RPC_TIMEOUT)
        .await
        .map_err(|_| anyhow::anyhow!("Molten connection unavailable"))?;
    let queue_sender = sender.clone();
    // An older host can still support queue cancellation without quiet aborts.
    tokio::join!(
        async {
            if let Err(err) = watch_sessions(queue_sender, endpoint, tx).await {
                eprintln!("[askhuman-daemon] Cursor session watch: {err}");
            }
            tx.send_modify(|s| s.queue = Phase::Unavailable);
        },
        async {
            if let Err(err) = quiet::watch_turns(sender, endpoint, tx).await {
                eprintln!("[askhuman-daemon] Cursor turn watch: {err}");
            }
            tx.send_modify(|s| s.turns = Phase::Unavailable);
        }
    );
    Ok(())
}

async fn owned(endpoint: &MoltenEndpoint, id: String) -> anyhow::Result<Option<String>> {
    // SQLite can wait on a writer. Keep it off the daemon's event loop.
    let target = endpoint.clone();
    Ok(tokio::task::spawn_blocking(move || desktop_owns(&target, &id).then_some(id)).await?)
}

async fn watch_sessions(
    mut sender: Sender,
    endpoint: &MoltenEndpoint,
    tx: &watch::Sender<State>,
) -> anyhow::Result<()> {
    let mut stream =
        Stream::open(&mut sender, "WatchSessions", &json!({"allWorkspaces":true})).await?;
    let mut queues = Queues::default();
    loop {
        let event: Event = stream.next().await?;
        if event.keepalive == Some(true) {
            continue;
        }
        if event.snapshot.is_some() {
            tx.send_modify(|s| s.queue = Phase::Live);
        }
        for id in queues.changed(event) {
            let Some(id) = owned(endpoint, id).await? else {
                continue;
            };
            match suppress(&mut sender, &id).await {
                Ok(removed) => tx.send_modify(|s| {
                    s.queue = Phase::Live;
                    s.suppressed += removed;
                }),
                // A session can be deleted after its queue update.
                Err(RpcFailure::Rejected { code, .. }) if code == "not_found" => continue,
                Err(RpcFailure::Rejected { code, .. }) if code == "unimplemented" => {
                    anyhow::bail!("Molten queue control unavailable");
                }
                // An oversized queue or a transient failure belongs to this update.
                Err(_) => tx.send_modify(|s| s.queue = Phase::Unavailable),
            }
        }
    }
}

#[cfg(test)]
mod tests;
