//! Antigravity local LanguageServerService Connect-RPC client (SendUserCascadeMessage).

use crate::agents::antigravity_presence::{self, Ownership};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    cell::OnceCell,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SurfaceHint {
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
    pub owner_pid: Option<u32>,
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
    is_shared: bool,
    pid: u32,
    port: u16,
    token: String,
}

fn read_endpoints(root: &Path, surface: SurfaceHint, alive: impl Fn(u32) -> bool) -> Vec<Endpoint> {
    let (dir, prefix) = match surface {
        SurfaceHint::App => ("antigravity/daemon", "hub_"),
        SurfaceHint::Cli => ("antigravity-cli/daemon", "cli_"),
    };
    let Ok(entries) = fs::read_dir(root.join(dir)) else {
        return Vec::new();
    };
    let mut endpoints = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_shared = surface == SurfaceHint::Cli && name == "cli-server.json";
        if !(is_shared || name.starts_with(prefix) && name.ends_with(".json")) {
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
        if record.pid <= 0 || record.csrf_token.trim().is_empty() || !alive(record.pid as u32) {
            continue;
        }
        let endpoint = Endpoint {
            is_shared,
            pid: record.pid as u32,
            port,
            token: record.csrf_token,
        };
        endpoints.push(endpoint);
    }
    endpoints
}

fn discover_endpoints_in(
    root: &Path,
    surface: SurfaceHint,
    session_id: &str,
    owner_pid: Option<u32>,
    alive: impl Fn(u32) -> bool,
    inspect_presence: impl Fn(u32, &str) -> Ownership,
    holds_db: impl Fn(u32, &str) -> bool,
) -> Vec<Endpoint> {
    if surface == SurfaceHint::App {
        return read_endpoints(root, surface, alive);
    }
    let Some(owner) = owner_pid.filter(|&pid| alive(pid)) else {
        return Vec::new();
    };
    let mut endpoints = read_endpoints(root, surface, alive);
    let shared = endpoints
        .iter()
        .position(|e| e.is_shared)
        .map(|i| endpoints.remove(i));
    let allowed = |endpoint: &Endpoint| {
        cli_endpoint_allowed(owner, endpoint, session_id, &inspect_presence, &holds_db)
    };
    endpoints.retain(allowed);
    if endpoints.is_empty() {
        endpoints.extend(shared.filter(allowed));
    }
    endpoints
}

fn cli_endpoint_allowed(
    owner: u32,
    endpoint: &Endpoint,
    session_id: &str,
    inspect_presence: &impl Fn(u32, &str) -> Ownership,
    holds_db: &impl Fn(u32, &str) -> bool,
) -> bool {
    if !endpoint.is_shared {
        return endpoint.pid == owner
            && matches!(
                inspect_presence(owner, session_id),
                Ownership::OwnedByPid | Ownership::Unknown
            );
    }
    if owner != endpoint.pid && holds_db(owner, session_id) {
        return false;
    }
    match inspect_presence(owner, session_id) {
        Ownership::OwnedByPid | Ownership::Unknown => true,
        Ownership::OwnedBySharedServer(pid) => pid == endpoint.pid,
        Ownership::PidOwnsOther { .. } => false,
        Ownership::LockedByOther => {
            inspect_presence(endpoint.pid, session_id) == Ownership::OwnedByPid
        }
    }
}

fn discover(surface: SurfaceHint, session_id: &str, owner_pid: Option<u32>) -> Vec<Endpoint> {
    let root = crate::paths::integration_home().join(".gemini");
    discover_endpoints_in(
        &root,
        surface,
        session_id,
        owner_pid,
        crate::agents::detect::pid_alive,
        |pid, sid| antigravity_presence::inspect_in(&root, pid, sid),
        |pid, sid| antigravity_presence::pid_holds_conversation_db_in(&root, pid, sid),
    )
}

/// Preview only. Sending re-discovers endpoints and rechecks ownership after the metadata RPC.
pub(crate) struct DiscoveryProbe {
    root: PathBuf,
    app: OnceCell<bool>,
    cli: OnceCell<Vec<Endpoint>>,
    presence: antigravity_presence::PresenceProbe,
}

impl DiscoveryProbe {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            presence: antigravity_presence::PresenceProbe::new(&root),
            root,
            app: OnceCell::new(),
            cli: OnceCell::new(),
        }
    }

    pub(crate) fn conflict(&self, sid: &str, pid: u32) -> bool {
        self.presence.inspect(pid, sid).is_conflict()
    }

    pub(crate) fn available(&self, surface: SurfaceHint, sid: &str, owner: Option<u32>) -> bool {
        use crate::agents::detect::pid_alive;
        if surface == SurfaceHint::App {
            return *self
                .app
                .get_or_init(|| !read_endpoints(&self.root, surface, pid_alive).is_empty());
        }
        let Some(owner) = owner.filter(|&pid| pid_alive(pid)) else {
            return false;
        };
        self.cli
            .get_or_init(|| read_endpoints(&self.root, surface, pid_alive))
            .iter()
            .any(|endpoint| {
                cli_endpoint_allowed(
                    owner,
                    endpoint,
                    sid,
                    &|pid, sid| self.presence.inspect(pid, sid),
                    &|pid, sid| self.presence.holds_db(pid, sid),
                )
            })
    }
}

pub(crate) fn has_live_discovery(
    surface: SurfaceHint,
    session_id: &str,
    owner_pid: Option<u32>,
) -> bool {
    !discover(surface, session_id, owner_pid).is_empty()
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
        if body.get("error").is_some()
            || metadata.contains_key("error")
            || body
                .get("conversationId")
                .or_else(|| metadata.get("conversationId"))
                .is_some_and(|id| id != session)
        {
            return None;
        }
        Some(
            body.get("numSteps")
                .or_else(|| metadata.get("numSteps"))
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
    let sid = req.session_id;
    let owner = req.owner_pid;
    let endpoints = discover(req.surface, sid, owner);
    match req.surface {
        SurfaceHint::App => send_to(endpoints, req, |_| true).await,
        SurfaceHint::Cli => {
            let root = crate::paths::integration_home().join(".gemini");
            send_to(endpoints, req, |endpoint| {
                owner.is_some_and(|pid| {
                    crate::agents::detect::pid_alive(pid)
                        && cli_endpoint_allowed(
                            pid,
                            endpoint,
                            sid,
                            &|pid, sid| antigravity_presence::inspect_in(&root, pid, sid),
                            &|pid, sid| {
                                antigravity_presence::pid_holds_conversation_db_in(&root, pid, sid)
                            },
                        )
                })
            })
            .await
        }
    }
}

async fn send_to(
    endpoints: Vec<Endpoint>,
    req: LsSendRequest<'_>,
    confirm_owner: impl Fn(&Endpoint) -> bool,
) -> LsSendOutcome {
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
        if !confirm_owner(&endpoint) {
            return UNAVAILABLE;
        }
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

    fn write(dir: &Path, name: &str, body: Value) {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, body.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn list_discovery_reuses_each_surface_and_pid_until_the_next_list() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let cli = root.join("antigravity-cli/daemon");
        let app = root.join("antigravity/daemon");
        let presence = root.join("antigravity-cli/presence");
        fs::create_dir_all(&presence).unwrap();
        let pid = std::process::id();
        let record = json!({"pid":pid,"port":1001,"csrfToken":"token"});
        write(&app, "hub_a.json", record.clone());
        write(&cli, "cli_a.json", record.clone());
        let lock = presence.join("other.lock");
        fs::write(&lock, "").unwrap();
        let probe = DiscoveryProbe::new(root.to_owned());
        assert!(probe.available(SurfaceHint::Cli, "first", Some(pid)));
        assert!(probe.available(SurfaceHint::App, "first", None));
        fs::remove_file(cli.join("cli_a.json")).unwrap();
        fs::remove_file(app.join("hub_a.json")).unwrap();
        let held = fs::File::open(lock).unwrap();
        for n in 0..16 {
            let sid = format!("session-{n}");
            assert!(probe.available(SurfaceHint::Cli, &sid, Some(pid)));
            assert!(probe.available(SurfaceHint::App, &sid, None));
            assert!(!probe.conflict(&sid, pid));
        }
        let next = DiscoveryProbe::new(root.to_owned());
        assert!(!next.available(SurfaceHint::Cli, "first", Some(pid)));
        assert!(!next.available(SurfaceHint::App, "first", None));
        assert!(next.conflict("first", pid));
        write(&cli, "cli_a.json", record);
        let next = DiscoveryProbe::new(root.to_owned());
        assert!(!next.available(SurfaceHint::Cli, "first", Some(pid)));
        assert!(next.available(SurfaceHint::Cli, "other", Some(pid)));
        drop(held);
        assert!(DiscoveryProbe::new(root.to_owned()).available(
            SurfaceHint::Cli,
            "first",
            Some(pid)
        ));
        let other = tempfile::tempdir().unwrap();
        assert!(!DiscoveryProbe::new(other.path().to_owned()).available(
            SurfaceHint::Cli,
            "first",
            Some(pid)
        ));
    }

    #[test]
    fn discovery_filters_records_and_isolates_surfaces() {
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("antigravity-cli/daemon");
        let app = root.path().join("antigravity/daemon");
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            write(
                &cli,
                "cli_public.json",
                json!({"pid":1,"port":1008,"csrfToken":"x"}),
            );
            fs::set_permissions(
                cli.join("cli_public.json"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap();
        }
        for (hint, expected) in [(SurfaceHint::Cli, 1001), (SurfaceHint::App, 1003)] {
            let ports: Vec<_> = discover_endpoints_in(
                root.path(),
                hint,
                "session",
                Some(1),
                |pid| pid == 1,
                |_, _| Ownership::Unknown,
                |_, _| false,
            )
            .into_iter()
            .map(|e| e.port)
            .collect();
            assert_eq!(ports, [expected]);
        }
    }

    #[tokio::test]
    async fn cli_probes_only_the_live_owner() {
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("antigravity-cli/daemon");
        let (other, skipped) = server(200, 200, Some(json!([echo()]))).await;
        let (owner, calls) = server(200, 200, Some(json!([echo()]))).await;
        for (pid, port) in [(100, other.port), (200, owner.port)] {
            write(
                &cli,
                &format!("cli_{pid}.json"),
                json!({"pid":pid,"port":port,"csrfToken":"a"}),
            );
        }
        for owner_pid in [None, Some(300), Some(400), Some(200)] {
            let req = LsSendRequest {
                surface: SurfaceHint::Cli,
                owner_pid,
                ..request(DeliveryStrategy::WhenIdle)
            };
            let endpoints = discover_endpoints_in(
                root.path(),
                req.surface,
                req.session_id,
                req.owner_pid,
                |pid| pid != 400,
                |_, _| Ownership::Unknown,
                |_, _| false,
            );
            let outcome = send_to(endpoints, req, |_| true).await;
            if owner_pid == Some(200) {
                assert_eq!(outcome, LsSendOutcome::Delivered);
                assert_eq!(calls.len(), 3);
            } else {
                assert_eq!(outcome, LsSendOutcome::NotSent("nativeUnavailable"));
                assert!(calls.is_empty());
            }
            assert!(skipped.is_empty());
        }
    }

    #[test]
    fn cli_shared_server_requires_an_attached_owner_and_compatible_presence() {
        use Ownership::*;
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("antigravity-cli/daemon");
        write(
            &cli,
            "cli-server.json",
            json!({"pid":300,"port":1003,"csrfToken":"shared"}),
        );
        write(
            &cli,
            "cli_other.json",
            json!({"pid":100,"port":1001,"csrfToken":"other"}),
        );
        let discover = |presence: Ownership, server_presence: Ownership, holds: bool| {
            discover_endpoints_in(
                root.path(),
                SurfaceHint::Cli,
                "session",
                Some(200),
                |_| true,
                |pid, sid| {
                    assert_eq!(sid, "session");
                    match pid {
                        200 => presence.clone(),
                        300 => server_presence.clone(),
                        _ => unreachable!(),
                    }
                },
                |pid, sid| {
                    assert_eq!((pid, sid), (200, "session"));
                    holds
                },
            )
            .into_iter()
            .map(|e| e.pid)
            .collect::<Vec<_>>()
        };
        let other = PidOwnsOther {
            others: vec!["other".into()],
            session_locked_elsewhere: false,
        };
        assert_eq!(discover(OwnedBySharedServer(300), Unknown, false), [300]);
        assert!(discover(OwnedBySharedServer(999), Unknown, false).is_empty());
        assert_eq!(discover(Unknown, Unknown, false), [300]);
        assert_eq!(discover(OwnedByPid, Unknown, false), [300]);
        assert!(discover(Unknown, Unknown, true).is_empty());
        assert!(discover(other.clone(), OwnedByPid, false).is_empty());
        assert!(discover(LockedByOther, Unknown, false).is_empty());
        assert_eq!(discover(LockedByOther, OwnedByPid, false), [300]);

        write(
            &cli,
            "cli_owner.json",
            json!({"pid":200,"port":1002,"csrfToken":"owner"}),
        );
        assert_eq!(discover(OwnedBySharedServer(300), Unknown, false), [300]);
        assert!(discover(OwnedBySharedServer(300), Unknown, true).is_empty());
        assert_eq!(discover(OwnedByPid, Unknown, true), [200]);
        assert!(discover(other, OwnedByPid, false).is_empty());
        assert!(discover(LockedByOther, Unknown, false).is_empty());
        assert_eq!(discover(LockedByOther, OwnedByPid, false), [300]);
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
        server_with_metadata(probe, send, steps, json!({"numSteps":42})).await
    }

    async fn server_with_metadata(
        probe: u16,
        send: u16,
        steps: Option<Value>,
        metadata: Value,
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
                    "GetConversationMetadata" => (probe, metadata.clone()),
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
                is_shared: false,
                pid: 1,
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
            surface: SurfaceHint::App,
            owner_pid: None,
        }
    }

    fn echo() -> Value {
        json!({"type":"CORTEX_STEP_TYPE_USER_INPUT","metadata":{"source":"CORTEX_STEP_SOURCE_USER_EXPLICIT"},"userInput":{"clientMessageId":"op"}})
    }

    #[tokio::test]
    async fn cli_session_switch_during_probe_prevents_submission() {
        let (endpoint, mut calls) = server(200, 200, Some(json!([echo()]))).await;
        let req = LsSendRequest {
            surface: SurfaceHint::Cli,
            owner_pid: Some(endpoint.pid),
            ..request(DeliveryStrategy::WhenIdle)
        };
        let result = send_to(vec![endpoint], req, |_| {
            assert_eq!(calls.len(), 1);
            false
        })
        .await;
        assert_eq!(result, LsSendOutcome::NotSent("nativeUnavailable"));
        assert_eq!(calls.try_recv().unwrap().method, "GetConversationMetadata");
        assert!(calls.is_empty());
    }

    #[tokio::test]
    async fn skips_wrong_owner_and_confirms_next_invocation() {
        let (wrong, mut rejected) = server(404, 200, Some(json!([]))).await;
        let (owner, mut calls) = server(200, 200, Some(json!([echo()]))).await;
        assert_eq!(
            send_to(
                vec![wrong, owner],
                request(DeliveryStrategy::NextInvocation),
                |_| true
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
            send_to(vec![owner], request(DeliveryStrategy::WhenIdle), |_| true).await,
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
            send_to(
                vec![owner],
                request(DeliveryStrategy::NextInvocation),
                |_| true
            )
            .await,
            LsSendOutcome::Accepted
        );
        assert!(calls.len() > 2);
    }

    #[tokio::test]
    async fn no_owner_never_sends() {
        let (endpoint, mut calls) = server(404, 200, Some(json!([]))).await;
        assert_eq!(
            send_to(vec![endpoint], request(DeliveryStrategy::WhenIdle), |_| {
                true
            })
            .await,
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
                send_to(vec![owner], request(DeliveryStrategy::WhenIdle), |_| true).await,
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
                    request(DeliveryStrategy::NextInvocation),
                    |_| true
                )
                .await,
                LsSendOutcome::Unknown
            );
            assert_eq!(calls.len(), 2);
            assert!(skipped.is_empty());
        }
    }

    #[tokio::test]
    async fn probe_uses_top_level_num_steps_from_agy_wire_format() {
        let (endpoint, mut calls) = server_with_metadata(
            200,
            200,
            Some(json!([echo()])),
            json!({
                "metadata": {"rootConversationId": "session"},
                "numSteps": 91,
                "trajectoryId": "traj-1"
            }),
        )
        .await;
        assert_eq!(
            send_to(
                vec![endpoint],
                request(DeliveryStrategy::NextInvocation),
                |_| true
            )
            .await,
            LsSendOutcome::Delivered
        );
        calls.try_recv().unwrap();
        calls.try_recv().unwrap();
        let check = calls.try_recv().unwrap();
        assert_eq!(check.method, "GetCascadeTrajectorySteps");
        assert_eq!(check.body["stepOffset"], 91);
    }

    #[tokio::test]
    async fn probe_checks_both_envelopes_and_prefers_top_level_steps() {
        let client = Client::builder().no_proxy().build().unwrap();
        for (body, expected) in [
            (json!({"metadata":{"numSteps":17}}), Some(17)),
            (json!({"numSteps":23,"metadata":{"numSteps":17}}), Some(23)),
            (json!({"error":"missing","metadata":{}}), None),
            (json!({"metadata":{"error":"missing"}}), None),
            (json!({"conversationId":"other","metadata":{}}), None),
            (json!({"metadata":{"conversationId":"other"}}), None),
        ] {
            let (endpoint, _calls) = server_with_metadata(200, 200, Some(json!([])), body).await;
            assert_eq!(endpoint.probe(&client, "session").await, expected);
        }
    }
}
