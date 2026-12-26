//! Codex CLI shared app-server. Failure observation stays read-only and separate from messaging.
//! Numbered Feishu commands can start a turn directly on a verified idle CLI thread.

#[cfg(any(target_os = "macos", all(test, unix)))]
mod idle;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use idle::{
    active_target_fixture, idle_target_fixture, incomplete_idle_fixture, missing_target_fixture,
    paused_unload_fixture, preflight_fixture, running_target_fixture, steer_target_fixture,
};
#[cfg(target_os = "macos")]
pub(crate) use idle::{inspect_threads, submit_idle, SubmitOutcome, ThreadState};

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use futures_util::{SinkExt, StreamExt};
#[cfg(any(unix, test))]
use serde_json::json;
use serde_json::Value;
#[cfg(unix)]
use tokio::net::UnixStream;
#[cfg(unix)]
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message};
#[cfg(unix)]
use tokio_tungstenite::WebSocketStream;

use super::result::{Observation, TurnOutcome, TurnResult};
use crate::models::FileAttachment;

#[cfg(unix)]
const MAX_FRAME: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
#[cfg(unix)]
const RPC_URL: &str = "ws://localhost/rpc";

#[cfg(unix)]
struct Proxy(Connection);

#[cfg(unix)]
impl Proxy {
    async fn connect(home: &Path) -> Result<Self, String> {
        Connection::connect(home, "askhuman_observer")
            .await
            .map(Self)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if !matches!(method, "initialize" | "thread/read" | "thread/turns/list") {
            return Err("Codex observer only permits read-only requests".into());
        }
        let response = self.0.exchange(method, params).await?;
        response
            .get("result")
            .cloned()
            .ok_or_else(|| "Codex observer request was rejected".into())
    }
}

#[cfg(unix)]
struct Connection {
    stream: WebSocketStream<UnixStream>,
    next_id: u64,
}

#[cfg(unix)]
impl Connection {
    fn socket(home: &Path) -> PathBuf {
        home.join("app-server-control/app-server-control.sock")
    }

    async fn connect(home: &Path, client: &str) -> Result<Self, String> {
        let socket = Self::socket(home);
        if !socket.exists() {
            return Err("Codex CLI shared server is unavailable".into());
        }
        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(MAX_FRAME);
        ws_config.max_frame_size = Some(MAX_FRAME);
        let (stream, _) = tokio::time::timeout(REQUEST_TIMEOUT, async {
            let io = UnixStream::connect(&socket)
                .await
                .map_err(|e| e.to_string())?;
            tokio_tungstenite::client_async_with_config(RPC_URL, io, Some(ws_config))
                .await
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|_| "Codex connection timed out".to_string())??;

        let mut connection = Self { stream, next_id: 0 };
        let response = connection
            .exchange(
                "initialize",
                json!({"clientInfo":{"name":client,"version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
            )
            .await?;
        if !response["result"].is_object() || response.get("error").is_some() {
            return Err("Codex initialization was rejected".into());
        }
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            connection
                .stream
                .send(Message::Text("{\"method\":\"initialized\"}".into())),
        )
        .await
        .map_err(|_| "Codex connection timed out".to_string())?
        .map_err(|e| e.to_string())?;
        Ok(connection)
    }

    async fn exchange(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let payload = serde_json::to_string(&json!({"id":id,"method":method,"params":params}))
            .map_err(|e| e.to_string())?;
        tokio::time::timeout(REQUEST_TIMEOUT, async {
            self.stream
                .send(Message::Text(payload.into()))
                .await
                .map_err(|e| e.to_string())?;
            loop {
                let message = match self.stream.next().await {
                    Some(Ok(message)) => message,
                    Some(Err(error)) => {
                        return Err(format!("Codex connection stream error: {error}"))
                    }
                    None => return Err("Codex connection closed".into()),
                };
                let response: Value = match message {
                    Message::Text(text) => {
                        serde_json::from_str(&text).map_err(|e| e.to_string())?
                    }
                    Message::Binary(bytes) => {
                        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
                    }
                    Message::Ping(payload) => {
                        self.stream
                            .send(Message::Pong(payload))
                            .await
                            .map_err(|e| e.to_string())?;
                        continue;
                    }
                    Message::Pong(_) => continue,
                    Message::Close(_) => return Err("Codex connection closed".into()),
                    Message::Frame(_) => continue,
                };
                if response["id"] != id || response.get("method").is_some() {
                    continue;
                }
                if response.get("result").is_some() == response.get("error").is_some() {
                    return Err("Invalid Codex response envelope".into());
                }
                return Ok(response);
            }
        })
        .await
        .map_err(|_| "Codex connection timed out".to_string())?
    }
}

#[derive(Default)]
pub struct Observer {
    #[cfg(unix)]
    proxy: Option<(PathBuf, Proxy)>,
    #[cfg(not(unix))]
    _private: (),
}

impl Observer {
    pub fn close(&mut self) {
        #[cfg(unix)]
        {
            self.proxy = None;
        }
    }

    pub async fn failed_turn(
        &mut self,
        home: &Path,
        session_id: &str,
        expected_turn: &str,
    ) -> Option<Observation> {
        #[cfg(not(unix))]
        {
            let _ = (home, session_id, expected_turn);
            None
        }
        #[cfg(unix)]
        {
            if self
                .proxy
                .as_ref()
                .is_none_or(|(directory, _)| directory != home)
            {
                self.close();
                self.proxy = Some((home.to_path_buf(), Proxy::connect(home).await.ok()?));
            }
            let proxy = &mut self.proxy.as_mut()?.1;
            let result = async {
                let metadata = proxy
                    .request(
                        "thread/read",
                        json!({"threadId":session_id,"includeTurns":false}),
                    )
                    .await?;
                let turns = proxy
                    .request(
                        "thread/turns/list",
                        json!({"threadId":session_id,"limit":1,"sortDirection":"desc","itemsView":"notLoaded"}),
                    )
                    .await?;
                Ok::<_, String>(failure(
                    &metadata["thread"],
                    &turns["data"],
                    session_id,
                    expected_turn,
                ))
            }
            .await;
            match result {
                Ok(observation) => observation,
                Err(_) => {
                    self.close();
                    None
                }
            }
        }
    }
}

/// A historical failure is not evidence that the currently active round failed.
fn failure(thread: &Value, turns: &Value, session: &str, expected: &str) -> Option<Observation> {
    if thread["id"] != session
        || !matches!(
            thread["status"]["type"].as_str(),
            Some("idle" | "notLoaded" | "systemError")
        )
    {
        return None;
    }
    let turn = turns.as_array()?.first()?;
    if turn["id"] != expected || turn["status"] != "failed" {
        return None;
    }
    Some(Observation {
        turn_id: Some(expected.into()),
        result: Some(TurnResult {
            notify: None,
            id: String::new(),
            outcome: TurnOutcome::Failed,
            source: Some("codexCli".into()),
            turn_id: Some(expected.into()),
            reason: Some("runtime_error".into()),
            summary: turn["error"]["message"]
                .as_str()
                .map(|s| s.chars().filter(|c| !c.is_control()).take(320).collect()),
            at: 0,
        }),
        ..Observation::default()
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CodexCliSend {
    Delivered { turn_id: String },
    NativeQueued { queue_id: String },
    NotSent(&'static str),
    Unknown,
}

pub(crate) fn socket_available(home: &Path) -> bool {
    home.join("app-server-control/app-server-control.sock")
        .exists()
}

#[cfg(not(unix))]
pub(crate) async fn probe_send(_: &Path, _: &str, _: bool) -> Result<(), &'static str> {
    Err("nativeUnavailable")
}

#[cfg(unix)]
async fn connect_sender(home: &Path) -> Result<UnixStream, &'static str> {
    let socket = home.join("app-server-control/app-server-control.sock");
    tokio::time::timeout(REQUEST_TIMEOUT, UnixStream::connect(socket))
        .await
        .map_err(|_| "nativeUnavailable")?
        .map_err(|_| "nativeUnavailable")
}

#[cfg(unix)]
pub(crate) async fn probe_send(
    home: &Path,
    thread_id: &str,
    steer: bool,
) -> Result<(), &'static str> {
    probe_send_on(connect_sender(home).await?, thread_id, steer).await
}

#[cfg(unix)]
async fn probe_send_on(io: UnixStream, thread_id: &str, steer: bool) -> Result<(), &'static str> {
    let (sender, turn) = Sender::prepare(io, thread_id).await?;
    sender.close().await;
    check_turn(&turn, steer).map(|_| ())
}

#[cfg(unix)]
fn check_turn(turn: &Value, steer: bool) -> Result<Option<&str>, &'static str> {
    let active = matches!(turn["status"].as_str(), Some("inProgress" | "in_progress"));
    if active != steer || (!turn.is_null() && !turn["status"].is_string()) {
        return Err("stateChanged");
    }
    if !steer {
        return Ok(None);
    }
    let id = turn["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("stateChanged")?;
    Ok(Some(id))
}

pub(crate) async fn steer_working(
    home: &Path,
    thread_id: &str,
    operation_id: &str,
    text: &str,
    files: &[FileAttachment],
) -> CodexCliSend {
    send(home, thread_id, operation_id, text, files, true).await
}

/// A numbered command can join only the turn observed on the selected CLI profile.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(crate) async fn steer_working_turn(
    home: &Path,
    thread_id: &str,
    operation_id: &str,
    text: &str,
    expected_turn: &str,
    before_write: impl FnOnce() -> Result<(), &'static str>,
) -> CodexCliSend {
    if !home.is_absolute() || thread_id.trim().is_empty() || expected_turn.trim().is_empty() {
        return CodexCliSend::NotSent("stateChanged");
    }
    if operation_id.trim().is_empty() || text.trim().is_empty() {
        return CodexCliSend::NotSent("refusedText");
    }
    let Ok(io) = connect_sender(home).await else {
        return CodexCliSend::NotSent("nativeUnavailable");
    };
    send_on(
        io,
        thread_id,
        operation_id,
        text,
        &[],
        SendMode::Steer(Some(expected_turn)),
        before_write,
    )
    .await
}

pub(crate) async fn send_idle(
    home: &Path,
    thread_id: &str,
    operation_id: &str,
    text: &str,
    files: &[FileAttachment],
) -> CodexCliSend {
    send(home, thread_id, operation_id, text, files, false).await
}

#[cfg(not(unix))]
async fn send(_: &Path, _: &str, _: &str, _: &str, _: &[FileAttachment], _: bool) -> CodexCliSend {
    CodexCliSend::NotSent("nativeUnavailable")
}

#[cfg(unix)]
struct Sender {
    stream: WebSocketStream<UnixStream>,
    peer_closed: bool,
}

#[cfg(unix)]
impl Sender {
    async fn close(mut self) {
        let limit = Duration::from_millis(250);
        if self.peer_closed {
            // Tungstenite queued the reply when it read the peer's Close.
            let _ = tokio::time::timeout(limit, self.stream.flush()).await;
        } else {
            let _ = tokio::time::timeout(limit, self.stream.close(None)).await;
        }
    }

    async fn prepare(io: UnixStream, thread: &str) -> Result<(Self, Value), &'static str> {
        use tokio::time::{timeout_at, Instant};
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        let mut config = WebSocketConfig::default();
        config.max_message_size = Some(MAX_FRAME);
        config.max_frame_size = Some(MAX_FRAME);
        let handshake = tokio_tungstenite::client_async_with_config(RPC_URL, io, Some(config));
        let Ok(Ok((stream, _))) = timeout_at(deadline, handshake).await else {
            eprintln!("[askhuman-daemon] codex_cli WebSocket handshake failed");
            return Err("nativeUnavailable");
        };
        let mut sender = Self {
            stream,
            peer_closed: false,
        };
        match timeout_at(deadline, sender.latest_turn(thread)).await {
            Ok(Ok(turn)) => return Ok((sender, turn)),
            Ok(Err(reason)) => eprintln!("[askhuman-daemon] codex_cli {reason}"),
            Err(_) => eprintln!("[askhuman-daemon] codex_cli preparation timed out"),
        }
        sender.close().await;
        Err("nativeUnavailable")
    }

    async fn latest_turn(&mut self, thread: &str) -> Result<Value, String> {
        self.request(
            1,
            "initialize",
            json!({
                "clientInfo":{"name":"askhuman_messenger","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":true}
            }),
        )
        .await
        .filter(|reply| reply.get("result").is_some())
        .ok_or("initialize failed")?;
        self.stream
            .send(Message::Text(r#"{"method":"initialized"}"#.into()))
            .await
            .map_err(|_| "initialized failed")?;
        let response = self
            .request(
                2,
                "thread/turns/list",
                json!({
                    "threadId":thread,"limit":1,"sortDirection":"desc","itemsView":"notLoaded"
                }),
            )
            .await
            .ok_or("thread/turns/list failed")?;
        if let Some(error) = response.get("error") {
            return Err(match error["code"].as_i64() {
                Some(code) => format!("thread/turns/list RPC error code={code}"),
                None => "thread/turns/list RPC error code=missing".into(),
            });
        }
        let turns = response["result"]["data"]
            .as_array()
            .ok_or("unexpected thread/turns/list response shape")?;
        Ok(turns.first().cloned().unwrap_or(Value::Null))
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> Option<Value> {
        let message = json!({"id":id,"method":method,"params":params});
        self.stream
            .send(Message::Text(message.to_string().into()))
            .await
            .ok()?;
        loop {
            let frame = self.stream.next().await?.ok()?;
            match frame {
                Message::Close(_) => {
                    self.peer_closed = true;
                    return None;
                }
                Message::Text(_) | Message::Binary(_) => {
                    let response: Value = serde_json::from_slice(&frame.into_data()).ok()?;
                    if response["id"] == id {
                        return Some(response);
                    }
                }
                // Tungstenite flushes automatic pong replies on the next read.
                _ => continue,
            }
        }
    }
}

#[cfg(unix)]
fn input_params(thread: &str, operation: &str, text: &str, files: &[FileAttachment]) -> Value {
    let paths: Vec<_> = files
        .iter()
        .filter(|f| !f.is_image)
        .map(|f| &f.path)
        .collect();
    let mut text = text.to_owned();
    if !paths.is_empty() {
        text.push_str("\n\nAttached files:\n");
        text.push_str(&json!(paths).to_string());
    }
    let mut input = vec![json!({"type":"text","text":text,"text_elements":[]})];
    input.extend(
        files
            .iter()
            .filter(|f| f.is_image)
            .map(|f| json!({"type":"localImage","path":f.path})),
    );
    json!({"threadId":thread,"clientUserMessageId":operation,"input":input})
}

#[cfg(unix)]
async fn send(
    home: &Path,
    thread: &str,
    operation: &str,
    text: &str,
    files: &[FileAttachment],
    steer: bool,
) -> CodexCliSend {
    let Ok(io) = connect_sender(home).await else {
        return CodexCliSend::NotSent("nativeUnavailable");
    };
    let mode = if steer {
        SendMode::Steer(None)
    } else {
        SendMode::Queue
    };
    send_on(io, thread, operation, text, files, mode, || Ok(())).await
}

#[cfg(unix)]
enum SendMode<'a> {
    Queue,
    /// A numbered operation already has a turn ID from its own discovery.
    Steer(Option<&'a str>),
}

#[cfg(unix)]
fn rejected_before_admission(code: i64) -> bool {
    matches!(code, -32602..=-32600 | -32001)
}

#[cfg(unix)]
async fn send_on(
    io: UnixStream,
    thread: &str,
    operation: &str,
    text: &str,
    files: &[FileAttachment],
    mode: SendMode<'_>,
    before_write: impl FnOnce() -> Result<(), &'static str>,
) -> CodexCliSend {
    use tokio::time::timeout;
    use CodexCliSend::*;
    let (mut sender, turn) = match Sender::prepare(io, thread).await {
        Ok(prepared) => prepared,
        Err(reason) => return NotSent(reason),
    };
    let (steer, expected_turn) = match mode {
        SendMode::Queue => (false, None),
        SendMode::Steer(expected) => (true, expected),
    };
    let turn_id = match check_turn(&turn, steer) {
        Ok(id) => id,
        Err(reason) => {
            sender.close().await;
            return NotSent(reason);
        }
    };
    if expected_turn.is_some_and(|expected| {
        turn_id != Some(expected) || turn.get("threadId").is_some_and(|id| id != thread)
    }) {
        sender.close().await;
        return NotSent("stateChanged");
    }
    let mut params = input_params(thread, operation, text, files);
    let method = if let Some(id) = turn_id {
        params["expectedTurnId"] = json!(id);
        "turn/steer"
    } else {
        "thread/queue/add"
    };
    // The local binding, waiting state or queue may have changed during preparation.
    if let Err(reason) = before_write() {
        sender.close().await;
        return NotSent(reason);
    }
    // Once the write begins, a transport failure cannot rule out delivery.
    let response = timeout(REQUEST_TIMEOUT, sender.request(3, method, params)).await;
    sender.close().await;
    let response = match response {
        Ok(Some(response)) => response,
        Ok(None) => {
            eprintln!("[askhuman-daemon] codex_cli {method} response unavailable");
            return Unknown;
        }
        Err(_) => {
            eprintln!("[askhuman-daemon] codex_cli {method} timed out");
            return Unknown;
        }
    };
    if expected_turn.is_some()
        && (response.get("method").is_some()
            || response.get("error").is_some() == response.get("result").is_some())
    {
        return Unknown;
    }
    if let Some(error) = response.get("error") {
        let Some(code) = error["code"].as_i64() else {
            eprintln!("[askhuman-daemon] codex_cli {method} RPC error code=missing");
            return Unknown;
        };
        eprintln!("[askhuman-daemon] codex_cli {method} RPC error code={code}");
        // A numbered steer may fall back only on an explicit pre-admission refusal.
        if expected_turn.is_some() && !rejected_before_admission(code) {
            return Unknown;
        }
        return NotSent(match code {
            -32600 => "stateChanged",
            -32602 => "refusedText",
            _ => "nativeUnavailable",
        });
    }
    let result = &response["result"];
    if expected_turn.is_some_and(|expected| {
        result["turnId"] != expected || result.get("threadId").is_some_and(|id| id != thread)
    }) {
        return Unknown;
    }
    let id = if steer {
        &result["turnId"]
    } else {
        &result["queuedSubmission"]["id"]
    };
    match id.as_str().filter(|id| !id.is_empty()) {
        Some(id) if steer => Delivered { turn_id: id.into() },
        Some(id) => NativeQueued {
            queue_id: id.into(),
        },
        None => {
            eprintln!("[askhuman-daemon] codex_cli {method} missing ack id");
            Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn the_observer_connects_over_unix_websocket_and_never_queues_a_prompt() {
        use std::sync::{Arc, Mutex};
        use tokio::net::UnixListener;

        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let control = directory.path().join("app-server-control");
        std::fs::create_dir_all(&control).unwrap();
        let listener = UnixListener::bind(control.join("app-server-control.sock")).unwrap();
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded = Arc::clone(&calls);

        let server = tokio::spawn(async move {
            let (io, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(io).await.unwrap();
            while let Some(Ok(message)) = ws.next().await {
                let text = match message {
                    Message::Text(text) => text,
                    Message::Pong(_) => continue,
                    Message::Close(_) => break,
                    other => panic!("unexpected frame: {other:?}"),
                };
                let request: Value = serde_json::from_str(&text).unwrap();
                let method = request["method"].as_str().unwrap().to_string();
                recorded.lock().unwrap().push(method.clone());
                if method == "initialized" {
                    continue;
                }
                assert!(matches!(
                    method.as_str(),
                    "initialize" | "thread/read" | "thread/turns/list"
                ));
                if method == "thread/read" {
                    // Interleave an unsolicited notification and a ping before replying.
                    ws.send(Message::Text(
                        json!({"method":"thread/status/changed","params":{"threadId":"other"}})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                    ws.send(Message::Ping(vec![1, 2, 3].into())).await.unwrap();
                }
                let result = match method.as_str() {
                    "initialize" => json!({"userAgent":"fake-codex/0.174.0"}),
                    "thread/read" => json!({"thread":{"id":"s","status":{"type":"systemError"}}}),
                    "thread/turns/list" => {
                        json!({"data":[{"id":"t","status":"failed","error":{"message":"selected model is at capacity"}}]})
                    }
                    _ => unreachable!(),
                };
                ws.send(Message::Text(
                    json!({"id":request["id"],"result":result})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            }
        });

        let mut observer = Observer::default();
        let observation = observer
            .failed_turn(directory.path(), "s", "t")
            .await
            .unwrap();
        assert_eq!(observation.result.unwrap().outcome, TurnOutcome::Failed);
        let proxy = &mut observer.proxy.as_mut().unwrap().1;
        assert!(proxy
            .request("turn/start", json!({"threadId":"s"}))
            .await
            .is_err());
        assert!(proxy
            .request("thread/queue/add", json!({"threadId":"s"}))
            .await
            .is_err());
        observer.close();
        server.await.unwrap();

        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                "initialize",
                "initialized",
                "thread/read",
                "thread/turns/list"
            ]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn oversized_websocket_frames_fail_cleanly_and_reset_the_connection() {
        use tokio::net::UnixListener;

        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let control = directory.path().join("app-server-control");
        std::fs::create_dir_all(&control).unwrap();
        let listener = UnixListener::bind(control.join("app-server-control.sock")).unwrap();

        let server = tokio::spawn(async move {
            let (io, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(io).await.unwrap();
            let first = ws.next().await.unwrap().unwrap().into_text().unwrap();
            let request: Value = serde_json::from_str(&first).unwrap();
            let huge = "x".repeat(MAX_FRAME + 1024);
            let _ = ws
                .send(Message::Text(
                    json!({"id":request["id"],"result":{"blob":huge}})
                        .to_string()
                        .into(),
                ))
                .await;
        });

        let mut observer = Observer::default();
        assert!(observer
            .failed_turn(directory.path(), "s", "t")
            .await
            .is_none());
        assert!(observer.proxy.is_none());
        let _ = server.await;
    }

    #[test]
    fn a_final_capacity_failure_keeps_its_native_identity_and_reason() {
        let thread = json!({"id":"session","status":{"type":"idle"}});
        let turns = json!([{"id":"round","status":"failed","error":{"message":"The selected model is at capacity"}}]);
        let observation = failure(&thread, &turns, "session", "round").unwrap();
        assert_eq!(observation.turn_id.as_deref(), Some("round"));
        assert_eq!(
            observation.result.unwrap().summary.as_deref(),
            Some("The selected model is at capacity")
        );
        for status in ["active", "unknown"] {
            let thread = json!({"id":"session","status":{"type":status}});
            assert!(failure(&thread, &turns, "session", "round").is_none());
        }
        assert!(failure(&thread, &turns, "session", "new-round").is_none());
        assert!(failure(&thread, &turns, "other-session", "round").is_none());
        let system_error = json!({"id":"session","status":{"type":"systemError"}});
        assert!(failure(&system_error, &turns, "session", "round").is_some());
    }

    #[test]
    fn retrying_completed_interrupted_and_unidentified_rounds_are_not_failures() {
        let thread = json!({"id":"s","status":{"type":"idle"}});
        for status in ["inProgress", "completed", "interrupted", "future"] {
            assert!(failure(&thread, &json!([{"id":"t","status":status}]), "s", "t").is_none());
        }
        assert!(failure(&thread, &json!([{"status":"failed"}]), "s", "t").is_none());
        assert!(failure(&thread, &json!([]), "s", "t").is_none());
        let system_error = json!({"id":"s","status":{"type":"systemError"}});
        assert!(failure(
            &system_error,
            &json!([{"id":"t","status":"inProgress"}]),
            "s",
            "t"
        )
        .is_none());
    }
}

#[cfg(all(test, unix))]
mod sender_tests {
    use super::*;
    use CodexCliSend::*;

    fn turns_reply(status: Option<&str>) -> Value {
        match status {
            Some(status) => json!({"id":2,"result":{"data":[{"id":"t","status":status}]}}),
            None => json!({"id":2,"error":{"code":-32600,"message":"thread not loaded"}}),
        }
    }

    async fn server_saw_close(io: UnixStream, turns: Value, steer: bool) -> bool {
        let mut ws = tokio_tungstenite::accept_async(io).await.unwrap();
        for method in [
            "initialize",
            "initialized",
            "thread/turns/list",
            "turn/steer",
        ] {
            if method == "turn/steer" && !steer {
                break;
            }
            let frame = ws.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_slice(&frame.into_data()).unwrap();
            assert_eq!(request["method"], method);
            let reply = match method {
                "initialize" => json!({"id":request["id"],"result":{}}),
                "initialized" => continue,
                "thread/turns/list" => turns.clone(),
                _ => json!({"id":request["id"],"result":{"turnId":"t"}}),
            };
            ws.send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
        }
        matches!(ws.next().await, Some(Ok(Message::Close(_))))
    }

    #[tokio::test]
    async fn sender_flushes_peer_initiated_close_reply() {
        let (client, io) = UnixStream::pair().unwrap();
        let server = tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(io).await.unwrap();
            let frame = ws.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_slice(&frame.into_data()).unwrap();
            assert_eq!(request["method"], "initialize");
            ws.send(Message::Close(None)).await.unwrap();
            assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
        });
        assert_eq!(
            probe_send_on(client, "s", true).await,
            Err("nativeUnavailable")
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn probe_rejects_active_turn_without_a_nonempty_id() {
        for turn in [
            json!({"status":"inProgress"}),
            json!({"status":"inProgress","id":""}),
        ] {
            let (client, io) = UnixStream::pair().unwrap();
            let reply = json!({"id":2,"result":{"data":[turn]}});
            let server = tokio::spawn(server_saw_close(io, reply, false));
            assert_eq!(probe_send_on(client, "s", true).await, Err("stateChanged"));
            assert!(server.await.unwrap());
        }
    }

    #[tokio::test]
    async fn sender_sends_websocket_close_frame_on_prepare_error_and_after_send() {
        let mut closed = Vec::new();
        for (status, expected) in [
            (None, NotSent("nativeUnavailable")),
            (
                Some("inProgress"),
                Delivered {
                    turn_id: "t".into(),
                },
            ),
        ] {
            let (client, io) = UnixStream::pair().unwrap();
            let server = tokio::spawn(server_saw_close(io, turns_reply(status), status.is_some()));
            assert_eq!(
                send_on(
                    client,
                    "s",
                    "op",
                    "hello",
                    &[],
                    SendMode::Steer(None),
                    || Ok(())
                )
                .await,
                expected
            );
            closed.push(server.await.unwrap());
        }
        assert_eq!(closed, [true, true], "Close after prepare error and steer");
    }

    #[tokio::test]
    async fn probe_send_reports_ok_state_changed_and_native_unavailable() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        assert_eq!(
            probe_send(home.path(), "s", true).await,
            Err("nativeUnavailable")
        );
        for (status, expected) in [
            (Some("inProgress"), Ok(())),
            (Some("completed"), Err("stateChanged")),
            (None, Err("nativeUnavailable")),
        ] {
            let home = tempfile::tempdir_in("/tmp").unwrap();
            let dir = home.path().join("app-server-control");
            std::fs::create_dir(&dir).unwrap();
            let listener =
                tokio::net::UnixListener::bind(dir.join("app-server-control.sock")).unwrap();
            let server = tokio::spawn(async move {
                let (io, _) = listener.accept().await.unwrap();
                server_saw_close(io, turns_reply(status), false).await
            });
            assert_eq!(probe_send(home.path(), "s", true).await, expected);
            assert!(
                tokio::time::timeout(REQUEST_TIMEOUT, server)
                    .await
                    .unwrap()
                    .unwrap(),
                "expected Close after probing {status:?}"
            );
        }
    }

    async fn exercise(steer: bool, turns: Value, reply: Value) -> (CodexCliSend, Option<Value>) {
        exercise_for_turn(steer, turns, reply, None).await
    }

    async fn exercise_for_turn(
        steer: bool,
        turns: Value,
        reply: Value,
        expected_turn: Option<&str>,
    ) -> (CodexCliSend, Option<Value>) {
        let (client, io) = UnixStream::pair().unwrap();
        let server = tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(io).await.unwrap();
            for method in ["initialize", "initialized", "thread/turns/list"] {
                let frame = ws.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_slice(&frame.into_data()).unwrap();
                assert_eq!(request["method"], method);
                let result = match method {
                    "initialize" => {
                        assert_eq!(
                            request["params"],
                            json!({
                                "clientInfo":{"name":"askhuman_messenger","version":env!("CARGO_PKG_VERSION")},
                                "capabilities":{"experimentalApi":true}
                            })
                        );
                        json!({})
                    }
                    "initialized" => continue,
                    _ => {
                        assert_eq!(
                            request["params"],
                            json!({"threadId":"s","limit":1,"sortDirection":"desc","itemsView":"notLoaded"})
                        );
                        json!({"data":turns})
                    }
                };
                ws.send(Message::Text(
                    json!({"id":request["id"],"result":result})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            }
            let frame = ws.next().await?.ok()?;
            if matches!(frame, Message::Close(_)) {
                return None;
            }
            let request: Value = serde_json::from_slice(&frame.into_data()).unwrap();
            if !reply.is_null() {
                let mut response = reply;
                response["id"] = request["id"].clone();
                ws.send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
            Some(request)
        });
        let file = |path: &str, is_image| FileAttachment {
            path: path.into(),
            name: path.into(),
            size: 1,
            is_image,
        };
        let files = [file("/tmp/a.png", true), file("/tmp/b.txt", false)];
        let outcome = send_on(
            client,
            "s",
            "op",
            "hello",
            if steer && expected_turn.is_none() {
                &files
            } else {
                &[]
            },
            if steer {
                SendMode::Steer(expected_turn)
            } else {
                SendMode::Queue
            },
            || Ok(()),
        )
        .await;
        (outcome, server.await.unwrap())
    }

    #[tokio::test]
    async fn steer_binds_the_turn_and_separates_images_from_paths() {
        let (outcome, request) = exercise(
            true,
            json!([{"status":"inProgress","id":"t"}]),
            json!({"result":{"turnId":"t"}}),
        )
        .await;
        assert_eq!(
            outcome,
            Delivered {
                turn_id: "t".into()
            }
        );
        let request = request.unwrap();
        assert_eq!(request["method"], "turn/steer");
        assert_eq!(
            request["params"],
            json!({"threadId":"s","expectedTurnId":"t","clientUserMessageId":"op","input":[
                {"type":"text","text":"hello\n\nAttached files:\n[\"/tmp/b.txt\"]","text_elements":[]},
                {"type":"localImage","path":"/tmp/a.png"}
            ]})
        );
    }

    #[tokio::test]
    async fn unavailable_socket_and_rejected_queue_are_not_sent() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        assert!(!socket_available(home.path()));
        assert_eq!(
            steer_working_turn(home.path(), "s", "op", "hello", "t", || {
                panic!("missing sockets must fail before the write guard")
            })
            .await,
            NotSent("nativeUnavailable")
        );
        assert_eq!(
            steer_working(home.path(), "s", "op", "hello", &[]).await,
            NotSent("nativeUnavailable")
        );
        assert_eq!(
            send_idle(home.path(), "s", "op", "hello", &[]).await,
            NotSent("nativeUnavailable")
        );
        for (code, reason) in [(-32601, "nativeUnavailable"), (-32602, "refusedText")] {
            let (result, request) =
                exercise(false, json!([]), json!({"error":{"code":code}})).await;
            assert_eq!(request.unwrap()["method"], "thread/queue/add");
            assert_eq!(result, NotSent(reason));
        }
    }

    #[tokio::test]
    async fn numbered_steer_propagates_the_last_write_guard_refusal() {
        for reason in ["stateChanged", "hookOnly"] {
            let home = tempfile::tempdir_in("/tmp").unwrap();
            let path = Connection::socket(home.path());
            std::fs::create_dir(path.parent().unwrap()).unwrap();
            let listener = tokio::net::UnixListener::bind(path).unwrap();
            let server = tokio::spawn(async move {
                let (io, _) = listener.accept().await.unwrap();
                server_saw_close(io, turns_reply(Some("inProgress")), false).await
            });
            let mut checked = false;
            let outcome = steer_working_turn(home.path(), "s", "op", "hello", "t", || {
                checked = true;
                Err(reason)
            })
            .await;
            assert!(checked);
            assert_eq!(outcome, NotSent(reason));
            assert!(server.await.unwrap(), "only Close may follow the turn read");
        }
    }

    #[tokio::test]
    async fn numbered_steer_rejects_a_changed_turn_before_writing() {
        for turn in [
            json!({"id":"successor","status":"inProgress"}),
            json!({"id":"t","status":"completed"}),
            json!({"id":"t","status":"inProgress","threadId":"other"}),
        ] {
            assert_eq!(
                exercise_for_turn(true, json!([turn]), Value::Null, Some("t")).await,
                (NotSent("stateChanged"), None)
            );
        }
    }

    #[tokio::test]
    async fn numbered_steer_requires_a_matching_acknowledgement_or_an_explicit_refusal() {
        for (reply, expected) in [
            (
                json!({"result":{"turnId":"t"}}),
                Delivered {
                    turn_id: "t".into(),
                },
            ),
            (json!({"error":{"code":-32600}}), NotSent("stateChanged")),
            (json!({"error":{"code":-32603}}), Unknown),
            (json!({"result":{"turnId":"other"}}), Unknown),
            (json!({"result":{"threadId":"other","turnId":"t"}}), Unknown),
            (
                json!({"result":{"turnId":"t"},"error":{"code":-32602}}),
                Unknown,
            ),
            (Value::Null, Unknown),
        ] {
            let (outcome, request) = exercise_for_turn(
                true,
                json!([{"status":"inProgress","id":"t"}]),
                reply,
                Some("t"),
            )
            .await;
            let request = request.unwrap();
            assert_eq!(request["method"], "turn/steer");
            assert_eq!(
                request["params"],
                json!({
                    "threadId":"s", "expectedTurnId":"t", "clientUserMessageId":"op",
                    "input":[{"type":"text","text":"hello","text_elements":[]}]
                })
            );
            assert_eq!(outcome, expected);
        }
    }

    #[tokio::test]
    async fn stale_steer_is_rejected() {
        let (outcome, request) = exercise(
            true,
            json!([{"status":"in_progress","id":"t"}]),
            json!({"error":{"code":-32600}}),
        )
        .await;
        assert_eq!(request.unwrap()["method"], "turn/steer");
        assert_eq!(outcome, NotSent("stateChanged"));
    }

    #[tokio::test]
    async fn idle_queues_with_operation_id() {
        let (outcome, request) = exercise(
            false,
            json!([{"status":"completed"}]),
            json!({"result":{"queuedSubmission":{"id":"q"}}}),
        )
        .await;
        assert_eq!(
            outcome,
            NativeQueued {
                queue_id: "q".into()
            }
        );
        let request = request.unwrap();
        assert_eq!(request["method"], "thread/queue/add");
        assert_eq!(
            request["params"],
            json!({"threadId":"s","clientUserMessageId":"op","input":[{"type":"text","text":"hello","text_elements":[]}]})
        );
    }

    #[tokio::test]
    async fn changed_state_prevents_both_writes() {
        for (steer, turns) in [
            (false, json!([{"status":"inProgress","id":"t"}])),
            (true, json!([])),
        ] {
            assert_eq!(
                exercise(steer, turns, Value::Null).await,
                (NotSent("stateChanged"), None)
            );
        }
    }

    #[tokio::test]
    async fn lost_acknowledgement_is_unknown() {
        for (steer, turns) in [
            (true, json!([{"status":"inProgress","id":"t"}])),
            (false, json!([])),
        ] {
            let (outcome, request) = exercise(steer, turns, Value::Null).await;
            assert!(request.is_some());
            assert_eq!(outcome, Unknown);
        }
    }
}
