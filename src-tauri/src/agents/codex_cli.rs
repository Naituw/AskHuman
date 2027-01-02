//! Codex CLI shared app-server. Failure observation stays read-only and separate from messaging.

use std::path::{Path, PathBuf};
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

mod hosted;
pub(crate) use hosted::Hosted;

#[cfg(unix)]
const MAX_FRAME: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
#[cfg(unix)]
const RPC_URL: &str = "ws://localhost/rpc";

#[cfg(unix)]
struct Proxy {
    stream: WebSocketStream<UnixStream>,
    next_id: u64,
}

#[cfg(unix)]
impl Proxy {
    async fn connect(home: &Path) -> Result<Self, String> {
        let socket = home.join("app-server-control/app-server-control.sock");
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
        .map_err(|_| "Codex observer connection timed out".to_string())??;

        let mut proxy = Self { stream, next_id: 0 };
        proxy
            .request(
                "initialize",
                json!({"clientInfo":{"name":"askhuman_observer","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
            )
            .await?;
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            proxy
                .stream
                .send(Message::Text("{\"method\":\"initialized\"}".into())),
        )
        .await
        .map_err(|_| "Codex observer timed out".to_string())?
        .map_err(|e| e.to_string())?;
        Ok(proxy)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if !matches!(method, "initialize" | "thread/read" | "thread/turns/list") {
            return Err("Codex observer only permits read-only requests".into());
        }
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
                        return Err(format!("Codex observer stream error: {error}"))
                    }
                    None => return Err("Codex observer connection closed".into()),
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
                    Message::Close(_) => return Err("Codex observer connection closed".into()),
                    Message::Frame(_) => continue,
                };
                if response["id"] != id {
                    continue;
                }
                return response
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "Codex observer request was rejected".into());
            }
        })
        .await
        .map_err(|_| "Codex observer timed out".to_string())?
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
pub(crate) async fn probe_send(
    _: &Path,
    _: &str,
    _: bool,
    _: Option<&str>,
) -> Result<(), &'static str> {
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
    expected_turn_id: Option<&str>,
) -> Result<(), &'static str> {
    probe_send_on(
        connect_sender(home).await?,
        thread_id,
        steer,
        expected_turn_id,
    )
    .await
}

#[cfg(unix)]
async fn probe_send_on(
    io: UnixStream,
    thread_id: &str,
    steer: bool,
    expected_turn_id: Option<&str>,
) -> Result<(), &'static str> {
    let (sender, _) = Sender::prepare(io, thread_id, steer, expected_turn_id).await?;
    sender.close().await;
    Ok(())
}

#[cfg(unix)]
fn check_turn(
    turn: &Value,
    steer: bool,
    expected_turn_id: Option<&str>,
) -> Result<Option<String>, &'static str> {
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
    if expected_turn_id.is_some_and(|expected| id != expected) {
        return Err("stateChanged");
    }
    Ok(Some(id.to_owned()))
}

pub(crate) async fn steer_working(
    home: &Path,
    thread_id: &str,
    operation_id: &str,
    text: &str,
    files: &[FileAttachment],
    expected_turn_id: Option<&str>,
) -> CodexCliSend {
    send(
        home,
        thread_id,
        operation_id,
        text,
        files,
        true,
        expected_turn_id,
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
    send(home, thread_id, operation_id, text, files, false, None).await
}

#[cfg(not(unix))]
async fn send(
    _: &Path,
    _: &str,
    _: &str,
    _: &str,
    _: &[FileAttachment],
    _: bool,
    _: Option<&str>,
) -> CodexCliSend {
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

    async fn prepare(
        io: UnixStream,
        thread: &str,
        steer: bool,
        expected_turn_id: Option<&str>,
    ) -> Result<(Self, Option<String>), &'static str> {
        use tokio::time::{timeout_at, Instant};
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        let mut sender = timeout_at(deadline, Self::open(io))
            .await
            .map_err(|_| "nativeUnavailable")??;
        let reason = match timeout_at(deadline, async {
            sender.initialize().await?;
            sender
                .prepare_turn(thread, steer, expected_turn_id, false)
                .await
        })
        .await
        {
            Ok(Ok(turn_id)) => return Ok((sender, turn_id)),
            Ok(Err(reason)) => reason,
            Err(_) => {
                eprintln!("[askhuman-daemon] codex_cli preparation timed out");
                "nativeUnavailable"
            }
        };
        sender.close().await;
        Err(reason)
    }

    async fn open(io: UnixStream) -> Result<Self, &'static str> {
        let mut config = WebSocketConfig::default();
        config.max_message_size = Some(MAX_FRAME);
        config.max_frame_size = Some(MAX_FRAME);
        let handshake = tokio_tungstenite::client_async_with_config(RPC_URL, io, Some(config));
        let Ok((stream, _)) = handshake.await else {
            eprintln!("[askhuman-daemon] codex_cli WebSocket handshake failed");
            return Err("nativeUnavailable");
        };
        Ok(Self {
            stream,
            peer_closed: false,
        })
    }

    async fn initialize(&mut self) -> Result<(), &'static str> {
        self.read_result(
            1,
            "initialize",
            json!({
                "clientInfo":{"name":"askhuman_messenger","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":true}
            }),
            None,
        )
        .await?;
        self.stream
            .send(Message::Text(r#"{"method":"initialized"}"#.into()))
            .await
            .map_err(|_| "nativeUnavailable")
    }

    async fn prepare_turn(
        &mut self,
        thread: &str,
        steer: bool,
        expected_turn_id: Option<&str>,
        require_host: bool,
    ) -> Result<Option<String>, &'static str> {
        let metadata = self
            .read_result(
                2,
                "thread/read",
                json!({"threadId":thread,"includeTurns":false}),
                require_host.then_some(thread),
            )
            .await?;
        let info = &metadata["thread"];
        if info["id"].as_str() != Some(thread) {
            return Err("nativeUnavailable");
        }
        if require_host && !hosted::accepts_input(info) {
            return Err("stateChanged");
        }
        // For an unhosted thread, turns/list can report a running CLI turn as interrupted.
        match (steer, info["status"]["type"].as_str()) {
            (true, Some("active")) | (false, Some("idle" | "notLoaded" | "systemError")) => {}
            (true, Some("idle" | "systemError")) | (false, Some("active")) => {
                return Err("stateChanged");
            }
            _ => return Err("nativeUnavailable"),
        }
        let result = self
            .read_result(
                3,
                "thread/turns/list",
                json!({
                    "threadId":thread,"limit":1,"sortDirection":"desc","itemsView":"notLoaded"
                }),
                require_host.then_some(thread),
            )
            .await?;
        let turns = result["data"].as_array().ok_or("nativeUnavailable")?;
        check_turn(
            turns.first().unwrap_or(&Value::Null),
            steer,
            expected_turn_id,
        )
    }

    async fn read_result(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        require_idle: Option<&str>,
    ) -> Result<Value, &'static str> {
        let mut response = self
            .request(id, method, params, require_idle)
            .await
            .ok_or("nativeUnavailable")?;
        if let Some(error) = response.get("error") {
            let code = error["code"]
                .as_i64()
                .map_or_else(|| "missing".into(), |code| code.to_string());
            eprintln!("[askhuman-daemon] codex_cli {method} RPC error code={code}");
            return Err("nativeUnavailable");
        }
        response
            .get_mut("result")
            .map(Value::take)
            .ok_or("nativeUnavailable")
    }

    async fn request(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        require_idle: Option<&str>,
    ) -> Option<Value> {
        let message = json!({"id":id,"method":method,"params":params});
        self.stream
            .send(Message::Text(message.to_string().into()))
            .await
            .ok()?;
        loop {
            let response = self.receive().await?;
            // Notifications can precede the last preflight response. Never lose an
            // unload or a concurrent turn while handing the socket to the watcher.
            if let Some(thread) = require_idle {
                let params = &response["params"];
                if params["threadId"] == thread
                    && (response["method"] == "thread/closed"
                        || response["method"] == "thread/status/changed"
                            && !hosted::settled_status(&params["status"]))
                {
                    return None;
                }
            }
            if response["id"] == id {
                return Some(response);
            }
        }
    }

    async fn receive(&mut self) -> Option<Value> {
        loop {
            let frame = self.stream.next().await?.ok()?;
            match frame {
                Message::Close(_) => {
                    self.peer_closed = true;
                    return None;
                }
                Message::Text(_) | Message::Binary(_) => {
                    return serde_json::from_slice(&frame.into_data()).ok();
                }
                // Tungstenite flushes automatic pong replies on the next read.
                _ => continue,
            }
        }
    }
}

#[cfg(unix)]
fn input_items(text: &str, files: &[FileAttachment]) -> Vec<Value> {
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
    input
}

#[cfg(unix)]
async fn send(
    home: &Path,
    thread: &str,
    operation: &str,
    text: &str,
    files: &[FileAttachment],
    steer: bool,
    expected_turn_id: Option<&str>,
) -> CodexCliSend {
    let Ok(io) = connect_sender(home).await else {
        return CodexCliSend::NotSent("nativeUnavailable");
    };
    send_on(io, thread, operation, text, files, steer, expected_turn_id).await
}

#[cfg(unix)]
async fn send_on(
    io: UnixStream,
    thread: &str,
    operation: &str,
    text: &str,
    files: &[FileAttachment],
    steer: bool,
    expected_turn_id: Option<&str>,
) -> CodexCliSend {
    use tokio::time::timeout;
    use CodexCliSend::*;
    let (mut sender, turn_id) = match Sender::prepare(io, thread, steer, expected_turn_id).await {
        Ok(prepared) => prepared,
        Err(reason) => return NotSent(reason),
    };
    let mut params =
        json!({"threadId":thread,"clientUserMessageId":operation,"input":input_items(text,files)});
    let method = if let Some(id) = turn_id {
        params["expectedTurnId"] = json!(id);
        "turn/steer"
    } else {
        "thread/queue/add"
    };
    // Once the write begins, a transport failure cannot rule out delivery.
    let response = timeout(REQUEST_TIMEOUT, sender.request(4, method, params, None)).await;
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
    if let Some(error) = response.get("error") {
        let Some(code) = error["code"].as_i64() else {
            eprintln!("[askhuman-daemon] codex_cli {method} RPC error code=missing");
            return Unknown;
        };
        eprintln!("[askhuman-daemon] codex_cli {method} RPC error code={code}");
        return NotSent(match code {
            -32600 => "stateChanged",
            -32602 => "refusedText",
            _ => "nativeUnavailable",
        });
    }
    let result = &response["result"];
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
    async fn issue45_interleaved_host_status_keeps_only_settled_loaded_threads() {
        for status in ["idle", "notLoaded", "active", "systemError"] {
            let (client, server) = UnixStream::pair().unwrap();
            let peer = tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                ws.next().await.unwrap().unwrap();
                for event in [
                    json!({"method":"thread/status/changed","params":{"threadId":"s","status":{"type":status}}}),
                    json!({"id":3,"result":{"data":[]}}),
                ] {
                    ws.send(Message::Text(event.to_string().into()))
                        .await
                        .unwrap();
                }
            });
            let mut sender = Sender::open(client).await.unwrap();
            let reply = sender
                .request(3, "thread/turns/list", json!({"threadId":"s"}), Some("s"))
                .await;
            peer.await.unwrap();
            assert_eq!(
                reply.is_some(),
                matches!(status, "idle" | "systemError"),
                "{status}"
            );
        }
    }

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

    fn thread_reply(status: &str) -> Value {
        json!({"id":2,"result":{"thread":{"id":"s","status":{"type":status}}}})
    }

    fn turns_reply(status: Option<&str>) -> Value {
        match status {
            Some(status) => json!({"id":3,"result":{"data":[{"id":"t","status":status}]}}),
            None => json!({"id":3,"error":{"code":-32600,"message":"thread not loaded"}}),
        }
    }

    async fn prepare_server(
        io: UnixStream,
        read: Value,
        turns: Option<Value>,
    ) -> WebSocketStream<UnixStream> {
        let mut ws = tokio_tungstenite::accept_async(io).await.unwrap();
        let replies = [
            ("initialize", json!({"id":1,"result":{}})),
            ("initialized", Value::Null),
            ("thread/read", read),
        ];
        for (method, reply) in replies
            .into_iter()
            .chain(turns.map(|t| ("thread/turns/list", t)))
        {
            let frame = ws.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_slice(&frame.into_data()).unwrap();
            assert_eq!(request["method"], method);
            assert_eq!(request["id"], reply["id"]);
            let params = match method {
                "initialize" => json!({
                    "clientInfo":{"name":"askhuman_messenger","version":env!("CARGO_PKG_VERSION")},
                    "capabilities":{"experimentalApi":true}
                }),
                "initialized" => continue,
                "thread/read" => json!({"threadId":"s","includeTurns":false}),
                _ => {
                    json!({"threadId":"s","limit":1,"sortDirection":"desc","itemsView":"notLoaded"})
                }
            };
            assert_eq!(request["params"], params);
            ws.send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
        }
        ws
    }

    async fn expect_close(io: UnixStream, read: Value, turns: Option<Value>, write: Option<&str>) {
        let mut ws = prepare_server(io, read, turns).await;
        if let Some(method) = write {
            let frame = ws.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_slice(&frame.into_data()).unwrap();
            assert_eq!(request["method"], method);
            assert_eq!(request["id"], 4);
            let reply = match method {
                "turn/steer" => {
                    assert_eq!(request["params"]["expectedTurnId"], "t");
                    json!({"id":4,"result":{"turnId":"t"}})
                }
                "thread/queue/add" => json!({"id":4,"result":{"queuedSubmission":{"id":"q"}}}),
                _ => unreachable!(),
            };
            ws.send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
        }
        assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
    }

    fn expected_route(expected: &CodexCliSend) -> (Result<(), &'static str>, Option<&'static str>) {
        match expected {
            Delivered { .. } => (Ok(()), Some("turn/steer")),
            NativeQueued { .. } => (Ok(()), Some("thread/queue/add")),
            NotSent(reason) => (Err(*reason), None),
            Unknown => unreachable!(),
        }
    }

    async fn check_probe_and_send(
        steer: bool,
        expected_turn_id: Option<&str>,
        read: Value,
        turns: Option<Value>,
        expected: CodexCliSend,
    ) {
        let (probe, write) = expected_route(&expected);
        let (client, io) = UnixStream::pair().unwrap();
        let (result, ()) = tokio::join!(
            probe_send_on(client, "s", steer, expected_turn_id),
            expect_close(io, read.clone(), turns.clone(), None)
        );
        assert_eq!(result, probe);
        let (client, io) = UnixStream::pair().unwrap();
        let (sent, ()) = tokio::join!(
            send_on(client, "s", "op", "hello", &[], steer, expected_turn_id),
            expect_close(io, read, turns, write)
        );
        assert_eq!(sent, expected);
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
            probe_send_on(client, "s", true, None).await,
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
            let reply = json!({"id":3,"result":{"data":[turn]}});
            check_probe_and_send(
                true,
                None,
                thread_reply("active"),
                Some(reply),
                NotSent("stateChanged"),
            )
            .await;
        }
    }

    #[tokio::test]
    async fn sender_sends_websocket_close_frame_on_prepare_error_and_after_send() {
        for (status, expected_turn_id, expected) in [
            (None, None, NotSent("nativeUnavailable")),
            (Some("completed"), None, NotSent("stateChanged")),
            (
                Some("in_progress"),
                Some("previous"),
                NotSent("stateChanged"),
            ),
            (
                Some("inProgress"),
                Some("t"),
                Delivered {
                    turn_id: "t".into(),
                },
            ),
        ] {
            check_probe_and_send(
                true,
                expected_turn_id,
                thread_reply("active"),
                Some(turns_reply(status)),
                expected,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn probe_send_reports_ok_state_changed_and_native_unavailable() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        assert_eq!(
            probe_send(home.path(), "s", true, None).await,
            Err("nativeUnavailable")
        );
        let dir = home.path().join("app-server-control");
        std::fs::create_dir(&dir).unwrap();
        let listener = tokio::net::UnixListener::bind(dir.join("app-server-control.sock")).unwrap();
        let active = Some(turns_reply(Some("inProgress")));
        let completed = Some(turns_reply(Some("completed")));
        let delivered = || Delivered {
            turn_id: "t".into(),
        };
        let queued = NativeQueued {
            queue_id: "q".into(),
        };
        for (steer, expected_turn_id, status, turns, expected) in [
            (true, None, "active", active.clone(), delivered()),
            (true, Some("t"), "active", active.clone(), delivered()),
            (
                true,
                Some("previous"),
                "active",
                active,
                NotSent("stateChanged"),
            ),
            (
                true,
                None,
                "active",
                completed.clone(),
                NotSent("stateChanged"),
            ),
            (
                true,
                None,
                "active",
                Some(turns_reply(None)),
                NotSent("nativeUnavailable"),
            ),
            (true, None, "notLoaded", None, NotSent("nativeUnavailable")),
            (true, None, "idle", None, NotSent("stateChanged")),
            (true, None, "systemError", None, NotSent("stateChanged")),
            (false, None, "notLoaded", completed, queued),
            (false, None, "active", None, NotSent("stateChanged")),
        ] {
            let (probe, write) = expected_route(&expected);
            let server = async {
                for method in [None, write] {
                    let (io, _) = listener.accept().await.unwrap();
                    expect_close(io, thread_reply(status), turns.clone(), method).await;
                }
            };
            let client = async {
                assert_eq!(
                    probe_send(home.path(), "s", steer, expected_turn_id).await,
                    probe
                );
                let sent = if steer {
                    steer_working(home.path(), "s", "op", "hello", &[], expected_turn_id).await
                } else {
                    send_idle(home.path(), "s", "op", "hello", &[]).await
                };
                assert_eq!(sent, expected);
            };
            let ((), closed) = tokio::join!(client, tokio::time::timeout(REQUEST_TIMEOUT, server));
            closed.unwrap();
        }
    }

    #[tokio::test]
    async fn unhosted_steer_skips_history_but_hosted_inactive_threads_stop_routing() {
        for (status, reason) in [
            ("notLoaded", "nativeUnavailable"),
            ("idle", "stateChanged"),
            ("systemError", "stateChanged"),
        ] {
            check_probe_and_send(true, None, thread_reply(status), None, NotSent(reason)).await;
        }
    }

    #[tokio::test]
    async fn inconclusive_thread_reads_allow_fallback_without_consulting_turns() {
        for read in [
            json!({"id":2,"error":{"code":-32600}}),
            json!({"id":2,"result":{}}),
            json!({"id":2,"result":{"thread":{"id":"other","status":{"type":"idle"}}}}),
            json!({"id":2,"result":{"thread":{"id":"s"}}}),
            thread_reply("unknown"),
        ] {
            for steer in [true, false] {
                check_probe_and_send(
                    steer,
                    None,
                    read.clone(),
                    None,
                    NotSent("nativeUnavailable"),
                )
                .await;
            }
        }
    }

    #[tokio::test]
    async fn idle_queue_accepts_unloaded_threads_but_rejects_active_threads() {
        check_probe_and_send(
            false,
            None,
            thread_reply("active"),
            None,
            NotSent("stateChanged"),
        )
        .await;
        for status in ["notLoaded", "idle", "systemError"] {
            check_probe_and_send(
                false,
                None,
                thread_reply(status),
                Some(turns_reply(Some("completed"))),
                NativeQueued {
                    queue_id: "q".into(),
                },
            )
            .await;
        }
    }

    async fn exercise(steer: bool, turns: Value, reply: Value) -> (CodexCliSend, Option<Value>) {
        let (client, io) = UnixStream::pair().unwrap();
        let server = tokio::spawn(async move {
            let read = thread_reply(if steer { "active" } else { "idle" });
            let turns = json!({"id":3,"result":{"data":turns}});
            let mut ws = prepare_server(io, read, Some(turns)).await;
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
            if steer { &files } else { &[] },
            steer,
            None,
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
            steer_working(home.path(), "s", "op", "hello", &[], None).await,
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
            (false, json!([{"id":"t"}])),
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
