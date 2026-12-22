//! Short-lived one-time bindings used to carry a native Agent session through MCP tool input.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::agents::AgentKind;

pub const HIDDEN_TOKEN_FIELD: &str = "__askhuman_session_token_v1";
const TOKEN_TTL_MS: i64 = 30_000;
const GROK_PENDING_TTL_MS: i64 = 5_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TokenRecord {
    agent_kind: String,
    session_id: String,
    tool_name: String,
    expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentBinding {
    pub agent_kind: String,
    pub session_id: String,
}

/// Agents whose PreToolUse hook cannot rewrite the MCP tool input and therefore binds a call to a
/// native session through a side channel (the hook reports a hash of the call, the MCP server
/// claims it). Each carries the prefix the host puts in front of the MCP tool name.
const SIDE_CHANNEL_AGENTS: [(AgentKind, &str); 2] = [
    (AgentKind::Grok, "askhuman__"),
    (AgentKind::Dsh, "mcp__askhuman__"),
];

/// The tools a bound MCP call may name; shared by the hook side and the registry.
const BINDABLE_TOOLS: &[&str] = &[
    "agents",
    "ask",
    "whats_next",
    "show_last",
    "todo",
    "todo_add",
    "todo_list",
    "todo_update",
    "todo_complete",
    "set_session_title",
];

/// Splits a qualified MCP tool name into the agent whose naming it follows and the bare tool.
fn split_qualified_tool(qualified: &str) -> Option<(AgentKind, &str)> {
    // Longest prefix first: `mcp__askhuman__` must not be read through `askhuman__`.
    let mut agents = SIDE_CHANNEL_AGENTS;
    agents.sort_by_key(|(_, prefix)| std::cmp::Reverse(prefix.len()));
    agents.into_iter().find_map(|(kind, prefix)| {
        let tool = qualified.strip_prefix(prefix)?;
        BINDABLE_TOOLS.contains(&tool).then_some((kind, tool))
    })
}

fn qualified_tool(kind: AgentKind, tool: &str) -> Option<String> {
    SIDE_CHANNEL_AGENTS
        .iter()
        .find(|(candidate, _)| *candidate == kind)
        .map(|(_, prefix)| format!("{prefix}{tool}"))
}

/// A DeepSeek Harness host serves every session it runs through one MCP server process, and that
/// process's working directory is the host's, not the session's. The host process alone
/// partitions its calls; the project is not a partition dimension for it.
fn project_partitions(kind: AgentKind) -> bool {
    kind != AgentKind::Dsh
}

/// The native session one claimed MCP call belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedBinding {
    pub agent_kind: AgentKind,
    pub session_id: String,
}

#[derive(Debug, Clone)]
struct McpInstance {
    kind: AgentKind,
    project: String,
    server_pid: u32,
    agent_pid: u32,
}

#[derive(Debug, Clone)]
struct SideChannelPending {
    mcp_instance_id: String,
    agent_session_id: String,
    qualified_tool_name: String,
    arguments_sha256: String,
    project: String,
    tool_use_id: Option<String>,
    created_at_ms: i64,
}

#[derive(Default)]
struct SideChannelInner {
    instances: HashMap<String, McpInstance>,
    pending: Vec<SideChannelPending>,
}

#[derive(Default)]
pub struct SideChannelRegistry {
    inner: Mutex<SideChannelInner>,
}

impl SideChannelRegistry {
    pub fn register(
        &self,
        mcp_instance_id: String,
        project: String,
        server_pid: u32,
        parent_pid_hint: Option<u32>,
    ) {
        if uuid::Uuid::parse_str(&mcp_instance_id).is_err() || project.is_empty() {
            return;
        }
        let start = parent_pid_hint.unwrap_or(server_pid);
        // A server process has exactly one agent ancestor; the first kind that finds one owns it.
        let Some((kind, agent_pid)) = SIDE_CHANNEL_AGENTS.iter().find_map(|(kind, _)| {
            crate::agents::detect::walk_agent_pid(*kind, start)
                .or_else(|| crate::agents::detect::walk_agent_pid(*kind, server_pid))
                .map(|pid| (*kind, pid))
        }) else {
            return;
        };
        self.register_resolved(kind, mcp_instance_id, project, server_pid, agent_pid);
    }

    fn register_resolved(
        &self,
        kind: AgentKind,
        mcp_instance_id: String,
        project: String,
        server_pid: u32,
        agent_pid: u32,
    ) {
        if uuid::Uuid::parse_str(&mcp_instance_id).is_err()
            || project.is_empty()
            || !crate::agents::detect::pid_alive(server_pid)
        {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        clean_side_channel(&mut inner);
        inner.instances.insert(
            mcp_instance_id,
            McpInstance {
                kind,
                project,
                server_pid,
                agent_pid,
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_pending(
        &self,
        agent_session_id: String,
        qualified_tool_name: String,
        arguments_sha256: String,
        project: String,
        hook_parent_hint: Option<u32>,
        tool_use_id: Option<String>,
        created_at_ms: i64,
    ) {
        let Some((kind, _)) = split_qualified_tool(&qualified_tool_name) else {
            return;
        };
        if agent_session_id.trim().is_empty() || project.is_empty() {
            return;
        }
        let Some(agent_pid) =
            hook_parent_hint.and_then(|pid| crate::agents::detect::walk_agent_pid(kind, pid))
        else {
            return;
        };
        self.add_pending_resolved(
            agent_session_id,
            qualified_tool_name,
            arguments_sha256,
            project,
            agent_pid,
            tool_use_id,
            created_at_ms,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn add_pending_resolved(
        &self,
        agent_session_id: String,
        qualified_tool_name: String,
        arguments_sha256: String,
        project: String,
        agent_pid: u32,
        tool_use_id: Option<String>,
        created_at_ms: i64,
    ) {
        let Some((kind, _)) = split_qualified_tool(&qualified_tool_name) else {
            return;
        };
        if agent_session_id.trim().is_empty() || project.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        clean_side_channel(&mut inner);
        let matching: Vec<String> = inner
            .instances
            .iter()
            .filter(|(_, instance)| {
                instance.kind == kind
                    && (!project_partitions(kind) || instance.project == project)
                    && instance.agent_pid == agent_pid
                    && crate::agents::detect::pid_alive(instance.server_pid)
            })
            .map(|(id, _)| id.clone())
            .collect();
        // Partition permanently only when process (+project, where it partitions) identify
        // exactly one MCP instance.
        if matching.len() != 1 {
            return;
        }
        inner.pending.push(SideChannelPending {
            mcp_instance_id: matching[0].clone(),
            agent_session_id,
            qualified_tool_name,
            arguments_sha256,
            project,
            tool_use_id,
            created_at_ms,
        });
    }

    pub fn claim(
        &self,
        mcp_instance_id: &str,
        project: &str,
        tool_name: &str,
        arguments_sha256: &str,
        server_pid: u32,
    ) -> Option<ClaimedBinding> {
        let mut inner = self.inner.lock().unwrap();
        clean_side_channel(&mut inner);
        let instance = inner.instances.get(mcp_instance_id)?;
        let kind = instance.kind;
        if (project_partitions(kind) && instance.project != project)
            || instance.server_pid != server_pid
            || !crate::agents::detect::pid_alive(server_pid)
        {
            return None;
        }
        let qualified = qualified_tool(kind, tool_name)?;
        let matches: Vec<usize> = inner
            .pending
            .iter()
            .enumerate()
            .filter(|(_, pending)| {
                pending.mcp_instance_id == mcp_instance_id
                    && (!project_partitions(kind) || pending.project == project)
                    && pending.qualified_tool_name == qualified
                    && pending.arguments_sha256 == arguments_sha256
            })
            .map(|(index, _)| index)
            .collect();
        if matches.len() != 1 {
            return None;
        }
        Some(ClaimedBinding {
            agent_kind: kind,
            session_id: inner.pending.remove(matches[0]).agent_session_id,
        })
    }
}

fn clean_side_channel(inner: &mut SideChannelInner) {
    let now = crate::history::now_ms();
    inner
        .instances
        .retain(|_, instance| crate::agents::detect::pid_alive(instance.server_pid));
    inner.pending.retain(|pending| {
        let _ = pending.tool_use_id.as_deref();
        now.saturating_sub(pending.created_at_ms) <= GROK_PENDING_TTL_MS
            && inner.instances.contains_key(&pending.mcp_instance_id)
    });
}

/// Versioned canonical JSON hash shared by Grok's hook and MCP handler.
pub fn canonical_arguments_sha256(arguments: &Value) -> String {
    fn canonical(value: &Value, output: &mut String) {
        match value {
            Value::Object(object) => {
                let mut keys: Vec<&String> = object.keys().collect();
                keys.sort();
                output.push('{');
                for (index, key) in keys.into_iter().enumerate() {
                    if index > 0 {
                        output.push(',');
                    }
                    output.push_str(&serde_json::to_string(key).unwrap());
                    output.push(':');
                    canonical(&object[key], output);
                }
                output.push('}');
            }
            Value::Array(array) => {
                output.push('[');
                for (index, item) in array.iter().enumerate() {
                    if index > 0 {
                        output.push(',');
                    }
                    canonical(item, output);
                }
                output.push(']');
            }
            other => output.push_str(&serde_json::to_string(other).unwrap()),
        }
    }
    let mut canonical_json = String::from("askhuman-args-v1:");
    canonical(arguments, &mut canonical_json);
    format!("{:x}", Sha256::digest(canonical_json.as_bytes()))
}

/// Normalize raw hook arguments through the same typed shapes used by the MCP handler before
/// hashing. This keeps omitted nested defaults (for example `recommended: false`) identical on
/// both sides of Grok's side channel.
pub fn canonical_tool_arguments_sha256(tool_name: &str, arguments: &Value) -> Option<String> {
    let normalized = match tool_name {
        "ask" => {
            let params =
                serde_json::from_value::<crate::mcp::ask::AskParams>(arguments.clone()).ok()?;
            crate::mcp::ask::ask_arguments_value(&params)
        }
        "whats_next" => {
            let params =
                serde_json::from_value::<crate::mcp::ask::WhatsNextParams>(arguments.clone())
                    .ok()?;
            crate::mcp::ask::whats_next_arguments_value(&params)
        }
        "show_last" => {
            let params =
                serde_json::from_value::<crate::mcp::ask::ShowLastParams>(arguments.clone())
                    .ok()?;
            // Reject unknown public keys by requiring deserialize + only known fields.
            if let Some(object) = arguments.as_object() {
                if object.keys().any(|key| {
                    key != "count"
                        && key != "full"
                        && key != "note_id"
                        && !key.starts_with("__askhuman_")
                }) {
                    return None;
                }
            }
            crate::mcp::ask::show_last_arguments_value(&params)
        }
        "agents" => crate::mcp::ask::todo_arguments_value(
            &serde_json::from_value::<crate::mcp::agents::AgentsParams>(arguments.clone()).ok()?,
        ),
        "todo" => crate::mcp::ask::todo_arguments_value(
            &serde_json::from_value::<crate::mcp::todo::TodoParams>(arguments.clone()).ok()?,
        ),
        "todo_add" => crate::mcp::ask::todo_arguments_value(
            &serde_json::from_value::<crate::mcp::todo::TodoAddParams>(arguments.clone()).ok()?,
        ),
        "todo_list" => crate::mcp::ask::todo_arguments_value(
            &serde_json::from_value::<crate::mcp::todo::TodoListParams>(arguments.clone()).ok()?,
        ),
        "todo_update" => crate::mcp::ask::todo_arguments_value(
            &serde_json::from_value::<crate::mcp::todo::TodoUpdateParams>(arguments.clone())
                .ok()?,
        ),
        "todo_complete" => crate::mcp::ask::todo_arguments_value(
            &serde_json::from_value::<crate::mcp::todo::TodoCompleteParams>(arguments.clone())
                .ok()?,
        ),
        "set_session_title" => crate::mcp::ask::todo_arguments_value(
            &serde_json::from_value::<crate::mcp::ask::SetSessionTitleParams>(arguments.clone())
                .ok()?,
        ),
        _ => return None,
    };
    Some(canonical_arguments_sha256(&normalized))
}

/// Hook side of the side channel: report the hash of one MCP call so the MCP server process can
/// claim the native session it belongs to. `kind` is the agent whose hook runs.
pub fn record_pending(
    kind: AgentKind,
    session_id: &str,
    qualified_tool_name: &str,
    tool_name: &str,
    arguments: &Value,
    hook_input: &Value,
    env: &HashMap<String, String>,
) {
    let project = side_channel_project(kind, session_id, env, hook_input);
    if project.is_empty() {
        return;
    }
    let Some(arguments_sha256) = canonical_tool_arguments_sha256(tool_name, arguments) else {
        return;
    };
    let tool_use_id = ["tool_use_id", "toolUseId"]
        .into_iter()
        .find_map(|key| hook_input.get(key).and_then(Value::as_str))
        .map(str::to_string);
    let hook_parent_hint = crate::agents::detect::parent_pid(std::process::id());
    crate::client::report_side_channel_pending(crate::ipc::ClientMsg::GrokBindingPending {
        agent_session_id: session_id.to_string(),
        qualified_tool_name: qualified_tool_name.to_string(),
        arguments_sha256,
        project,
        hook_parent_hint,
        tool_use_id,
        created_at_ms: crate::history::now_ms(),
    });
}

fn side_channel_project(
    kind: AgentKind,
    session_id: &str,
    env: &HashMap<String, String>,
    input: &Value,
) -> String {
    let cwd = crate::agents::report::resolve_cwd(env, Some(input))
        .map(PathBuf::from)
        .unwrap_or_default();
    if !cwd.as_os_str().is_empty() {
        return crate::project::for_session(Some(kind.as_str()), Some(session_id), &cwd);
    }
    // Where the project does not partition, a missing working directory costs nothing.
    if project_partitions(kind) {
        String::new()
    } else {
        kind.as_str().to_string()
    }
}

/// Create a private 128-bit random token. The native session id never enters the Agent transcript.
pub fn create_token(agent_kind: &str, session_id: &str, tool_name: &str) -> Option<String> {
    create_token_at(
        &crate::paths::session_token_dir(),
        agent_kind,
        session_id,
        tool_name,
    )
}

fn create_token_at(
    token_dir: &Path,
    agent_kind: &str,
    session_id: &str,
    tool_name: &str,
) -> Option<String> {
    if crate::agents::AgentKind::parse(agent_kind).is_none()
        || session_id.trim().is_empty()
        || !BINDABLE_TOOLS.contains(&tool_name)
    {
        return None;
    }
    let token = uuid::Uuid::new_v4().to_string();
    let path = token_path_at(token_dir, &token)?;
    let record = TokenRecord {
        agent_kind: agent_kind.to_string(),
        session_id: session_id.to_string(),
        tool_name: tool_name.to_string(),
        expires_at_ms: crate::history::now_ms() + TOKEN_TTL_MS,
    };
    let bytes = serde_json::to_vec(&record).ok()?;
    crate::integrations::hook_edit::atomic_write_private(&path, &bytes).ok()?;
    cleanup_expired_at(token_dir);
    Some(token)
}

/// Atomically consume a token. Invalid, expired, replayed, or wrong-tool tokens yield no binding.
pub fn consume_token(token: &str, expected_tool: &str) -> Option<AgentBinding> {
    consume_token_at(&crate::paths::session_token_dir(), token, expected_tool)
}

fn consume_token_at(token_dir: &Path, token: &str, expected_tool: &str) -> Option<AgentBinding> {
    if !BINDABLE_TOOLS.contains(&expected_tool) {
        return None;
    }
    let path = token_path_at(token_dir, token)?;
    let claimed = path.with_extension("claim");
    // Windows can let concurrent renames of one source all succeed. CREATE_NEW is the portable
    // exclusive operation here, so hold the claim file until the token path has been removed.
    let claim_file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&claimed)
        .ok()?;
    let bytes = std::fs::read(&path).ok();
    let _ = std::fs::remove_file(&path);
    drop(claim_file);
    let _ = std::fs::remove_file(&claimed);
    let result = bytes
        .and_then(|bytes| serde_json::from_slice::<TokenRecord>(&bytes).ok())
        .filter(|record| {
            record.expires_at_ms >= crate::history::now_ms()
                && record.tool_name == expected_tool
                && crate::agents::AgentKind::parse(&record.agent_kind).is_some()
                && !record.session_id.trim().is_empty()
        })
        .map(|record| AgentBinding {
            agent_kind: record.agent_kind,
            session_id: record.session_id,
        });
    cleanup_expired_at(token_dir);
    result
}

fn token_path_at(token_dir: &Path, token: &str) -> Option<PathBuf> {
    let parsed = uuid::Uuid::parse_str(token).ok()?;
    Some(token_dir.join(format!("{}.json", parsed.hyphenated())))
}

fn cleanup_expired_at(token_dir: &Path) {
    let now = crate::history::now_ms();
    let Ok(entries) = std::fs::read_dir(token_dir) else {
        return;
    };
    for entry in entries.flatten().take(256) {
        let path = entry.path();
        let extension = path.extension().and_then(|value| value.to_str());
        let expired = if extension == Some("json") {
            std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<TokenRecord>(&bytes).ok())
                .map(|record| record.expires_at_ms < now)
                .unwrap_or(true)
        } else if extension.is_some_and(|value| value == "claim" || value.starts_with("claim-")) {
            std::fs::metadata(&path)
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age.as_millis() > TOKEN_TTL_MS as u128)
        } else {
            false
        };
        if expired {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_single_use_and_tool_bound() {
        let dir = tempfile::tempdir().unwrap();

        let wrong = create_token_at(dir.path(), "claude", "session", "ask").unwrap();
        assert!(consume_token_at(dir.path(), &wrong, "show_last").is_none());
        assert!(consume_token_at(dir.path(), &wrong, "ask").is_none());

        let token = create_token_at(dir.path(), "cursor", "conversation", "show_last").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let token_path = token_path_at(dir.path(), &token).unwrap();
            assert_eq!(
                std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&token_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(
            consume_token_at(dir.path(), &token, "show_last"),
            Some(AgentBinding {
                agent_kind: "cursor".into(),
                session_id: "conversation".into()
            })
        );
        assert!(consume_token_at(dir.path(), &token, "show_last").is_none());

        let expired = create_token_at(dir.path(), "claude", "old", "ask").unwrap();
        let expired_path = token_path_at(dir.path(), &expired).unwrap();
        let mut record: TokenRecord =
            serde_json::from_slice(&std::fs::read(&expired_path).unwrap()).unwrap();
        record.expires_at_ms = crate::history::now_ms() - 1;
        crate::integrations::hook_edit::atomic_write_private(
            &expired_path,
            &serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        assert!(consume_token_at(dir.path(), &expired, "ask").is_none());
    }

    #[test]
    fn agents_binds_native_tokens_and_side_channels_to_public_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let token = create_token_at(dir.path(), "claude", "session", "agents").unwrap();
        let public =
            serde_json::json!({"action":"send","target":"abc","message":"ready","dryRun":true});
        let mut raw = public.clone();
        raw[HIDDEN_TOKEN_FIELD] = token.clone().into();
        assert_eq!(
            canonical_tool_arguments_sha256("agents", &raw),
            Some(canonical_arguments_sha256(&public))
        );
        let binding = consume_token_at(dir.path(), &token, "agents").unwrap();
        assert_eq!(binding.session_id, "session");
        for (kind, prefix) in SIDE_CHANNEL_AGENTS {
            assert_eq!(
                split_qualified_tool(&format!("{prefix}agents")),
                Some((kind, "agents"))
            );
        }
    }

    #[test]
    fn token_creation_and_paths_reject_untrusted_shapes() {
        let dir = tempfile::tempdir().unwrap();
        assert!(create_token_at(dir.path(), "unknown", "session", "ask").is_none());
        assert!(create_token_at(dir.path(), "claude", "   ", "ask").is_none());
        assert!(create_token_at(dir.path(), "claude", "session", "other").is_none());
        for token in ["", "../escape", "not-a-uuid"] {
            assert!(consume_token_at(dir.path(), token, "ask").is_none());
        }
        assert!(
            consume_token_at(dir.path(), "5c2bfe55-f587-4f0f-9671-f02d5259f2e1", "other").is_none()
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn concurrent_token_consumers_have_exactly_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        for round in 0..32 {
            let token = create_token_at(dir.path(), "claude", "session", "ask").unwrap();
            let token_dir = dir.path().to_path_buf();
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let token_dir = token_dir.clone();
                    let token = token.clone();
                    std::thread::spawn(move || consume_token_at(&token_dir, &token, "ask"))
                })
                .collect();
            let winners: Vec<_> = handles
                .into_iter()
                .filter_map(|handle| handle.join().unwrap())
                .collect();
            assert_eq!(winners.len(), 1, "round {round}");
            assert_eq!(winners[0].session_id, "session");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn canonical_arguments_hash_sorts_object_keys() {
        let a = serde_json::json!({"b": 2, "a": {"y": 1, "x": 0}});
        let b = serde_json::json!({"a": {"x": 0, "y": 1}, "b": 2});
        assert_eq!(
            canonical_arguments_sha256(&a),
            canonical_arguments_sha256(&b)
        );
    }

    #[test]
    fn grok_hash_normalizes_nested_mcp_defaults() {
        let raw = serde_json::json!({
            "questions": [{
                "question": "Continue?",
                "options": [{"text": "Yes"}]
            }]
        });
        let handler_shape = serde_json::json!({
            "questions": [{
                "question": "Continue?",
                "options": [{"text": "Yes", "recommended": false}]
            }]
        });
        assert_eq!(
            canonical_tool_arguments_sha256("ask", &raw),
            canonical_tool_arguments_sha256("ask", &handler_shape)
        );
        assert_eq!(
            canonical_tool_arguments_sha256("whats_next", &serde_json::json!({})),
            Some(canonical_arguments_sha256(&serde_json::json!({})))
        );
        assert_eq!(
            canonical_tool_arguments_sha256("show_last", &serde_json::json!({})),
            Some(canonical_arguments_sha256(&serde_json::json!({})))
        );
        assert_eq!(
            canonical_tool_arguments_sha256("show_last", &serde_json::json!({"count": 3})),
            Some(canonical_arguments_sha256(&serde_json::json!({"count": 3})))
        );
        assert!(canonical_tool_arguments_sha256(
            "show_last",
            &serde_json::json!({"unexpected": true})
        )
        .is_none());
        assert!(canonical_tool_arguments_sha256("unknown", &serde_json::json!({})).is_none());
    }

    #[test]
    fn show_last_fingerprint_includes_full_only_when_true() {
        use serde_json::json;

        let fingerprint = |input: Value| canonical_tool_arguments_sha256("show_last", &input);
        assert_eq!(fingerprint(json!({"full": false})), fingerprint(json!({})));
        for input in [
            json!({"full": true}),
            json!({"count": 3, "full": true}),
            json!({"note_id": "note-8632f77c"}),
            json!({"note_id": "note-8632f77c", "full": true}),
        ] {
            let expected = canonical_arguments_sha256(&input);
            assert_eq!(fingerprint(input), Some(expected));
        }
        assert!(fingerprint(json!({"full": "yes"})).is_none());
        assert!(fingerprint(json!({"full": true, "unexpected": 1})).is_none());
    }

    #[test]
    fn escalation_reason_participates_in_the_same_binding_fingerprint_as_the_handler() {
        for value in [
            serde_json::json!(" reason \n"),
            serde_json::json!(true),
            serde_json::json!(false),
            serde_json::Value::Null,
        ] {
            let raw = serde_json::json!({"message": "done", "escalate": value});
            let ask: crate::mcp::ask::AskParams = serde_json::from_value(raw.clone()).unwrap();
            let next: crate::mcp::ask::WhatsNextParams =
                serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(
                canonical_tool_arguments_sha256("ask", &raw),
                Some(canonical_arguments_sha256(
                    &crate::mcp::ask::ask_arguments_value(&ask)
                ))
            );
            assert_eq!(
                canonical_tool_arguments_sha256("whats_next", &raw),
                Some(canonical_arguments_sha256(
                    &crate::mcp::ask::whats_next_arguments_value(&next)
                ))
            );
        }
        assert_ne!(
            canonical_tool_arguments_sha256(
                "ask",
                &serde_json::json!({"message": "Q", "escalate": "a"})
            ),
            canonical_tool_arguments_sha256(
                "ask",
                &serde_json::json!({"message": "Q", "escalate": "b"})
            )
        );
    }

    #[test]
    fn the_handoff_and_the_note_flag_of_ask_share_the_fingerprint_of_the_handler() {
        let fingerprint = |raw: &Value| canonical_tool_arguments_sha256("ask", raw);
        // `async` is the old name of `no_reply`: both are the same call, and not an ordinary ask.
        let note = serde_json::json!({"message": "FYI", "no_reply": true});
        assert_eq!(
            fingerprint(&serde_json::json!({"message": "FYI", "async": true})),
            fingerprint(&note)
        );
        assert_ne!(
            fingerprint(&note),
            fingerprint(&serde_json::json!({"message": "FYI"}))
        );
        assert_eq!(
            fingerprint(&serde_json::json!({"message": "FYI", "no_reply": false})),
            fingerprint(&serde_json::json!({"message": "FYI"}))
        );

        // The handoff's options normalize like the options of a question, and the handoff is not
        // the same call as the report on its own.
        let raw = serde_json::json!({
            "message": "done",
            "whats_next": {"options": [{"text": "Next"}]}
        });
        let handler_shape = serde_json::json!({
            "message": "done",
            "whats_next": {"options": [{"text": "Next", "recommended": false}]}
        });
        assert_eq!(fingerprint(&raw), fingerprint(&handler_shape));
        assert_ne!(
            fingerprint(&raw),
            fingerprint(&serde_json::json!({"message": "done"}))
        );
        assert_ne!(
            fingerprint(&serde_json::json!({"message": "done", "whats_next": {}})),
            fingerprint(&serde_json::json!({"message": "done"}))
        );
        let params: crate::mcp::ask::AskParams = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(
            fingerprint(&raw),
            Some(canonical_arguments_sha256(
                &crate::mcp::ask::ask_arguments_value(&params)
            ))
        );
    }

    #[test]
    fn grok_claim_requires_one_candidate_in_exact_instance_partition() {
        let registry = SideChannelRegistry::default();
        let now = crate::history::now_ms();
        let pid = std::process::id();
        {
            let mut inner = registry.inner.lock().unwrap();
            inner.instances.insert(
                "instance-1".into(),
                McpInstance {
                    kind: AgentKind::Grok,
                    project: "/p".into(),
                    server_pid: pid,
                    agent_pid: 42,
                },
            );
            inner.instances.insert(
                "instance-2".into(),
                McpInstance {
                    kind: AgentKind::Grok,
                    project: "/p".into(),
                    server_pid: pid,
                    agent_pid: 42,
                },
            );
            inner.pending.push(SideChannelPending {
                mcp_instance_id: "instance-1".into(),
                agent_session_id: "session-1".into(),
                qualified_tool_name: "askhuman__show_last".into(),
                arguments_sha256: "hash".into(),
                project: "/p".into(),
                tool_use_id: Some("tool-1".into()),
                created_at_ms: now,
            });
        }
        assert!(registry
            .claim("instance-2", "/p", "show_last", "hash", pid)
            .is_none());
        assert_eq!(
            registry.claim("instance-1", "/p", "show_last", "hash", pid),
            Some(claimed(AgentKind::Grok, "session-1"))
        );

        let mut inner = registry.inner.lock().unwrap();
        for session in ["s2", "s3"] {
            inner.pending.push(SideChannelPending {
                mcp_instance_id: "instance-1".into(),
                agent_session_id: session.into(),
                qualified_tool_name: "askhuman__ask".into(),
                arguments_sha256: "same".into(),
                project: "/p".into(),
                tool_use_id: None,
                created_at_ms: now,
            });
        }
        drop(inner);
        assert!(registry
            .claim("instance-1", "/p", "ask", "same", pid)
            .is_none());
    }

    #[test]
    fn grok_claim_rejects_every_mismatched_or_expired_dimension() {
        fn registry_with(created_at_ms: i64) -> SideChannelRegistry {
            let registry = SideChannelRegistry::default();
            let mut inner = registry.inner.lock().unwrap();
            inner.instances.insert(
                "instance".into(),
                McpInstance {
                    kind: AgentKind::Grok,
                    project: "/p".into(),
                    server_pid: std::process::id(),
                    agent_pid: 42,
                },
            );
            inner.pending.push(SideChannelPending {
                mcp_instance_id: "instance".into(),
                agent_session_id: "session".into(),
                qualified_tool_name: "askhuman__ask".into(),
                arguments_sha256: "hash".into(),
                project: "/p".into(),
                tool_use_id: Some("tool".into()),
                created_at_ms,
            });
            drop(inner);
            registry
        }

        let now = crate::history::now_ms();
        for (instance, project, tool, hash, pid) in [
            ("other", "/p", "ask", "hash", std::process::id()),
            ("instance", "/other", "ask", "hash", std::process::id()),
            ("instance", "/p", "show_last", "hash", std::process::id()),
            ("instance", "/p", "ask", "other", std::process::id()),
            ("instance", "/p", "ask", "hash", std::process::id() + 1),
        ] {
            assert!(registry_with(now)
                .claim(instance, project, tool, hash, pid)
                .is_none());
        }
        assert!(registry_with(now - GROK_PENDING_TTL_MS - 1)
            .claim("instance", "/p", "ask", "hash", std::process::id())
            .is_none());

        let registry = registry_with(now);
        assert_eq!(
            registry.claim("instance", "/p", "ask", "hash", std::process::id()),
            Some(claimed(AgentKind::Grok, "session"))
        );
        assert!(registry
            .claim("instance", "/p", "ask", "hash", std::process::id())
            .is_none());
    }

    #[test]
    fn grok_registration_and_pending_partition_require_unique_live_process_project() {
        let registry = SideChannelRegistry::default();
        let pid = std::process::id();
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        registry.register_resolved(AgentKind::Grok, "not-a-uuid".into(), "/p".into(), pid, 42);
        registry.register_resolved(AgentKind::Grok, first.clone(), String::new(), pid, 42);
        assert!(registry.inner.lock().unwrap().instances.is_empty());

        registry.register_resolved(AgentKind::Grok, first.clone(), "/p".into(), pid, 42);
        registry.add_pending_resolved(
            "session-1".into(),
            "askhuman__show_last".into(),
            "hash".into(),
            "/p".into(),
            42,
            Some("tool-1".into()),
            crate::history::now_ms(),
        );
        assert_eq!(
            registry.claim(&first, "/p", "show_last", "hash", pid),
            Some(claimed(AgentKind::Grok, "session-1"))
        );

        registry.register_resolved(AgentKind::Grok, second.clone(), "/p".into(), pid, 42);
        registry.add_pending_resolved(
            "ambiguous".into(),
            "askhuman__show_last".into(),
            "same".into(),
            "/p".into(),
            42,
            None,
            crate::history::now_ms(),
        );
        assert!(registry.inner.lock().unwrap().pending.is_empty());

        registry.add_pending_resolved(
            "different-process".into(),
            "askhuman__show_last".into(),
            "hash".into(),
            "/p".into(),
            99,
            None,
            crate::history::now_ms(),
        );
        registry.add_pending_resolved(
            "different-project".into(),
            "askhuman__show_last".into(),
            "hash".into(),
            "/other".into(),
            42,
            None,
            crate::history::now_ms(),
        );
        registry.add_pending_resolved(
            "".into(),
            "askhuman__other".into(),
            "hash".into(),
            "/p".into(),
            42,
            None,
            crate::history::now_ms(),
        );
        assert!(registry.inner.lock().unwrap().pending.is_empty());
    }

    fn claimed(agent_kind: AgentKind, session_id: &str) -> ClaimedBinding {
        ClaimedBinding {
            agent_kind,
            session_id: session_id.into(),
        }
    }

    #[test]
    fn qualified_names_follow_the_naming_of_the_agent_that_owns_them() {
        assert_eq!(
            split_qualified_tool("askhuman__ask"),
            Some((AgentKind::Grok, "ask"))
        );
        assert_eq!(
            split_qualified_tool("mcp__askhuman__whats_next"),
            Some((AgentKind::Dsh, "whats_next"))
        );
        assert_eq!(split_qualified_tool("mcp__askhuman__other"), None);
        assert_eq!(split_qualified_tool("mcp__other__ask"), None);
        assert_eq!(
            qualified_tool(AgentKind::Dsh, "ask").as_deref(),
            Some("mcp__askhuman__ask")
        );
        assert_eq!(qualified_tool(AgentKind::Claude, "ask"), None);
    }

    #[test]
    fn a_dsh_host_is_partitioned_by_its_process_not_by_project() {
        let registry = SideChannelRegistry::default();
        let pid = std::process::id();
        let instance = uuid::Uuid::new_v4().to_string();
        // The MCP server of a DeepSeek Harness host runs in the host's directory while its
        // sessions run elsewhere, so the two projects differ and must not matter.
        registry.register_resolved(AgentKind::Dsh, instance.clone(), "/host".into(), pid, 42);
        registry.add_pending_resolved(
            "session-a".into(),
            "mcp__askhuman__ask".into(),
            "hash".into(),
            "/session-project".into(),
            42,
            None,
            crate::history::now_ms(),
        );
        // A pending report of the other agent family never lands on a DeepSeek Harness instance.
        registry.add_pending_resolved(
            "grok-session".into(),
            "askhuman__ask".into(),
            "hash".into(),
            "/host".into(),
            42,
            None,
            crate::history::now_ms(),
        );
        assert_eq!(registry.inner.lock().unwrap().pending.len(), 1);
        assert_eq!(
            registry.claim(&instance, "/host", "ask", "hash", pid),
            Some(claimed(AgentKind::Dsh, "session-a"))
        );
    }
}
