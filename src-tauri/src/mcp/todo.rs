//! The MCP `todo` tool: the project's todo queue as one tool with an `action`
//! (docs/specs/todo-collaboration.md D2), plus the four tools it replaces.
//!
//! `todo_add`, `todo_list`, `todo_update` and `todo_complete` stay callable under their old names
//! but are no longer listed (`UNLISTED_TOOLS` in `ask.rs`, the same way the old `whats_next` tool
//! is kept): sessions that learned them keep working. Every one of them ends up in
//! [`AskServer::run_todo`], which hands the request to the command layer (`crate::todo_command`), so
//! the rules live in one place whichever name the call came in under.

use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ask::{
    codex_thread_guard, delegated_child_guard, silent_binding_guard, silent_session_guard,
    AskOption, AskServer,
};
use crate::todo_command::{
    self, AttachmentRef, Caller, TodoAction, TodoError, TodoOutcome, TodoRef, TodoRequest,
};
use crate::todos::{Actor, AskedOption};

/// The description of the `todo` tool (what the Agent reads in `tools/list`).
pub(super) const TODO_DESCRIPTION: &str = "Manage the todo queue of the current project: tasks the human saved to \
pick up later (they appear as choices at the end-of-task handoff, in the Todos window and in IM). Pick an `action`: \
`list` shows the pending todos with their stable ids, status, origin and attachments; `get` shows one todo in full, \
with its thread and what its attachments hold (`todoId`); `add` appends a todo (`text`, optional `files` to attach); `update` attaches `files` to a \
todo or removes `removeAttachmentIds` from it (`todoId`); `claim` takes a todo you are going to work on so no other \
agent does (`todoId`); `release` gives a claimed todo back (`todoId`); `note` writes progress or a result on a todo's \
thread (`todoId`, `text`, optional `files`); `ask_later` leaves the human a question on a todo without waiting for \
the answer (`todoId`, `text`, optional `options`); `done` marks a todo complete (`todoId`); `help` explains the \
actions and topics such as `threads` (optional `topic`). `todoId` accepts an ID or a todo link. Add a \
todo only when the human asked to record a deferred task or accepted a concrete suggestion for later, and attach \
files only when they asked for it; never use todos for your own work plan. Use `update` only when the human \
explicitly asks to attach or remove files; you can remove only attachments an agent added. `claim` a todo before \
you work on it and `done` it once you finished the work; never claim or complete a reminder meant for the human \
(one marked `status: reminder for the human` is refused) or a todo another agent holds. A todo waiting for the \
human's answer cannot be claimed; read its thread with `get`. Mention a todo to the human by pasting its `ref` \
link (`[label](askhuman://todo/<id>)`). Both `get` and `claim` return the details, thread and attachments. A completed todo moves to the execution history, \
where the human can restore it. Uses the trusted native session's project when available, otherwise the MCP \
server's cwd (git root).";

/// Input of the `todo` tool. Which fields matter depends on the `action`; the rest are ignored.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoParams {
    /// What to do: `list`, `get`, `add`, `update`, `claim`, `release`, `note`, `ask_later`, `done` or `help`.
    pub action: TodoAction,
    /// `add`: the todo as one concrete, executable sentence, ideally under 100 characters. `note`: the
    /// note. `ask_later`: the question.
    #[serde(default)]
    pub text: Option<String>,
    /// `add`, `update`, `note`: local files to attach, absolute or relative to the MCP server's working directory.
    /// Files up to 10 MiB are copied into managed storage; larger ones are kept as references.
    #[serde(default)]
    pub files: Option<Vec<String>>,
    /// All actions on one todo: its stable id, as returned by `list` or `add`.
    #[serde(default)]
    pub todo_id: Option<String>,
    /// `ask_later`: choices the human may pick from, as in `ask`.
    #[serde(default)]
    pub options: Option<Vec<AskOption>>,
    /// `update`: ids of attachments to remove from the todo; only attachments an agent added can be removed.
    #[serde(default)]
    pub remove_attachment_ids: Option<Vec<String>>,
    /// `help`: a topic to explain (`attachments`, `claims`, `threads`, `refs`); omit it for the overview of the actions.
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    pub(super) session_token: Option<String>,
}

// ===== The tools `todo` replaced =====

// Input for `todo_add` (project-scoped queue; same store as CLI `todo add`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoAddParams {
    /// Concise task text to append to the current project's todo queue.
    /// Prefer a single executable sentence, ideally under 100 characters.
    pub text: String,
    /// Optional local file paths to attach. Paths may be absolute or relative to the MCP
    /// server's working directory. Files up to 10 MiB are copied into managed storage;
    /// larger files are retained as references.
    #[serde(default)]
    pub files: Option<Vec<String>>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    pub(super) session_token: Option<String>,
}

// Publicly zero-argument input for `todo_list`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct TodoListParams {
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    pub(super) session_token: Option<String>,
}

// Input for stable-id attachment edits on an existing todo.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoUpdateParams {
    /// Stable todo UUID returned by `todo_add` or `todo_list`.
    pub todo_id: String,
    /// Local paths to append to this todo. Relative paths use the MCP server cwd.
    #[serde(default)]
    pub add_files: Option<Vec<String>>,
    /// Stable attachment UUIDs to remove from this todo.
    #[serde(default)]
    pub remove_attachment_ids: Option<Vec<String>>,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    pub(super) session_token: Option<String>,
}

// Input for `todo_complete`: one pending todo, selected by its stable id.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoCompleteParams {
    /// Stable todo UUID returned by `todo_add` or `todo_list`.
    pub todo_id: String,
    #[serde(default, rename = "__askhuman_session_token_v1")]
    #[schemars(skip)]
    pub(super) session_token: Option<String>,
}

impl From<TodoAddParams> for TodoParams {
    fn from(old: TodoAddParams) -> Self {
        Self {
            action: TodoAction::Add,
            text: Some(old.text),
            files: old.files,
            todo_id: None,
            options: None,
            remove_attachment_ids: None,
            topic: None,
            session_token: old.session_token,
        }
    }
}

impl From<TodoListParams> for TodoParams {
    fn from(old: TodoListParams) -> Self {
        Self {
            action: TodoAction::List,
            text: None,
            files: None,
            todo_id: None,
            options: None,
            remove_attachment_ids: None,
            topic: None,
            session_token: old.session_token,
        }
    }
}

impl From<TodoUpdateParams> for TodoParams {
    fn from(old: TodoUpdateParams) -> Self {
        Self {
            action: TodoAction::Update,
            text: None,
            files: old.add_files,
            todo_id: Some(old.todo_id),
            options: None,
            remove_attachment_ids: old.remove_attachment_ids,
            topic: None,
            session_token: old.session_token,
        }
    }
}

impl From<TodoCompleteParams> for TodoParams {
    fn from(old: TodoCompleteParams) -> Self {
        Self {
            action: TodoAction::Done,
            text: None,
            files: None,
            todo_id: Some(old.todo_id),
            options: None,
            remove_attachment_ids: None,
            topic: None,
            session_token: old.session_token,
        }
    }
}

/// The request the command layer runs for a call, or what is wrong with the call's arguments.
fn request_from(params: &TodoParams) -> Result<TodoRequest, TodoError> {
    let mut request = TodoRequest::new(params.action);
    request.text = params.text.clone();
    request.files = params.files.clone().unwrap_or_default();
    request.topic = params.topic.clone();
    if matches!(
        params.action,
        TodoAction::Get
            | TodoAction::Update
            | TodoAction::Claim
            | TodoAction::Release
            | TodoAction::Note
            | TodoAction::AskLater
            | TodoAction::Done
    ) {
        request.todo = params
            .todo_id
            .as_deref()
            .map(TodoRef::from_id)
            .transpose()?;
    }
    request.options = params
        .options
        .iter()
        .flatten()
        .map(|option| AskedOption::new(option.text.clone(), option.recommended))
        .collect();
    request.remove_attachments = params
        .remove_attachment_ids
        .iter()
        .flatten()
        .map(|id| AttachmentRef::Id(id.trim().to_string()))
        .collect();
    Ok(request)
}

/// Errors that say the call's arguments are wrong (the protocol's invalid-params error); the rest
/// are results of a well-formed call that did not go through, which the Agent reads as a tool error.
fn is_invalid_params(error: &TodoError) -> bool {
    matches!(
        error,
        TodoError::MissingText
            | TodoError::MissingNote
            | TodoError::MissingQuestion
            | TodoError::MissingTodo(_)
            | TodoError::NothingToUpdate
            | TodoError::InvalidTodoId(_)
            | TodoError::AmbiguousTodo { .. }
            | TodoError::AttachmentNotFound(_)
            | TodoError::Attachment(_)
    )
}

fn invalid(error: &TodoError) -> McpError {
    McpError::invalid_params(todo_command::error_text(error), None)
}

impl AskServer {
    /// Runs one call of the `todo` tool, or of a tool it replaced (`tool` is the name the call came in
    /// under, and `public_arguments` its arguments in that tool's own shape, which is what the Grok
    /// binding side channel fingerprints).
    pub(super) async fn run_todo(
        &self,
        tool: &'static str,
        public_arguments: Value,
        params: TodoParams,
        context: &RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        // Reading the queue changes nothing, so a delegated run may do it; the guards are for writes.
        let writes = params.action.writes();
        let guard = if writes {
            codex_thread_guard
        } else {
            silent_session_guard
        };
        if let Some(blocked) = guard(&context.meta, tool) {
            return Ok(blocked);
        }
        let request = request_from(&params).map_err(|error| invalid(&error))?;
        let binding = self
            .resolve_binding(
                &context.meta,
                params.session_token.as_deref(),
                tool,
                &public_arguments,
            )
            .await;
        let guard = if writes {
            delegated_child_guard
        } else {
            silent_binding_guard
        };
        if let Some(blocked) = guard(binding.as_ref(), tool) {
            return Ok(blocked);
        }
        // The family this server process runs under, for a call no hook bound to a session.
        let detected = crate::agents::detect::detect_invoking_agent();
        let actor = actor_for(binding.as_ref(), detected);
        let origin = binding
            .as_ref()
            .and_then(|binding| crate::agents::AgentKind::parse(&binding.agent_kind))
            .or(detected);
        let project = self.project_for_binding(binding).await;
        if project.is_empty() && request.action != TodoAction::Help {
            return Err(McpError::internal_error(
                "cannot determine project (cwd unavailable)",
                None,
            ));
        }
        let caller = Caller {
            project,
            actor,
            origin,
            cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
        };
        let (asked, result) = tokio::task::spawn_blocking(move || {
            let outcome = todo_command::execute(&caller, &request);
            let asked = matches!(outcome, Ok(TodoOutcome::Asked { .. }));
            (asked, finish(outcome, &caller.actor))
        })
        .await
        .map_err(|error| McpError::internal_error(format!("{tool} task failed: {error}"), None))?;
        // The daemon is what puts a question left on a todo in front of the person (a card), so one has
        // to be running. Best effort: the question is on the thread whatever happens, and the next
        // daemon shows it.
        if asked {
            let _ = crate::client::ensure_running().await;
        }
        result
    }
}

/// The Agent behind an MCP call: the session the trusted hook (or the Grok side channel) bound it to,
/// otherwise the Agent family the server process runs under, otherwise just "an Agent": nobody but
/// an Agent calls an MCP tool.
fn actor_for(
    binding: Option<&crate::context_binding::AgentBinding>,
    detected: Option<crate::agents::AgentKind>,
) -> Actor {
    match binding {
        Some(binding) => Actor::Agent {
            agent_kind: binding.agent_kind.clone(),
            session_id: Some(binding.session_id.clone()).filter(|id| !id.trim().is_empty()),
        },
        None => Actor::Agent {
            agent_kind: detected
                .map(|kind| kind.as_str().to_string())
                .unwrap_or_else(|| "unknown".to_string()),
            session_id: None,
        },
    }
}

/// The largest image, and all the images of one result, that are handed over as images.
const INLINE_IMAGE_MAX_BYTES: u64 = 4 * 1024 * 1024;
const INLINE_IMAGES_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// The largest text file, and all the text files of one result, that are handed over as text.
const INLINE_TEXT_MAX_BYTES: u64 = 16 * 1024;
const INLINE_TEXTS_TOTAL_BYTES: u64 = 48 * 1024;

/// What of a todo's attachments goes in the result of `get` or `claim` beside the paths the text gives
/// (docs/specs/todo-collaboration.md I11): an image as an image (as `ask` hands back the human's
/// images), a small text file as text, in the order the todo lists them. A file that is missing, too
/// big, or neither stays a path: the Agent reads it there, or leaves it.
fn attachment_blocks(attachments: &[crate::todo_attachments::TodoAttachment]) -> Vec<ContentBlock> {
    use base64::Engine as _;
    let mut blocks = Vec::new();
    let (mut images, mut texts) = (0_u64, 0_u64);
    for attachment in attachments {
        let path = std::path::Path::new(&attachment.path);
        let size = match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata.len(),
            _ => continue,
        };
        let label = format!("`{}` (attachment id: {})", attachment.name, attachment.id);
        if let Some(mime) = super::ask::image_mime(path) {
            if size > INLINE_IMAGE_MAX_BYTES || images + size > INLINE_IMAGES_TOTAL_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            images += size;
            blocks.push(ContentBlock::text(format!("Attachment {label}:")));
            blocks.push(ContentBlock::image(
                base64::engine::general_purpose::STANDARD.encode(bytes),
                mime.to_string(),
            ));
        } else if size <= INLINE_TEXT_MAX_BYTES && texts + size <= INLINE_TEXTS_TOTAL_BYTES {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            // Text is what decodes as text and has no NUL: anything else is a file for a tool to open.
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            if text.contains('\0') {
                continue;
            }
            texts += size;
            blocks.push(ContentBlock::text(format!(
                "Contents of attachment {label}:\n{text}"
            )));
        }
    }
    blocks
}

fn finish(
    outcome: Result<TodoOutcome, TodoError>,
    viewer: &Actor,
) -> Result<CallToolResult, McpError> {
    match outcome {
        Ok(outcome) => {
            let mut blocks = vec![ContentBlock::text(todo_command::render_text(
                &outcome, viewer,
            ))];
            // A sandboxed Agent may have no way to open the paths itself (I11).
            let attachments = match &outcome {
                TodoOutcome::Got { entry, .. } | TodoOutcome::Claimed { entry, .. } => {
                    entry.attachments.as_slice()
                }
                TodoOutcome::GotCompleted { entry } => entry.attachments.as_slice(),
                _ => &[],
            };
            blocks.extend(attachment_blocks(attachments));
            Ok(CallToolResult::success(blocks))
        }
        Err(error) if is_invalid_params(&error) => Err(invalid(&error)),
        Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(
            todo_command::error_text(&error),
        )])),
    }
}

/// The keys a `todo` call may carry, for the hooks that check the shape of a call before they bind a
/// session to it (`agents::context_recovery`). Kept in step with [`TodoParams`] by a test.
pub(crate) const TODO_PARAM_KEYS: &[&str] = &[
    "action",
    "text",
    "files",
    "todoId",
    "options",
    "removeAttachmentIds",
    "topic",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo_attachments::TodoAttachment;
    use crate::todos::TodoEntry;
    use serde_json::json;

    fn params(value: Value) -> TodoParams {
        serde_json::from_value(value).expect("valid todo params")
    }

    #[test]
    fn the_known_keys_are_the_fields_of_the_params() {
        let schema = serde_json::to_value(schemars::schema_for!(TodoParams)).unwrap();
        let mut in_schema: Vec<&str> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        in_schema.sort_unstable();
        let mut known = TODO_PARAM_KEYS.to_vec();
        known.sort_unstable();
        assert_eq!(in_schema, known);
        assert_eq!(schema["required"], json!(["action"]));
        // The session token is plumbing, never part of what the Agent sees.
        assert!(!schema.to_string().contains("askhuman_session"));
    }

    #[test]
    fn the_schema_is_flat_with_the_actions_listed() {
        let schema = serde_json::to_value(schemars::schema_for!(TodoParams)).unwrap();
        assert!(
            schema.get("$defs").is_none(),
            "inline: some hosts cannot follow $ref"
        );
        assert_eq!(
            schema["properties"]["action"]["enum"],
            json!([
                "list",
                "get",
                "add",
                "update",
                "claim",
                "release",
                "note",
                "ask_later",
                "done",
                "help"
            ])
        );
    }

    #[test]
    fn an_old_tool_call_becomes_the_same_request_as_the_new_one() {
        let id = "5f3c9a1e-0000-4000-8000-000000000001";
        let old: TodoParams = TodoUpdateParams {
            todo_id: id.into(),
            add_files: Some(vec!["a.txt".into()]),
            remove_attachment_ids: Some(vec!["att-1".into()]),
            session_token: None,
        }
        .into();
        let new = params(json!({
            "action": "update", "todoId": id, "files": ["a.txt"], "removeAttachmentIds": ["att-1"]
        }));
        let (old, new) = (request_from(&old).unwrap(), request_from(&new).unwrap());
        assert_eq!(old.action, new.action);
        assert_eq!(old.todo, new.todo);
        assert_eq!(old.files, new.files);
        assert_eq!(old.remove_attachments, new.remove_attachments);

        let list: TodoParams = TodoListParams::default().into();
        assert_eq!(list.action, TodoAction::List);
        let done: TodoParams = TodoCompleteParams {
            todo_id: id.into(),
            session_token: None,
        }
        .into();
        assert_eq!(
            request_from(&done).unwrap().todo,
            Some(TodoRef::Id(id.into()))
        );
        let add: TodoParams = TodoAddParams {
            text: "later".into(),
            files: None,
            session_token: None,
        }
        .into();
        assert_eq!(request_from(&add).unwrap().text.as_deref(), Some("later"));
    }

    #[test]
    fn a_retired_auto_flag_is_ignored_wherever_it_comes_from() {
        // Old rule files still tell an Agent about `auto`; the call must not fail on it.
        let new = params(json!({"action": "add", "text": "later", "auto": true}));
        assert_eq!(new.text.as_deref(), Some("later"));
        let old: TodoAddParams =
            serde_json::from_value(json!({"text": "later", "auto": true})).unwrap();
        assert_eq!(old.text, "later");
    }

    #[test]
    fn a_malformed_todo_id_is_an_argument_error_and_an_unknown_one_is_not() {
        let bad = request_from(&params(json!({"action": "done", "todoId": "3"}))).unwrap_err();
        assert!(is_invalid_params(&bad));
        let id = "5f3c9a1e-0000-4000-8000-000000000001";
        let unknown = TodoError::TodoNotFound(id.into());
        assert!(!is_invalid_params(&unknown));
        // Ids are only read for the actions that work on one todo.
        let listing = request_from(&params(json!({"action": "list", "todoId": "3"}))).unwrap();
        assert_eq!(listing.todo, None);
    }

    #[test]
    fn claiming_and_releasing_work_on_one_todo_named_by_its_id() {
        let id = "5f3c9a1e-0000-4000-8000-000000000001";
        for action in ["claim", "release"] {
            let request = request_from(&params(json!({"action": action, "todoId": id}))).unwrap();
            assert_eq!(request.todo, Some(TodoRef::Id(id.into())), "{action}");
            let missing = request_from(&params(json!({"action": action}))).unwrap();
            assert_eq!(missing.todo, None, "{action}");
        }
        assert!(TodoAction::Claim.writes() && TodoAction::Release.writes());
        assert!(!TodoAction::List.writes() && !TodoAction::Get.writes());
    }

    #[test]
    fn well_formed_calls_that_did_not_go_through_read_as_tool_errors() {
        let viewer = Actor::Human;
        let refused = finish(Err(TodoError::NotPending { index: 1 }), &viewer).unwrap();
        assert_eq!(refused.is_error, Some(true));
        // Holding back a todo is an answer, not a mistake in the call.
        for error in [
            TodoError::ReminderOnly { text: "x".into() },
            TodoError::ClaimedByOther {
                claim: crate::todos::Claim {
                    by: Actor::Human,
                    at_ms: 1,
                    lease_until_ms: 2,
                },
                action: TodoAction::Claim,
            },
        ] {
            assert!(!is_invalid_params(&error));
        }
        let wrong = finish(Err(TodoError::MissingText), &viewer).unwrap_err();
        assert_eq!(wrong.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    }

    #[test]
    fn an_mcp_caller_is_always_an_agent() {
        let bound = crate::context_binding::AgentBinding {
            agent_kind: "cursor".into(),
            session_id: "s-1".into(),
        };
        assert_eq!(
            actor_for(Some(&bound), None),
            Actor::Agent {
                agent_kind: "cursor".into(),
                session_id: Some("s-1".into())
            }
        );
        // Unbound: the family the process runs under, or no family, but never a person.
        assert_eq!(
            actor_for(None, Some(crate::agents::AgentKind::Codex)),
            Actor::Agent {
                agent_kind: "codex".into(),
                session_id: None
            }
        );
        assert!(actor_for(None, None).is_agent());
    }

    fn bytes(limit: u64) -> usize {
        usize::try_from(limit).unwrap()
    }

    fn stored(dir: &std::path::Path, name: &str, content: &[u8]) -> TodoAttachment {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        TodoAttachment {
            id: format!("id-{name}"),
            name: name.into(),
            size: content.len() as u64,
            is_image: false,
            source_path: path.to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            storage: crate::todo_attachments::TodoAttachmentStorage::Managed,
            thumbnail_path: None,
            source_modified_ms: None,
            added_by: None,
        }
    }

    fn json_of(blocks: &[ContentBlock]) -> Vec<Value> {
        blocks
            .iter()
            .map(|block| serde_json::to_value(block).unwrap())
            .collect()
    }

    #[test]
    fn an_agent_reads_small_text_files_and_images_from_the_result_of_get() {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let png = [0x89, b'P', b'N', b'G', 1, 2, 3];
        let attachments = [
            stored(dir.path(), "notes.txt", "hello\n你好".as_bytes()),
            stored(dir.path(), "shot.png", &png),
        ];
        let blocks = json_of(&attachment_blocks(&attachments));

        assert_eq!(blocks.len(), 3, "{blocks:?}");
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(
            blocks[0]["text"],
            "Contents of attachment `notes.txt` (attachment id: id-notes.txt):\nhello\n你好"
        );
        assert_eq!(blocks[1]["type"], "text");
        assert!(blocks[1]["text"]
            .as_str()
            .unwrap()
            .contains("`shot.png` (attachment id: id-shot.png)"));
        assert_eq!(blocks[2]["type"], "image");
        assert_eq!(blocks[2]["mimeType"], "image/png");
        assert_eq!(
            blocks[2]["data"],
            base64::engine::general_purpose::STANDARD.encode(png)
        );
    }

    #[test]
    fn what_cannot_be_shown_inline_is_left_to_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let mut gone = stored(dir.path(), "gone.txt", b"x");
        std::fs::remove_file(&gone.path).unwrap();
        gone.size = 1;
        let folder = dir.path().join("folder.txt");
        std::fs::create_dir(&folder).unwrap();
        let mut a_folder = stored(dir.path(), "placeholder.txt", b"x");
        a_folder.path = folder.to_string_lossy().into_owned();
        let attachments = [
            stored(
                dir.path(),
                "too-long.log",
                &vec![b'a'; bytes(INLINE_TEXT_MAX_BYTES) + 1],
            ),
            stored(dir.path(), "binary.dat", b"abc\0def"),
            stored(dir.path(), "latin.txt", &[b'o', 0xe9]),
            stored(
                dir.path(),
                "huge.png",
                &vec![1u8; bytes(INLINE_IMAGE_MAX_BYTES) + 1],
            ),
            gone,
            a_folder,
        ];
        assert!(attachment_blocks(&attachments).is_empty());
    }

    #[test]
    fn a_todo_with_many_files_does_not_flood_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let picture = vec![7u8; bytes(INLINE_IMAGE_MAX_BYTES) - 1];
        let pictures: Vec<TodoAttachment> = (0..4)
            .map(|n| stored(dir.path(), &format!("p{n}.png"), &picture))
            .collect();
        let shown = json_of(&attachment_blocks(&pictures));
        let images = shown
            .iter()
            .filter(|block| block["type"] == "image")
            .count();
        assert_eq!(
            images,
            bytes(INLINE_IMAGES_TOTAL_BYTES) / picture.len(),
            "{images}"
        );

        let page = vec![b'a'; bytes(INLINE_TEXT_MAX_BYTES)];
        let pages: Vec<TodoAttachment> = (0..5)
            .map(|n| stored(dir.path(), &format!("t{n}.txt"), &page))
            .collect();
        let shown = json_of(&attachment_blocks(&pages));
        assert_eq!(shown.len(), bytes(INLINE_TEXTS_TOTAL_BYTES) / page.len());
    }

    #[test]
    fn the_files_of_a_todo_follow_its_text_in_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let entry = TodoEntry {
            id: "t-1".into(),
            text: "read".into(),
            attachments: vec![stored(dir.path(), "a.txt", b"body")],
            ..Default::default()
        };
        let viewer = Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: None,
        };
        let outcome = TodoOutcome::Got {
            index: 1,
            entry,
            now_ms: 0,
        };
        let with = finish(Ok(outcome), &viewer).unwrap();
        let blocks = json_of(&with.content);
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        assert!(blocks[0]["text"].as_str().unwrap().contains("read"));
        assert!(blocks[1]["text"].as_str().unwrap().contains("body"));
    }

    #[test]
    fn completed_todos_inline_text_and_images_after_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let outcome = TodoOutcome::GotCompleted {
            entry: crate::todos::DoneTodoEntry {
                id: "t-1".into(),
                text: "read".into(),
                attachments: vec![
                    stored(dir.path(), "report.txt", b"report body"),
                    stored(dir.path(), "shot.png", b"image"),
                ],
                ..Default::default()
            },
        };
        let result = finish(Ok(outcome), &actor_for(None, None)).unwrap();
        let blocks = json_of(&result.content);
        assert_eq!(blocks.len(), 4);
        let record: Value = serde_json::from_str(blocks[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(record["status"], "completed");
        assert!(blocks[1]["text"].as_str().unwrap().contains("report body"));
        assert!(blocks[2]["text"].as_str().unwrap().contains("shot.png"));
        assert_eq!(blocks[3]["type"], "image");
        assert_eq!(blocks[3]["mimeType"], "image/png");
    }

    #[test]
    fn the_tool_description_names_every_action_and_the_rules_that_bind_an_agent() {
        for action in [
            "list",
            "get",
            "add",
            "update",
            "claim",
            "release",
            "note",
            "ask_later",
            "done",
            "help",
        ] {
            assert!(
                TODO_DESCRIPTION.contains(&format!("`{action}`")),
                "{action}"
            );
        }
        for rule in [
            "never use todos for your own work plan",
            "only attachments an agent added",
            "never claim or complete a reminder meant for the human",
            "or a todo another agent holds",
            "`todoId` accepts an ID or a todo link",
            "askhuman://todo/<id>",
        ] {
            assert!(TODO_DESCRIPTION.contains(rule), "{rule}");
        }
    }
}
