use super::*;
use bytes::Bytes;
use futures_util::stream;
use http_body_util::StreamBody;
use hyper::{body::Frame, service::service_fn, Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::UnixListener, time::timeout};

fn completion(id: &str, items: Value) -> Value {
    json!({"turnId":id, "action":{"backgroundTaskCompletionAction":{"completions":items}}})
}

#[test]
fn selects_only_complete_shell_batches() {
    let shell = json!({"kind":"BACKGROUND_TASK_KIND_SHELL","reason":"BACKGROUND_TASK_COMPLETION_REASON_TASK_FINISHED"});
    let numeric = json!({"kind":1,"reason":1});
    assert_eq!(
        shell_completion_id(&completion("both", json!([shell, numeric]))),
        Some("both")
    );
    for other in [
        json!({"kind":2,"reason":1}),
        json!({"kind":1,"reason":2}),
        json!({"kind":1}),
        json!({"kind":1,"reason":27}),
        json!({"kind":27,"reason":1}),
    ] {
        assert!(shell_completion_id(&completion("mixed", json!([shell, other]))).is_none());
    }
    assert!(shell_completion_id(&completion("empty", json!([]))).is_none());
    assert!(shell_completion_id(&json!({"turnId":"user","action":{"userMessageAction":{"text":"backgroundTaskCompletionAction"}}})).is_none());
}

fn event(value: Value) -> Event {
    serde_json::from_value(value).unwrap()
}

#[test]
fn tracks_queue_ids_without_a_revision_and_forgets_deleted_sessions() {
    let mut queues = Queues::default();
    let update =
        |id: &str| event(json!({"updated":{"session":{"sessionId":"s","queuedTurnIds":[id]}}}));
    assert_eq!(queues.changed(update("one")), ["s"]);
    assert!(queues.changed(update("one")).is_empty());
    assert_eq!(queues.changed(update("two")), ["s"]);
    assert!(queues
        .changed(event(json!({"deleted":{"sessionId":"s"}})))
        .is_empty());
    assert_eq!(queues.changed(update("two")), ["s"]);
    assert!(queues
        .changed(event(json!({"updated":{"session":{"sessionId":"s"}}})))
        .is_empty());
    assert!(queues.0.is_empty());
}

fn envelope(value: Value) -> Vec<u8> {
    let body = serde_json::to_vec(&value).unwrap();
    let mut framed = vec![0];
    framed.extend((body.len() as u32).to_be_bytes());
    framed.extend(body);
    framed
}

fn owned_store(endpoint: &MoltenEndpoint, session_id: &str, client: &str) {
    let root = endpoint.daemon_root.join("sessions").join(session_id);
    std::fs::create_dir_all(&root).unwrap();
    let db = rusqlite::Connection::open(root.join("session.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE ItemTable(key TEXT PRIMARY KEY, value TEXT)")
        .unwrap();
    db.execute(
        "INSERT INTO ItemTable VALUES ('agentHost:owningClientInstanceId', json_quote(?1))",
        [client],
    )
    .unwrap();
}

#[tokio::test]
async fn one_stream_skips_idle_duplicate_and_unowned_updates_and_closes_on_disable() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = MoltenEndpoint {
        daemon_root: dir.path().into(),
        socket_path: dir.path().join("daemon.sock"),
        client_instance_id: "desktop".into(),
    };
    owned_store(&endpoint, "local", "desktop");
    owned_store(&endpoint, "other", "other-client");
    let mut guard = Guard::default();
    let listener = UnixListener::bind(&endpoint.socket_path).unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let received = calls.clone();
    let session =
        json!({"sessionId":"local","queuedTurnIds":["user","done","too-late"],"queueRevision":1});
    let mut frames = envelope(
        json!({"snapshot":{"sessions":[{"sessionId":"other","queuedTurnIds":["foreign"]}]}}),
    );
    for _ in 0..1000 {
        frames.extend(envelope(
            json!({"updated":{"session":{"sessionId":"local","runningTurnId":"working"}}}),
        ));
    }
    frames.extend(envelope(json!({"keepalive":true})));
    frames.extend(envelope(json!({"added":{"session":session}})));
    for _ in 0..1000 {
        frames.extend(envelope(json!({"updated":{"session":session}})));
    }
    frames.extend(envelope(json!({"updated":{"session":{"sessionId":"local","queuedTurnIds":["last"],"queueRevision":2}}})));
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let service = service_fn(move |req: Request<hyper::body::Incoming>| {
            let frames = frames.clone();
            let received = received.clone();
            async move {
                let (parts, body) = req.into_parts();
                let method = parts
                    .uri
                    .path()
                    .strip_prefix(&format!("{SERVICE_PREFIX}/"))
                    .unwrap();
                let bytes = body.collect().await.unwrap().to_bytes();
                let mut calls = received.lock().unwrap();
                let mut chunks = Vec::new();
                let watching = method == "WatchSessions";
                if watching {
                    assert_eq!(parts.headers["content-type"], STREAM_TYPE);
                    assert_eq!(parts.headers["connect-protocol-version"], "1");
                    assert_eq!(bytes, envelope(json!({"allWorkspaces":true})));
                    calls.push(method.to_string());
                    chunks.push(Bytes::copy_from_slice(&frames[..2]));
                    chunks.push(Bytes::copy_from_slice(&frames[2..11]));
                    chunks.push(Bytes::copy_from_slice(&frames[11..]));
                } else if method == "GetDaemonInfo" {
                    chunks.push(Bytes::from_static(br#"{"capabilities":[]}"#));
                } else {
                    let payload: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(payload["sessionId"], "local");
                    let response = match method {
                        "ListQueuedTurns" => {
                            let first = !calls.iter().any(|v| v == method);
                            calls.push(method.to_string());
                            let shell = json!([{"kind":1,"reason":1}]);
                            if first {
                                json!({"turns":[
                                    {"turnId":"user","action":{"userMessageAction":{}}},
                                    completion("done",shell.clone()),completion("too-late",shell)
                                ]})
                            } else {
                                json!({"turns":[completion("last",shell)]})
                            }
                        }
                        "CancelQueuedTurn" => {
                            let turn = payload["turnId"].as_str().unwrap();
                            calls.push(format!("cancel {turn}"));
                            json!({"cancelled":turn!="too-late"})
                        }
                        _ => panic!("unexpected request {method}"),
                    };
                    chunks.push(Bytes::from(serde_json::to_vec(&response).unwrap()));
                }
                let stream = stream::iter(
                    chunks
                        .into_iter()
                        .map(|bytes| Ok::<_, Infallible>(Frame::data(bytes))),
                );
                use futures_util::StreamExt;
                let body = if watching {
                    stream.chain(stream::pending()).boxed()
                } else {
                    stream.boxed()
                };
                Ok::<_, Infallible>(
                    Response::builder()
                        .header(
                            "content-type",
                            if watching {
                                STREAM_TYPE
                            } else {
                                "application/json"
                            },
                        )
                        .body(StreamBody::new(body))
                        .unwrap(),
                )
            }
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(socket), service)
            .await;
    });
    assert_eq!(
        guard.sync(Some(endpoint.clone())),
        State::new(Phase::Starting)
    );
    let mut state = guard.0.as_ref().unwrap().state.clone();
    timeout(
        Duration::from_secs(5),
        state.wait_for(|s| {
            *s == State {
                queue: Phase::Live,
                turns: Phase::Unavailable,
                suppressed: 2,
            }
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        guard.sync(Some(endpoint)),
        State {
            queue: Phase::Live,
            turns: Phase::Unavailable,
            suppressed: 2
        }
    );
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "WatchSessions",
            "ListQueuedTurns",
            "cancel done",
            "cancel too-late",
            "ListQueuedTurns",
            "cancel last"
        ]
    );
    guard.sync(None);
    assert!(timeout(Duration::from_secs(2), state.changed())
        .await
        .unwrap()
        .is_err());
    timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn unsupported_hosts_stay_partial_until_the_socket_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = MoltenEndpoint {
        daemon_root: dir.path().into(),
        socket_path: dir.path().join("daemon.sock"),
        client_instance_id: "desktop".into(),
    };
    let mut guard = Guard::default();
    let listener = UnixListener::bind(&endpoint.socket_path).unwrap();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let service = service_fn(|req: Request<hyper::body::Incoming>| async move {
            assert!(
                req.uri().path().ends_with("/WatchSessions")
                    || req.uri().path().ends_with("/GetDaemonInfo")
            );
            Ok::<_, Infallible>(
                Response::builder()
                    .status(404)
                    .body(Full::new(Bytes::new()))
                    .unwrap(),
            )
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(socket), service)
            .await;
        listener
    });
    assert_eq!(
        guard.sync(Some(endpoint.clone())),
        State::new(Phase::Starting)
    );
    let mut state = guard.0.as_ref().unwrap().state.clone();
    timeout(
        Duration::from_secs(3),
        state.wait_for(|s| *s == State::new(Phase::Unavailable)),
    )
    .await
    .unwrap()
    .unwrap();
    let _old_socket = timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        guard.sync(Some(endpoint.clone())),
        State::new(Phase::Unavailable)
    );
    std::fs::remove_file(&endpoint.socket_path).unwrap();
    let replacement = UnixListener::bind(&endpoint.socket_path).unwrap();
    assert_eq!(guard.sync(Some(endpoint)), State::new(Phase::Starting));
    let _socket = timeout(Duration::from_secs(3), replacement.accept())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn desktop_turn_checks_native_work_and_latest_session_before_one_quiet_abort() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = MoltenEndpoint {
        daemon_root: dir.path().into(),
        socket_path: dir.path().join("daemon.sock"),
        client_instance_id: "desktop".into(),
    };
    owned_store(&endpoint, "build", "desktop");
    owned_store(&endpoint, "foreign", "cli");
    note_filtered("build", true, &json!({"turnId":"askhuman"}));
    let mut turns = envelope(json!({"ready":{}}));
    for (id, tid) in [
        ("foreign", "other"),
        ("build", "askhuman"),
        ("build", "manual"),
    ] {
        turns.extend(envelope(
            json!({"turn":{"sessionId":id,"started":{"turnId":tid}}}),
        ));
        turns.extend(envelope(json!({"turn":{"sessionId":id,"settled":{
            "turnId":tid,"outcome":"AGENT_HOST_TURN_OUTCOME_COMPLETED","settledAtMs":"3000"
        }}})));
    }
    let listener = UnixListener::bind(&endpoint.socket_path).unwrap();
    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let service = service_fn(move |req: Request<hyper::body::Incoming>| {
            let turns = turns.clone();
            let sent = sent.clone();
            async move {
                use futures_util::StreamExt;
                let (parts, body) = req.into_parts();
                let method = parts.uri.path().rsplit('/').next().unwrap();
                let bytes = body.collect().await.unwrap().to_bytes();
                let watching = method.starts_with("Watch");
                let payload: Value =
                    serde_json::from_slice(if watching { &bytes[5..] } else { &bytes }).unwrap();
                if let Some(sid) = payload.get("sessionId") {
                    assert_eq!(sid, "build");
                }
                let data = match method {
                    "GetDaemonInfo" => {
                        assert_eq!(
                            payload,
                            json!({"expectedApiSchemaRevision":"1","desiredLocalLoopEnabled":false,"allowNewerSchema":true})
                        );
                        serde_json::to_vec(
                            &json!({"capabilities":["agent_host_abort_without_wakeup.v1"]}),
                        )
                        .unwrap()
                    }
                    "WatchTurns" => {
                        assert_eq!(payload, json!({"clientInstanceId":"desktop"}));
                        turns
                    }
                    "WatchSessions" => envelope(json!({"snapshot":{}})),
                    "WatchSessionBackgroundWork" => {
                        assert_eq!(payload, json!({"sessionId":"build"}));
                        envelope(json!({"snapshot":{"work":[{
                            "id":"native","kind":"AGENT_HOST_BACKGROUND_WORK_KIND_SHELL",
                            "state":"AGENT_HOST_BACKGROUND_WORK_STATE_RUNNING","hasAbort":true,
                            "metadata":{"startTimeMs":"1200"}
                        }]}}))
                    }
                    "ListSessions" => {
                        assert_eq!(
                            payload,
                            json!({"sessionId":"build","allWorkspaces":true,"limit":1})
                        );
                        serde_json::to_vec(&json!({"sessions":[{
                            "sessionId":"build","status":"AGENT_HOST_SESSION_STATUS_IDLE",
                            "lastTurnOutcome":"AGENT_HOST_TURN_OUTCOME_COMPLETED"
                        }]}))
                        .unwrap()
                    }
                    "AbortAllBackgroundWork" => {
                        assert_eq!(
                            payload,
                            json!({"sessionId":"build","kind":"AGENT_HOST_BACKGROUND_WORK_KIND_SHELL",
                        "state":"AGENT_HOST_BACKGROUND_WORK_STATE_RUNNING","suppressWakeups":true})
                        );
                        br#"{"abortedCount":1}"#.to_vec()
                    }
                    _ => panic!("unexpected request {method}"),
                };
                sent.send(method.to_string()).unwrap();
                let frames = stream::iter([Ok::<_, Infallible>(Frame::data(Bytes::from(data)))]);
                let stream = if watching {
                    frames.chain(stream::pending()).boxed()
                } else {
                    frames.boxed()
                };
                Ok::<_, Infallible>(Response::new(StreamBody::new(stream)))
            }
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(socket), service)
            .await;
    });
    let mut guard = Guard::default();
    guard.sync(Some(endpoint));
    let mut state = guard.0.as_ref().unwrap().state.clone();
    timeout(Duration::from_secs(5), async {
        state
            .wait_for(|s| *s == State::new(Phase::Live))
            .await
            .unwrap();
        for wanted in [
            "GetDaemonInfo",
            "WatchTurns",
            "WatchSessionBackgroundWork",
            "ListSessions",
            "AbortAllBackgroundWork",
        ] {
            let mut got = received.recv().await.unwrap();
            if got == "WatchSessions" {
                got = received.recv().await.unwrap();
            }
            assert_eq!(got, wanted);
        }
    })
    .await
    .unwrap();
    guard.sync(None);
    timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
    assert!(received.recv().await.is_none());
}
