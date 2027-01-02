//! One discovery entry for the daemon's collaboration actions.
use super::ask::{
    codex_thread_guard, delegated_child_guard, silent_binding_guard, silent_session_guard,
    todo_arguments_value, AskServer,
};
use crate::agents::collab::{CollabAction, CollabRequest, ReplyQuestionAnswer, SpawnPermission};
use crate::agents::AgentKind;
use crate::cli::{agents_collab_cmd, file_attachment};
use crate::i18n::Lang;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(super) const AGENTS_DESCRIPTION: &str = "Use action=help.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
pub enum AgentsAction {
    List,
    Read,
    Wait,
    Send,
    Spawn,
    Inbox,
    Reply,
    Adopt,
    Detach,
    Close,
    History,
    Dock,
    Help,
}

impl AgentsAction {
    fn is_write(self) -> bool {
        use AgentsAction::*;
        match self {
            Send | Spawn | Reply | Adopt | Detach | Close | Dock => true,
            List | Read | Wait | Inbox | History | Help => false,
        }
    }
}

// Optional arguments can be omitted. Avoid advertising a null alternative on every field.
fn compact_arguments(schema: &mut schemars::Schema) {
    if let Some(properties) = schema
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    {
        for field in properties.values_mut() {
            if let Some(object) = field.as_object_mut() {
                object.remove("format");
                object.remove("minimum");
                if object.contains_key("enum") {
                    object.remove("type");
                }
            }
            if let Some(types) = field["type"].as_array() {
                if types.len() == 2 && types[1] == "null" {
                    field["type"] = types[0].clone();
                }
            }
        }
    }
}

// The reply help topic describes each answer. Serde enforces its shape.
fn answers_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": "array", "items": {"type": "object"}})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpReplyAnswer {
    pub question: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    pub request_id: Option<String>,
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "answers_schema")]
    pub answers: Option<Vec<McpReplyAnswer>>,
    pub approve_end: Option<bool>,
    pub escalate: Option<String>,
    pub session: Option<String>,
    pub topic: Option<String>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    pub(super) session_token: Option<String>,
}

const HELP: &[(&str, &str)] = &[
    ("list", "Filter by title substring, set limit, include ended sessions with all, or group by lineage with tree. Example: {\"action\":\"list\",\"tree\":true}"),
    ("read", "Requires target. Returns status, activity and recent messages. Set limit (default 6), maxChars per message (default 1200) or full (up to 20000). Check clipped before relying on a message."),
    ("wait", "Specify target or any:true, never both. Wait until a session settles or a supervised child hits a new human approval (status:\"waitingHuman\", waitingReason:\"humanApproval\", pendingApproval); already-seen approvals do not busy-spin. timeoutSecs defaults to 60, maximum 300. Example: {\"action\":\"wait\",\"any\":true}"),
    ("send", "Requires target and message. Optional files are paths relative to the server cwd or absolute. Set noWake to avoid waking idle or ended sessions, or idleOnly to send only when not working. Use dryRun to preview. Ended sessions can be woken when their native channel is still available; otherwise send returns sessionEnded. Do not send to yourself or sessions waiting for a human. On rateLimited, ask the human to decide."),
    ("spawn", "Requires agent and task. Optional cwd (defaults to parent workspace), title, label, model, effort, permission, placement (auto, split, float, tab), keepOpen and detached (skip supervision). Omit permission to inherit parent YOLO when allowed by policy, otherwise use Agent defaults. Explicit default skips inheritance, yolo requires allowYoloSpawn, read-only is a prompt instruction. Launched means registration is pending. status: \"waitingTrust\" means the child opened in the terminal and is blocked at a workspace trust prompt. See notice for how to proceed. Do not spawn a duplicate child."),
    ("inbox", "Read supervised requests, consume unread notices, and inspect read-only pendingHumanApprovals (human-only; never call reply on them). Filter by requestId. Use full:true for clipped messages. Requests remain pending until resolved."),
    ("reply", r#"Use requestId from inbox. Send message and/or files, or choose by 1-based index, full option text, or unambiguous bare label with options:["1"]. For multiple questions (required for multi-question native prompts) use {"action":"reply","requestId":"req_1","answers":[{"question":1,"options":["1","2"],"text":"details"},{"question":2,"text":"other"}]}. For whats_next set approveEnd:true to finish or send new instructions in message. To hand off to a human use escalate:"reason" alone. On requestClosed check reason and refresh inbox; human-only confirmations return permissionApprovalHumanOnly."#),
    ("adopt", "Supervise target. The human may be asked to confirm."),
    ("detach", "Release supervision of target and return pending requests to the human. Does not close the child process or free the parent's child-quota slot, and cancels scheduled auto-close (approvedEnd); use close to shut down a finished spawned child."),
    ("close", "Close a spawned child by target. Use force:true only after confirmation. Eligible Rex children auto-close by default 10 minutes after completing a turn approved with approveEnd:true (--approve-end). Reuse idle children with send and idleOnly:true (send --idle-only)."),
    ("history", "Review deliveries with optional session and limit. Check history before repeating a send whose outcome is unknown."),
    ("dock", "Reopen the child-session dock in this Rex tab."),
];

fn help(topic: Option<&str>) -> Result<String, McpError> {
    let mut text = String::from("Target is kind:session_id, kind:prefix, a unique prefix from list, askhuman://agent/<kind>:<id>, or a full [label](askhuman://agent/<kind>:<id>) link. When mentioning a session to a human, paste the `ref` field from list/spawn/inbox/read verbatim. For one action use {\"action\":\"help\",\"topic\":\"send\"}.");
    for (name, detail) in HELP {
        if topic.is_none_or(|t| t == *name) {
            text.push_str(&format!("\n{name}: {detail}"));
            if matches!(*name, "list" | "read") {
                text.push_str(" An ended session may still wake. Check canWake, then use send with dryRun:true (CLI send --dry-run) to verify delivery and permissions.");
            }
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
    pub(super) fn input_schema() -> std::sync::Arc<rmcp::model::JsonObject> {
        let mut schema = rmcp::handler::server::common::schema_for_input::<Self>()
            .expect("agents input is an object");
        // MCP already defaults to JSON Schema 2020-12.
        std::sync::Arc::make_mut(&mut schema).remove("$schema");
        schema
    }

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
                permission_omitted: self.permission.is_none(),
                permission: self
                    .permission
                    .as_deref()
                    .map(|value| SpawnPermission::parse(value).ok_or("invalid permission"))
                    .transpose()?
                    .unwrap_or_default(),
                placement: self
                    .placement
                    .map(|v| crate::config::RexPlacementMode::parse(&v).ok_or("invalid placement"))
                    .transpose()?,
                keep_open: self.keep_open.unwrap_or_default(),
                detached: self.detached.unwrap_or_default(),
            },
            AgentsAction::Inbox => CollabAction::Inbox {
                request_id: self.request_id,
                full: self.full.unwrap_or_default(),
            },
            AgentsAction::Adopt => CollabAction::Adopt {
                target: required()?,
            },
            AgentsAction::Detach => CollabAction::Detach {
                target: required()?,
            },
            AgentsAction::Close => CollabAction::Close {
                target: required()?,
                force: self.force.unwrap_or(false),
            },
            AgentsAction::Reply => {
                let request_id = self
                    .request_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("requestId is required")?;
                let approve_end = self.approve_end.unwrap_or_default();
                if self.escalate.is_some()
                    && (approve_end || self.options.is_some() || self.answers.is_some())
                {
                    return Err("escalate conflicts with approveEnd, options and answers".into());
                }
                if self.escalate.as_ref().is_some_and(|s| s.trim().is_empty()) {
                    return Err("escalate requires a reason".into());
                }
                CollabAction::Reply {
                    request_id,
                    options: self.options.unwrap_or_default(),
                    answers: self
                        .answers
                        .unwrap_or_default()
                        .into_iter()
                        .map(|answer| ReplyQuestionAnswer {
                            question: answer.question,
                            options: answer.options.unwrap_or_default(),
                            text: answer.text,
                        })
                        .collect(),
                    message: self.message,
                    attachments: file_attachment::resolve(
                        self.files.as_deref().unwrap_or_default(),
                        Lang::En,
                    )?,
                    approve_end,
                    escalate: self.escalate,
                }
            }
            AgentsAction::History => CollabAction::History {
                session: self.session,
                limit,
            },
            AgentsAction::Dock => CollabAction::Dock,
            AgentsAction::Help => unreachable!(),
        })
    }
}

fn format_mcp_result(value: serde_json::Value) -> CallToolResult {
    if value["ok"] == false {
        return CallToolResult::error(vec![ContentBlock::text(value.to_string())]);
    }
    let mut blocks = vec![ContentBlock::text(value.to_string())];
    if let Some(approvals) = value["pendingHumanApprovals"]
        .as_array()
        .filter(|list| !list.is_empty())
    {
        let mut lines = vec![
            "Read-only human approvals pending (human-only; do NOT call agents(action=\"reply\") on these reqIds):".to_string(),
        ];
        for item in approvals {
            let req_id = item["reqId"].as_str().unwrap_or_default();
            let child_kind = item["childKind"].as_str().unwrap_or_default();
            let child_id = item["childSessionId"].as_str().unwrap_or_default();
            let short: String = child_id.chars().take(8).collect();
            let kind = item["kind"].as_str().unwrap_or_default();
            let tool = item["tool"].as_str().filter(|s| !s.is_empty());
            let tag = match tool {
                Some(tool) => format!("{kind}/{tool}"),
                None => kind.to_string(),
            };
            let title = item["title"].as_str().unwrap_or_default();
            let summary = item["summary"].as_str().unwrap_or_default();
            let mut line = format!("- {req_id}  {child_kind}:{short}  [{tag}]  {title}");
            if !summary.is_empty() && summary != title {
                line.push_str(&format!(" — {summary}"));
            }
            if let Some(child_ref) = item["childRef"].as_str().filter(|s| !s.is_empty()) {
                line.push_str(&format!("  Ref: {child_ref}"));
            }
            lines.push(line);
        }
        blocks.push(ContentBlock::text(lines.join("\n")));
    }
    CallToolResult::success(blocks)
}

impl AskServer {
    pub(super) async fn run_agents(
        &self,
        params: AgentsParams,
        context: &RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let writes = params.action.is_write();
        let guard = if writes {
            codex_thread_guard
        } else {
            silent_session_guard
        };
        if let Some(blocked) = guard(&context.meta, "agents") {
            return Ok(blocked);
        }
        let binding = self
            .resolve_binding(
                &context.meta,
                params.session_token.as_deref(),
                "agents",
                &todo_arguments_value(&params),
            )
            .await;
        let guard = if writes {
            delegated_child_guard
        } else {
            silent_binding_guard
        };
        if let Some(blocked) = guard(binding.as_ref(), "agents") {
            return Ok(blocked);
        }
        if params.action == AgentsAction::Help {
            return Ok(CallToolResult::success(vec![ContentBlock::text(help(
                params.topic.as_deref(),
            )?)]));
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
                Ok(value) => format_mcp_result(value),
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
    fn help_distinguishes_detach_from_close() {
        let detach = help(Some("detach")).unwrap();
        assert!(detach.contains("Does not close the child process"));
        assert!(detach.contains("or free the parent's child-quota slot"));
        assert!(detach.contains("cancels scheduled auto-close (approvedEnd)"));
        assert!(detach.contains("use close to shut down"));
        let close = help(Some("close")).unwrap();
        assert!(close.contains("Close a spawned child by target"));
    }

    #[test]
    fn issue45_read_and_list_explain_wake_preflight() {
        for topic in ["read", "list"] {
            let text = help(Some(topic)).unwrap();
            assert!(
                text.contains("canWake")
                    && text.contains("dryRun:true")
                    && text.contains("send --dry-run"),
                "{text}"
            );
        }
    }

    #[test]
    fn help_and_public_arguments_are_local_and_token_free() {
        let overview = help(None).unwrap();
        assert!(overview.contains("timeoutSecs"));
        assert!(overview.contains("askhuman://agent/<kind>:<id>"));
        assert!(overview.contains("paste the `ref` field"));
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
    fn spawn_preserves_omission_and_explicit_default() {
        for (input, omitted) in [
            (
                json!({"action":"spawn","agent":"codex","task":"review"}),
                true,
            ),
            (
                json!({"action":"spawn","agent":"codex","task":"review","permission":"default"}),
                false,
            ),
        ] {
            let params: AgentsParams = serde_json::from_value(input).unwrap();
            assert!(matches!(params.into_action(), Ok(CollabAction::Spawn {
                permission: SpawnPermission::AgentDefault, permission_omitted, ..
            }) if permission_omitted == omitted));
        }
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
    fn close_is_a_write_and_force_is_opt_in() {
        assert!(AgentsAction::Close.is_write());
        assert!(!AgentsAction::Read.is_write());
        for (input, force) in [
            (json!({"action":"close","target":"pi:a"}), false),
            (json!({"action":"close","target":"pi:a","force":true}), true),
        ] {
            let params: AgentsParams = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(todo_arguments_value(&params), input);
            assert_eq!(
                params.into_action().unwrap(),
                CollabAction::Close {
                    target: "pi:a".into(),
                    force,
                }
            );
        }
    }

    #[test]
    fn supervision_actions_use_the_shared_wire_types() {
        let action = |input| {
            serde_json::from_value::<AgentsParams>(input)
                .unwrap()
                .into_action()
                .unwrap()
        };
        for topic in ["inbox", "reply", "adopt", "detach", "close", "dock"] {
            assert!(help(Some(topic)).unwrap().contains(topic));
        }
        assert_eq!(action(json!({"action":"dock"})), CollabAction::Dock);
        assert_eq!(
            action(json!({"action":"inbox","requestId":"r","full":true})),
            CollabAction::Inbox {
                request_id: Some("r".into()),
                full: true
            }
        );
        assert_eq!(
            action(json!({"action":"adopt","target":"pi:a"})),
            CollabAction::Adopt {
                target: "pi:a".into()
            }
        );
        assert_eq!(
            action(json!({"action":"detach","target":"pi:a"})),
            CollabAction::Detach {
                target: "pi:a".into()
            }
        );
        let input = json!({"action":"reply","requestId":"r","answers":[{"question":1,"options":["2"]},{"question":2,"text":"other"}],"message":"notes"});
        let params = serde_json::from_value::<AgentsParams>(input.clone()).unwrap();
        assert_eq!(todo_arguments_value(&params), input);
        assert_eq!(
            action(input),
            CollabAction::Reply {
                request_id: "r".into(),
                options: vec![],
                answers: vec![
                    ReplyQuestionAnswer {
                        question: 1,
                        options: vec!["2".into()],
                        text: None
                    },
                    ReplyQuestionAnswer {
                        question: 2,
                        options: vec![],
                        text: Some("other".into())
                    },
                ],
                message: Some("notes".into()),
                attachments: vec![],
                approve_end: false,
                escalate: None,
            }
        );
        assert!(matches!(
            action(json!({"action":"reply","requestId":"r","approveEnd":true})),
            CollabAction::Reply {
                approve_end: true,
                ..
            }
        ));
        assert!(
            matches!(action(json!({"action":"reply","requestId":"r","escalate":"review"})),CollabAction::Reply { escalate:Some(reason),.. } if reason=="review")
        );
    }

    #[test]
    fn rejects_missing_or_conflicting_arguments() {
        for input in [
            json!({"action":"spawn","agent":"pi","task":" "}),
            json!({"action":"spawn","agent":"pi","task":"review","permission":"bad"}),
            json!({"action":"adopt"}),
            json!({"action":"detach","target":" "}),
            json!({"action":"close"}),
            json!({"action":"close","target":" ","force":true}),
            json!({"action":"reply","message":"hello"}),
            json!({"action":"reply","requestId":"r","escalate":" "}),
            json!({"action":"reply","requestId":"r","escalate":"ask","options":["1"]}),
            json!({"action":"reply","requestId":"r","escalate":"ask","approveEnd":true}),
            json!({"action":"reply","requestId":"r","escalate":"ask","answers":[{"question":1}]}),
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

    #[test]
    fn mcp_inbox_result_appends_read_only_human_approvals_warning_and_keeps_json_first() {
        let payload = json!({
            "ok": true,
            "items": [],
            "notices": [],
            "pendingHumanApprovals": [{
                "reqId": "confirm-42",
                "kind": "permission",
                "tool": "Bash",
                "title": "Allow Bash?",
                "summary": "Run tests",
                "childKind": "claude",
                "childSessionId": "child-abcdef01",
                "childRef": "[Worker](askhuman://agent/claude:child-ab)",
                "createdAt": 123
            }]
        });
        let result = format_mcp_result(payload.clone());
        assert_eq!(result.is_error, Some(false));
        assert_eq!(result.content.len(), 2);
        let first = result.content[0].as_text().unwrap().text.as_str();
        let parsed: serde_json::Value = serde_json::from_str(first).unwrap();
        assert_eq!(parsed, payload);
        let second = result.content[1].as_text().unwrap().text.as_str();
        assert!(
            second.contains("do NOT call agents(action=\"reply\")"),
            "{second}"
        );
        assert!(second.contains("confirm-42"), "{second}");
        assert!(second.contains("[permission/Bash]"), "{second}");

        let empty = format_mcp_result(json!({
            "ok": true,
            "items": [],
            "notices": [],
            "pendingHumanApprovals": []
        }));
        assert_eq!(empty.content.len(), 1);

        let err = format_mcp_result(json!({
            "ok": false,
            "code": "permissionApprovalHumanOnly",
            "requestId": "confirm-42"
        }));
        assert_eq!(err.is_error, Some(true));
        assert!(help(Some("inbox"))
            .unwrap()
            .contains("pendingHumanApprovals"));
        assert!(help(Some("reply"))
            .unwrap()
            .contains("permissionApprovalHumanOnly"));
        assert!(help(Some("wait")).unwrap().contains("humanApproval"));
    }
}
