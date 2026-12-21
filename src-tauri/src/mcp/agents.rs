//! One discovery entry for the daemon's collaboration actions.
use super::ask::{codex_thread_guard, delegated_child_guard, todo_arguments_value, AskServer};
use crate::agents::collab::{CollabAction, CollabRequest, SpawnPermission};
use crate::agents::AgentKind;
use crate::cli::{agents_collab_cmd, file_attachment};
use crate::i18n::Lang;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(super) const AGENTS_DESCRIPTION: &str =
    "Local agent sessions. spawn starts a child, send may wake a session. Use help for parameters.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
pub enum AgentsAction {
    List,
    Read,
    Wait,
    Send,
    Spawn,
    History,
    Help,
}

// Optional arguments can be omitted. Avoid advertising a null alternative on every field.
fn compact_arguments(schema: &mut schemars::Schema) {
    if let Some(properties) = schema
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    {
        for field in properties.values_mut() {
            if let Some(types) = field["type"].as_array() {
                if types.len() == 2 && types[1] == "null" {
                    field["type"] = types[0].clone();
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform=compact_arguments)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentsParams {
    pub action: AgentsAction,
    pub target: Option<String>,
    pub all: Option<bool>,
    pub tree: Option<bool>,
    pub title: Option<String>,
    pub limit: Option<usize>,
    pub max_chars: Option<usize>,
    pub full: Option<bool>,
    pub any: Option<bool>,
    pub timeout_secs: Option<u64>,
    pub message: Option<String>,
    pub files: Option<Vec<String>>,
    pub no_wake: Option<bool>,
    pub idle_only: Option<bool>,
    pub dry_run: Option<bool>,
    pub agent: Option<String>,
    pub task: Option<String>,
    pub cwd: Option<String>,
    pub label: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission: Option<String>,
    pub placement: Option<String>,
    pub keep_open: Option<bool>,
    pub detached: Option<bool>,
    pub session: Option<String>,
    pub topic: Option<String>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    pub(super) session_token: Option<String>,
}

const HELP: &[(&str, &str)] = &[
    ("list", "Filter by title substring, set limit, include ended sessions with all, or group by lineage with tree. Example: {\"action\":\"list\",\"tree\":true}"),
    ("read", "Requires target. Returns status, activity and recent messages. Set limit (default 6), maxChars per message (default 1200) or full (up to 20000). Check clipped before relying on a message."),
    ("wait", "Specify target or any:true, never both. Wait until a session settles. timeoutSecs defaults to 60, maximum 300. Example: {\"action\":\"wait\",\"any\":true}"),
    ("send", "Requires target and message. Optional files are paths relative to the server cwd or absolute. Set noWake to avoid waking idle sessions or idleOnly to send only to idle sessions. Use dryRun to preview. Do not send to yourself, ended sessions or sessions waiting for a human. On rateLimited, ask the human to decide."),
    ("spawn", "Requires agent and task. Optional cwd (defaults to parent workspace), title, label, model, effort, permission (default, yolo, read-only by prompt), placement (auto, split, float, tab), keepOpen and detached (skip supervision). Launched means registration is pending. Do not repeat."),
    ("history", "Review deliveries with optional session and limit. Check history before repeating a send whose outcome is unknown."),
];

fn help(topic: Option<&str>) -> Result<String, McpError> {
    let mut text = String::from("Target is kind:session_id, kind:prefix or a unique prefix from list. For one action use {\"action\":\"help\",\"topic\":\"send\"}.");
    for (name, detail) in HELP {
        if topic.is_none_or(|t| t == *name) {
            text.push_str(&format!("\n{name}: {detail}"));
            if topic.is_some() {
                return Ok(text);
            }
        }
    }
    if topic.is_some() {
        return Err(McpError::invalid_params("Unknown agents help topic", None));
    }
    Ok(text)
}

impl AgentsParams {
    fn into_action(self) -> Result<CollabAction, String> {
        let target = self.target.filter(|s| !s.trim().is_empty());
        let required = || target.clone().ok_or("target is required");
        let limit = self.limit;
        if limit == Some(0) || self.max_chars == Some(0) {
            return Err("limit and maxChars must be positive".into());
        }
        Ok(match self.action {
            AgentsAction::List => CollabAction::List {
                all: self.all.unwrap_or_default(),
                tree: self.tree.unwrap_or_default(),
                title: self.title,
                limit,
            },
            AgentsAction::Read => CollabAction::Read {
                target: required()?,
                limit,
                max_chars: self.max_chars,
                full: self.full.unwrap_or_default(),
            },
            AgentsAction::Wait => {
                let any = self.any.unwrap_or_default();
                if any == target.is_some() {
                    return Err("Specify target or any:true".into());
                }
                if self.timeout_secs.is_some_and(|n| !(1..=300).contains(&n)) {
                    return Err("timeoutSecs must be 1..300".into());
                }
                CollabAction::Wait {
                    target,
                    any,
                    timeout_secs: self.timeout_secs,
                }
            }
            AgentsAction::Send => {
                let no_wake = self.no_wake.unwrap_or_default();
                let idle_only = self.idle_only.unwrap_or_default();
                if no_wake && idle_only {
                    return Err("noWake and idleOnly are mutually exclusive".into());
                }
                CollabAction::Send {
                    target: required()?,
                    message: self
                        .message
                        .filter(|m| !m.trim().is_empty())
                        .ok_or("message is required")?,
                    attachments: file_attachment::resolve(
                        self.files.as_deref().unwrap_or_default(),
                        Lang::En,
                    )?,
                    no_wake,
                    idle_only,
                    dry_run: self.dry_run.unwrap_or_default(),
                }
            }
            AgentsAction::Spawn => CollabAction::Spawn {
                agent: self
                    .agent
                    .as_deref()
                    .and_then(AgentKind::parse)
                    .ok_or("valid agent required")?,
                task: self
                    .task
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("task is required")?,
                cwd: self.cwd,
                title: self.title,
                label: self.label,
                model: self.model,
                effort: self.effort,
                permission: SpawnPermission::parse(self.permission.as_deref().unwrap_or("default"))
                    .ok_or("invalid permission")?,
                placement: self
                    .placement
                    .map(|v| crate::config::RexPlacementMode::parse(&v).ok_or("invalid placement"))
                    .transpose()?,
                keep_open: self.keep_open.unwrap_or_default(),
                detached: self.detached.unwrap_or_default(),
            },
            AgentsAction::History => CollabAction::History {
                session: self.session,
                limit,
            },
            AgentsAction::Help => unreachable!(),
        })
    }
}

impl AskServer {
    pub(super) async fn run_agents(
        &self,
        params: AgentsParams,
        context: &RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        if params.action == AgentsAction::Help {
            return Ok(CallToolResult::success(vec![ContentBlock::text(help(
                params.topic.as_deref(),
            )?)]));
        }
        let writes = matches!(params.action, AgentsAction::Send | AgentsAction::Spawn);
        if writes {
            if let Some(blocked) = codex_thread_guard(&context.meta, "agents") {
                return Ok(blocked);
            }
        }
        let binding = self
            .resolve_binding(
                &context.meta,
                params.session_token.as_deref(),
                "agents",
                &todo_arguments_value(&params),
            )
            .await;
        if writes {
            if let Some(blocked) = delegated_child_guard(binding.as_ref(), "agents") {
                return Ok(blocked);
            }
        }
        let action = params
            .into_action()
            .map_err(|e| McpError::invalid_params(e, None))?;
        let mut caller = agents_collab_cmd::caller(true);
        // A long-lived server's environment may describe a previous conversation.
        // Without a per-call binding the daemon must resolve a unique process owner.
        caller.antigravity_candidates.clear();
        caller.session_id = binding.map(|binding| {
            caller.kind = AgentKind::parse(&binding.agent_kind);
            binding.session_id
        });
        Ok(
            match crate::client::collab_request(
                CollabRequest { caller, action },
                agents_collab_cmd::RESPONSE_TIMEOUT,
            )
            .await
            {
                Ok(value) if value["ok"] == false => {
                    CallToolResult::error(vec![ContentBlock::text(value.to_string())])
                }
                Ok(value) => CallToolResult::success(vec![ContentBlock::text(value.to_string())]),
                Err(error) => CallToolResult::error(vec![ContentBlock::text(error)]),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn help_and_public_arguments_are_local_and_token_free() {
        assert!(help(None).unwrap().contains("timeoutSecs"));
        assert!(help(Some("send")).unwrap().contains("dryRun"));
        assert!(help(Some("mode")).is_err());
        let params: AgentsParams = serde_json::from_value(json!({
            "action":"send","target":"abc","message":"test","dryRun":true,
            "__askhuman_session_token_v1":"placeholder"
        }))
        .unwrap();
        assert_eq!(
            todo_arguments_value(&params),
            json!({"action":"send","target":"abc","message":"test","dryRun":true})
        );
        assert!(matches!(
            params.into_action(),
            Ok(CollabAction::Send { dry_run: true, .. })
        ));
    }

    #[test]
    fn spawn_converts_flat_options() {
        let params:AgentsParams=serde_json::from_value(json!({"action":"spawn","agent":"pi","task":"review","permission":"read-only","placement":"float","keepOpen":true,"detached":true})).unwrap();
        assert!(matches!(
            params.into_action(),
            Ok(CollabAction::Spawn {
                agent: AgentKind::Pi,
                permission: SpawnPermission::ReadOnly,
                placement: Some(crate::config::RexPlacementMode::Float),
                keep_open: true,
                detached: true,
                ..
            })
        ));
    }

    #[test]
    fn rejects_missing_or_conflicting_arguments() {
        for input in [
            json!({"action":"spawn","agent":"pi","task":" "}),
            json!({"action":"spawn","agent":"pi","task":"review","permission":"bad"}),
            json!({"action":"read"}),
            json!({"action":"wait","target":"abc","any":true}),
            json!({"action":"wait","any":true,"timeoutSecs":301}),
            json!({"action":"send","target":"abc","message":" "}),
            json!({"action":"send","target":"abc","message":"test","noWake":true,"idleOnly":true}),
        ] {
            assert!(serde_json::from_value::<AgentsParams>(input)
                .unwrap()
                .into_action()
                .is_err());
        }
    }
}
