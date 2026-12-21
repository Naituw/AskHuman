//! Unified Grok CLI agent-host lease-socket client (SendAction.injectContextAction / SendMessage).

use crate::models::FileAttachment;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GrokSend {
    Delivered { turn_id: String },
    NativeQueued { turn_id: String },
    NotSent(&'static str),
    Unknown,
}

#[cfg(unix)]
fn owner(session_id: &str) -> Option<std::path::PathBuf> {
    super::grok_title::Session::find(session_id)?.socket(session_id)
}

pub(crate) fn available(session_id: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        owner(session_id)
            .is_some_and(|path| path.metadata().is_ok_and(|m| m.file_type().is_socket()))
    }
    #[cfg(not(unix))]
    {
        let _ = session_id;
        false
    }
}

pub(crate) async fn steer_working(
    session_id: &str,
    operation_id: &str,
    text: &str,
    files: &[FileAttachment],
) -> GrokSend {
    #[cfg(unix)]
    if let Some(socket) = owner(session_id) {
        return unix::steer_working_at(&socket, session_id, operation_id, text, files).await;
    }
    #[cfg(not(unix))]
    let _ = (session_id, operation_id, text, files);
    GrokSend::NotSent("nativeUnavailable")
}

pub(crate) async fn send_idle(
    session_id: &str,
    operation_id: &str,
    text: &str,
    files: &[FileAttachment],
) -> GrokSend {
    #[cfg(unix)]
    if let Some(socket) = owner(session_id) {
        return unix::send_idle_at(&socket, session_id, operation_id, text, files).await;
    }
    #[cfg(not(unix))]
    let _ = (session_id, operation_id, text, files);
    GrokSend::NotSent("nativeUnavailable")
}

#[cfg(unix)]
mod unix {
    use super::{FileAttachment, GrokSend, GrokSend::*};
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full, Limited};
    use hyper::client::conn::http2;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use serde_json::{json, Value};
    use std::{path::Path, time::Duration};
    use tokio::{net::UnixStream, time::timeout};

    const TIMEOUT: Duration = Duration::from_secs(4);
    const UNAVAILABLE: GrokSend = NotSent("nativeUnavailable");
    const CHANGED: GrokSend = NotSent("stateChanged");

    struct Client(http2::SendRequest<Full<Bytes>>);

    impl Client {
        async fn session(stream: UnixStream, id: &str) -> Result<(Self, Value), GrokSend> {
            let prepare = async {
                let (sender, connection) =
                    http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
                        .await
                        .map_err(|_| UNAVAILABLE)?;
                tokio::spawn(async move {
                    let _ = connection.await;
                });
                let mut client = Self(sender);
                // A lost list response is safe to fall back from. No message has been sent.
                let result = client
                    .call(
                        "ListSessions",
                        json!({
                            "sessionId":id,"allWorkspaces":true,"includeArchived":true,"limit":1
                        }),
                    )
                    .await
                    .map_err(|_| UNAVAILABLE)?;
                let session = result["sessions"]
                    .as_array()
                    .ok_or(UNAVAILABLE)?
                    .iter()
                    .find(|s| s["sessionId"] == id)
                    .ok_or(CHANGED)?
                    .clone();
                client.0.ready().await.map_err(|_| UNAVAILABLE)?;
                Ok((client, session))
            };
            timeout(TIMEOUT, prepare).await.unwrap_or(Err(UNAVAILABLE))
        }

        async fn call(&mut self, method: &str, params: Value) -> Result<Value, GrokSend> {
            let request = http::Request::post(format!(
                "http://localhost/agent.v1.AgentHostService/{method}"
            ))
            .header("content-type", "application/json")
            .header("connect-protocol-version", "1")
            .body(Full::new(Bytes::from(params.to_string())))
            .map_err(|_| UNAVAILABLE)?;
            let exchange = async {
                let response = self.0.send_request(request).await.map_err(|_| Unknown)?;
                let status = response.status();
                let bytes = Limited::new(response.into_body(), 2 * 1024 * 1024)
                    .collect()
                    .await
                    .map_err(|_| Unknown)?
                    .to_bytes();
                let body: Value = serde_json::from_slice(&bytes).map_err(|_| Unknown)?;
                if !status.is_success() {
                    return Err(match body["code"].as_str() {
                        Some("not_found" | "failed_precondition") => CHANGED,
                        Some("invalid_argument") => NotSent("refusedText"),
                        Some(_) => UNAVAILABLE,
                        None => Unknown,
                    });
                }
                Ok(body)
            };
            timeout(TIMEOUT, exchange).await.unwrap_or(Err(Unknown))
        }
    }

    fn with_paths(text: &str, files: &[FileAttachment]) -> String {
        let mut message = text.to_owned();
        for file in files {
            message.push('\n');
            message.push_str(&file.path);
        }
        message
    }

    pub(super) async fn steer_working_at(
        socket: &Path,
        id: &str,
        op: &str,
        text: &str,
        files: &[FileAttachment],
    ) -> GrokSend {
        let Ok(Ok(stream)) = timeout(TIMEOUT, UnixStream::connect(socket)).await else {
            return UNAVAILABLE;
        };
        steer_working_on(stream, id, op, text, files).await
    }

    pub(super) async fn steer_working_on(
        stream: UnixStream,
        id: &str,
        op: &str,
        text: &str,
        files: &[FileAttachment],
    ) -> GrokSend {
        let (mut client, session) = match Client::session(stream, id).await {
            Ok(pair) => pair,
            Err(outcome) => return outcome,
        };
        let Some(run) = session["runningTurnId"].as_str().filter(|s| !s.is_empty()) else {
            return CHANGED;
        };
        let params = json!({
            "sessionId":id,
            "action":{"injectContextAction":{
                "injectionId":op,"expectedRunId":run,
                "userContext":{"userMessage":{"text":with_paths(text,files),"messageId":op}}
            }}
        });
        let result = match client.call("SendAction", params).await {
            Ok(result) => result,
            Err(outcome) => return outcome,
        };
        let Some(id) = result["turnId"].as_str().filter(|s| !s.is_empty()) else {
            return Unknown;
        };
        let delivery = &result["deliveredAs"];
        if delivery == "AGENT_HOST_SEND_DELIVERY_STEERED" || delivery == 3 {
            Delivered { turn_id: id.into() }
        } else if delivery == "AGENT_HOST_SEND_DELIVERY_QUEUE" || delivery == 1 {
            NativeQueued { turn_id: id.into() }
        } else {
            Unknown
        }
    }

    pub(super) async fn send_idle_at(
        socket: &Path,
        id: &str,
        op: &str,
        text: &str,
        files: &[FileAttachment],
    ) -> GrokSend {
        let Ok(Ok(stream)) = timeout(TIMEOUT, UnixStream::connect(socket)).await else {
            return UNAVAILABLE;
        };
        send_idle_on(stream, id, op, text, files).await
    }

    pub(super) async fn send_idle_on(
        stream: UnixStream,
        id: &str,
        op: &str,
        text: &str,
        files: &[FileAttachment],
    ) -> GrokSend {
        let (mut client, session) = match Client::session(stream, id).await {
            Ok(pair) => pair,
            Err(outcome) => return outcome,
        };
        if session["status"] != "AGENT_HOST_SESSION_STATUS_IDLE"
            || session.get("runningTurnId").is_some_and(|run| run != "")
            || session
                .get("queuedTurnIds")
                .is_some_and(|ids| !ids.as_array().is_some_and(Vec::is_empty))
        {
            return CHANGED;
        }
        let mut params = json!({"sessionId":id,"text":with_paths(text,files),"messageId":op});
        for key in ["requestedModel", "modelId"] {
            if let Some(model) = session.get(key) {
                params[key] = model.clone();
            }
        }
        match client.call("SendMessage", params).await {
            Ok(result) => match result["turnId"].as_str().filter(|s| !s.is_empty()) {
                Some(id) => Delivered { turn_id: id.into() },
                None => Unknown,
            },
            Err(outcome) => outcome,
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{unix::*, FileAttachment, GrokSend, GrokSend::*};
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full};
    use hyper::{body::Incoming, service::service_fn, Request, Response};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use serde_json::{json, Value};
    use tokio::net::UnixStream;

    async fn exercise(
        steer: bool,
        session: Value,
        reply: Value,
    ) -> (GrokSend, Vec<(String, Value)>) {
        let (client, stream) = UnixStream::pair().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let service = service_fn(move |request: Request<Incoming>| {
                let tx = tx.clone();
                let session = session.clone();
                let reply = reply.clone();
                async move {
                    let method = request
                        .uri()
                        .path()
                        .strip_prefix("/agent.v1.AgentHostService/")
                        .unwrap()
                        .to_owned();
                    assert_eq!(request.method(), "POST");
                    assert_eq!(request.headers()["content-type"], "application/json");
                    assert_eq!(request.headers()["connect-protocol-version"], "1");
                    let body = request.into_body().collect().await.unwrap().to_bytes();
                    tx.send((
                        method.clone(),
                        serde_json::from_slice::<Value>(&body).unwrap(),
                    ))
                    .unwrap();
                    let response = if method == "ListSessions" {
                        json!({"sessions":[session]})
                    } else if reply.is_null() {
                        return Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
                    } else {
                        reply
                    };
                    let status = if response.get("code").is_some() {
                        400
                    } else {
                        200
                    };
                    Ok(Response::builder()
                        .status(status)
                        .header("content-type", "application/json")
                        .body(Full::new(Bytes::from(response.to_string())))
                        .unwrap())
                }
            });
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
        let files = [FileAttachment {
            path: "/tmp/a.png".into(),
            name: "a.png".into(),
            size: 1,
            is_image: true,
        }];
        let result = if steer {
            steer_working_on(client, "s", "op", "hello", &files).await
        } else {
            send_idle_on(client, "s", "op", "hello", &files).await
        };
        server.await.unwrap();
        assert_eq!(
            rx.try_recv().unwrap(),
            (
                "ListSessions".into(),
                json!({
                    "sessionId":"s","allWorkspaces":true,"includeArchived":true,"limit":1
                })
            )
        );
        let mut writes = vec![];
        while let Ok(call) = rx.try_recv() {
            writes.push(call);
        }
        (result, writes)
    }

    fn running() -> Value {
        json!({"sessionId":"s","runningTurnId":"run"})
    }
    fn idle() -> Value {
        json!({"sessionId":"s","status":"AGENT_HOST_SESSION_STATUS_IDLE"})
    }

    #[tokio::test]
    async fn steer_reports_actual_delivery_and_never_overrides_delivery_mode() {
        for (delivery, queued) in [
            (json!("AGENT_HOST_SEND_DELIVERY_STEERED"), false),
            (json!(3), false),
            (json!("AGENT_HOST_SEND_DELIVERY_QUEUE"), true),
            (json!(1), true),
        ] {
            let (outcome, writes) = exercise(
                true,
                running(),
                json!({"turnId":"t","deliveredAs":delivery}),
            )
            .await;
            assert_eq!(
                writes,
                vec![(
                    "SendAction".into(),
                    json!({
                        "sessionId":"s","action":{"injectContextAction":{
                            "injectionId":"op","expectedRunId":"run",
                            "userContext":{"userMessage":{"text":"hello\n/tmp/a.png","messageId":"op"}}
                        }}
                    })
                )]
            );
            let turn_id = "t".into();
            assert_eq!(
                outcome,
                if queued {
                    NativeQueued { turn_id }
                } else {
                    Delivered { turn_id }
                }
            );
        }
    }

    #[tokio::test]
    async fn steer_requires_a_matching_running_session() {
        for session in [
            idle(),
            json!({"sessionId":"other","runningTurnId":"r"}),
            json!({"sessionId":"s","runningTurnId":""}),
        ] {
            assert_eq!(
                exercise(true, session, Value::Null).await,
                (NotSent("stateChanged"), vec![])
            );
        }
    }

    #[tokio::test]
    async fn idle_preserves_model_fields_without_permission_calls() {
        let mut session = idle();
        let model = json!({"id":"model","options":{"mode":"deep"}});
        session["requestedModel"] = model.clone();
        session["modelId"] = json!("model");
        session["queuedTurnIds"] = json!([]);
        session["runningTurnId"] = json!("");
        let (outcome, writes) = exercise(false, session, json!({"turnId":"new"})).await;
        assert_eq!(
            outcome,
            Delivered {
                turn_id: "new".into()
            }
        );
        assert_eq!(
            writes,
            vec![(
                "SendMessage".into(),
                json!({
                    "sessionId":"s","messageId":"op","text":"hello\n/tmp/a.png","requestedModel":model,"modelId":"model"
                })
            )]
        );
    }

    #[tokio::test]
    async fn missing_status_running_or_queued_prevents_idle_send() {
        for (key, value) in [
            ("status", json!("AGENT_HOST_SESSION_STATUS_RUNNING")),
            ("runningTurnId", json!("r")),
            ("queuedTurnIds", json!(["q"])),
        ] {
            let mut session = idle();
            session[key] = value;
            assert_eq!(
                exercise(false, session, Value::Null).await,
                (NotSent("stateChanged"), vec![])
            );
        }
        assert_eq!(
            exercise(false, json!({"sessionId":"s"}), Value::Null).await,
            (NotSent("stateChanged"), vec![])
        );
    }

    #[tokio::test]
    async fn unavailable_owner_is_not_sent() {
        assert!(!super::available("invalid"));
        assert_eq!(
            super::send_idle("invalid", "op", "hello", &[]).await,
            NotSent("nativeUnavailable")
        );
        assert_eq!(
            super::steer_working("invalid", "op", "hello", &[]).await,
            NotSent("nativeUnavailable")
        );
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        assert_eq!(
            send_idle_at(&dir.path().join("missing.sock"), "s", "op", "hello", &[]).await,
            NotSent("nativeUnavailable")
        );
    }

    #[tokio::test]
    async fn connect_rejection_is_not_sent() {
        for (code, reason) in [
            ("failed_precondition", "stateChanged"),
            ("not_found", "stateChanged"),
            ("invalid_argument", "refusedText"),
        ] {
            let (result, writes) = exercise(true, running(), json!({"code":code})).await;
            assert_eq!(writes.len(), 1);
            assert_eq!(result, NotSent(reason));
        }
    }

    #[tokio::test]
    async fn lost_response_after_write_is_unknown() {
        for (steer, session) in [(true, running()), (false, idle())] {
            let (result, writes) = exercise(steer, session, Value::Null).await;
            assert_eq!(writes.len(), 1);
            assert_eq!(result, Unknown);
        }
    }
}
