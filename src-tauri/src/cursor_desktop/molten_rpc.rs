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

#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) mod queue;
mod stop_turn;
pub(crate) use stop_turn::StopReply;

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

    let pid = pid_from_file.or(pid_from_json)?;
    if !pid_alive(pid) {
        return None;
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
    discover_endpoint_for_session_in(daemon_roots, molten_dir, None)
}

/// Discover an active `agent-host-daemon` socket, preferring the candidate root that owns
/// `sessions/<session_id>/meta.json` when `session_id` is supplied and multiple live roots exist.
pub fn discover_endpoint_for_session_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    molten_dir: Option<&Path>,
    session_id: Option<&str>,
) -> Option<MoltenEndpoint> {
    let client_instance_id = read_client_instance_id_in(molten_dir?)?;
    let valid_sid = session_id.and_then(valid_session_id);
    let mut first_live: Option<MoltenEndpoint> = None;
    for root in daemon_roots {
        let Some(socket_path) = daemon_root_has_live_socket(&root) else {
            continue;
        };
        let candidate = MoltenEndpoint {
            daemon_root: root.clone(),
            socket_path,
            client_instance_id: client_instance_id.clone(),
        };
        if let Some(sid) = valid_sid {
            if root.join("sessions").join(sid).join("meta.json").is_file() {
                return Some(candidate);
            }
        }
        if first_live.is_none() {
            first_live = Some(candidate);
        }
    }
    first_live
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

pub(crate) fn open_session_sqlite_ro(path: &Path) -> Option<rusqlite::Connection> {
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
        if matches!(
            item.get("type").and_then(Value::as_str),
            Some("text" | "input_text")
        ) {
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

/// Persisted `agent.v1.AgentHostRequestedModel` decoded from `<daemon-root>/data.sqlite`
/// (`cursorDiskKV["agentHostDaemon:requestedModel:<sid>"]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersistedRequestedModel {
    pub model_id: String,
    pub max_mode: bool,
    pub parameters: Vec<(String, String)>,
}

fn read_proto_varint(buf: &[u8], idx: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *idx < buf.len() {
        let byte = buf[*idx];
        *idx += 1;
        result |= u64::from(byte & 0x7f).checked_shl(shift)?;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn skip_proto_field(buf: &[u8], idx: &mut usize, wire_type: u64) -> Option<()> {
    match wire_type {
        0 => {
            read_proto_varint(buf, idx)?;
            Some(())
        }
        1 => {
            *idx = idx.checked_add(8)?;
            (*idx <= buf.len()).then_some(())
        }
        2 => {
            let len = usize::try_from(read_proto_varint(buf, idx)?).ok()?;
            *idx = idx.checked_add(len)?;
            (*idx <= buf.len()).then_some(())
        }
        5 => {
            *idx = idx.checked_add(4)?;
            (*idx <= buf.len()).then_some(())
        }
        _ => None,
    }
}

fn decode_model_param_proto(buf: &[u8]) -> Option<(String, String)> {
    let mut idx = 0usize;
    let mut id = String::new();
    let mut val = String::new();
    while idx < buf.len() {
        let tag = read_proto_varint(buf, &mut idx)?;
        let field_no = tag >> 3;
        let wire_type = tag & 0x7;
        match (field_no, wire_type) {
            (1, 2) => {
                let len = usize::try_from(read_proto_varint(buf, &mut idx)?).ok()?;
                let end = idx.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                id = std::str::from_utf8(&buf[idx..end]).ok()?.trim().to_string();
                idx = end;
            }
            (2, 2) => {
                let len = usize::try_from(read_proto_varint(buf, &mut idx)?).ok()?;
                let end = idx.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                val = std::str::from_utf8(&buf[idx..end]).ok()?.trim().to_string();
                idx = end;
            }
            _ => skip_proto_field(buf, &mut idx, wire_type)?,
        }
    }
    (!id.is_empty()).then_some((id, val))
}

/// Decode `agent.v1.AgentHostRequestedModel` (`1 model_id 9 | 2 max_mode 8 | 3 parameters #0*`).
pub fn decode_requested_model_proto(buf: &[u8]) -> Option<PersistedRequestedModel> {
    if buf.is_empty() || buf.len() > 64 * 1024 {
        return None;
    }
    let mut idx = 0usize;
    let mut model_id = String::new();
    let mut max_mode = false;
    let mut parameters = Vec::new();
    while idx < buf.len() {
        let tag = read_proto_varint(buf, &mut idx)?;
        let field_no = tag >> 3;
        let wire_type = tag & 0x7;
        match (field_no, wire_type) {
            (1, 2) => {
                let len = usize::try_from(read_proto_varint(buf, &mut idx)?).ok()?;
                let end = idx.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                model_id = std::str::from_utf8(&buf[idx..end]).ok()?.trim().to_string();
                idx = end;
            }
            (2, 0) => {
                max_mode = read_proto_varint(buf, &mut idx)? != 0;
            }
            (3, 2) => {
                let len = usize::try_from(read_proto_varint(buf, &mut idx)?).ok()?;
                let end = idx.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                if parameters.len() < 32 {
                    if let Some(pair) = decode_model_param_proto(&buf[idx..end]) {
                        parameters.push(pair);
                    }
                }
                idx = end;
            }
            _ => skip_proto_field(buf, &mut idx, wire_type)?,
        }
    }
    (!model_id.is_empty()).then_some(PersistedRequestedModel {
        model_id,
        max_mode,
        parameters,
    })
}

/// Read the persisted `AgentHostRequestedModel` for `session_id` from `<daemon-root>/data.sqlite`.
pub fn read_session_requested_model_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
) -> Option<PersistedRequestedModel> {
    let trimmed = valid_session_id(session_id)?;
    let key = format!("agentHostDaemon:requestedModel:{trimmed}");
    for root in daemon_roots {
        let db_path = root.join("data.sqlite");
        if !db_path.is_file() {
            continue;
        }
        let Some(conn) = open_session_sqlite_ro(&db_path) else {
            continue;
        };
        let raw = conn
            .query_row(
                "SELECT CAST(value AS BLOB) FROM cursorDiskKV WHERE key = ?1 AND length(value) <= 65536",
                [&key],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .ok();
        if let Some(bytes) = raw {
            if let Some(decoded) = decode_requested_model_proto(&bytes) {
                return Some(decoded);
            }
        }
    }
    None
}

/// Production wrapper around [`read_session_requested_model_in`].
pub fn read_session_requested_model(session_id: &str) -> Option<PersistedRequestedModel> {
    read_session_requested_model_in(crate::paths::cursor_agent_host_dirs(), session_id)
}

/// Molten checkpoints the turn before Stop. Its prompt list can end at the last tool result,
/// and the JSONL transcript can still be missing or belong to the preceding turn.
fn stop_reply_in(
    daemon_roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
    generation: Option<&str>,
) -> Option<StopReply> {
    let db_path = find_session_sqlite_in(daemon_roots, session_id)?;
    let conn = open_session_sqlite_ro(&db_path)?;
    if let Some(reply) = stop_turn::read(&conn, generation) {
        return Some(reply);
    }
    // Older stores only expose the prompt list.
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
        match doc.get("role").and_then(Value::as_str) {
            Some("user") => break,
            Some("assistant") => {}
            _ => continue,
        }
        if let Some(text) = extract_prompt_blob_text(&doc) {
            return Some(StopReply::Text(text));
        }
    }
    None
}

pub(crate) fn stop_reply(session_id: &str, generation: Option<&str>) -> Option<StopReply> {
    stop_reply_in(
        crate::paths::cursor_agent_host_dirs(),
        session_id,
        generation,
    )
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

/// Read the first non-injected user message from Cursor 3.33+
/// `sessions/<session_id>/session.sqlite` as a title fallback when `meta.json` has no title and
/// the async `agent-transcripts/<sid>.jsonl` file has not been written yet.
pub fn read_session_first_user_text_in(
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
             ORDER BY p.key ASC
             LIMIT 32",
        )
        .ok()?;
    let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0)).ok()?;
    for raw in rows.flatten() {
        let Ok(doc) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        if doc.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(text) = extract_prompt_blob_text(&doc) else {
            continue;
        };
        let (cleaned, _) = crate::agents::transcript_full::clean_user(&text);
        let trimmed = cleaned.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('<')
            || trimmed.starts_with("# AGENTS.md instructions")
        {
            continue;
        }
        return Some(trimmed.to_string());
    }
    None
}

/// Production wrapper around [`read_session_first_user_text_in`].
pub fn read_session_first_user_text(session_id: &str) -> Option<String> {
    read_session_first_user_text_in(crate::paths::cursor_agent_host_dirs(), session_id)
}

#[cfg(unix)]
type Sender = hyper::client::conn::http2::SendRequest<http_body_util::Full<bytes::Bytes>>;

#[cfg(unix)]
async fn connect(socket_path: &Path, rpc_timeout: Duration) -> Result<Sender, RpcFailure> {
    use hyper_util::rt::{TokioExecutor, TokioIo};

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

    tokio::time::timeout(rpc_timeout, connect_and_handshake)
        .await
        .map_err(|_| RpcFailure::NotSent("timed out connecting to agent-host-daemon".into()))?
}

#[cfg(unix)]
async fn call_json(
    socket_path: &Path,
    method: &str,
    body: &Value,
    rpc_timeout: Duration,
) -> Result<Value, RpcFailure> {
    let deadline = Instant::now() + rpc_timeout;
    let mut sender = connect(socket_path, rpc_timeout).await?;
    call_json_on(&mut sender, method, body, deadline).await
}

#[cfg(unix)]
async fn call_json_on(
    sender: &mut Sender,
    method: &str,
    body: &Value,
    deadline: Instant,
) -> Result<Value, RpcFailure> {
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full, Limited};

    let payload = serde_json::to_vec(body)
        .map_err(|e| RpcFailure::NotSent(format!("failed to encode request JSON: {e}")))?;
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

/// How long the Agent host gets to take a session's new title.
const SESSION_TITLE_TIMEOUT: Duration = Duration::from_millis(1500);

/// How a request to name a session in its Agent host ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionTitleWrite {
    /// The host took the title: its sidebar shows the name at once and it keeps the name with the
    /// session.
    Written,
    /// No running host holds this session: the app is closed, or the chat is one the host never
    /// owned (a chat from before Molten, or a `cursor-agent` CLI chat).
    NotHosted,
}

/// Name a session in the running Agent host that owns it (`SetSessionTitle`, the call a task
/// created from AskHuman uses to seed its title).
pub(crate) async fn set_session_title(
    session_id: &str,
    title: &str,
) -> Result<SessionTitleWrite, String> {
    let Some(molten_dir) = crate::paths::cursor_molten_dir() else {
        return Ok(SessionTitleWrite::NotHosted);
    };
    set_session_title_in(
        crate::paths::cursor_agent_host_dirs(),
        &molten_dir,
        session_id,
        title,
        SESSION_TITLE_TIMEOUT,
    )
    .await
}

async fn set_session_title_in(
    daemon_roots: Vec<PathBuf>,
    molten_dir: &Path,
    session_id: &str,
    title: &str,
    timeout: Duration,
) -> Result<SessionTitleWrite, String> {
    let Some(sid) = valid_session_id(session_id) else {
        return Ok(SessionTitleWrite::NotHosted);
    };
    // The host that owns a session is the one whose folder holds the session's files; another
    // live host would answer "no such session", and a title must not go to a guess.
    let Some(endpoint) =
        discover_endpoint_for_session_in(daemon_roots, Some(molten_dir), Some(sid)).filter(
            |endpoint| {
                endpoint
                    .daemon_root
                    .join("sessions")
                    .join(sid)
                    .join("meta.json")
                    .is_file()
            },
        )
    else {
        return Ok(SessionTitleWrite::NotHosted);
    };
    write_host_title(&endpoint.socket_path, sid, title, timeout).await
}

/// Cursor and Grok select their hosts differently but speak the same Connect RPC.
pub(crate) async fn write_host_title(
    socket: &Path,
    sid: &str,
    title: &str,
    timeout: Duration,
) -> Result<SessionTitleWrite, String> {
    call_json(
        socket,
        "SetSessionTitle",
        &json!({ "sessionId": sid, "title": title }),
        timeout,
    )
    .await
    .map(|_| SessionTitleWrite::Written)
    .map_err(|failure| failure.summary())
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

    let read_small_json = |name: &str| -> Option<Value> {
        let dir = molten_dir?;
        let path = dir.join(name);
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
            return None;
        }
        serde_json::from_slice::<Value>(&std::fs::read(&path).ok()?).ok()
    };

    let run_modes = read_small_json("run-modes.json");
    let admin_cfg = read_small_json("team-admin-settings.json");

    let Some(cfg) = run_modes else {
        return json!({
            "allow": [],
            "deny": [],
            "approvalMode": "AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME",
            "readBoundary": "AGENT_READ_BOUNDARY_SYSTEM",
            "userConfiguredPolicy": {
                "type": "TYPE_WORKSPACE_READWRITE",
                "readBoundary": "READ_BOUNDARY_MODE_SYSTEM",
                "networkAccess": false,
                "networkPolicy": {
                    "defaultAction": "DEFAULT_ACTION_DENY",
                },
            },
            "replaceLists": true,
        });
    };

    let admin_obj = admin_cfg.as_ref().and_then(|v| {
        v.get("admin")
            .filter(|a| a.is_object())
            .or_else(|| v.is_object().then_some(v))
    });
    let admin_allows_run_everything = admin_obj
        .and_then(|a| a.get("enableRunEverything"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let admin_allows_allowlist = admin_obj
        .and_then(|a| a.get("enableAllowlistMode"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let admin_allows_smart_auto = admin_obj
        .and_then(|a| a.get("enableSmartAuto"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let admin_forces_sandbox = admin_obj
        .and_then(|a| a.get("sandboxing"))
        .and_then(Value::as_str)
        .is_some_and(|s| s == "required" || s == "enforced");

    let raw_mode = cfg
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("ask_every_time");
    // Align with Molten `engine.cjs` `resolveMode`:
    // - `smart_auto` upgrades to `smart_auto_with_sandbox` (`TYPE_WORKSPACE_READWRITE`) on macOS;
    // - unrecognized/future modes and admin-disallowed modes fail closed to `ask_every_time`
    //   inside a `TYPE_WORKSPACE_READWRITE` sandbox.
    let effective_mode = match raw_mode {
        "full_yolo" if admin_allows_run_everything && !admin_forces_sandbox => "full_yolo",
        "full_yolo" if admin_allows_allowlist => "yolo_with_sandbox",
        "yolo" if admin_allows_allowlist => {
            if admin_forces_sandbox {
                "yolo_with_sandbox"
            } else {
                "yolo"
            }
        }
        "yolo_with_sandbox" if admin_allows_allowlist => "yolo_with_sandbox",
        "smart_auto" | "smart_auto_with_sandbox"
            if admin_allows_smart_auto && admin_allows_allowlist =>
        {
            "smart_auto_with_sandbox"
        }
        "smart_auto" | "smart_auto_with_sandbox" if admin_allows_allowlist => "yolo_with_sandbox",
        _ => "ask_every_time",
    };

    let approval_mode = match effective_mode {
        "full_yolo" => "AGENT_EXEC_APPROVAL_MODE_UNRESTRICTED",
        "ask_every_time" => "AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME",
        _ => "AGENT_EXEC_APPROVAL_MODE_ALLOWLIST",
    };
    let policy_type = match effective_mode {
        "full_yolo" | "yolo" => "TYPE_INSECURE_NONE",
        _ => "TYPE_WORKSPACE_READWRITE",
    };

    let admin_forces_workspace_read = admin_obj
        .and_then(|a| a.get("readBoundary"))
        .and_then(Value::as_str)
        == Some("workspace");
    let (read_boundary, nested_read_boundary) = if admin_forces_workspace_read
        || cfg.get("readBoundary").and_then(Value::as_str) == Some("workspace")
    {
        (
            "AGENT_READ_BOUNDARY_WORKSPACE",
            "READ_BOUNDARY_MODE_WORKSPACE",
        )
    } else {
        ("AGENT_READ_BOUNDARY_SYSTEM", "READ_BOUNDARY_MODE_SYSTEM")
    };

    let network_default = cfg
        .get("sandboxNetworkDefault")
        .and_then(Value::as_str)
        .unwrap_or("user_config_with_defaults");
    // Match `engine.cjs`: only explicit `"allow_all"` enables unrestricted sandbox `networkAccess`;
    // `"user_config_with_defaults"` and `"user_config_only"` keep `networkAccess: false` with a
    // default-deny `networkPolicy` (letting the daemon apply Statsig defaults unless skipped).
    let network_access = network_default == "allow_all";
    let skip_statsig_defaults = network_default == "user_config_only";
    let network_default_action = if network_access {
        "DEFAULT_ACTION_ALLOW"
    } else {
        "DEFAULT_ACTION_DENY"
    };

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
    if effective_mode != "ask_every_time" {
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
        "networkPolicy": {
            "defaultAction": network_default_action,
        },
        "skipStatsigDefaults": skip_statsig_defaults,
    });
    if read_boundary == "AGENT_READ_BOUNDARY_WORKSPACE" && !read_allowlist.is_empty() {
        user_policy["additionalReadPaths"] = json!(read_allowlist);
    }

    let smart_allowlist = cfg
        .get("smartAllowlist")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && effective_mode == "smart_auto_with_sandbox";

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

#[cfg(target_os = "macos")]
fn single_turn_enabled() -> bool {
    super::configured(&crate::config::AppConfig::load_without_secrets().cursor_desktop)
}

/// Molten replaces these options on each send. On 3.34.8 singleTurn filters shell
/// completions before they can start a turn and also disables automatic goal continuation.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn turn_options(single_turn: bool) -> Value {
    let mut options = json!({
        "hostFiresTurnHooks": true,
        "enableAgentRetries": true,
    });
    if single_turn {
        options["singleTurn"] = json!(true);
    }
    options
}

/// Create a new task in Cursor 3.33+ Molten via `agent-host-daemon` (`daemon.sock`) using the
/// normalized request payload produced by [`super::create`].
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) async fn create_at(
    endpoint: Option<MoltenEndpoint>,
    molten_dir: Option<&Path>,
    request: Value,
    deadline: Instant,
    single_turn: bool,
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
    //    Explicit `model` or `maxMode` requests are strict (rejection on failure). When neither
    //    is supplied, fall back best-effort to `molten/prefs.json` so a freshly created session
    //    inherits the user's configured default model instead of the daemon's bare fallback.
    let explicit_model = request.get("model").filter(|v| v.is_object());
    let desired_model: Option<(String, Vec<Value>, bool, bool)> = if let Some(m) = explicit_model {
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
        Some((
            normalized.to_string(),
            params,
            max_mode.unwrap_or(false),
            true,
        ))
    } else if let Some(sel) = read_molten_prefs_selection(molten_dir) {
        let params = sel
            .params
            .into_iter()
            .map(|(id, value)| json!({ "id": id, "value": value }))
            .collect();
        Some((
            sel.model,
            params,
            max_mode.unwrap_or(sel.max_mode),
            max_mode.is_some(),
        ))
    } else {
        max_mode.map(|mm| ("default".to_string(), Vec::new(), mm, true))
    };

    let mut resolved_requested_model: Option<Value> = None;
    let mut resolved_model_id: Option<String> = None;
    if let Some((wanted_id, wanted_params, wanted_max_mode, strict)) = desired_model {
        let resolve_body = json!({
            "modelId": wanted_id,
            "currentParameters": wanted_params,
            "maxMode": wanted_max_mode,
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
                if let Some(rm) = res.get("requestedModel").filter(|v| v.is_object()).cloned() {
                    let actual_max = rm.get("maxMode").and_then(Value::as_bool).unwrap_or(false);
                    if max_mode == Some(false) && actual_max {
                        return Reply::Rejected {
                            reason: "maxModeMismatch".into(),
                            detail: Some(format!(
                                "model {wanted_id} resolved with Max mode enabled"
                            )),
                        };
                    }
                    resolved_model_id = rm
                        .get("modelId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or(Some(wanted_id));
                    resolved_requested_model = Some(rm);
                } else if strict {
                    return Reply::Rejected {
                        reason: "modelUnavailable".into(),
                        detail: Some("ResolveModel returned no requestedModel".into()),
                    };
                }
            }
            Err(err) => {
                if strict {
                    return Reply::Rejected {
                        reason: "modelUnavailable".into(),
                        detail: Some(err.summary()),
                    };
                }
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
    //    `sessionStart`, `beforeSubmitPrompt`, `afterAgentResponse`, and `stop` hooks, and
    //    `enableAgentRetries = true` keeps Cursor's built-in stream-reset retry loop active.
    let mut send_body = json!({
        "sessionId": session_id,
        "clientInstanceId": endpoint.client_instance_id,
        "text": text,
        "messageId": session_id,
        "turnOptions": turn_options(single_turn),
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
    let response = call_json(
        &endpoint.socket_path,
        "SendMessage",
        &send_body,
        send_timeout,
    )
    .await;
    if let Ok(reply) = &response {
        queue::note_filtered(session_id, single_turn, reply);
    }
    match response {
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
    create_at(
        endpoint,
        molten_dir.as_deref(),
        request,
        deadline,
        single_turn_enabled(),
    )
    .await
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn session_was_created_yolo_in(receipts_dir: &Path, session_id: &str) -> bool {
    let Some(sid) = valid_session_id(session_id) else {
        return false;
    };
    let receipt_path = receipts_dir.join(format!("{sid}.json"));
    let Ok(bytes) = std::fs::read(&receipt_path) else {
        return false;
    };
    let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    doc.pointer("/answer/observed/yolo")
        .and_then(Value::as_bool)
        .or_else(|| {
            doc.pointer("/input/permission")
                .or_else(|| doc.pointer("/operation/permission"))
                .and_then(Value::as_str)
                .map(|p| p == "yolo")
        })
        .unwrap_or(false)
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn session_was_created_yolo(session_id: &str) -> bool {
    session_was_created_yolo_in(&super::create::receipts_dir(), session_id)
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn session_summary_is_busy(session: &Value) -> bool {
    if session.get("status").and_then(Value::as_str) != Some("AGENT_HOST_SESSION_STATUS_IDLE") {
        return true;
    }
    if session
        .get("runningTurnId")
        .and_then(Value::as_str)
        .is_some_and(|tid| !tid.trim().is_empty())
    {
        return true;
    }
    session
        .get("queuedTurnIds")
        .and_then(Value::as_array)
        .is_some_and(|q| !q.is_empty())
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn idle_session<'a>(response: &'a Value, session_id: &str) -> Result<&'a Value, &'static str> {
    let session = response["sessions"]
        .as_array()
        .and_then(|list| list.iter().find(|item| item["sessionId"] == session_id))
        .ok_or("nativeUnavailable")?;
    if session_summary_is_busy(session) {
        return Err("stateChanged");
    }
    Ok(session)
}

/// Verify that `session_id` is idle on `agent-host-daemon` and resolve the model to preserve on a
/// follow-up `SendMessage`.
///
/// Returns `Err("stateChanged")` when `ListSessions` shows a running or queued turn (including
/// silent background-completion turns that do not fire `beforeSubmitPrompt`), preventing
/// `SendMessage` from queuing behind active work. Resolves the session's existing `requestedModel`
/// from `ListSessions`, then `<daemon_root>/data.sqlite`, then `molten/prefs.json`.
#[cfg(any(target_os = "macos", all(test, unix)))]
async fn inspect_session_for_follow_up(
    endpoint: &MoltenEndpoint,
    molten_dir: Option<&Path>,
    session_id: &str,
) -> Result<(Option<String>, Option<Value>), &'static str> {
    let socket_path = &endpoint.socket_path;
    let lookup_timeout = Duration::from_secs(3);
    let res = call_json(
        socket_path,
        "ListSessions",
        &json!({
            "sessionId": session_id,
            "allWorkspaces": true,
            "includeArchived": true,
            "limit": 1,
        }),
        lookup_timeout,
    )
    .await
    .map_err(|_| "nativeUnavailable")?;
    let session = idle_session(&res, session_id)?;
    let requested = session
        .get("requestedModel")
        .filter(|v| v.is_object())
        .cloned();
    let model_id = requested
        .as_ref()
        .and_then(|rm| rm.get("modelId"))
        .and_then(Value::as_str)
        .or_else(|| session.get("modelId").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(rm) = requested {
        return Ok((model_id, Some(rm)));
    }
    if let Some(persisted) =
        read_session_requested_model_in(std::iter::once(endpoint.daemon_root.clone()), session_id)
    {
        let params: Vec<Value> = persisted
            .parameters
            .into_iter()
            .map(|(id, value)| json!({ "id": id, "value": value }))
            .collect();
        let rm = json!({
            "modelId": persisted.model_id,
            "maxMode": persisted.max_mode,
            "parameters": params,
        });
        return Ok((Some(persisted.model_id), Some(rm)));
    }
    if let Some(mid) = model_id {
        if let Ok(resolved) = call_json(
            socket_path,
            "ResolveModel",
            &json!({
                "modelId": mid,
                "currentParameters": [],
            }),
            lookup_timeout,
        )
        .await
        {
            if let Some(rm) = resolved
                .get("requestedModel")
                .filter(|v| v.is_object())
                .cloned()
            {
                let resolved_id = rm
                    .get("modelId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or(Some(mid));
                return Ok((resolved_id, Some(rm)));
            }
        }
        return Ok((Some(mid), None));
    }

    if let Some(sel) = read_molten_prefs_selection(molten_dir) {
        let params: Vec<Value> = sel
            .params
            .into_iter()
            .map(|(id, value)| json!({ "id": id, "value": value }))
            .collect();
        if let Ok(resolved) = call_json(
            socket_path,
            "ResolveModel",
            &json!({
                "modelId": sel.model,
                "currentParameters": params,
                "maxMode": sel.max_mode,
            }),
            lookup_timeout,
        )
        .await
        {
            if let Some(rm) = resolved
                .get("requestedModel")
                .filter(|v| v.is_object())
                .cloned()
            {
                let resolved_id = rm
                    .get("modelId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or(Some(sel.model));
                return Ok((resolved_id, Some(rm)));
            }
        }
    }

    Ok((None, None))
}

/// Send a follow-up message to an existing Cursor 3.33+ Molten session over `daemon.sock`.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) async fn send_message_at(
    endpoint: Option<MoltenEndpoint>,
    molten_dir: Option<&Path>,
    session_id: &str,
    id: &str,
    text: &str,
    single_turn: bool,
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

    let (resolved_model_id, resolved_requested_model) =
        match inspect_session_for_follow_up(&endpoint, molten_dir, session_id).await {
            Ok(pair) => pair,
            Err(reason) => return super::MessageResult::Rejected(reason.into()),
        };

    // Best-effort re-seed of in-memory `SessionPermissionsStore` so sessions not yet reopened in
    // Molten UI after an `agent-host-daemon` restart do not stay trapped in `PRE_PUSH_DENY`.
    let yolo = session_was_created_yolo(session_id);
    let perm_body = json!({
        "sessionId": session_id,
        "clientInstanceId": endpoint.client_instance_id,
        "permissions": build_molten_session_permissions(yolo, molten_dir),
    });
    let _ = call_json(
        &endpoint.socket_path,
        "PushAgentHostSessionPermissions",
        &perm_body,
        Duration::from_secs(3),
    )
    .await;

    let mut send_body = json!({
        "sessionId": session_id,
        "clientInstanceId": endpoint.client_instance_id,
        "text": text,
        "messageId": id,
        "turnOptions": turn_options(single_turn),
    });
    if let Some(mid) = &resolved_model_id {
        send_body["modelId"] = json!(mid);
    }
    if let Some(rm) = &resolved_requested_model {
        send_body["requestedModel"] = rm.clone();
    }
    let response = call_json(
        &endpoint.socket_path,
        "SendMessage",
        &send_body,
        Duration::from_secs(15),
    )
    .await;
    if let Ok(reply) = &response {
        queue::note_filtered(session_id, single_turn, reply);
    }
    match response {
        // Note: `agent-host-daemon` always returns `deliveredAs: "AGENT_HOST_SEND_DELIVERY_QUEUE"`
        // for normal turn submissions (even on an idle session whose turn starts immediately;
        // `NOW` is only a request-side steer/interrupt flag). Busy-session rejection is enforced
        // upfront by `inspect_session_for_follow_up`.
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
    let molten_dir = crate::paths::cursor_molten_dir();
    let endpoint = discover_endpoint_for_session_in(
        crate::paths::cursor_agent_host_dirs(),
        molten_dir.as_deref(),
        Some(session_id),
    );
    send_message_at(
        endpoint,
        molten_dir.as_deref(),
        session_id,
        id,
        text,
        single_turn_enabled(),
    )
    .await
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

/// Format a synthesized variant suffix token for human display in `AgentCatalog`.
fn format_variant_suffix_token(token: &str) -> String {
    let mut chars = token.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => token.to_string(),
    }
}

/// Parse a `ListAgentHostModelsResponse` JSON value into [`AgentCatalog`] for UI/iOS/IM pickers.
///
/// Cursor folds reasoning effort and speed variants into flat model IDs (`ModelChoice::check_for`
/// rejects separate `effort` / `speed` fields for `AgentKind::Cursor`), so every entry keeps
/// `efforts` empty and exposes flat variant slugs alongside the base model ID, matching
/// `cursor-agent --list-models` and [`parse_list_models_to_max_catalog`].
pub fn parse_list_models_to_agent_catalog(
    response: &Value,
    composer: Option<&MaxSelection>,
) -> Option<AgentCatalog> {
    let items = response.get("models")?.as_array()?;
    let normalize_id = |raw: &str| {
        if raw == "default" {
            "auto".to_string()
        } else {
            raw.to_string()
        }
    };
    let listed_default_id = response
        .get("defaultModelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_id);

    let mut raw_models = Vec::new();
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
        let id = normalize_id(raw_id);
        raw_models.push(ModelEntry::plain(&id, &label));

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

        if let Some(vlist) = item.get("variants").and_then(Value::as_array) {
            for v in vlist.iter().take(64) {
                let mut params = Vec::new();
                if let Some(plist) = v.get("parameters").and_then(Value::as_array) {
                    for p in plist.iter().take(16) {
                        if let (Some(pid), Some(pval)) = (
                            p.get("id").and_then(Value::as_str),
                            p.get("value").and_then(Value::as_str),
                        ) {
                            params.push((pid.to_string(), pval.to_string()));
                        }
                    }
                }
                let is_default_ctx = match (
                    default_context,
                    params
                        .iter()
                        .find(|(k, _)| k == "context")
                        .map(|(_, val)| val.as_str()),
                ) {
                    (Some(def), Some(cur)) => def == cur,
                    _ => true,
                };
                if let Some(slug) = synthesize_variant_slug(&id, &params, is_default_ctx) {
                    if slug != id {
                        let suffix = slug
                            .strip_prefix(&format!("{id}-"))
                            .unwrap_or(&slug)
                            .split('-')
                            .filter(|s| !s.is_empty())
                            .map(format_variant_suffix_token)
                            .collect::<Vec<_>>()
                            .join(" ");
                        let variant_label = v
                            .get("displayName")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                if suffix.is_empty() {
                                    label.clone()
                                } else {
                                    format!("{label} {suffix}")
                                }
                            });
                        raw_models.push(ModelEntry::plain(&slug, &variant_label));
                    }
                }
            }
        }
    }
    let models = crate::agents::model_catalog::finish_entries(raw_models);
    if models.is_empty() {
        return None;
    }

    let listed_default = listed_default_id.filter(|id| models.iter().any(|m| &m.id == id));
    let default_label = composer
        .and_then(|sel| {
            let lookup_id = normalize_id(&sel.model);
            models
                .iter()
                .find(|m| m.id == lookup_id)
                .map(|m| m.label.clone())
                .or_else(|| Some(sel.model.clone()))
        })
        .or_else(|| {
            listed_default
                .as_deref()
                .and_then(|id| models.iter().find(|m| m.id == id).map(|m| m.label.clone()))
        });

    Some(AgentCatalog {
        models,
        default: DefaultInfo {
            label: default_label,
            ..DefaultInfo::default()
        },
        listed_default,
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

    #[cfg(unix)]
    #[test]
    fn follow_up_requires_positive_idle_evidence_for_this_session() {
        for response in [
            json!({}),
            json!({"sessions":[]}),
            json!({"sessions":[{"sessionId":"other","status":"AGENT_HOST_SESSION_STATUS_IDLE"}]}),
            json!({"sessions":[{"sessionId":"s"}]}),
            json!({"sessions":[{"sessionId":"s","status":"AGENT_HOST_SESSION_STATUS_UNSPECIFIED"}]}),
            json!({"sessions":[{"sessionId":"s","status":"AGENT_HOST_SESSION_STATUS_IDLE","queuedTurnIds":["q"]}]}),
        ] {
            assert!(idle_session(&response, "s").is_err());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_list_sessions_prevents_follow_up() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = MoltenEndpoint {
            daemon_root: dir.path().to_owned(),
            socket_path: dir.path().join("absent.sock"),
            client_instance_id: "test".into(),
        };
        assert_eq!(
            inspect_session_for_follow_up(&endpoint, None, "s").await,
            Err("nativeUnavailable")
        );
    }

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
        // `listed_default` must store the normalized model ID (`"auto"`), not display text (`"Auto"`),
        // so `model_catalog::source::refresh_default` resolves the listed default entry accurately.
        assert_eq!(agent_cat.listed_default.as_deref(), Some("auto"));
        assert!(agent_cat
            .models
            .iter()
            .any(|m| m.id == "auto" && m.label == "Auto"));
        assert!(agent_cat
            .models
            .iter()
            .all(|m| m.efforts.is_empty() && m.default_effort.is_none()));
        assert!(agent_cat
            .models
            .iter()
            .any(|m| m.id == "grok-4.7" && m.label == "Grok 4.7"));
        assert!(agent_cat
            .models
            .iter()
            .any(|m| m.id == "grok-4.7-high" && m.label == "Grok 4.7 High"));
        assert!(agent_cat
            .models
            .iter()
            .any(|m| m.id == "grok-4.7-high-fast" && m.label == "Grok 4.7 High Fast"));

        #[cfg(unix)]
        {
            let receipts = tempfile::tempdir().unwrap();
            let sid = "3f2b1c0e-5a4d-4e6f-8a7b-9c0d1e2f3a4b";
            std::fs::write(
                receipts.path().join(format!("{sid}.json")),
                serde_json::to_vec(&json!({
                    "input": { "op": "create", "permission": "yolo" },
                    "status": "accepted"
                }))
                .unwrap(),
            )
            .unwrap();
            assert!(session_was_created_yolo_in(receipts.path(), sid));
        }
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
        let sessions: Arc<Mutex<std::collections::HashMap<String, Option<Value>>>> =
            Arc::new(Mutex::new(std::collections::HashMap::new()));

        let busy_sessions: Arc<Mutex<std::collections::HashSet<String>>> =
            Arc::new(Mutex::new(std::collections::HashSet::new()));

        let calls_srv = Arc::clone(&calls);
        let sessions_srv = Arc::clone(&sessions);
        let busy_srv = Arc::clone(&busy_sessions);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let calls_conn = Arc::clone(&calls_srv);
                let sessions_conn = Arc::clone(&sessions_srv);
                let busy_conn = Arc::clone(&busy_srv);
                tokio::spawn(async move {
                    let svc = service_fn(move |req: http::Request<hyper::body::Incoming>| {
                        let calls = Arc::clone(&calls_conn);
                        let sessions = Arc::clone(&sessions_conn);
                        let busy = Arc::clone(&busy_conn);
                        async move {
                            let path = req.uri().path().to_string();
                            let body_bytes = req.into_body().collect().await.unwrap().to_bytes();
                            let payload: Value =
                                serde_json::from_slice(&body_bytes).unwrap_or(json!({}));
                            calls.lock().unwrap().push((path.clone(), payload.clone()));

                            let (status, resp) = match path.as_str() {
                                "/agent.v1.AgentHostService/HasSession" => {
                                    let sid = payload["sessionId"].as_str().unwrap_or_default();
                                    let exists = sessions.lock().unwrap().contains_key(sid);
                                    (200, json!({ "exists": exists }))
                                }
                                "/agent.v1.AgentHostService/ListSessions" => {
                                    let sid = payload["sessionId"].as_str().unwrap_or_default();
                                    let is_busy = busy.lock().unwrap().contains(sid);
                                    let status_str = if is_busy {
                                        "AGENT_HOST_SESSION_STATUS_RUNNING"
                                    } else {
                                        "AGENT_HOST_SESSION_STATUS_IDLE"
                                    };
                                    let running_tid = if is_busy { "turn-active" } else { "" };
                                    let sessions_guard = sessions.lock().unwrap();
                                    let list = match sessions_guard.get(sid) {
                                        Some(Some(rm)) => vec![json!({
                                            "sessionId": sid,
                                            "status": status_str,
                                            "runningTurnId": running_tid,
                                            "modelId": rm["modelId"],
                                            "requestedModel": rm,
                                        })],
                                        Some(None) => vec![json!({
                                            "sessionId": sid,
                                            "status": status_str,
                                            "runningTurnId": running_tid,
                                        })],
                                        None => Vec::new(),
                                    };
                                    (200, json!({ "sessions": list }))
                                }
                                "/agent.v1.AgentHostService/ResolveModel" => {
                                    let mid = payload["modelId"].as_str().unwrap_or_default();
                                    let mm = payload["maxMode"].as_bool().unwrap_or(false);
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
                                                    "maxMode": mm,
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
                                    sessions.lock().unwrap().insert(sid, None);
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
                                    assert_eq!(
                                        payload.pointer("/turnOptions/enableAgentRetries"),
                                        Some(&json!(true)),
                                        "SendMessage must enable enableAgentRetries for stream-reset recovery"
                                    );
                                    if let Some(sid) = payload["sessionId"].as_str() {
                                        if let Some(rm) =
                                            payload.get("requestedModel").filter(|v| v.is_object())
                                        {
                                            sessions
                                                .lock()
                                                .unwrap()
                                                .insert(sid.to_string(), Some(rm.clone()));
                                        }
                                    }
                                    (
                                        200,
                                        json!({
                                            "turnId": "turn-molten-1",
                                            "deliveredAs": "AGENT_HOST_SEND_DELIVERY_QUEUE"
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
            true,
        )
        .await;
        assert!(matches!(dry_reply, super::super::create::Reply::DryRun(_)));
        assert!(
            !sessions
                .lock()
                .unwrap()
                .contains_key("11111111-1111-1111-1111-111111111111"),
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
            true,
        )
        .await;
        match started {
            super::super::create::Reply::Started(val) => {
                assert_eq!(val["turnId"], "turn-molten-1");
            }
            other => panic!("expected Reply::Started, got {other:?}"),
        }

        // 3. Follow-up send_message on the existing session preserves its model via ListSessions.
        let follow_up = send_message_at(
            Some(endpoint.clone()),
            Some(&molten_dir),
            "22222222-2222-2222-2222-222222222222",
            "msg-2",
            "follow up prompt",
            false,
        )
        .await;
        assert!(matches!(
            follow_up,
            super::super::MessageResult::Started(ref tid) if tid == "turn-molten-1"
        ));
        {
            let recorded = calls.lock().unwrap();
            let follow_up_send = recorded
                .iter()
                .rev()
                .find(|(path, payload)| {
                    path == "/agent.v1.AgentHostService/SendMessage"
                        && payload["messageId"] == "msg-2"
                })
                .map(|(_, payload)| payload)
                .expect("follow-up SendMessage recorded");
            assert_eq!(follow_up_send["modelId"], "grok-4.7");
            assert_eq!(
                follow_up_send.pointer("/requestedModel/modelId"),
                Some(&json!("grok-4.7"))
            );
        }

        // 4. Create without explicit model or maxMode inherits `molten/prefs.json` default model,
        //    and a follow-up on a session whose ListSessions omits model falls back to `prefs.json`.
        std::fs::write(
            molten_dir.join("prefs.json"),
            serde_json::to_vec(&json!({
                "lastUsedModels": {
                    "local": {
                        "id": "grok-4.7",
                        "maxMode": false,
                        "params": {"reasoning_effort": "high"}
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let default_model_req = json!({
            "id": "33333333-3333-3333-3333-333333333333",
            "cwd": dir.path(),
            "text": "Create with prefs default",
            "yolo": false,
            "dryRun": false,
        });
        let started_default = create_at(
            Some(endpoint.clone()),
            Some(&molten_dir),
            default_model_req,
            Instant::now() + Duration::from_secs(5),
            false,
        )
        .await;
        assert!(matches!(
            started_default,
            super::super::create::Reply::Started(_)
        ));
        {
            let recorded = calls.lock().unwrap();
            let default_send = recorded
                .iter()
                .rev()
                .find(|(path, payload)| {
                    path == "/agent.v1.AgentHostService/SendMessage"
                        && payload["sessionId"] == "33333333-3333-3333-3333-333333333333"
                })
                .map(|(_, payload)| payload)
                .expect("default-model SendMessage recorded");
            assert_eq!(default_send["modelId"], "grok-4.7");
            assert_eq!(
                default_send.pointer("/requestedModel/modelId"),
                Some(&json!("grok-4.7"))
            );
        }

        sessions
            .lock()
            .unwrap()
            .insert("44444444-4444-4444-4444-444444444444".into(), None);
        let prefs_follow_up = send_message_at(
            Some(endpoint.clone()),
            Some(&molten_dir),
            "44444444-4444-4444-4444-444444444444",
            "msg-4",
            "follow up without ListSessions model",
            true,
        )
        .await;
        assert!(matches!(
            prefs_follow_up,
            super::super::MessageResult::Started(ref tid) if tid == "turn-molten-1"
        ));
        {
            let recorded = calls.lock().unwrap();
            let prefs_send = recorded
                .iter()
                .rev()
                .find(|(path, payload)| {
                    path == "/agent.v1.AgentHostService/SendMessage"
                        && payload["messageId"] == "msg-4"
                })
                .map(|(_, payload)| payload)
                .expect("prefs fallback SendMessage recorded");
            assert_eq!(prefs_send["modelId"], "grok-4.7");
            assert_eq!(
                prefs_send.pointer("/requestedModel/modelId"),
                Some(&json!("grok-4.7"))
            );
            assert!(
                recorded.iter().any(|(path, payload)| {
                    path == "/agent.v1.AgentHostService/PushAgentHostSessionPermissions"
                        && payload["sessionId"] == "44444444-4444-4444-4444-444444444444"
                }),
                "follow-up SendMessage must re-seed session permissions in case daemon restarted"
            );
        }

        // 5. Busy session (`RUNNING` / non-empty `runningTurnId`) rejects follow-up with `stateChanged`
        //    instead of silently queuing behind an active background wakeup turn.
        busy_sessions
            .lock()
            .unwrap()
            .insert("44444444-4444-4444-4444-444444444444".into());
        let busy_follow_up = send_message_at(
            Some(endpoint),
            Some(&molten_dir),
            "44444444-4444-4444-4444-444444444444",
            "msg-5",
            "must not queue while running",
            true,
        )
        .await;
        assert!(matches!(
            busy_follow_up,
            super::super::MessageResult::Rejected(ref reason) if reason == "stateChanged"
        ));

        // Opening and follow-up messages both use the preference at send time. A dry run
        // and a busy session must not send any message, even with protection enabled.
        let recorded = calls.lock().unwrap();
        let options: Vec<_> = recorded
            .iter()
            .filter(|(path, _)| path == "/agent.v1.AgentHostService/SendMessage")
            .map(|(_, body)| body.pointer("/turnOptions/singleTurn"))
            .collect();
        assert_eq!(
            options,
            [Some(&json!(true)), None, None, Some(&json!(true))]
        );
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
        assert_eq!(
            fallback_perms["userConfiguredPolicy"]["networkAccess"],
            false
        );
        assert_eq!(
            fallback_perms["userConfiguredPolicy"]["networkPolicy"]["defaultAction"],
            "DEFAULT_ACTION_DENY"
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
            sandbox_perms["userConfiguredPolicy"]["networkAccess"],
            false
        );
        assert_eq!(
            sandbox_perms["userConfiguredPolicy"]["networkPolicy"]["defaultAction"],
            "DEFAULT_ACTION_DENY"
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

        // `smart_auto` keeps `TYPE_WORKSPACE_READWRITE` sandboxing, and `allow_all` opens network.
        std::fs::write(
            dir.path().join("run-modes.json"),
            serde_json::to_vec(&json!({
                "mode": "smart_auto",
                "smartAllowlist": true,
                "sandboxNetworkDefault": "allow_all"
            }))
            .unwrap(),
        )
        .unwrap();
        let smart_perms = build_molten_session_permissions(false, Some(dir.path()));
        assert_eq!(
            smart_perms["userConfiguredPolicy"]["type"],
            "TYPE_WORKSPACE_READWRITE"
        );
        assert_eq!(smart_perms["smartAllowlistEnabled"], true);
        assert_eq!(smart_perms["userConfiguredPolicy"]["networkAccess"], true);
        assert_eq!(
            smart_perms["userConfiguredPolicy"]["networkPolicy"]["defaultAction"],
            "DEFAULT_ACTION_ALLOW"
        );

        // Unknown future mode fails closed to `ASK_EVERY_TIME` + `TYPE_WORKSPACE_READWRITE`.
        std::fs::write(
            dir.path().join("run-modes.json"),
            serde_json::to_vec(&json!({ "mode": "future_mode_v2" })).unwrap(),
        )
        .unwrap();
        let unknown_perms = build_molten_session_permissions(false, Some(dir.path()));
        assert_eq!(
            unknown_perms["approvalMode"],
            "AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME"
        );
        assert_eq!(
            unknown_perms["userConfiguredPolicy"]["type"],
            "TYPE_WORKSPACE_READWRITE"
        );
    }

    #[test]
    fn decode_requested_model_proto_reads_data_sqlite_requested_model_blob() {
        let dir = tempfile::tempdir().unwrap();
        let sid = "molten-data-sqlite-1";
        let db = rusqlite::Connection::open(dir.path().join("data.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
            [],
        )
        .unwrap();
        // Hand-craft proto wire bytes for `AgentHostRequestedModel`:
        // field 1 (`model_id` = "grok-4.7"): 0x0a 0x08 "grok-4.7"
        // field 2 (`max_mode` = true): 0x10 0x01
        // field 3 (`parameters` = {1: "reasoning_effort", 2: "high"}): 0x1a <len> (0x0a 0x10 ... 0x12 0x04 "high")
        let mut param = Vec::new();
        param.extend_from_slice(&[0x0a, 16]);
        param.extend_from_slice(b"reasoning_effort");
        param.extend_from_slice(&[0x12, 4]);
        param.extend_from_slice(b"high");

        let mut blob = Vec::new();
        blob.extend_from_slice(&[0x0a, 8]);
        blob.extend_from_slice(b"grok-4.7");
        blob.extend_from_slice(&[0x10, 0x01]);
        blob.extend_from_slice(&[0x1a, param.len() as u8]);
        blob.extend_from_slice(&param);

        db.execute(
            "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
            rusqlite::params![format!("agentHostDaemon:requestedModel:{sid}"), blob],
        )
        .unwrap();

        let decoded =
            read_session_requested_model_in(vec![dir.path().to_path_buf()], sid).expect("decoded");
        assert_eq!(decoded.model_id, "grok-4.7");
        assert!(decoded.max_mode);
        assert_eq!(
            decoded.parameters,
            vec![("reasoning_effort".to_string(), "high".to_string())]
        );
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
                "content": [{"type": "text", "text": "<environment_context>injected</environment_context>"}]
            }),
        );
        insert_prompt(
            1,
            json!({
                "role": "user",
                "content": [{"type": "text", "text": "<timestamp>2026-12-09T09:00:00Z</timestamp>\n<user_query>Initial task</user_query>"}]
            }),
        );
        insert_prompt(
            2,
            json!({
                "role": "assistant",
                "content": [
                    {"type": "reasoning", "text": "Thinking about task..."},
                    {"type": "tool-call", "toolName": "Shell", "args": {"command": "pwd"}}
                ]
            }),
        );
        insert_prompt(
            3,
            json!({
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "All done!\n\n[user_confirmed_end_turn]"}
                ]
            }),
        );

        assert_eq!(
            read_session_first_user_text_in(vec![dir.path().to_path_buf()], sid).as_deref(),
            Some("Initial task")
        );
        assert_eq!(
            stop_reply_in(vec![dir.path().to_path_buf()], sid, None),
            Some(StopReply::Text(
                "All done!\n\n[user_confirmed_end_turn]".into()
            ))
        );
        let end_key =
            read_session_latest_prompt_key_in(vec![dir.path().to_path_buf()], sid).unwrap();
        assert_eq!(end_key, "agentHost:prompt:000000000003");
        assert_eq!(
            read_session_user_prompts_after_in(vec![dir.path().to_path_buf()], sid, Some(&end_key))
                .unwrap(),
            Vec::<String>::new()
        );

        insert_prompt(
            4,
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

#[cfg(all(test, unix))]
mod session_title_tests {
    use super::*;
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full};
    use hyper::service::service_fn;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use std::sync::{Arc, Mutex};

    const SESSION: &str = "6a1f0f3e-8a54-4f0e-b9a0-0d7e6c3f5a21";

    struct FakeHost {
        root: PathBuf,
        molten_dir: PathBuf,
        calls: Arc<Mutex<Vec<(String, Value)>>>,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for FakeHost {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    /// A live fake `agent-host-daemon`: a socket speaking Connect-RPC over h2c, the files of one
    /// session, and the desktop shell's `client-instance-id`. `reply` answers `SetSessionTitle`.
    fn fake_host(
        dir: &Path,
        name: &str,
        owns_session: bool,
        reply: fn(&Value) -> (u16, Value),
    ) -> FakeHost {
        let root = dir.join(name);
        let molten_dir = dir.join("molten");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&molten_dir).unwrap();
        std::fs::write(molten_dir.join("client-instance-id"), "client-1\n").unwrap();
        std::fs::write(
            root.join("molten-daemon.pid"),
            std::process::id().to_string(),
        )
        .unwrap();
        if owns_session {
            let session = root.join("sessions").join(SESSION);
            std::fs::create_dir_all(&session).unwrap();
            std::fs::write(session.join("meta.json"), "{}").unwrap();
        }
        let listener = tokio::net::UnixListener::bind(root.join("daemon.sock")).unwrap();
        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let seen = Arc::clone(&calls);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let svc = service_fn(move |req: http::Request<hyper::body::Incoming>| {
                        let seen = Arc::clone(&seen);
                        async move {
                            let path = req.uri().path().to_string();
                            let body = req.into_body().collect().await.unwrap().to_bytes();
                            let payload: Value = serde_json::from_slice(&body).unwrap_or_default();
                            seen.lock().unwrap().push((path, payload.clone()));
                            let (status, answer) = reply(&payload);
                            Ok::<_, std::convert::Infallible>(
                                http::Response::builder()
                                    .status(status)
                                    .header(http::header::CONTENT_TYPE, "application/json")
                                    .body(Full::new(Bytes::from(answer.to_string())))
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
        FakeHost {
            root,
            molten_dir,
            calls,
            server,
        }
    }

    fn accept(_: &Value) -> (u16, Value) {
        (200, json!({}))
    }

    fn unknown_session(_: &Value) -> (u16, Value) {
        (
            404,
            json!({"code": "not_found", "message": "session not found"}),
        )
    }

    #[tokio::test]
    async fn the_host_that_owns_the_session_is_asked_to_name_it() {
        let dir = tempfile::tempdir().unwrap();
        let other = fake_host(dir.path(), "other-host", false, unknown_session);
        let owner = fake_host(dir.path(), "owner-host", true, accept);

        let written = set_session_title_in(
            vec![other.root.clone(), owner.root.clone()],
            &owner.molten_dir,
            SESSION,
            "Fix the login redirect",
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(written, Ok(SessionTitleWrite::Written));
        assert_eq!(
            owner.calls.lock().unwrap().as_slice(),
            [(
                "/agent.v1.AgentHostService/SetSessionTitle".to_string(),
                json!({"sessionId": SESSION, "title": "Fix the login redirect"})
            )]
        );
        assert!(
            other.calls.lock().unwrap().is_empty(),
            "a host that does not own the session is never asked"
        );
    }

    #[tokio::test]
    async fn a_session_no_live_host_owns_is_not_hosted() {
        let dir = tempfile::tempdir().unwrap();
        let host = fake_host(dir.path(), "host", false, accept);
        let result = set_session_title_in(
            vec![host.root.clone()],
            &host.molten_dir,
            SESSION,
            "Anything",
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(result, Ok(SessionTitleWrite::NotHosted));
        assert!(host.calls.lock().unwrap().is_empty());

        // No running host at all, and a session id that cannot be a folder name.
        let nobody = set_session_title_in(
            Vec::new(),
            &host.molten_dir,
            SESSION,
            "Anything",
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(nobody, Ok(SessionTitleWrite::NotHosted));
        let escaping = set_session_title_in(
            vec![host.root.clone()],
            &host.molten_dir,
            "../outside",
            "Anything",
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(escaping, Ok(SessionTitleWrite::NotHosted));
    }

    #[tokio::test]
    async fn a_host_that_refuses_the_title_is_reported_with_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let host = fake_host(dir.path(), "host", true, unknown_session);
        let result = set_session_title_in(
            vec![host.root.clone()],
            &host.molten_dir,
            SESSION,
            "Anything",
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(result, Err("not_found: session not found".to_string()));
    }
}
