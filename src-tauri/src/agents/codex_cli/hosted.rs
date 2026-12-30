//! An idle shared-server thread has no process of its own. Only the server that
//! still has it loaded can vouch for its lifetime or start its next turn.

use super::*;
use tokio::sync::watch;

#[derive(Clone, Debug)]
pub(crate) struct Hosted {
    home: PathBuf,
    connection: watch::Receiver<()>,
}

impl Hosted {
    pub(crate) fn same_connection(&self, other: &Self) -> bool {
        self.live() && self.connection.same_channel(&other.connection)
    }

    pub(crate) fn live(&self) -> bool {
        self.connection.has_changed().is_ok()
    }

    #[cfg(unix)]
    pub(crate) async fn watch(homes: Vec<PathBuf>, thread: String) -> Option<Self> {
        let (home, mut sender) = owner(homes, &thread).await.ok()?;
        let (tx, connection) = watch::channel(());
        tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    _ = tx.closed() => break,
                    frame = sender.receive() => match frame {
                        Some(event) => event,
                        None => break,
                    }
                };
                let params = &event["params"];
                if params["threadId"] == thread
                    && (event["method"] == "thread/closed"
                        || event["method"] == "thread/status/changed"
                            && params["status"]["type"] == "notLoaded")
                {
                    break;
                }
            }
            drop(tx);
            sender.close().await;
        });
        Some(Self { home, connection })
    }

    #[cfg(not(unix))]
    pub(crate) async fn watch(_: Vec<PathBuf>, _: String) -> Option<Self> {
        None
    }

    #[cfg(unix)]
    pub(crate) async fn prepare(
        &self,
        homes: Vec<PathBuf>,
        thread: &str,
    ) -> Result<IdleSender, &'static str> {
        let (home, sender) = owner(homes, thread).await?;
        if !self.live() || home != self.home {
            return Err("stateChanged");
        }
        Ok(IdleSender(sender))
    }

    #[cfg(not(unix))]
    pub(crate) async fn prepare(
        &self,
        _: Vec<PathBuf>,
        _: &str,
    ) -> Result<IdleSender, &'static str> {
        Err("nativeUnavailable")
    }
}

#[cfg(unix)]
pub(super) fn accepts_input(info: &Value) -> bool {
    info["originator"] == "codex-tui"
        && matches!(info["source"].as_str(), Some("cli" | "vscode"))
        && info["parentThreadId"].is_null()
        && info["canAcceptDirectInput"] == true
        && settled_status(&info["status"])
}

#[cfg(unix)]
pub(super) fn settled_status(status: &Value) -> bool {
    matches!(status["type"].as_str(), Some("idle" | "systemError"))
}

#[cfg(unix)]
async fn owner(homes: Vec<PathBuf>, thread: &str) -> Result<(PathBuf, Sender), &'static str> {
    tokio::time::timeout(REQUEST_TIMEOUT, async {
        let mut found = None;
        let mut seen = std::collections::HashSet::new();
        for home in homes {
            if !socket_available(&home) {
                continue;
            }
            // Keep the original socket path: resolving a short symlink can exceed sun_path.
            let canonical = home.canonicalize().map_err(|_| "nativeUnavailable")?;
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let mut sender = Sender::open(connect_sender(&home).await?).await?;
            if let Err(reason) = sender.initialize().await {
                sender.close().await;
                return Err(reason);
            }
            let mut cursor = Value::Null;
            let mut id = 10;
            loop {
                let page = sender
                    .read_result(
                        id,
                        "thread/loaded/list",
                        json!({"limit":100,"cursor":cursor}),
                        None,
                    )
                    .await?;
                if page["data"]
                    .as_array()
                    .ok_or("nativeUnavailable")?
                    .iter()
                    .any(|v| v == thread)
                {
                    if found.is_some() {
                        return Err("stateChanged");
                    }
                    found = Some((canonical, sender));
                    break;
                }
                cursor = page["nextCursor"].clone();
                if cursor.is_null() {
                    sender.close().await;
                    break;
                }
                id += 1;
            }
        }
        let (home, mut sender) = found.ok_or("nativeUnavailable")?;
        sender.prepare_turn(thread, false, None, true).await?;
        Ok((home, sender))
    })
    .await
    .map_err(|_| "nativeUnavailable")?
}

#[cfg(unix)]
fn settled_turn(event: &Value, thread: &str, turn: &str) -> bool {
    let p = &event["params"];
    p["threadId"] == thread
        && match event["method"].as_str() {
            Some("thread/status/changed") => p["status"]["type"] == "idle",
            Some("turn/completed") => p["turn"]["id"] == turn,
            // Marking a thread read or unread does not imply that the new input is visible.
            Some("thread/readState/changed") => p["readState"]["firstUnread"]["turnId"] == turn,
            _ => false,
        }
}

pub(crate) struct IdleSender(#[cfg(unix)] Sender);

impl IdleSender {
    #[cfg(unix)]
    pub(crate) async fn start(
        mut self,
        thread: &str,
        operation: &str,
        text: &str,
        files: &[FileAttachment],
    ) -> CodexCliSend {
        let params = json!({"threadId":thread,"clientUserMessageId":operation,"input":input_items(text, files)});
        // Once the write begins, neither a disconnect nor missing evidence allows a resend.
        let result = self.start_once(thread, operation, params).await;
        self.0.close().await;
        result.unwrap_or(CodexCliSend::Unknown)
    }

    #[cfg(unix)]
    async fn start_once(
        &mut self,
        thread: &str,
        operation: &str,
        params: Value,
    ) -> Option<CodexCliSend> {
        use tokio::time::timeout;
        let ack = timeout(
            REQUEST_TIMEOUT,
            self.0.request(4, "turn/start", params, None),
        )
        .await
        .ok()??;
        if ack["error"]["code"].is_i64() {
            return Some(CodexCliSend::NotSent("stateChanged"));
        }
        let turn = ack["result"]["turn"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())?;

        // The ACK precedes the input. A second connection gets thread status but
        // no item stream. Read exactly once, even when the model is still working.
        let settled = timeout(REQUEST_TIMEOUT, async {
            loop {
                let event = self.0.receive().await?;
                if settled_turn(&event, thread, turn) {
                    return Some(());
                }
            }
        })
        .await;
        if let Ok(None) = settled {
            return None;
        }
        let page = timeout(
            REQUEST_TIMEOUT,
            self.0.read_result(
                5,
                "thread/items/list",
                json!({
                    "threadId":thread, "turnId":turn, "limit":1, "sortDirection":"asc"
                }),
                None,
            ),
        )
        .await
        .ok()?
        .ok()?;
        let first = page["data"].as_array()?.first()?;
        (first["turnId"] == turn
            && first["item"]["type"] == "userMessage"
            && first["item"]["clientId"] == operation)
            .then(|| CodexCliSend::Delivered {
                turn_id: turn.into(),
            })
    }

    #[cfg(not(unix))]
    pub(crate) async fn start(
        self,
        _: &str,
        _: &str,
        _: &str,
        _: &[FileAttachment],
    ) -> CodexCliSend {
        unreachable!()
    }
}

#[cfg(all(test, unix))]
#[test]
fn expired_cli_requires_an_idle_top_level_tui_accepting_input() {
    let thread = json!({"originator":"codex-tui","source":"cli","status":{"type":"idle"},"canAcceptDirectInput":true});
    assert!(accepts_input(&thread));
    for (key, value) in [
        ("originator", json!("codex-desktop")),
        ("source", json!({"subAgent":{}})),
        ("parentThreadId", json!("parent")),
        ("canAcceptDirectInput", json!(false)),
        ("status", json!({"type":"active"})),
        ("status", json!({"type":"notLoaded"})),
    ] {
        let mut other = thread.clone();
        other[key] = value;
        assert!(!accepts_input(&other));
    }
}

#[cfg(all(test, unix))]
#[test]
fn issue45_system_error_accepts_only_direct_top_level_tui_threads() {
    let thread = json!({"originator":"codex-tui","source":"cli","parentThreadId":null,
        "status":{"type":"systemError"},"canAcceptDirectInput":true});
    for (key, value) in [
        ("originator", json!("codex-desktop")),
        ("source", json!({"subAgent":{}})),
        ("parentThreadId", json!("parent")),
        ("canAcceptDirectInput", json!(false)),
        ("status", json!({"type":"active"})),
        ("status", json!({"type":"notLoaded"})),
    ] {
        let mut other = thread.clone();
        other[key] = value;
        assert!(!accepts_input(&other), "{other}");
    }
    assert!(accepts_input(&thread), "{thread}");
}

#[cfg(all(test, unix))]
#[test]
fn a_read_marker_cannot_spend_the_only_confirmation_read() {
    let changed = |unread: Value| json!({"method":"thread/readState/changed", "params":{"threadId":"s","readState":{"firstUnread":unread}}});
    assert!(!settled_turn(&changed(Value::Null), "s", "new"));
    assert!(!settled_turn(
        &changed(json!({"type":"threadStart"})),
        "s",
        "new"
    ));
    assert!(!settled_turn(
        &changed(json!({"type":"turn","turnId":"old"})),
        "s",
        "new"
    ));
    assert!(settled_turn(
        &changed(json!({"type":"turn","turnId":"new"})),
        "s",
        "new"
    ));
    let completed =
        json!({"method":"turn/completed","params":{"threadId":"s","turn":{"id":"new"}}});
    assert!(!settled_turn(&completed, "other", "new"));
    assert!(!settled_turn(&completed, "s", "old"));
    assert!(settled_turn(&completed, "s", "new"));
}
