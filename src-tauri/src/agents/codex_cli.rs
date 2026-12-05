//! Read-only observation of an existing Codex CLI shared app-server.
//! Queueing is deliberately unavailable: 0.163 cannot bind an idle submission atomically to
//! the failed result, and its ordinary turn/start can steer a different, newly active turn.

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
