//! Antigravity local LanguageServerService Connect-RPC client (SendUserCascadeMessage).

use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SurfaceHint {
    Any,
    Cli,
    App,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub(crate) enum DeliveryStrategy {
    #[serde(rename = "MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION")]
    NextInvocation,
    #[serde(rename = "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE")]
    WhenIdle,
}

use crate::agents::messenger::NativeDelivery as LsSendOutcome;

pub(crate) struct LsSendRequest<'a> {
    pub session_id: &'a str,
    pub operation_id: &'a str,
    pub text: &'a str,
    pub strategy: DeliveryStrategy,
    pub surface: SurfaceHint,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Discovery {
    pid: i32,
    http_port: Option<u16>,
    port: Option<u16>,
    csrf_token: String,
}

struct Endpoint {
    port: u16,
    token: String,
}

fn discover_endpoints_in(
    root: &Path,
    surface: SurfaceHint,
    alive: impl Fn(u32) -> bool,
) -> Vec<Endpoint> {
    let cli = ("antigravity-cli/daemon", "cli_");
    let app = ("antigravity/daemon", "hub_");
    let order = match surface {
        SurfaceHint::App => [app, cli],
        SurfaceHint::Cli | SurfaceHint::Any => [cli, app],
    };
    let mut endpoints = Vec::new();
    for (dir, prefix) in order {
        let Ok(entries) = fs::read_dir(root.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with(prefix) && name.ends_with(".json")
                || prefix == "cli_" && name == "cli-server.json")
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if meta.permissions().mode() & 0o077 != 0 {
                    continue;
                }
            }
            let Ok(bytes) = fs::read(entry.path()) else {
                continue;
            };
            let Ok(record) = serde_json::from_slice::<Discovery>(&bytes) else {
                continue;
            };
            let Some(port) = record
                .http_port
                .filter(|p| *p != 0)
                .or(record.port)
                .filter(|p| *p != 0)
            else {
                continue;
            };
            if record.pid > 0 && !record.csrf_token.trim().is_empty() && alive(record.pid as u32) {
                endpoints.push(Endpoint {
                    port,
                    token: record.csrf_token,
                });
            }
        }
    }
    endpoints
}

fn discover(surface: SurfaceHint) -> Vec<Endpoint> {
    discover_endpoints_in(
        &crate::paths::integration_home().join(".gemini"),
        surface,
        crate::agents::detect::pid_alive,
    )
}

pub(crate) fn has_live_discovery(surface: SurfaceHint) -> bool {
    !discover(surface).is_empty()
}

impl Endpoint {
    fn post(&self, client: &Client, method: &str, body: Value) -> RequestBuilder {
        client
            .post(format!(
                "http://127.0.0.1:{}/exa.language_server_pb.LanguageServerService/{method}",
                self.port
            ))
            .header("Connect-Protocol-Version", "1")
            .header("x-antigravity-csrf-token", &self.token)
            .header("x-codeium-csrf-token", &self.token)
            .json(&body)
    }

    async fn probe(&self, client: &Client, session: &str) -> Option<u64> {
        let response = self
            .post(
                client,
                "GetConversationMetadata",
                json!({"conversationId": session}),
            )
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        let body = response.json::<Value>().await.ok()?;
        let metadata = body
            .get("metadata")
            .or_else(|| body.get("conversationMetadata"))
            .unwrap_or(&body)
            .as_object()?;
        if metadata.contains_key("error")
            || metadata
                .get("conversationId")
                .is_some_and(|id| id != session)
        {
            return None;
        }
        Some(
            metadata
                .get("numSteps")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        )
    }

    async fn confirm_trajectory_step(
        &self,
        client: &Client,
        req: &LsSendRequest<'_>,
        offset: u64,
    ) -> bool {
        let check = async {
            loop {
                let response = self
                    .post(
                        client,
                        "GetCascadeTrajectorySteps",
                        json!({"cascadeId": req.session_id, "stepOffset": offset}),
                    )
                    .send()
                    .await
                    .ok()?;
                if response.status() != StatusCode::OK {
                    return None;
                }
                let body = response.json::<Value>().await.ok()?;
                if body["steps"].as_array().is_some_and(|steps| {
                    steps.iter().any(|step| {
                        step["type"] == "CORTEX_STEP_TYPE_USER_INPUT"
                            && step["metadata"]["source"] == "CORTEX_STEP_SOURCE_USER_EXPLICIT"
                            && step["userInput"]["clientMessageId"] == req.operation_id
                    })
                }) {
                    return Some(());
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        };
        matches!(
            tokio::time::timeout(Duration::from_millis(1500), check).await,
            Ok(Some(()))
        )
    }
}

pub(crate) async fn send(req: LsSendRequest<'_>) -> LsSendOutcome {
    send_to(discover(req.surface), req).await
}

async fn send_to(endpoints: Vec<Endpoint>, req: LsSendRequest<'_>) -> LsSendOutcome {
    use LsSendOutcome::*;
    const UNAVAILABLE: LsSendOutcome = NotSent("nativeUnavailable");
    // The discovery token must never reach a proxy or redirect target.
    let Ok(client) = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(10))
        .build()
    else {
        return UNAVAILABLE;
    };
    for endpoint in endpoints {
        let Some(offset) = endpoint.probe(&client, req.session_id).await else {
            continue;
        };
        let body = json!({
            "cascadeId": req.session_id,
            "items": [{"text": req.text}],
            "deliveryStrategy": req.strategy,
            "clientMessageId": req.operation_id,
        });
        // Only a definite refusal permits fallback. Never try another owner after admission.
        let response = match endpoint
            .post(&client, "SendUserCascadeMessage", body)
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) if err.is_connect() || err.is_builder() => return UNAVAILABLE,
            Err(_) => return Unknown,
        };
        match response.status().as_u16() {
            400 | 401 | 403 | 404 => return UNAVAILABLE,
            200 => {}
            _ => return Unknown,
        }
        if !matches!(response.json::<Value>().await, Ok(Value::Object(_))) {
            return Unknown;
        }
        return if endpoint
            .confirm_trajectory_step(&client, &req, offset)
            .await
        {
            Delivered
        } else {
            Accepted
        };
    }
    UNAVAILABLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        sync::mpsc,
    };

    #[test]
    fn discovery_filters_records_and_orders_surfaces() {
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("antigravity-cli/daemon");
        let app = root.path().join("antigravity/daemon");
        fs::create_dir_all(&cli).unwrap();
        fs::create_dir_all(&app).unwrap();
        let write = |dir: &Path, name: &str, body: Value| {
            let path = dir.join(name);
            fs::write(&path, body.to_string()).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            }
        };
        write(
            &cli,
            "cli_a.json",
            json!({"pid":1,"httpPort":1001,"httpsPort":2001,"csrfToken":"a"}),
        );
        write(
            &cli,
            "cli-server.json",
            json!({"pid":1,"port":1002,"csrfToken":"b"}),
        );
        write(
            &app,
            "hub_a.json",
            json!({"pid":1,"httpPort":1003,"httpsPort":2003,"csrfToken":"c"}),
        );
        for (name, pid, port, token) in [
            ("cli_dead.json", 2, 1004, "x"),
            ("cli_zero.json", 1, 0, "x"),
            ("cli_bad.json", 1, 65536, "x"),
            ("cli_empty.json", 1, 1005, " "),
            ("hub_wrong.json", 1, 1006, "x"),
            ("cli_pid.json", -1, 1007, "x"),
        ] {
            write(&cli, name, json!({"pid":pid,"port":port,"csrfToken":token}));
        }
        for hint in [SurfaceHint::Any, SurfaceHint::Cli, SurfaceHint::App] {
            let mut ports: Vec<_> = discover_endpoints_in(root.path(), hint, |pid| pid == 1)
                .into_iter()
                .map(|e| e.port)
                .collect();
            assert_eq!(
                ports.remove(if matches!(hint, SurfaceHint::App) {
                    0
                } else {
                    2
                }),
                1003
            );
            ports.sort();
            assert_eq!(ports, [1001, 1002]);
        }
    }

    struct Call {
        method: String,
        headers: String,
        body: Value,
    }

    // A missing reply body simulates a truncated response after reading the entire POST.
    async fn server(
        probe: u16,
        send: u16,
        steps: Option<Value>,
    ) -> (Endpoint, mpsc::UnboundedReceiver<Call>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let method = line
                    .strip_prefix("POST /exa.language_server_pb.LanguageServerService/")
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .to_owned();
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    if stream.read_line(&mut headers).await.unwrap() == 0 {
                        return;
                    }
                }
                let headers = headers.to_ascii_lowercase();
                let size = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut bytes = vec![0; size];
                stream.read_exact(&mut bytes).await.unwrap();
                let (status, body) = match method.as_str() {
                    "GetConversationMetadata" => (probe, json!({"numSteps":42})),
                    "SendUserCascadeMessage" => (send, json!({})),
                    "GetCascadeTrajectorySteps" => (200, json!({"steps":steps})),
                    _ => panic!("unexpected method {method}"),
                };
                tx.send(Call {
                    method,
                    headers,
                    body: serde_json::from_slice(&bytes).unwrap(),
                })
                .unwrap();
                let body = body.to_string();
                let response = format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
                if status == 200 && steps.is_none() && body == "{}" {
                    return;
                }
                stream.write_all(body.as_bytes()).await.unwrap();
            }
        });
        (
            Endpoint {
                port,
                token: "test-token".into(),
            },
            rx,
        )
    }

    fn request(strategy: DeliveryStrategy) -> LsSendRequest<'static> {
        LsSendRequest {
            session_id: "session",
            operation_id: "op",
            text: "hello",
            strategy,
            surface: SurfaceHint::Any,
        }
    }

    fn echo() -> Value {
        json!({"type":"CORTEX_STEP_TYPE_USER_INPUT","metadata":{"source":"CORTEX_STEP_SOURCE_USER_EXPLICIT"},"userInput":{"clientMessageId":"op"}})
    }

    #[tokio::test]
    async fn skips_wrong_owner_and_confirms_next_invocation() {
        let (wrong, mut rejected) = server(404, 200, Some(json!([]))).await;
        let (owner, mut calls) = server(200, 200, Some(json!([echo()]))).await;
        assert_eq!(
            send_to(
                vec![wrong, owner],
                request(DeliveryStrategy::NextInvocation)
            )
            .await,
            LsSendOutcome::Delivered
        );
        assert_eq!(
            rejected.try_recv().unwrap().method,
            "GetConversationMetadata"
        );
        assert!(rejected.is_empty());
        assert_eq!(
            calls.try_recv().unwrap().body,
            json!({"conversationId":"session"})
        );
        let send = calls.try_recv().unwrap();
        assert_eq!(send.method, "SendUserCascadeMessage");
        assert_eq!(
            send.body["deliveryStrategy"],
            "MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION"
        );
        let check = calls.try_recv().unwrap();
        assert_eq!(check.method, "GetCascadeTrajectorySteps");
        assert_eq!(check.body, json!({"cascadeId":"session","stepOffset":42}));
    }

    #[tokio::test]
    async fn idle_payload_and_connect_headers() {
        let (owner, mut calls) = server(200, 200, Some(json!([echo()]))).await;
        assert_eq!(
            send_to(vec![owner], request(DeliveryStrategy::WhenIdle)).await,
            LsSendOutcome::Delivered
        );
        let probe = calls.try_recv().unwrap();
        let send = calls.try_recv().unwrap();
        assert_eq!(
            send.body,
            json!({"cascadeId":"session","items":[{"text":"hello"}],
            "deliveryStrategy":"MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE","clientMessageId":"op"})
        );
        for call in [probe, send, calls.try_recv().unwrap()] {
            for header in [
                "content-type: application/json",
                "connect-protocol-version: 1",
                "x-antigravity-csrf-token: test-token",
                "x-codeium-csrf-token: test-token",
            ] {
                assert!(call.headers.lines().any(|line| line == header));
            }
        }
    }

    #[tokio::test]
    async fn queued_without_matching_explicit_step_is_accepted() {
        let mut other = echo();
        other["userInput"]["clientMessageId"] = json!("other");
        let mut sdk = echo();
        sdk["metadata"]["source"] = json!("CORTEX_STEP_SOURCE_SYSTEM_SDK");
        let mut wrong_type = echo();
        wrong_type["type"] = json!("other");
        let (owner, calls) = server(200, 200, Some(json!([other, sdk, wrong_type]))).await;
        assert_eq!(
            send_to(vec![owner], request(DeliveryStrategy::NextInvocation)).await,
            LsSendOutcome::Accepted
        );
        assert!(calls.len() > 2);
    }

    #[tokio::test]
    async fn no_owner_never_sends() {
        let (endpoint, mut calls) = server(404, 200, Some(json!([]))).await;
        assert_eq!(
            send_to(vec![endpoint], request(DeliveryStrategy::WhenIdle)).await,
            LsSendOutcome::NotSent("nativeUnavailable")
        );
        assert_eq!(calls.try_recv().unwrap().method, "GetConversationMetadata");
        assert!(calls.is_empty());
    }

    #[tokio::test]
    async fn definite_refusals_allow_fallback() {
        for status in [400, 401, 403, 404] {
            let (owner, calls) = server(200, status, Some(json!([]))).await;
            assert_eq!(
                send_to(vec![owner], request(DeliveryStrategy::WhenIdle)).await,
                LsSendOutcome::NotSent("nativeUnavailable")
            );
            assert_eq!(calls.len(), 2);
        }
    }

    #[tokio::test]
    async fn truncated_or_ambiguous_send_never_retries() {
        for status in [200, 500] {
            let (owner, calls) = server(200, status, None).await;
            let (other, skipped) = server(200, 200, Some(json!([]))).await;
            assert_eq!(
                send_to(
                    vec![owner, other],
                    request(DeliveryStrategy::NextInvocation)
                )
                .await,
                LsSendOutcome::Unknown
            );
            assert_eq!(calls.len(), 2);
            assert!(skipped.is_empty());
        }
    }
}
