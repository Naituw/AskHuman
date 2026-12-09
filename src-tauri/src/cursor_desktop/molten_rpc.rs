//! Native HTTP/2 Connect-RPC client for Cursor 3.33+ (`agent-host-daemon` / Molten).
//!
//! Cursor 3.33+ disables Electron's `EnableNodeCliInspectArguments` fuse and moves local Agent
//! execution out of the VS Code renderer into `agent-host-daemon` (`<daemon-root>/daemon.sock`),
//! exposing `agent.v1.AgentHostService` over cleartext HTTP/2 (`h2c`) with JSON payloads.
//!
//! This module provides:
//! 1. Fast local endpoint discovery (`daemon.sock` + live daemon PID + `Cursor/molten/client-instance-id`);
//! 2. Task creation (`CreateSession` -> `SetSessionTitle` -> `PushAgentHostSessionPermissions` -> `SendMessage`)
//!    with pre-submit Max-mode and permission checks plus `DeleteSession` rollback on refusal or `dryRun`;
//! 3. Idle session follow-up messaging (`SendMessage` with `messageId` deduplication);
//! 4. Live model catalog discovery (`ListModels` + `Cursor/molten/prefs.json`) for both Max-mode
//!    assessment (`cursor_max::catalog::Catalog`) and UI/iOS/IM model pickers (`AgentCatalog`).

use std::path::{Path, PathBuf};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use serde_json::{json, Value};

use crate::agents::cursor_max::catalog::{
    Catalog as MaxCatalog, Model as MaxModel, Selection as MaxSelection, Variant as MaxVariant,
};
use crate::agents::model_catalog::{AgentCatalog, DefaultInfo, ModelEntry};

#[cfg(unix)]
const SERVICE_PREFIX: &str = "/agent.v1.AgentHostService";
#[cfg(unix)]
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
#[cfg(any(target_os = "macos", all(test, unix)))]
const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(6);

/// Discovered `agent-host-daemon` Unix socket and owning Molten Desktop `client-instance-id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoltenEndpoint {
    pub daemon_root: PathBuf,
    pub socket_path: PathBuf,
    pub client_instance_id: String,
}

#[derive(Debug)]
#[cfg_attr(not(unix), allow(dead_code))]
enum RpcFailure {
    /// Failed before the HTTP/2 request could be dispatched to the daemon.
    NotSent(String),
    /// The daemon returned an explicit Connect/HTTP error without executing the turn.
    Rejected { code: String, message: String },
    /// Transport failed after sending; the daemon may or may not have processed the request.
    Unclear(String),
}

impl RpcFailure {
    fn summary(&self) -> String {
        match self {
            Self::NotSent(msg) | Self::Unclear(msg) => clip_chars(msg, 160),
            Self::Rejected { code, message } => {
                if code.is_empty() {
                    clip_chars(message, 160)
                } else {
                    clip_chars(&format!("{code}: {message}"), 160)
                }
            }
        }
    }
}

fn clip_chars(text: &str, limit: usize) -> String {
    text.trim().chars().take(limit).collect()
}

fn valid_client_instance_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_graphic() && !matches!(c, '/' | '\\'))
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Read the active Molten desktop shell's `client-instance-id` from `<molten_dir>/client-instance-id`.
pub fn read_client_instance_id_in(molten_dir: &Path) -> Option<String> {
    let path = molten_dir.join("client-instance-id");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    valid_client_instance_id(&text)
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    pid > 0 && pid <= i32::MAX as u32 && unsafe { libc::kill(pid as i32, 0) } == 0
}

#[cfg(unix)]
fn daemon_root_has_live_socket(root: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    let sock = root.join("daemon.sock");
    let meta = std::fs::symlink_metadata(&sock).ok()?;
    if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } {
        return None;
    }

    // Verify the recorded daemon PID when present so a leftover crashed socket is ignored.
    // `molten-daemon.pid` starts with `<pid> <ctime>` (e.g. `91479 Tue Dec 8 18:16:09 2026`).
    let pid_from_file = std::fs::read_to_string(root.join("molten-daemon.pid"))
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<u32>().ok());
    let pid_from_json = std::fs::read(root.join("daemon.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("pid").and_then(Value::as_u64))
        .and_then(|n| u32::try_from(n).ok());

    if let Some(pid) = pid_from_file.or(pid_from_json) {
        if !pid_alive(pid) {
            return None;
        }
    }
    Some(sock)
}

#[cfg(not(unix))]
fn daemon_root_has_live_socket(_root: &Path) -> Option<PathBuf> {
    None
}

/// Discover an active `agent-host-daemon` socket paired with Molten's `client-instance-id`
/// from explicit candidate roots.
pub fn discover_endpoint_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    molten_dir: Option<&Path>,
) -> Option<MoltenEndpoint> {
    let client_instance_id = read_client_instance_id_in(molten_dir?)?;
    for root in daemon_roots {
        if let Some(socket_path) = daemon_root_has_live_socket(&root) {
            return Some(MoltenEndpoint {
                daemon_root: root,
                socket_path,
                client_instance_id,
            });
        }
    }
    None
}

/// Discover the active Molten `agent-host-daemon` endpoint on this machine, respecting test isolation.
pub fn discover_endpoint() -> Option<MoltenEndpoint> {
    let molten_dir = crate::paths::cursor_molten_dir()?;
    discover_endpoint_in(crate::paths::cursor_agent_host_dirs(), Some(&molten_dir))
}

/// Cheap non-attaching check for whether Cursor 3.33+ Molten's `agent-host-daemon` control socket
/// and owning `client-instance-id` are present and alive.
pub fn is_available_blocking() -> bool {
    discover_endpoint().is_some()
}

fn valid_session_id(session_id: &str) -> Option<&str> {
    let trimmed = session_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed == "."
        || trimmed == ".."
    {
        None
    } else {
        Some(trimmed)
    }
}

/// Whether `session_id` exists in any active `agent-host-daemon` `sessions/<sid>/meta.json`.
pub fn session_exists_on_disk(session_id: &str) -> bool {
    let Some(trimmed) = valid_session_id(session_id) else {
        return false;
    };
    crate::paths::cursor_agent_host_dirs()
        .into_iter()
        .any(|root| {
            root.join("sessions")
                .join(trimmed)
                .join("meta.json")
                .is_file()
        })
}

/// Locate `<daemon-root>/sessions/<session_id>/session.sqlite` across candidate roots.
pub fn find_session_sqlite_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
) -> Option<PathBuf> {
    let trimmed = valid_session_id(session_id)?;
    daemon_roots
        .into_iter()
        .map(|root| root.join("sessions").join(trimmed).join("session.sqlite"))
        .find(|p| p.is_file())
}

fn open_session_sqlite_ro(path: &Path) -> Option<rusqlite::Connection> {
    use rusqlite::{Connection, OpenFlags};
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(150));
    Some(conn)
}

fn extract_prompt_blob_text(doc: &Value) -> Option<String> {
    let content = doc.get("content")?;
    if let Some(s) = content.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let arr = content.as_array()?;
    let mut parts = Vec::new();
    for item in arr {
        if item.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(t) = item.get("text").and_then(Value::as_str) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// Read the latest non-empty assistant prose message directly from Cursor 3.33+
/// `sessions/<session_id>/session.sqlite` (`cursorDiskKV`: `agentHost:prompt:*` -> `agentKv:blob:<hex>`).
///
/// Unlike `<daemon-root>/projects/<slug>/agent-transcripts/<sid>/<sid>.jsonl` (which Molten's
/// `engine.cjs` writes asynchronously *after* `Stop` completes and `turnEnded` fires),
/// `session.sqlite` is checkpointed inside `agent-host-daemon` *before* `Stop` hooks run.
pub fn read_session_last_assistant_text_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
) -> Option<String> {
    let db_path = find_session_sqlite_in(daemon_roots, session_id)?;
    let conn = open_session_sqlite_ro(&db_path)?;
    let mut stmt = conn
        .prepare(
            "SELECT CAST(b.value AS BLOB)
             FROM cursorDiskKV p
             JOIN cursorDiskKV b ON b.key = 'agentKv:blob:' || lower(hex(p.value))
             WHERE p.key LIKE 'agentHost:prompt:%'
               AND length(p.value) = 32
               AND length(b.value) <= 2097152
             ORDER BY p.key DESC
             LIMIT 64",
        )
        .ok()?;
    let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0)).ok()?;
    for raw in rows.flatten() {
        let Ok(doc) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        if doc.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(text) = extract_prompt_blob_text(&doc) {
            return Some(text);
        }
    }
    None
}

/// Production wrapper around [`read_session_last_assistant_text_in`].
pub fn read_session_last_assistant_text(session_id: &str) -> Option<String> {
    read_session_last_assistant_text_in(crate::paths::cursor_agent_host_dirs(), session_id)
}

/// Read the maximum `agentHost:prompt:*` key currently committed in `sessions/<session_id>/session.sqlite`.
pub fn read_session_latest_prompt_key_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
) -> Option<String> {
    let db_path = find_session_sqlite_in(daemon_roots, session_id)?;
    let conn = open_session_sqlite_ro(&db_path)?;
    conn.query_row(
        "SELECT MAX(key) FROM cursorDiskKV WHERE key LIKE 'agentHost:prompt:%' AND length(value) = 32",
        [],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// Production wrapper around [`read_session_latest_prompt_key_in`].
pub fn read_session_latest_prompt_key(session_id: &str) -> Option<String> {
    read_session_latest_prompt_key_in(crate::paths::cursor_agent_host_dirs(), session_id)
}

/// Read `"role": "user"` prompt texts from `sessions/<session_id>/session.sqlite` whose
/// `agentHost:prompt:*` key is strictly greater than `after_key` (or the latest user prompt when
/// `after_key` is `None`). Returns `None` if `session.sqlite` does not exist for `session_id`.
pub fn read_session_user_prompts_after_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
    after_key: Option<&str>,
) -> Option<Vec<String>> {
    let db_path = find_session_sqlite_in(daemon_roots, session_id)?;
    let conn = open_session_sqlite_ro(&db_path)?;
    let mut prompts = Vec::new();
    if let Some(after) = after_key {
        let mut stmt = conn
            .prepare(
                "SELECT CAST(b.value AS BLOB)
                 FROM cursorDiskKV p
                 JOIN cursorDiskKV b ON b.key = 'agentKv:blob:' || lower(hex(p.value))
                 WHERE p.key LIKE 'agentHost:prompt:%'
                   AND p.key > ?1
                   AND length(p.value) = 32
                   AND length(b.value) <= 2097152
                 ORDER BY p.key ASC
                 LIMIT 64",
            )
            .ok()?;
        let rows = stmt
            .query_map([after], |row| row.get::<_, Vec<u8>>(0))
            .ok()?;
        for raw in rows.flatten() {
            let Ok(doc) = serde_json::from_slice::<Value>(&raw) else {
                continue;
            };
            if doc.get("role").and_then(Value::as_str) == Some("user") {
                if let Some(text) = extract_prompt_blob_text(&doc) {
                    prompts.push(text);
                }
            }
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT CAST(b.value AS BLOB)
                 FROM cursorDiskKV p
                 JOIN cursorDiskKV b ON b.key = 'agentKv:blob:' || lower(hex(p.value))
                 WHERE p.key LIKE 'agentHost:prompt:%'
                   AND length(p.value) = 32
                   AND length(b.value) <= 2097152
                 ORDER BY p.key DESC
                 LIMIT 32",
            )
            .ok()?;
        let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0)).ok()?;
        for raw in rows.flatten() {
            let Ok(doc) = serde_json::from_slice::<Value>(&raw) else {
                continue;
            };
            if doc.get("role").and_then(Value::as_str) == Some("user") {
                if let Some(text) = extract_prompt_blob_text(&doc) {
                    prompts.push(text);
                    break;
                }
            }
        }
    }
    Some(prompts)
}

/// Production wrapper around [`read_session_user_prompts_after_in`].
pub fn read_session_user_prompts_after(
    session_id: &str,
    after_key: Option<&str>,
) -> Option<Vec<String>> {
    read_session_user_prompts_after_in(
        crate::paths::cursor_agent_host_dirs(),
        session_id,
        after_key,
    )
}

#[cfg(unix)]
async fn call_json(
    socket_path: &Path,
    method: &str,
    body: &Value,
    rpc_timeout: Duration,
) -> Result<Value, RpcFailure> {
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full, Limited};
    use hyper_util::rt::{TokioExecutor, TokioIo};

    let payload = serde_json::to_vec(body)
        .map_err(|e| RpcFailure::NotSent(format!("failed to encode request JSON: {e}")))?;

    let connect_and_handshake = async {
        let stream = tokio::net::UnixStream::connect(socket_path)
            .await
            .map_err(|e| {
                RpcFailure::NotSent(format!(
                    "could not connect to {}: {e}",
                    socket_path.display()
                ))
            })?;
        let io = TokioIo::new(stream);
        let (mut sender, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
            .await
            .map_err(|e| {
                RpcFailure::NotSent(format!(
                    "HTTP/2 handshake with agent-host-daemon failed: {e}"
                ))
            })?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender
            .ready()
            .await
            .map_err(|e| RpcFailure::NotSent(format!("HTTP/2 connection not ready: {e}")))?;
        Ok::<_, RpcFailure>(sender)
    };

    let deadline = Instant::now() + rpc_timeout;
    let mut sender = tokio::time::timeout(rpc_timeout, connect_and_handshake)
        .await
        .map_err(|_| RpcFailure::NotSent("timed out connecting to agent-host-daemon".into()))??;

    let uri = format!("http://localhost{SERVICE_PREFIX}/{method}");
    let request = http::Request::builder()
        .method(http::Method::POST)
        .uri(&uri)
        .header(http::header::CONTENT_TYPE, "application/json")
        .header(http::header::ACCEPT, "application/json")
        .body(Full::new(Bytes::from(payload)))
        .map_err(|e| RpcFailure::NotSent(format!("invalid Connect-RPC request: {e}")))?;

    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(100));
    let response = tokio::time::timeout(remaining, sender.send_request(request))
        .await
        .map_err(|_| RpcFailure::Unclear(format!("{method} timed out waiting for response")))?
        .map_err(|e| RpcFailure::Unclear(format!("{method} transport error: {e}")))?;

    let status = response.status();
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(100));
    let collected = tokio::time::timeout(
        remaining,
        Limited::new(response.into_body(), MAX_RESPONSE_BYTES).collect(),
    )
    .await
    .map_err(|_| RpcFailure::Unclear(format!("{method} timed out reading response body")))?
    .map_err(|e| RpcFailure::Unclear(format!("{method} response body error: {e}")))?;

    let bytes = collected.to_bytes();
    if !status.is_success() {
        if let Ok(err_json) = serde_json::from_slice::<Value>(&bytes) {
            let code = err_json
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let message = err_json
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Connect-RPC error")
                .to_string();
            return Err(RpcFailure::Rejected { code, message });
        }
        return Err(RpcFailure::Rejected {
            code: format!("http_{}", status.as_u16()),
            message: String::from_utf8_lossy(&bytes).trim().to_string(),
        });
    }

    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(&bytes)
        .map_err(|e| RpcFailure::Unclear(format!("{method} returned invalid JSON: {e}")))
}

#[cfg(not(unix))]
async fn call_json(
    _socket_path: &Path,
    _method: &str,
    _body: &Value,
    _rpc_timeout: Duration,
) -> Result<Value, RpcFailure> {
    Err(RpcFailure::NotSent(
        "Molten Unix socket RPC is not supported on this platform".into(),
    ))
}

fn read_molten_prefs_selection(molten_dir: Option<&Path>) -> Option<MaxSelection> {
    let dir = molten_dir?;
    let path = dir.join("prefs.json");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let doc: Value = serde_json::from_slice(&bytes).ok()?;
    let local = doc
        .pointer("/newChatModels/local")
        .filter(|v| v.is_object())
        .or_else(|| {
            doc.pointer("/lastUsedModels/local")
                .filter(|v| v.is_object())
        })?;
    let model = local
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let mut params = Vec::new();
    if let Some(obj) = local.get("params").and_then(Value::as_object) {
        for (k, v) in obj {
            let val = match v {
                Value::String(s) => Some(s.clone()),
                Value::Bool(b) => Some(b.to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            if let Some(val) = val {
                params.push((k.clone(), val));
            }
        }
    }
    let max_mode = local
        .get("maxMode")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(MaxSelection {
        model,
        params,
        max_mode,
    })
}

/// Build an `AgentExecPermissions` JSON payload matching Molten's `De.permissions(...)`.
///
/// Every new session in `agent-host-daemon` starts in `SessionPermissionsStore` with
/// `denyAllPermissions()` (`userConfiguredPolicy.type = "workspace_readonly"`,
/// `deny = ["Shell(*)", "Mcp(*:*)"]`), and `canApplyPermissionsPush` rejects any push that
/// elevates `approvalMode` to `UNRESTRICTED` or `ALLOWLIST` without specifying a non-readonly
/// `userConfiguredPolicy.type`. We therefore always push an explicit `userConfiguredPolicy` for
/// both `yolo` (`UNRESTRICTED` + `INSECURE_NONE`) and `agent-default` (honoring `<molten_dir>/run-modes.json`
/// when available, with a safe writable fallback).
#[cfg(any(target_os = "macos", test))]
pub fn build_molten_session_permissions(yolo: bool, molten_dir: Option<&Path>) -> Value {
    if yolo {
        return json!({
            "allow": [],
            "deny": [],
            "approvalMode": "AGENT_EXEC_APPROVAL_MODE_UNRESTRICTED",
            "readBoundary": "AGENT_READ_BOUNDARY_SYSTEM",
            "userConfiguredPolicy": {
                "type": "TYPE_INSECURE_NONE",
                "readBoundary": "READ_BOUNDARY_MODE_SYSTEM",
                "networkAccess": true,
            },
            "replaceLists": true,
        });
    }

    let run_modes = molten_dir.and_then(|dir| {
        let path = dir.join("run-modes.json");
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
            return None;
        }
        serde_json::from_slice::<Value>(&std::fs::read(&path).ok()?).ok()
    });

    let Some(cfg) = run_modes else {
        return json!({
            "allow": [],
            "deny": [],
            "approvalMode": "AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME",
            "readBoundary": "AGENT_READ_BOUNDARY_SYSTEM",
            "userConfiguredPolicy": {
                "type": "TYPE_WORKSPACE_READWRITE",
                "readBoundary": "READ_BOUNDARY_MODE_SYSTEM",
                "networkAccess": true,
            },
            "replaceLists": true,
        });
    };

    let mode = cfg
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("ask_every_time");
    let approval_mode = match mode {
        "full_yolo" => "AGENT_EXEC_APPROVAL_MODE_UNRESTRICTED",
        "ask_every_time" => "AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME",
        _ => "AGENT_EXEC_APPROVAL_MODE_ALLOWLIST",
    };
    let policy_type = match mode {
        "yolo_with_sandbox" | "smart_auto_with_sandbox" => "TYPE_WORKSPACE_READWRITE",
        _ => "TYPE_INSECURE_NONE",
    };
    let (read_boundary, nested_read_boundary) =
        match cfg.get("readBoundary").and_then(Value::as_str) {
            Some("workspace") => (
                "AGENT_READ_BOUNDARY_WORKSPACE",
                "READ_BOUNDARY_MODE_WORKSPACE",
            ),
            _ => ("AGENT_READ_BOUNDARY_SYSTEM", "READ_BOUNDARY_MODE_SYSTEM"),
        };
    let network_default = cfg
        .get("sandboxNetworkDefault")
        .and_then(Value::as_str)
        .unwrap_or("user_config_with_defaults");
    let network_access = network_default != "user_config_only";
    let skip_statsig_defaults = network_default == "user_config_only";

    let str_list = |key: &str| -> Vec<String> {
        cfg.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .take(256)
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };

    let mut allow = Vec::new();
    if mode != "ask_every_time" {
        for entry in str_list("commandAllowlist") {
            allow.push(format!("Shell({entry})"));
        }
        for entry in str_list("mcpAllowlist") {
            allow.push(format!("Mcp({entry})"));
        }
        for entry in str_list("fetchDomainAllowlist") {
            allow.push(format!("WebFetch({entry})"));
        }
    }
    let read_allowlist = str_list("readAllowlist");
    for entry in &read_allowlist {
        allow.push(format!("Read({entry})"));
    }

    let mut deny = Vec::new();
    for entry in str_list("commandDenylist") {
        deny.push(format!("Shell({entry})"));
    }

    let mut user_policy = json!({
        "type": policy_type,
        "readBoundary": nested_read_boundary,
        "networkAccess": network_access,
        "skipStatsigDefaults": skip_statsig_defaults,
    });
    if read_boundary == "AGENT_READ_BOUNDARY_WORKSPACE" && !read_allowlist.is_empty() {
        user_policy["additionalReadPaths"] = json!(read_allowlist);
    }

    let smart_allowlist = cfg
        .get("smartAllowlist")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && matches!(mode, "smart_auto" | "smart_auto_with_sandbox");

    json!({
        "allow": allow,
        "deny": deny,
        "approvalMode": approval_mode,
        "readBoundary": read_boundary,
        "userConfiguredPolicy": user_policy,
        "smartAllowlistEnabled": smart_allowlist,
        "replaceLists": true,
    })
}

#[cfg(any(target_os = "macos", all(test, unix)))]
async fn best_effort_delete_session(socket_path: &Path, session_id: &str) -> bool {
    call_json(
        socket_path,
        "DeleteSession",
        &json!({ "sessionId": session_id }),
        Duration::from_secs(3),
    )
    .await
    .is_ok()
}

/// Create a new task in Cursor 3.33+ Molten via `agent-host-daemon` (`daemon.sock`) using the
/// normalized request payload produced by [`super::create`].
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) async fn create_at(
    endpoint: Option<MoltenEndpoint>,
    molten_dir: Option<&Path>,
    request: Value,
    deadline: Instant,
) -> super::create::Reply {
    use super::create::Reply;

    let Some(endpoint) = endpoint else {
        return Reply::Rejected {
            reason: "nativeUnavailable".into(),
            detail: Some(
                "Cursor agent-host-daemon socket or client-instance-id is unavailable".into(),
            ),
        };
    };

    let Some(session_id) = request
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Reply::Rejected {
            reason: "nativeUnavailable".into(),
            detail: Some("missing session id".into()),
        };
    };
    let Some(cwd) = request
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Reply::Rejected {
            reason: "projectMismatch".into(),
            detail: Some("missing workspace path".into()),
        };
    };
    let text = request
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let yolo = request
        .get("yolo")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = request
        .get("dryRun")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let title = request
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let max_mode = request.get("maxMode").and_then(Value::as_bool);

    let step_timeout = |cap: Duration| {
        deadline
            .saturating_duration_since(Instant::now())
            .min(cap)
            .max(Duration::from_millis(250))
    };

    // 1. Refuse if the session already exists on the daemon so retries remain fail-closed.
    match call_json(
        &endpoint.socket_path,
        "HasSession",
        &json!({ "sessionId": session_id }),
        step_timeout(DEFAULT_RPC_TIMEOUT),
    )
    .await
    {
        Ok(res) if res.get("exists").and_then(Value::as_bool) == Some(true) => {
            return Reply::Unknown(format!(
                "session {session_id} already exists on agent-host-daemon"
            ));
        }
        Ok(_) => {}
        Err(RpcFailure::NotSent(msg) | RpcFailure::Rejected { message: msg, .. }) => {
            return Reply::Rejected {
                reason: "nativeUnavailable".into(),
                detail: Some(clip_chars(&msg, 160)),
            };
        }
        Err(err) => {
            return Reply::Rejected {
                reason: "nativeUnavailable".into(),
                detail: Some(err.summary()),
            };
        }
    }

    // 2. Resolve and verify the requested model (and Max-mode constraint) BEFORE creating the session.
    let explicit_model = request.get("model").filter(|v| v.is_object());
    let desired_model: Option<(String, Vec<Value>)> = if let Some(m) = explicit_model {
        let raw_name = m
            .get("modelName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if raw_name.is_empty() {
            return Reply::Rejected {
                reason: "modelUnavailable".into(),
                detail: Some("empty model name".into()),
            };
        }
        let normalized = if raw_name == "auto" {
            "default"
        } else {
            raw_name
        };
        let params = m
            .get("parameters")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Some((normalized.to_string(), params))
    } else if max_mode.is_some() {
        if let Some(sel) = read_molten_prefs_selection(molten_dir) {
            let params = sel
                .params
                .into_iter()
                .map(|(id, value)| json!({ "id": id, "value": value }))
                .collect();
            Some((sel.model, params))
        } else {
            Some(("default".to_string(), Vec::new()))
        }
    } else {
        None
    };

    let mut resolved_requested_model: Option<Value> = None;
    let mut resolved_model_id: Option<String> = None;
    if let Some((wanted_id, wanted_params)) = desired_model {
        let resolve_body = json!({
            "modelId": wanted_id,
            "currentParameters": wanted_params,
            "maxMode": max_mode.unwrap_or(false),
        });
        match call_json(
            &endpoint.socket_path,
            "ResolveModel",
            &resolve_body,
            step_timeout(DEFAULT_RPC_TIMEOUT),
        )
        .await
        {
            Ok(res) => {
                let Some(rm) = res.get("requestedModel").filter(|v| v.is_object()).cloned() else {
                    return Reply::Rejected {
                        reason: "modelUnavailable".into(),
                        detail: Some("ResolveModel returned no requestedModel".into()),
                    };
                };
                let actual_max = rm.get("maxMode").and_then(Value::as_bool).unwrap_or(false);
                if max_mode == Some(false) && actual_max {
                    return Reply::Rejected {
                        reason: "maxModeMismatch".into(),
                        detail: Some(format!("model {wanted_id} resolved with Max mode enabled")),
                    };
                }
                resolved_model_id = rm
                    .get("modelId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(Some(wanted_id));
                resolved_requested_model = Some(rm);
            }
            Err(err) => {
                return Reply::Rejected {
                    reason: "modelUnavailable".into(),
                    detail: Some(err.summary()),
                };
            }
        }
    }

    if Instant::now() >= deadline {
        return Reply::Rejected {
            reason: "timeout".into(),
            detail: None,
        };
    }

    // 3. Create the local session owned by the running Molten Desktop `client-instance-id`.
    let create_body = json!({
        "sessionId": session_id,
        "clientInstanceId": endpoint.client_instance_id,
        "local": {},
        "sessionOptions": {
            "workspacePaths": [cwd],
            "isGlassRoot": true,
            "interactionPolicy": "SUBAGENT_INTERACTION_POLICY_SURFACE_TO_USER",
        }
    });
    if let Err(err) = call_json(
        &endpoint.socket_path,
        "CreateSession",
        &create_body,
        step_timeout(DEFAULT_RPC_TIMEOUT),
    )
    .await
    {
        return Reply::Rejected {
            reason: "nativeUnavailable".into(),
            detail: Some(err.summary()),
        };
    }

    // 4. Seed the session title if requested.
    if let Some(title_text) = title {
        if let Err(err) = call_json(
            &endpoint.socket_path,
            "SetSessionTitle",
            &json!({ "sessionId": session_id, "title": title_text }),
            step_timeout(Duration::from_secs(3)),
        )
        .await
        {
            let _ = best_effort_delete_session(&endpoint.socket_path, session_id).await;
            return Reply::Rejected {
                reason: "nativeUnavailable".into(),
                detail: Some(err.summary()),
            };
        }
    }

    // 5. Always push explicit session permissions (`yolo` or `agent-default` from `run-modes.json`)
    //    so `SessionPermissionsStore` exits its initial `denyAllPermissions()` read-only lockdown;
    //    fail closed and delete the unsubmitted session if not accepted.
    let perm_body = json!({
        "sessionId": session_id,
        "clientInstanceId": endpoint.client_instance_id,
        "permissions": build_molten_session_permissions(yolo, molten_dir),
    });
    match call_json(
        &endpoint.socket_path,
        "PushAgentHostSessionPermissions",
        &perm_body,
        step_timeout(DEFAULT_RPC_TIMEOUT),
    )
    .await
    {
        Ok(res) if res.get("accepted").and_then(Value::as_bool) == Some(true) => {}
        Ok(_) => {
            let _ = best_effort_delete_session(&endpoint.socket_path, session_id).await;
            return Reply::Rejected {
                reason: "approvalMismatch".into(),
                detail: Some("Cursor Desktop did not accept session permissions".into()),
            };
        }
        Err(err) => {
            let _ = best_effort_delete_session(&endpoint.socket_path, session_id).await;
            return Reply::Rejected {
                reason: "approvalMismatch".into(),
                detail: Some(err.summary()),
            };
        }
    }

    let observed = json!({
        "surface": "molten",
        "sessionId": session_id,
        "cwd": cwd,
        "yolo": yolo,
        "model": resolved_requested_model,
    });

    // 6. Dry-run stops before sending any message to a model and tidies up the empty session.
    if dry_run {
        let tidied = best_effort_delete_session(&endpoint.socket_path, session_id).await;
        return Reply::DryRun(json!({
            "status": "dryRun",
            "observed": observed,
            "tidied": tidied,
        }));
    }

    if Instant::now() >= deadline {
        let _ = best_effort_delete_session(&endpoint.socket_path, session_id).await;
        return Reply::Rejected {
            reason: "timeout".into(),
            detail: None,
        };
    }

    // 7. Send the opening user prompt to start Turn 1.
    //    `turnOptions.hostFiresTurnHooks = true` is required so `agent-host-daemon` executes
    //    `sessionStart`, `beforeSubmitPrompt`, `afterAgentResponse`, and `stop` hooks.
    let mut send_body = json!({
        "sessionId": session_id,
        "clientInstanceId": endpoint.client_instance_id,
        "text": text,
        "messageId": session_id,
        "turnOptions": {
            "hostFiresTurnHooks": true,
        },
    });
    if let Some(mid) = &resolved_model_id {
        send_body["modelId"] = json!(mid);
    }
    if let Some(rm) = &resolved_requested_model {
        send_body["requestedModel"] = rm.clone();
    }

    let send_timeout = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_secs(2));
    match call_json(
        &endpoint.socket_path,
        "SendMessage",
        &send_body,
        send_timeout,
    )
    .await
    {
        Ok(res) => Reply::Started(json!({
            "status": "started",
            "turnId": res.get("turnId").cloned().unwrap_or(Value::Null),
            "deliveredAs": res.get("deliveredAs").cloned().unwrap_or(Value::Null),
            "observed": observed,
            "tidied": false,
        })),
        Err(RpcFailure::NotSent(msg)) => {
            let _ = best_effort_delete_session(&endpoint.socket_path, session_id).await;
            Reply::Rejected {
                reason: "nativeUnavailable".into(),
                detail: Some(clip_chars(&msg, 160)),
            }
        }
        Err(RpcFailure::Rejected { code, message }) => {
            let _ = best_effort_delete_session(&endpoint.socket_path, session_id).await;
            Reply::Rejected {
                reason: "nativeUnavailable".into(),
                detail: Some(clip_chars(
                    &if code.is_empty() {
                        message
                    } else {
                        format!("{code}: {message}")
                    },
                    160,
                )),
            }
        }
        Err(RpcFailure::Unclear(msg)) => Reply::Unknown(clip_chars(&msg, 160)),
    }
}

/// Production entry point for creating a Cursor 3.33+ Molten Desktop session.
#[cfg(target_os = "macos")]
pub(super) async fn create(request: Value, deadline: Instant) -> super::create::Reply {
    let molten_dir = crate::paths::cursor_molten_dir();
    let endpoint = discover_endpoint_in(
        crate::paths::cursor_agent_host_dirs(),
        molten_dir.as_deref(),
    );
    create_at(endpoint, molten_dir.as_deref(), request, deadline).await
}

/// Send a follow-up message to an existing Cursor 3.33+ Molten session over `daemon.sock`.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) async fn send_message_at(
    endpoint: Option<MoltenEndpoint>,
    session_id: &str,
    id: &str,
    text: &str,
) -> super::MessageResult {
    let Some(endpoint) = endpoint else {
        return super::MessageResult::Rejected("nativeUnavailable".into());
    };
    match call_json(
        &endpoint.socket_path,
        "HasSession",
        &json!({ "sessionId": session_id }),
        DEFAULT_RPC_TIMEOUT,
    )
    .await
    {
        Ok(res) if res.get("exists").and_then(Value::as_bool) == Some(true) => {}
        Ok(_) => return super::MessageResult::Rejected("sessionNotFound".into()),
        Err(_) => return super::MessageResult::Rejected("nativeUnavailable".into()),
    }

    let send_body = json!({
        "sessionId": session_id,
        "clientInstanceId": endpoint.client_instance_id,
        "text": text,
        "messageId": id,
        "turnOptions": {
            "hostFiresTurnHooks": true,
        },
    });
    match call_json(
        &endpoint.socket_path,
        "SendMessage",
        &send_body,
        Duration::from_secs(15),
    )
    .await
    {
        Ok(res) => res
            .get("turnId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|tid| super::MessageResult::Started(tid.to_string()))
            .unwrap_or(super::MessageResult::Unknown),
        Err(RpcFailure::NotSent(_)) => super::MessageResult::Rejected("nativeUnavailable".into()),
        Err(RpcFailure::Rejected { code, .. }) => {
            super::MessageResult::Rejected(if code.is_empty() {
                "nativeUnavailable".into()
            } else {
                code
            })
        }
        Err(RpcFailure::Unclear(_)) => super::MessageResult::Unknown,
    }
}

/// Production entry point for sending a follow-up message to an idle Molten session.
#[cfg(target_os = "macos")]
pub(super) async fn send_message(session_id: &str, id: &str, text: &str) -> super::MessageResult {
    send_message_at(discover_endpoint(), session_id, id, text).await
}

// ---- Model Catalog Conversion (`ListModels` -> `MaxCatalog` & `AgentCatalog`) ----

fn synthesize_variant_slug(
    model_id: &str,
    params: &[(String, String)],
    is_default_ctx: bool,
) -> Option<String> {
    if params.is_empty() {
        return None;
    }
    let lookup = |key: &str| {
        params
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let mut parts = vec![model_id.to_string()];
    if let Some(ctx) = lookup("context") {
        if !is_default_ctx && !ctx.is_empty() {
            parts.push(ctx.to_string());
        }
    }
    if lookup("thinking") == Some("true") {
        parts.push("thinking".to_string());
    }
    if let Some(effort) = lookup("reasoning_effort").or_else(|| lookup("effort")) {
        if !effort.is_empty() {
            parts.push(effort.to_string());
        }
    }
    if lookup("fast") == Some("true") {
        parts.push("fast".to_string());
    }
    (parts.len() > 1).then(|| parts.join("-"))
}

/// Parse a `ListAgentHostModelsResponse` JSON value into [`MaxCatalog`].
pub fn parse_list_models_to_max_catalog(
    response: &Value,
    composer: Option<MaxSelection>,
    token_based: Option<bool>,
) -> Option<MaxCatalog> {
    let items = response.get("models")?.as_array()?;
    let mut models = Vec::new();
    for item in items.iter().take(400) {
        let Some(name) = item
            .get("modelId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let display = item
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let max_mode_only = item
            .get("maxModeOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let default_context = item
            .get("parameters")
            .and_then(Value::as_array)
            .and_then(|plist| {
                plist
                    .iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == Some("context"))
            })
            .and_then(|p| p.get("options").and_then(Value::as_array))
            .and_then(|opts| opts.first())
            .and_then(|opt| opt.get("value").and_then(Value::as_str));

        let mut variants = Vec::new();
        if let Some(vlist) = item.get("variants").and_then(Value::as_array) {
            for v in vlist.iter().take(256) {
                let mut params = Vec::new();
                if let Some(plist) = v.get("parameters").and_then(Value::as_array) {
                    for p in plist.iter().take(16) {
                        if let (Some(id), Some(val)) = (
                            p.get("id").and_then(Value::as_str),
                            p.get("value").and_then(Value::as_str),
                        ) {
                            params.push((id.to_string(), val.to_string()));
                        }
                    }
                }
                let is_default_ctx = match (
                    default_context,
                    params
                        .iter()
                        .find(|(k, _)| k == "context")
                        .map(|(_, v)| v.as_str()),
                ) {
                    (Some(def), Some(cur)) => def == cur,
                    _ => true,
                };
                let slug = synthesize_variant_slug(name, &params, is_default_ctx);
                let repr = (!params.is_empty()).then(|| {
                    let body = params
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!("{name}[{body}]")
                });
                variants.push(MaxVariant {
                    params,
                    max: v.get("isMaxMode").and_then(Value::as_bool).unwrap_or(false),
                    default_max: v
                        .get("isDefaultMax")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    default_non_max: v
                        .get("isDefaultNonMax")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    slug,
                    repr,
                });
            }
        }

        let mut aliases = Vec::new();
        if name == "default" {
            aliases.push("auto".to_string());
        }

        models.push(MaxModel {
            name: name.to_string(),
            display,
            supports_non_max: Some(!max_mode_only),
            aliases,
            variants,
        });
    }
    if models.is_empty() {
        return None;
    }
    Some(MaxCatalog {
        token_based,
        models,
        composer,
    })
}

/// Parse a `ListAgentHostModelsResponse` JSON value into [`AgentCatalog`] for UI/iOS/IM pickers.
pub fn parse_list_models_to_agent_catalog(
    response: &Value,
    composer: Option<&MaxSelection>,
) -> Option<AgentCatalog> {
    let items = response.get("models")?.as_array()?;
    let listed_default_id = response
        .get("defaultModelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut models = Vec::new();
    let mut listed_default_label: Option<String> = None;
    for item in items.iter().take(400) {
        let Some(raw_id) = item
            .get("modelId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let label = item
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(raw_id)
            .to_string();
        if listed_default_id == Some(raw_id) {
            listed_default_label = Some(label.clone());
        }
        let id = if raw_id == "default" {
            "auto".to_string()
        } else {
            raw_id.to_string()
        };
        models.push(ModelEntry::plain(&id, &label));
    }
    if models.is_empty() {
        return None;
    }

    let default_label = composer
        .and_then(|sel| {
            let lookup_id = if sel.model == "default" {
                "auto"
            } else {
                sel.model.as_str()
            };
            models
                .iter()
                .find(|m| m.id == lookup_id)
                .map(|m| m.label.clone())
                .or_else(|| Some(sel.model.clone()))
        })
        .or_else(|| listed_default_label.clone());

    Some(AgentCatalog {
        models,
        default: DefaultInfo {
            label: default_label,
            ..DefaultInfo::default()
        },
        listed_default: listed_default_label,
        speed: None,
    })
}

fn fetch_list_models_blocking(socket_path: &Path, timeout_dur: Duration) -> Result<Value, String> {
    let sock = socket_path.to_path_buf();
    let run = move || -> Result<Value, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        rt.block_on(async move {
            call_json(
                &sock,
                "ListModels",
                &json!({ "refresh": false }),
                timeout_dur,
            )
            .await
            .map_err(|e| e.summary())
        })
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::spawn(run)
            .join()
            .map_err(|_| "Molten ListModels worker panicked".to_string())?
    } else {
        run()
    }
}

/// Query the live Molten `agent-host-daemon` `ListModels` catalog and convert it to [`MaxCatalog`].
pub fn load_molten_max_catalog(fallback_token_based: Option<bool>) -> Option<MaxCatalog> {
    let molten_dir = crate::paths::cursor_molten_dir()?;
    let endpoint = discover_endpoint_in(crate::paths::cursor_agent_host_dirs(), Some(&molten_dir))?;
    let response =
        fetch_list_models_blocking(&endpoint.socket_path, Duration::from_secs(3)).ok()?;
    let composer = read_molten_prefs_selection(Some(&molten_dir));
    parse_list_models_to_max_catalog(&response, composer, fallback_token_based)
}

/// Query the live Molten `agent-host-daemon` `ListModels` catalog and convert it to [`AgentCatalog`].
pub fn load_molten_agent_catalog(timeout_dur: Duration) -> Result<AgentCatalog, String> {
    let molten_dir = crate::paths::cursor_molten_dir()
        .ok_or_else(|| "Cursor Molten directory is not available".to_string())?;
    let endpoint = discover_endpoint_in(crate::paths::cursor_agent_host_dirs(), Some(&molten_dir))
        .ok_or_else(|| "Cursor agent-host-daemon socket is not available".to_string())?;
    let response = fetch_list_models_blocking(&endpoint.socket_path, timeout_dur)?;
    let composer = read_molten_prefs_selection(Some(&molten_dir));
    parse_list_models_to_agent_catalog(&response, composer.as_ref())
        .ok_or_else(|| "Cursor agent-host-daemon returned no usable models".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::cursor_max::catalog::Found;

    fn sample_list_models_json() -> Value {
        json!({
            "defaultModelId": "default",
            "models": [
                {
                    "modelId": "default",
                    "displayName": "Auto",
                    "maxModeOnly": false,
                    "parameters": [],
                    "variants": [{}]
                },
                {
                    "modelId": "grok-4.7",
                    "displayName": "Grok 4.7",
                    "maxModeOnly": false,
                    "parameters": [
                        {
                            "id": "context",
                            "options": [{"value": "256k"}, {"value": "500k"}]
                        },
                        {
                            "id": "reasoning_effort",
                            "options": [{"value": "high"}]
                        },
                        {
                            "id": "fast",
                            "options": [{"value": "false"}, {"value": "true"}]
                        }
                    ],
                    "variants": [
                        {
                            "parameters": [
                                {"id": "context", "value": "256k"},
                                {"id": "reasoning_effort", "value": "high"},
                                {"id": "fast", "value": "false"}
                            ]
                        },
                        {
                            "parameters": [
                                {"id": "context", "value": "256k"},
                                {"id": "reasoning_effort", "value": "high"},
                                {"id": "fast", "value": "true"}
                            ],
                            "isDefaultNonMax": true,
                            "isDefaultMax": true
                        },
                        {
                            "parameters": [
                                {"id": "context", "value": "500k"},
                                {"id": "reasoning_effort", "value": "high"},
                                {"id": "fast", "value": "true"}
                            ],
                            "isMaxMode": true
                        }
                    ]
                },
                {
                    "modelId": "claude-max-only",
                    "displayName": "Claude Max",
                    "maxModeOnly": true,
                    "parameters": [],
                    "variants": []
                }
            ]
        })
    }

    #[test]
    fn list_models_converts_to_max_and_agent_catalogs_with_flat_variant_slugs() {
        let composer = MaxSelection {
            model: "grok-4.7".into(),
            params: Vec::new(),
            max_mode: false,
        };
        let raw = sample_list_models_json();
        let max_cat =
            parse_list_models_to_max_catalog(&raw, Some(composer.clone()), Some(false)).unwrap();
        assert_eq!(max_cat.token_based, Some(false));

        // Base model ID lookup works.
        assert!(matches!(max_cat.find_flat("grok-4.7"), Found::Model(m) if m.name == "grok-4.7"));
        // Flat CLI variant slugs work too.
        assert!(matches!(
            max_cat.find_flat("grok-4.7-high"),
            Found::Variant(m, v) if m.name == "grok-4.7" && !v.max
        ));
        assert!(matches!(
            max_cat.find_flat("grok-4.7-high-fast"),
            Found::Variant(m, v) if m.name == "grok-4.7" && v.default_non_max && !v.max
        ));
        assert!(matches!(
            max_cat.find_flat("grok-4.7-500k-high-fast"),
            Found::Variant(m, v) if m.name == "grok-4.7" && v.max
        ));
        assert_eq!(
            max_cat.model("claude-max-only").unwrap().supports_non_max,
            Some(false)
        );

        let agent_cat = parse_list_models_to_agent_catalog(&raw, Some(&composer)).unwrap();
        assert_eq!(agent_cat.default.label.as_deref(), Some("Grok 4.7"));
        assert_eq!(agent_cat.listed_default.as_deref(), Some("Auto"));
        assert!(agent_cat
            .models
            .iter()
            .any(|m| m.id == "auto" && m.label == "Auto"));
        assert!(agent_cat
            .models
            .iter()
            .any(|m| m.id == "grok-4.7" && m.label == "Grok 4.7"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn create_and_send_message_talk_http2_connect_rpc_over_unix_socket() {
        use bytes::Bytes;
        use http_body_util::{BodyExt, Full};
        use hyper::service::service_fn;
        use hyper_util::rt::{TokioExecutor, TokioIo};
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let daemon_root = dir.path().join("daemon");
        let molten_dir = dir.path().join("molten");
        std::fs::create_dir_all(&daemon_root).unwrap();
        std::fs::create_dir_all(&molten_dir).unwrap();
        std::fs::write(molten_dir.join("client-instance-id"), "client-uuid-1234\n").unwrap();
        std::fs::write(
            daemon_root.join("molten-daemon.pid"),
            std::process::id().to_string(),
        )
        .unwrap();

        let sock_path = daemon_root.join("daemon.sock");
        let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();

        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let sessions: Arc<Mutex<std::collections::HashSet<String>>> =
            Arc::new(Mutex::new(std::collections::HashSet::new()));

        let calls_srv = Arc::clone(&calls);
        let sessions_srv = Arc::clone(&sessions);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let calls_conn = Arc::clone(&calls_srv);
                let sessions_conn = Arc::clone(&sessions_srv);
                tokio::spawn(async move {
                    let svc = service_fn(move |req: http::Request<hyper::body::Incoming>| {
                        let calls = Arc::clone(&calls_conn);
                        let sessions = Arc::clone(&sessions_conn);
                        async move {
                            let path = req.uri().path().to_string();
                            let body_bytes = req.into_body().collect().await.unwrap().to_bytes();
                            let payload: Value =
                                serde_json::from_slice(&body_bytes).unwrap_or(json!({}));
                            calls.lock().unwrap().push((path.clone(), payload.clone()));

                            let (status, resp) = match path.as_str() {
                                "/agent.v1.AgentHostService/HasSession" => {
                                    let sid = payload["sessionId"].as_str().unwrap_or_default();
                                    let exists = sessions.lock().unwrap().contains(sid);
                                    (200, json!({ "exists": exists }))
                                }
                                "/agent.v1.AgentHostService/ResolveModel" => {
                                    let mid = payload["modelId"].as_str().unwrap_or_default();
                                    if mid == "missing-model" {
                                        (
                                            404,
                                            json!({
                                                "code": "not_found",
                                                "message": "model not listed"
                                            }),
                                        )
                                    } else {
                                        (
                                            200,
                                            json!({
                                                "requestedModel": {
                                                    "modelId": mid,
                                                    "maxMode": false,
                                                    "parameters": payload["currentParameters"]
                                                }
                                            }),
                                        )
                                    }
                                }
                                "/agent.v1.AgentHostService/CreateSession" => {
                                    let sid = payload["sessionId"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_string();
                                    sessions.lock().unwrap().insert(sid);
                                    (200, json!({}))
                                }
                                "/agent.v1.AgentHostService/SetSessionTitle" => (200, json!({})),
                                "/agent.v1.AgentHostService/PushAgentHostSessionPermissions" => {
                                    // Mirror `agent-host-daemon` `canApplyPermissionsPush`: elevating
                                    // `approvalMode` to UNRESTRICTED or ALLOWLIST requires an explicit
                                    // non-readonly `userConfiguredPolicy.type`.
                                    let approval = payload
                                        .pointer("/permissions/approvalMode")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default();
                                    let policy_type = payload
                                        .pointer("/permissions/userConfiguredPolicy/type")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default();
                                    let valid_approval = matches!(
                                        approval,
                                        "AGENT_EXEC_APPROVAL_MODE_UNRESTRICTED"
                                            | "AGENT_EXEC_APPROVAL_MODE_ALLOWLIST"
                                            | "AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME"
                                    );
                                    let elevates = matches!(
                                        approval,
                                        "AGENT_EXEC_APPROVAL_MODE_UNRESTRICTED"
                                            | "AGENT_EXEC_APPROVAL_MODE_ALLOWLIST"
                                    );
                                    let valid_policy = matches!(
                                        policy_type,
                                        "TYPE_INSECURE_NONE" | "TYPE_WORKSPACE_READWRITE"
                                    );
                                    let accepted = valid_approval && (!elevates || valid_policy);
                                    (200, json!({ "accepted": accepted }))
                                }
                                "/agent.v1.AgentHostService/DeleteSession" => {
                                    let sid = payload["sessionId"].as_str().unwrap_or_default();
                                    sessions.lock().unwrap().remove(sid);
                                    (200, json!({}))
                                }
                                "/agent.v1.AgentHostService/SendMessage" => {
                                    assert_eq!(
                                        payload.pointer("/turnOptions/hostFiresTurnHooks"),
                                        Some(&json!(true)),
                                        "SendMessage must enable hostFiresTurnHooks so Stop hooks run"
                                    );
                                    (
                                        200,
                                        json!({
                                            "turnId": "turn-molten-1",
                                            "deliveredAs": "NOW"
                                        }),
                                    )
                                }
                                _ => (404, json!({ "code": "unimplemented", "message": path })),
                            };

                            Ok::<_, std::convert::Infallible>(
                                http::Response::builder()
                                    .status(status)
                                    .header(http::header::CONTENT_TYPE, "application/json")
                                    .body(Full::new(Bytes::from(resp.to_string())))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });

        let endpoint =
            discover_endpoint_in(vec![daemon_root.clone()], Some(&molten_dir)).expect("endpoint");
        assert_eq!(endpoint.client_instance_id, "client-uuid-1234");

        // 1. Dry-run creates, verifies permissions, and deletes without calling SendMessage.
        let dry_req = json!({
            "id": "11111111-1111-1111-1111-111111111111",
            "cwd": dir.path(),
            "text": "dry run prompt",
            "yolo": true,
            "title": "Dry Run Seed",
            "dryRun": true,
            "maxMode": false,
            "model": {
                "modelName": "grok-4.7",
                "parameters": [{"id": "reasoning_effort", "value": "high"}]
            }
        });
        let dry_reply = create_at(
            Some(endpoint.clone()),
            Some(&molten_dir),
            dry_req,
            Instant::now() + Duration::from_secs(5),
        )
        .await;
        assert!(matches!(dry_reply, super::super::create::Reply::DryRun(_)));
        assert!(
            !sessions
                .lock()
                .unwrap()
                .contains("11111111-1111-1111-1111-111111111111"),
            "dryRun must delete temporary session"
        );

        // 2. Real Create starts Turn 1 with Grok 4.7 and yolo permissions.
        let start_req = json!({
            "id": "22222222-2222-2222-2222-222222222222",
            "cwd": dir.path(),
            "text": "Run E2E verification",
            "yolo": true,
            "title": "E2E Grok 4.7",
            "dryRun": false,
            "maxMode": false,
            "model": {
                "modelName": "grok-4.7",
                "parameters": []
            }
        });
        let started = create_at(
            Some(endpoint.clone()),
            Some(&molten_dir),
            start_req,
            Instant::now() + Duration::from_secs(5),
        )
        .await;
        match started {
            super::super::create::Reply::Started(val) => {
                assert_eq!(val["turnId"], "turn-molten-1");
            }
            other => panic!("expected Reply::Started, got {other:?}"),
        }

        // 3. Follow-up send_message on the existing session succeeds.
        let follow_up = send_message_at(
            Some(endpoint),
            "22222222-2222-2222-2222-222222222222",
            "msg-2",
            "follow up prompt",
        )
        .await;
        assert!(matches!(
            follow_up,
            super::super::MessageResult::Started(ref tid) if tid == "turn-molten-1"
        ));

        server.abort();
    }

    #[test]
    fn build_molten_session_permissions_sets_non_readonly_sandbox_policy_for_yolo_and_default() {
        let dir = tempfile::tempdir().unwrap();
        let yolo_perms = build_molten_session_permissions(true, None);
        assert_eq!(
            yolo_perms["approvalMode"],
            "AGENT_EXEC_APPROVAL_MODE_UNRESTRICTED"
        );
        assert_eq!(
            yolo_perms["userConfiguredPolicy"]["type"],
            "TYPE_INSECURE_NONE"
        );

        let fallback_perms = build_molten_session_permissions(false, Some(dir.path()));
        assert_eq!(
            fallback_perms["approvalMode"],
            "AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME"
        );
        assert_eq!(
            fallback_perms["userConfiguredPolicy"]["type"],
            "TYPE_WORKSPACE_READWRITE"
        );

        std::fs::write(
            dir.path().join("run-modes.json"),
            serde_json::to_vec(&json!({
                "mode": "yolo_with_sandbox",
                "commandAllowlist": ["git status"],
                "commandDenylist": ["rm -rf /"],
                "readBoundary": "workspace",
                "readAllowlist": ["/tmp/shared"],
                "sandboxNetworkDefault": "user_config_with_defaults"
            }))
            .unwrap(),
        )
        .unwrap();
        let sandbox_perms = build_molten_session_permissions(false, Some(dir.path()));
        assert_eq!(
            sandbox_perms["approvalMode"],
            "AGENT_EXEC_APPROVAL_MODE_ALLOWLIST"
        );
        assert_eq!(
            sandbox_perms["userConfiguredPolicy"]["type"],
            "TYPE_WORKSPACE_READWRITE"
        );
        assert_eq!(
            sandbox_perms["readBoundary"],
            "AGENT_READ_BOUNDARY_WORKSPACE"
        );
        assert_eq!(
            sandbox_perms["userConfiguredPolicy"]["readBoundary"],
            "READ_BOUNDARY_MODE_WORKSPACE"
        );
        assert!(sandbox_perms["allow"]
            .as_array()
            .unwrap()
            .contains(&json!("Shell(git status)")));
        assert!(sandbox_perms["deny"]
            .as_array()
            .unwrap()
            .contains(&json!("Shell(rm -rf /)")));
    }

    #[test]
    fn session_sqlite_readers_extract_last_assistant_and_post_end_user_prompts() {
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let sid = "molten-sqlite-session-1";
        let session_dir = dir.path().join("sessions").join(sid);
        std::fs::create_dir_all(&session_dir).unwrap();
        let db_path = session_dir.join("session.sqlite");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
            [],
        )
        .unwrap();

        let insert_prompt = |seq: u32, payload: Value| {
            let bytes = serde_json::to_vec(&payload).unwrap();
            let digest = Sha256::digest(&bytes);
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("agentKv:blob:{hex}"), bytes],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("agentHost:prompt:{seq:012}"), digest.as_slice()],
            )
            .unwrap();
        };

        insert_prompt(
            0,
            json!({
                "role": "user",
                "content": [{"type": "text", "text": "<user_query>Initial task</user_query>"}]
            }),
        );
        insert_prompt(
            1,
            json!({
                "role": "assistant",
                "content": [
                    {"type": "reasoning", "text": "Thinking about task..."},
                    {"type": "tool-call", "toolName": "Shell", "args": {"command": "pwd"}}
                ]
            }),
        );
        insert_prompt(
            2,
            json!({
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "All done!\n\n[user_confirmed_end_turn]"}
                ]
            }),
        );

        assert_eq!(
            read_session_last_assistant_text_in(vec![dir.path().to_path_buf()], sid).as_deref(),
            Some("All done!\n\n[user_confirmed_end_turn]")
        );
        let end_key =
            read_session_latest_prompt_key_in(vec![dir.path().to_path_buf()], sid).unwrap();
        assert_eq!(end_key, "agentHost:prompt:000000000002");
        assert_eq!(
            read_session_user_prompts_after_in(vec![dir.path().to_path_buf()], sid, Some(&end_key))
                .unwrap(),
            Vec::<String>::new()
        );

        insert_prompt(
            3,
            json!({
                "role": "user",
                "content": [{"type": "text", "text": "<user_query>Follow-up human task</user_query>"}]
            }),
        );
        assert_eq!(
            read_session_user_prompts_after_in(vec![dir.path().to_path_buf()], sid, Some(&end_key))
                .unwrap(),
            vec!["<user_query>Follow-up human task</user_query>".to_string()]
        );
    }
}
