//! The todo command layer: what a caller can do with the project's todo queue, who may do it, and
//! what comes back (docs/specs/todo-collaboration.md §4.3).
//!
//! Every surface that acts for an Agent turns its input into a [`TodoRequest`] and runs it with
//! [`execute`]: the MCP `todo` tool (and the legacy `todo_*` tools, which stay callable) and the CLI
//! `AskHuman todo` verbs. What is allowed is decided here ([`authorize_removal`]), not in the
//! surfaces, so a rule holds on every route in. The result is data ([`TodoOutcome`], [`TodoError`]):
//! each surface words it for its reader ([`render_text`] and [`error_text`] for MCP, `cli::todo_cmd`
//! for the terminal).
//!
//! The desktop window, the phone and IM still call `todos.rs` directly. They are people's surfaces
//! and have no rules to apply yet; they join when completion starts to record who did it.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::agents::AgentKind;
use crate::i18n::Lang;
use crate::todo_attachments::{TodoAttachment, TodoAttachmentStorage};
use crate::todos::{self, Actor, AddError, TodoEntry, UpdateError};

// What a caller can ask of the queue. Plain comments, not docs: a doc comment would be copied into the
// MCP tool schema, where the tool description already says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
pub enum TodoAction {
    List,
    Get,
    Add,
    Update,
    Done,
    Help,
}

impl TodoAction {
    /// Whether the action changes the queue.
    pub fn writes(self) -> bool {
        matches!(self, Self::Add | Self::Update | Self::Done)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Get => "get",
            Self::Add => "add",
            Self::Update => "update",
            Self::Done => "done",
            Self::Help => "help",
        }
    }
}

/// Shortest leading part of a todo id the CLI accepts: fewer characters match too many todos by
/// accident (and a short run of digits is a todo number anyway).
const MIN_ID_PREFIX_LEN: usize = 4;

/// How a request names one todo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TodoRef {
    /// A full todo id.
    Id(String),
    /// A 1-based position in the pending queue (`todo list`). The CLI only: positions shift whenever
    /// somebody completes or removes a todo, which an id never does.
    Index(usize),
    /// The first characters of a todo id. The CLI only.
    Prefix(String),
}

impl TodoRef {
    /// The MCP form: a full todo id, which stays valid while the queue changes.
    pub fn from_id(raw: &str) -> Result<Self, TodoError> {
        let raw = raw.trim();
        uuid::Uuid::parse_str(raw)
            .map(|id| Self::Id(id.hyphenated().to_string()))
            .map_err(|_| TodoError::InvalidTodoId(raw.to_string()))
    }

    /// The terminal form: a number is a position in `todo list`; anything else is a todo id or the
    /// start of one.
    pub fn from_cli(raw: &str) -> Result<Self, TodoError> {
        let raw = raw.trim();
        if let Ok(index) = raw.parse::<usize>() {
            return Ok(Self::Index(index));
        }
        if let Ok(id) = uuid::Uuid::parse_str(raw) {
            return Ok(Self::Id(id.hyphenated().to_string()));
        }
        let prefix = raw.to_ascii_lowercase();
        if prefix.len() >= MIN_ID_PREFIX_LEN
            && prefix.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        {
            return Ok(Self::Prefix(prefix));
        }
        Err(TodoError::TodoNotFound(raw.to_string()))
    }

    fn describe(&self) -> String {
        match self {
            Self::Id(id) => id.clone(),
            Self::Index(index) => index.to_string(),
            Self::Prefix(prefix) => prefix.clone(),
        }
    }
}

/// How a request names one attachment of a todo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentRef {
    /// A stable attachment id.
    Id(String),
    /// A 1-based position in the todo's attachment list. The CLI only.
    Number(usize),
}

/// One request to the queue, as every surface builds it.
#[derive(Debug, Clone)]
pub struct TodoRequest {
    pub action: TodoAction,
    /// `add`: the todo text.
    pub text: Option<String>,
    /// `add` and `update`: local files to attach (relative paths resolve against [`Caller::cwd`]).
    pub files: Vec<String>,
    /// `get`, `update`, `done`: the todo the action works on.
    pub todo: Option<TodoRef>,
    /// `update`: attachments to take off the todo.
    pub remove_attachments: Vec<AttachmentRef>,
    /// `help`: the topic to explain.
    pub topic: Option<String>,
}

impl TodoRequest {
    pub fn new(action: TodoAction) -> Self {
        Self {
            action,
            text: None,
            files: Vec::new(),
            todo: None,
            remove_attachments: Vec::new(),
            topic: None,
        }
    }
}

/// Who is asking, and from where: everything [`execute`] needs besides the request.
#[derive(Debug, Clone)]
pub struct Caller {
    /// Key of the project whose queue the action works on (its git root).
    pub project: String,
    pub actor: Actor,
    /// The Agent family recorded as the origin of a todo this caller adds.
    pub origin: Option<AgentKind>,
    /// Relative file paths in the request resolve against this directory.
    pub cwd: PathBuf,
}

/// What a request came to.
#[derive(Debug, Clone)]
pub enum TodoOutcome {
    Listed {
        entries: Vec<TodoEntry>,
    },
    Got {
        /// 1-based position in the pending queue.
        index: usize,
        entry: TodoEntry,
    },
    Added {
        index: usize,
        entry: TodoEntry,
    },
    Updated {
        index: usize,
        entry: TodoEntry,
    },
    Done {
        index: usize,
        entry: TodoEntry,
    },
    Help {
        topic: Option<String>,
    },
}

/// Why a request did not go through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TodoError {
    /// `add` without text.
    MissingText,
    /// An action that works on one todo got none.
    MissingTodo(TodoAction),
    /// `update` with nothing to attach or remove.
    NothingToUpdate,
    /// The todo id is malformed (MCP callers must pass a full id).
    InvalidTodoId(String),
    /// No pending todo matches the reference.
    TodoNotFound(String),
    /// The start of an id that fits several todos.
    AmbiguousTodo {
        prefix: String,
        matches: Vec<String>,
    },
    /// A removal names an attachment that is not on the todo.
    AttachmentNotFound(String),
    /// The caller may not do this.
    Denied(Denial),
    /// A file to attach could not be prepared.
    Attachment(String),
    /// `done` on a todo that was completed or removed between reading the queue and committing;
    /// `index` is the position it had when it was read.
    NotPending { index: usize },
    /// The todo changed while the action ran.
    Conflict,
    /// The queue could not be written.
    Persist,
    /// Anything else the storage layer reported.
    Other(String),
}

/// A rule the caller ran into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Denial {
    /// An Agent may remove only attachments an Agent added (D21): the others were put there by a
    /// person, who is the one to take them off.
    NotYourAttachment { name: String, id: String },
}

impl std::fmt::Display for TodoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&error_text(self))
    }
}

/// Where the queue lives. [`Store::account`] is the real one; tests point a store at a temp directory.
pub struct Store {
    path: PathBuf,
    lock: PathBuf,
    /// Cap of the execution history (`0` stops recording), the setting `todo_history_limit`.
    history_limit: usize,
}

impl Store {
    /// The account's own queue.
    pub fn account() -> Self {
        Self {
            path: todos::todos_file(),
            lock: todos::todos_lock(),
            history_limit: crate::config::AppConfig::load_without_secrets()
                .general
                .todo_history_limit as usize,
        }
    }

    #[cfg(test)]
    pub fn at(path: &std::path::Path, lock: &std::path::Path, history_limit: usize) -> Self {
        Self {
            path: path.to_path_buf(),
            lock: lock.to_path_buf(),
            history_limit,
        }
    }
}

/// Runs a request against the account's queue.
pub fn execute(caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    if request.action != TodoAction::Help {
        // iCloud todo sync: a worktree that has none of its todos yet gets them before anything reads.
        crate::todo_sync::service::before_read(&caller.project);
    }
    execute_in(&Store::account(), caller, request)
}

/// Runs a request against `store`.
pub fn execute_in(
    store: &Store,
    caller: &Caller,
    request: &TodoRequest,
) -> Result<TodoOutcome, TodoError> {
    match request.action {
        TodoAction::Help => Ok(TodoOutcome::Help {
            topic: request.topic.clone(),
        }),
        TodoAction::List => Ok(TodoOutcome::Listed {
            entries: todos::list_at(&store.path, &caller.project),
        }),
        TodoAction::Get => {
            let entries = todos::list_at(&store.path, &caller.project);
            let (index, entry) = resolve(&entries, required_todo(request)?)?;
            Ok(TodoOutcome::Got {
                index,
                entry: entry.clone(),
            })
        }
        TodoAction::Add => add(store, caller, request),
        TodoAction::Update => update(store, caller, request),
        TodoAction::Done => done(store, caller, request),
    }
}

fn required_todo(request: &TodoRequest) -> Result<&TodoRef, TodoError> {
    request
        .todo
        .as_ref()
        .ok_or(TodoError::MissingTodo(request.action))
}

/// The record a caller's attachments carry: only an Agent is recorded, a person is the default.
fn provenance(actor: &Actor) -> Option<&Actor> {
    actor.is_agent().then_some(actor)
}

fn add(store: &Store, caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    let text = request.text.as_deref().unwrap_or("").trim();
    if text.is_empty() {
        return Err(TodoError::MissingText);
    }
    let entry = todos::add_with_attachments_at(
        &store.path,
        &store.lock,
        &caller.project,
        text,
        caller.origin.map(AgentKind::as_str),
        provenance(&caller.actor),
        &request.files,
        &caller.cwd,
    )
    .map_err(|error| match error {
        AddError::EmptyInput => TodoError::MissingText,
        AddError::Persist => TodoError::Persist,
        AddError::Attachment(message) => TodoError::Attachment(message),
    })?;
    // Never report an index for an entry that is not readable back.
    let Some(index) = todos::list_at(&store.path, &caller.project)
        .iter()
        .position(|candidate| candidate.id == entry.id)
        .map(|position| position + 1)
    else {
        return Err(TodoError::Persist);
    };
    Ok(TodoOutcome::Added { index, entry })
}

fn update(store: &Store, caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    let reference = required_todo(request)?;
    if request.files.is_empty() && request.remove_attachments.is_empty() {
        return Err(TodoError::NothingToUpdate);
    }
    let entries = todos::list_at(&store.path, &caller.project);
    let (index, entry) = resolve(&entries, reference)?;
    let remove_ids = attachment_ids(entry, &request.remove_attachments)?;
    authorize_removal(&caller.actor, entry, &remove_ids)?;
    let updated = todos::update_attachment_ids_at(
        &store.path,
        &store.lock,
        &caller.project,
        &entry.id,
        &request.files,
        &remove_ids,
        provenance(&caller.actor),
        &caller.cwd,
    )
    .map_err(|error| match error {
        UpdateError::NotFound => TodoError::TodoNotFound(reference.describe()),
        // The checks above found the attachments on the todo, so one that is gone now was removed by
        // somebody else in between.
        UpdateError::UnknownAttachment | UpdateError::Conflict => TodoError::Conflict,
        UpdateError::Persist => TodoError::Persist,
        UpdateError::Attachment(message) => TodoError::Attachment(message),
        UpdateError::EmptyText => TodoError::Other(error.to_string()),
    })?;
    Ok(TodoOutcome::Updated {
        index,
        entry: updated,
    })
}

fn done(store: &Store, caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    let reference = required_todo(request)?;
    let entries = todos::list_at(&store.path, &caller.project);
    let (index, entry) = resolve(&entries, reference)?;
    let taken = todos::take_checked_at(
        &store.path,
        &store.lock,
        &caller.project,
        std::slice::from_ref(&entry.id),
        store.history_limit,
    )
    .map_err(|_| TodoError::Persist)?;
    let entry = taken
        .into_iter()
        .next()
        .ok_or(TodoError::NotPending { index })?;
    Ok(TodoOutcome::Done { index, entry })
}

/// Finds the todo a reference names, with its 1-based position.
fn resolve<'a>(
    entries: &'a [TodoEntry],
    reference: &TodoRef,
) -> Result<(usize, &'a TodoEntry), TodoError> {
    match reference {
        TodoRef::Id(id) => entries
            .iter()
            .position(|entry| entry.id.eq_ignore_ascii_case(id))
            .map(|position| (position + 1, &entries[position]))
            .ok_or_else(|| TodoError::TodoNotFound(reference.describe())),
        TodoRef::Index(index) => index
            .checked_sub(1)
            .and_then(|position| entries.get(position))
            .map(|entry| (*index, entry))
            .ok_or_else(|| TodoError::TodoNotFound(reference.describe())),
        TodoRef::Prefix(prefix) => {
            let matches: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.id.to_ascii_lowercase().starts_with(prefix.as_str()))
                .map(|(position, _)| position)
                .collect();
            match matches.as_slice() {
                [] => Err(TodoError::TodoNotFound(reference.describe())),
                [position] => Ok((position + 1, &entries[*position])),
                several => Err(TodoError::AmbiguousTodo {
                    prefix: prefix.clone(),
                    matches: several
                        .iter()
                        .map(|position| entries[*position].id.clone())
                        .collect(),
                }),
            }
        }
    }
}

/// The ids of the attachments a request takes off `entry`, each checked to be on it.
fn attachment_ids(
    entry: &TodoEntry,
    references: &[AttachmentRef],
) -> Result<Vec<String>, TodoError> {
    let mut ids: Vec<String> = Vec::new();
    for reference in references {
        let id = match reference {
            AttachmentRef::Id(id) => entry
                .attachments
                .iter()
                .find(|attachment| attachment.id.eq_ignore_ascii_case(id))
                .map(|attachment| attachment.id.clone())
                .ok_or_else(|| TodoError::AttachmentNotFound(id.clone()))?,
            AttachmentRef::Number(number) => number
                .checked_sub(1)
                .and_then(|position| entry.attachments.get(position))
                .map(|attachment| attachment.id.clone())
                .ok_or_else(|| TodoError::AttachmentNotFound(number.to_string()))?,
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The rule for taking attachments off a todo (D21): a person may remove any; an Agent only those an
/// Agent added. An attachment with no record (every one stored before the record existed) counts as a
/// person's, so the rule errs on the side of keeping what a person may have put there.
pub fn authorize_removal(
    actor: &Actor,
    entry: &TodoEntry,
    attachment_ids: &[String],
) -> Result<(), TodoError> {
    if !actor.is_agent() {
        return Ok(());
    }
    for id in attachment_ids {
        let Some(attachment) = entry
            .attachments
            .iter()
            .find(|candidate| &candidate.id == id)
        else {
            continue;
        };
        if !attachment.added_by.as_ref().is_some_and(Actor::is_agent) {
            return Err(TodoError::Denied(Denial::NotYourAttachment {
                name: attachment.name.clone(),
                id: attachment.id.clone(),
            }));
        }
    }
    Ok(())
}

// ===== Wording for MCP and Agents =====

/// The text of an outcome for an Agent reading it through MCP. `viewer` is who reads it: an Agent also
/// learns which attachments it may remove.
pub fn render_text(outcome: &TodoOutcome, viewer: &Actor) -> String {
    match outcome {
        TodoOutcome::Listed { entries, .. } => render_list(entries, viewer),
        TodoOutcome::Got { index, entry } => render_entry(*index, entry, viewer),
        TodoOutcome::Added { index, entry } => format!(
            "Added todo #{index} (id: {}): {}{}",
            entry.id,
            entry.text,
            attachment_ids_summary(&entry.attachments)
        ),
        TodoOutcome::Updated { entry, .. } => format!(
            "Updated todo {}: {} attachment(s){}",
            entry.id,
            entry.attachments.len(),
            attachment_ids_summary(&entry.attachments)
        ),
        TodoOutcome::Done { entry, .. } => {
            format!("Completed todo (id: {}): {}", entry.id, entry.text)
        }
        TodoOutcome::Help { topic } => help_text(topic.as_deref(), Lang::En),
    }
}

fn attachment_ids_summary(attachments: &[TodoAttachment]) -> String {
    if attachments.is_empty() {
        return String::new();
    }
    let items = attachments
        .iter()
        .map(|attachment| format!("{} (id: {})", attachment.name, attachment.id))
        .collect::<Vec<_>>()
        .join(", ");
    format!("; attachments: {items}")
}

fn render_list(entries: &[TodoEntry], viewer: &Actor) -> String {
    if entries.is_empty() {
        return "No pending todos for this project.".to_string();
    }
    let mut lines = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        let origin = entry
            .agent_kind
            .as_deref()
            .map(|kind| format!(", origin: {kind}"))
            .unwrap_or_default();
        lines.push(format!(
            "{}. {} (todo id: {}{origin})",
            position + 1,
            entry.text,
            entry.id
        ));
        for attachment in &entry.attachments {
            lines.push(attachment_line(attachment, viewer));
        }
    }
    lines.join("\n")
}

fn render_entry(index: usize, entry: &TodoEntry, viewer: &Actor) -> String {
    let mut lines = vec![
        format!("Todo #{index} (id: {})", entry.id),
        entry.text.clone(),
    ];
    if let Some(kind) = entry.agent_kind.as_deref() {
        lines.push(format!("Origin: {kind}"));
    }
    if entry.created_at_ms > 0 {
        if let Some(stamp) = i64::try_from(entry.created_at_ms / 1000)
            .ok()
            .and_then(crate::local_time::absolute)
        {
            lines.push(format!("Added: {stamp}"));
        }
    }
    if entry.attachments.is_empty() {
        lines.push("Attachments: none".to_string());
    } else {
        lines.push("Attachments:".to_string());
        for attachment in &entry.attachments {
            lines.push(attachment_line(attachment, viewer));
        }
    }
    lines.join("\n")
}

fn attachment_line(attachment: &TodoAttachment, viewer: &Actor) -> String {
    let storage = match attachment.storage {
        TodoAttachmentStorage::Managed => "managed",
        TodoAttachmentStorage::Reference => "reference",
    };
    // An Agent is told which attachments are its to remove (D21), so it does not have to find out by
    // being refused.
    let removable = if viewer.is_agent() {
        format!(
            ", removable: {}",
            attachment.added_by.as_ref().is_some_and(Actor::is_agent)
        )
    } else {
        String::new()
    };
    format!(
        "   - {} (attachment id: {}, {} bytes, storage: {}, available: {}{})",
        attachment.name,
        attachment.id,
        attachment.size,
        storage,
        attachment.available(),
        removable
    )
}

/// The English text of an error, for MCP results and for the terminal where no translation exists.
pub fn error_text(error: &TodoError) -> String {
    match error {
        TodoError::MissingText => "`add` requires non-empty `text`".to_string(),
        TodoError::MissingTodo(action) => {
            format!("`{}` requires `todoId`", action.as_str())
        }
        TodoError::NothingToUpdate => {
            "`update` requires at least one `files` or `removeAttachmentIds` entry".to_string()
        }
        TodoError::InvalidTodoId(raw) => format!(
            "`todoId` must be a todo id as returned by `list` or `add` (a UUID), got `{raw}`"
        ),
        TodoError::TodoNotFound(reference) => format!(
            "No pending todo matches `{reference}` in this project (already completed or removed?); \
call `todo` with action `list` to refresh."
        ),
        TodoError::AmbiguousTodo { prefix, matches } => format!(
            "`{prefix}` matches {} todos ({}); use more characters of the id.",
            matches.len(),
            matches.join(", ")
        ),
        TodoError::AttachmentNotFound(id) => {
            format!("Attachment `{id}` does not belong to this todo.")
        }
        TodoError::Denied(Denial::NotYourAttachment { name, id }) => format!(
            "Refused: `{name}` (attachment id: {id}) was not added by an agent. You can remove only \
attachments an agent added; ask the human to remove this one."
        ),
        TodoError::Attachment(message) => message.clone(),
        TodoError::NotPending { .. } => "Todo is not pending in this project (already completed or \
removed); call `todo` with action `list` to refresh."
            .to_string(),
        TodoError::Conflict => {
            "Todo changed concurrently; call `todo` with action `list` and retry.".to_string()
        }
        TodoError::Persist => "Failed to save todos: could not write ~/.askhuman/state/todos.json \
(check permissions)."
            .to_string(),
        TodoError::Other(message) => message.clone(),
    }
}

// ===== Help =====

/// Topics `help` can explain besides the overview.
const HELP_TOPICS: &[&str] = &["attachments"];

/// What `todo help [topic]` says. The overview is the default; an unknown topic gets the list of
/// topics with the overview.
pub fn help_text(topic: Option<&str>, lang: Lang) -> String {
    let topic = topic.map(|topic| topic.trim().to_ascii_lowercase());
    match topic.as_deref() {
        None | Some("") | Some("actions") | Some("overview") => overview(lang),
        Some("attachments") => attachments_help(lang).to_string(),
        Some(other) => {
            let topics = HELP_TOPICS.join(", ");
            let note = match lang {
                Lang::En => format!("Unknown help topic `{other}`. Topics: {topics}.\n\n"),
                Lang::Zh => format!("未知的帮助主题 `{other}`。可用主题：{topics}。\n\n"),
            };
            format!("{note}{}", overview(lang))
        }
    }
}

fn overview(lang: Lang) -> String {
    let lines: &[&str] = match lang {
        Lang::En => &[
            "Todo actions (MCP `todo` tool: pass `action`; CLI: `AskHuman todo <verb>`):",
            "  list    pending todos with their stable ids, origin and attachments    (CLI: list [--ids])",
            "  get     one todo in full; needs `todoId`                               (CLI: show <todo>)",
            "  add     append a todo; needs `text`, optional `files` to attach        (CLI: add [-f path] <text>)",
            "  update  attach `files` to a todo and/or remove `removeAttachmentIds`   (CLI: attach / detach <todo>)",
            "  done    complete a todo; needs `todoId`                                (CLI: done <todo>)",
            "  help    this text, or one topic: attachments                           (CLI: help [topic])",
            "A todo is named by its stable id, which `list` and `add` return. On the CLI <todo> may also be its number in `todo list`, or the first characters of its id.",
        ],
        Lang::Zh => &[
            "待办动作（MCP `todo` 工具传 `action`；CLI 用 `AskHuman todo <动词>`）：",
            "  list    列出待办，带稳定 id、来源和附件                         （CLI：list [--ids]）",
            "  get     查看一条待办的全部内容；需要 `todoId`                   （CLI：show <待办>）",
            "  add     追加一条待办；需要 `text`，可选 `files` 作为附件         （CLI：add [-f 路径] <文本>）",
            "  update  给待办加附件 `files`，和/或移除 `removeAttachmentIds`   （CLI：attach / detach <待办>）",
            "  done    完成一条待办；需要 `todoId`                             （CLI：done <待办>）",
            "  help    本说明，或某个主题：attachments                         （CLI：help [主题]）",
            "待办用稳定 id 指代，`list` 与 `add` 会返回。CLI 里 <待办> 也可以是它在 `todo list` 中的编号，或 id 的开头几位。",
        ],
    };
    lines.join("\n")
}

fn attachments_help(lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            "Attachments: `add` and `update` copy local files into AskHuman's managed storage (up to 10 MiB \
each, at most 20 per todo); larger files stay where they are and the todo keeps a reference to the path. \
Paths may be absolute or relative to the working directory. An agent can remove only attachments an agent \
added (`list` and `get` mark them `removable`); the human removes the rest. Removing an attachment never \
deletes the original file."
        }
        Lang::Zh => {
            "附件：`add` 与 `update` 会把本地文件复制进 AskHuman 的托管存储（单个最大 10 MiB，每条待办最多 20 个）；\
更大的文件留在原处，待办只保存路径引用。路径可以是绝对路径，也可以相对于当前工作目录。Agent 只能移除 Agent \
自己加的附件（`list` 与 `get` 会标出 `removable`），其余由人来移除。移除附件不会删除原文件。"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> Actor {
        Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: Some("s1".into()),
        }
    }

    fn entry(id: &str, text: &str) -> TodoEntry {
        TodoEntry {
            id: id.into(),
            text: text.into(),
            created_at_ms: 0,
            agent_kind: None,
            attachments: Vec::new(),
        }
    }

    fn attachment(id: &str, added_by: Option<Actor>) -> TodoAttachment {
        TodoAttachment {
            id: id.into(),
            name: format!("{id}.txt"),
            size: 3,
            is_image: false,
            source_path: format!("/nonexistent/askhuman-test/{id}.txt"),
            path: format!("/nonexistent/askhuman-test/{id}.txt"),
            storage: TodoAttachmentStorage::Reference,
            thumbnail_path: None,
            source_modified_ms: None,
            added_by,
        }
    }

    const ID_A: &str = "a1b2c3d4-0000-4000-8000-000000000001";
    const ID_B: &str = "a1b2ffff-0000-4000-8000-000000000002";

    #[test]
    fn the_mcp_form_of_a_reference_is_a_full_id_only() {
        assert_eq!(
            TodoRef::from_id(&format!(" {} ", ID_A.to_uppercase())).unwrap(),
            TodoRef::Id(ID_A.to_string())
        );
        for raw in ["", "1", "a1b2", "not-a-uuid"] {
            assert_eq!(
                TodoRef::from_id(raw),
                Err(TodoError::InvalidTodoId(raw.to_string()))
            );
        }
    }

    #[test]
    fn the_terminal_form_takes_a_number_an_id_or_the_start_of_one() {
        assert_eq!(TodoRef::from_cli("3").unwrap(), TodoRef::Index(3));
        assert_eq!(TodoRef::from_cli("0").unwrap(), TodoRef::Index(0));
        assert_eq!(
            TodoRef::from_cli(ID_A).unwrap(),
            TodoRef::Id(ID_A.to_string())
        );
        assert_eq!(
            TodoRef::from_cli("A1B2c").unwrap(),
            TodoRef::Prefix("a1b2c".into())
        );
        // Too short to be an id prefix, and not a number.
        assert!(TodoRef::from_cli("abc").is_err());
        assert!(TodoRef::from_cli("not-an-id").is_err());
    }

    #[test]
    fn a_reference_resolves_by_id_position_or_prefix() {
        let entries = vec![entry(ID_A, "first"), entry(ID_B, "second")];
        let by =
            |reference: &TodoRef| resolve(&entries, reference).map(|(i, e)| (i, e.text.clone()));
        assert_eq!(by(&TodoRef::Id(ID_B.into())), Ok((2, "second".into())));
        assert_eq!(by(&TodoRef::Index(1)), Ok((1, "first".into())));
        assert_eq!(
            by(&TodoRef::Prefix("a1b2c".into())),
            Ok((1, "first".into()))
        );
        assert_eq!(
            by(&TodoRef::Index(0)),
            Err(TodoError::TodoNotFound("0".into()))
        );
        assert_eq!(
            by(&TodoRef::Index(3)),
            Err(TodoError::TodoNotFound("3".into()))
        );
        assert_eq!(
            by(&TodoRef::Prefix("ffff".into())),
            Err(TodoError::TodoNotFound("ffff".into()))
        );
        // `a1b2` starts both ids: refusing to guess is the point.
        assert_eq!(
            by(&TodoRef::Prefix("a1b2".into())),
            Err(TodoError::AmbiguousTodo {
                prefix: "a1b2".into(),
                matches: vec![ID_A.into(), ID_B.into()],
            })
        );
    }

    #[test]
    fn an_agent_may_remove_only_what_an_agent_added() {
        let mut todo = entry(ID_A, "with files");
        todo.attachments = vec![
            attachment("mine", Some(agent())),
            attachment("theirs", Some(Actor::Human)),
            attachment("legacy", None),
        ];
        let ids = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(authorize_removal(&agent(), &todo, &ids(&["mine"])), Ok(()));
        for blocked in ["theirs", "legacy"] {
            assert_eq!(
                authorize_removal(&agent(), &todo, &ids(&["mine", blocked])),
                Err(TodoError::Denied(Denial::NotYourAttachment {
                    name: format!("{blocked}.txt"),
                    id: blocked.into(),
                })),
                "{blocked}"
            );
        }
        // A person removes anything.
        assert_eq!(
            authorize_removal(&Actor::Human, &todo, &ids(&["mine", "theirs", "legacy"])),
            Ok(())
        );
    }

    #[test]
    fn removals_name_attachments_by_id_or_number() {
        let mut todo = entry(ID_A, "with files");
        todo.attachments = vec![attachment("one", None), attachment("two", None)];
        assert_eq!(
            attachment_ids(
                &todo,
                &[
                    AttachmentRef::Number(2),
                    AttachmentRef::Id("ONE".into()),
                    AttachmentRef::Number(2)
                ]
            ),
            Ok(vec!["two".to_string(), "one".to_string()])
        );
        assert_eq!(
            attachment_ids(&todo, &[AttachmentRef::Number(3)]),
            Err(TodoError::AttachmentNotFound("3".into()))
        );
        assert_eq!(
            attachment_ids(&todo, &[AttachmentRef::Id("zzz".into())]),
            Err(TodoError::AttachmentNotFound("zzz".into()))
        );
    }

    /// A store in a temp directory, with the caller running in the same one.
    fn scratch() -> (tempfile::TempDir, Store, Caller) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(
            &dir.path().join("todos.json"),
            &dir.path().join("todos.lock"),
            50,
        );
        let caller = Caller {
            project: "/w/app".into(),
            actor: agent(),
            origin: Some(AgentKind::Cursor),
            cwd: dir.path().to_path_buf(),
        };
        (dir, store, caller)
    }

    fn request(action: TodoAction, text: Option<&str>, todo: Option<TodoRef>) -> TodoRequest {
        let mut request = TodoRequest::new(action);
        request.text = text.map(str::to_string);
        request.todo = todo;
        request
    }

    #[test]
    fn add_list_get_and_done_run_against_one_queue() {
        let (_dir, store, caller) = scratch();
        let added = execute_in(
            &store,
            &caller,
            &request(TodoAction::Add, Some("  write docs "), None),
        );
        let Ok(TodoOutcome::Added { index: 1, entry }) = added else {
            panic!("{added:?}");
        };
        assert_eq!(entry.text, "write docs");
        assert_eq!(entry.agent_kind.as_deref(), Some("cursor"));
        execute_in(
            &store,
            &caller,
            &request(TodoAction::Add, Some("ship it"), None),
        )
        .unwrap();

        let Ok(TodoOutcome::Listed { entries, .. }) =
            execute_in(&store, &caller, &TodoRequest::new(TodoAction::List))
        else {
            panic!("list");
        };
        assert_eq!(
            entries.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            ["write docs", "ship it"]
        );

        let got = execute_in(
            &store,
            &caller,
            &request(TodoAction::Get, None, Some(TodoRef::Id(entry.id.clone()))),
        );
        assert!(
            matches!(got, Ok(TodoOutcome::Got { index: 1, .. })),
            "{got:?}"
        );

        let done = execute_in(
            &store,
            &caller,
            &request(TodoAction::Done, None, Some(TodoRef::Id(entry.id.clone()))),
        );
        let Ok(TodoOutcome::Done {
            index: 1,
            entry: finished,
        }) = done
        else {
            panic!("{done:?}");
        };
        assert_eq!(finished.id, entry.id);
        // It left the queue and is in the history, where a person can restore it.
        assert_eq!(todos::list_at(&store.path, &caller.project).len(), 1);
        assert_eq!(todos::history_at(&store.path, &caller.project).len(), 1);
        // A second `done` finds nothing pending.
        assert_eq!(
            execute_in(
                &store,
                &caller,
                &request(TodoAction::Done, None, Some(TodoRef::Id(entry.id)))
            )
            .unwrap_err(),
            TodoError::TodoNotFound(finished.id)
        );
    }

    #[test]
    fn requests_that_lack_something_are_refused_before_touching_the_queue() {
        let (_dir, store, caller) = scratch();
        let run = |request: TodoRequest| execute_in(&store, &caller, &request).unwrap_err();
        assert_eq!(
            run(request(TodoAction::Add, Some("   "), None)),
            TodoError::MissingText
        );
        assert_eq!(
            run(request(TodoAction::Add, None, None)),
            TodoError::MissingText
        );
        for action in [TodoAction::Get, TodoAction::Update, TodoAction::Done] {
            let mut bare = TodoRequest::new(action);
            bare.files = vec!["x".into()];
            assert_eq!(run(bare), TodoError::MissingTodo(action));
        }
        let missing = request(TodoAction::Update, None, Some(TodoRef::Index(1)));
        assert_eq!(run(missing), TodoError::NothingToUpdate);
        assert!(todos::list_at(&store.path, &caller.project).is_empty());
    }

    #[test]
    fn an_agent_cannot_remove_an_attachment_a_person_added() {
        let (_dir, store, caller) = scratch();
        let entry = todos::add_at(&store.path, &store.lock, &caller.project, "task").unwrap();
        let mut file: todos::TodoFile =
            serde_json::from_slice(&std::fs::read(&store.path).unwrap()).unwrap();
        file.projects.get_mut(&caller.project).unwrap()[0].attachments = vec![
            attachment("human-made", None),
            attachment("agent-made", Some(agent())),
        ];
        std::fs::write(&store.path, serde_json::to_vec(&file).unwrap()).unwrap();

        let mut remove = request(
            TodoAction::Update,
            None,
            Some(TodoRef::Id(entry.id.clone())),
        );
        remove.remove_attachments = vec![AttachmentRef::Id("human-made".into())];
        let refused = execute_in(&store, &caller, &remove).unwrap_err();
        assert!(matches!(refused, TodoError::Denied(_)), "{refused:?}");
        assert_eq!(
            todos::list_at(&store.path, &caller.project)[0]
                .attachments
                .len(),
            2
        );

        remove.remove_attachments = vec![AttachmentRef::Id("agent-made".into())];
        let Ok(TodoOutcome::Updated { entry: updated, .. }) = execute_in(&store, &caller, &remove)
        else {
            panic!("an Agent removes its own attachment");
        };
        assert_eq!(
            updated
                .attachments
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            ["human-made"]
        );

        // The same removal by a person goes through.
        let person = Caller {
            actor: Actor::Human,
            ..caller.clone()
        };
        remove.remove_attachments = vec![AttachmentRef::Id("human-made".into())];
        let Ok(TodoOutcome::Updated { entry: updated, .. }) = execute_in(&store, &person, &remove)
        else {
            panic!("a person removes any attachment");
        };
        assert!(updated.attachments.is_empty());
    }

    #[test]
    fn text_for_agents_keeps_the_list_format_and_marks_removable_attachments() {
        let mut todo = entry(ID_A, "write docs");
        todo.agent_kind = Some("cursor".into());
        todo.attachments = vec![
            attachment("mine", Some(agent())),
            attachment("theirs", None),
        ];
        let outcome = TodoOutcome::Listed {
            entries: vec![todo.clone()],
        };
        let for_agent = render_text(&outcome, &agent());
        assert!(
            for_agent.starts_with(&format!(
                "1. write docs (todo id: {ID_A}, origin: cursor)\n"
            )),
            "{for_agent}"
        );
        assert!(for_agent.contains("mine.txt (attachment id: mine, 3 bytes, storage: reference, available: false, removable: true)"));
        assert!(for_agent.contains("theirs.txt (attachment id: theirs, 3 bytes, storage: reference, available: false, removable: false)"));
        // A person reading the same list is not told about the rule.
        assert!(!render_text(&outcome, &Actor::Human).contains("removable"));
        assert_eq!(
            render_text(&TodoOutcome::Listed { entries: vec![] }, &agent()),
            "No pending todos for this project."
        );
    }

    #[test]
    fn outcomes_read_the_way_the_old_tools_did() {
        let todo = entry(ID_A, "write docs");
        assert_eq!(
            render_text(
                &TodoOutcome::Added {
                    index: 2,
                    entry: todo.clone()
                },
                &agent()
            ),
            format!("Added todo #2 (id: {ID_A}): write docs")
        );
        assert_eq!(
            render_text(
                &TodoOutcome::Done {
                    index: 2,
                    entry: todo.clone()
                },
                &agent()
            ),
            format!("Completed todo (id: {ID_A}): write docs")
        );
        assert_eq!(
            render_text(
                &TodoOutcome::Updated {
                    index: 2,
                    entry: todo
                },
                &agent()
            ),
            format!("Updated todo {ID_A}: 0 attachment(s)")
        );
    }

    #[test]
    fn help_has_an_overview_and_topics_and_never_fails() {
        let overview = help_text(None, Lang::En);
        for action in ["list", "get", "add", "update", "done", "help"] {
            assert!(overview.contains(&format!("  {action} ")), "{action}");
        }
        assert_eq!(help_text(Some(" Actions "), Lang::En), overview);
        assert!(help_text(Some("attachments"), Lang::En).contains("10 MiB"));
        let unknown = help_text(Some("claims"), Lang::En);
        assert!(unknown.starts_with("Unknown help topic `claims`. Topics: attachments."));
        assert!(unknown.ends_with(&overview));
        assert!(help_text(Some("attachments"), Lang::Zh).contains("10 MiB"));
    }

    #[test]
    fn every_action_is_named_by_its_wire_value() {
        for action in [
            TodoAction::List,
            TodoAction::Get,
            TodoAction::Add,
            TodoAction::Update,
            TodoAction::Done,
            TodoAction::Help,
        ] {
            assert_eq!(
                serde_json::to_value(action).unwrap(),
                serde_json::json!(action.as_str())
            );
        }
        assert!(
            TodoAction::Add.writes() && TodoAction::Done.writes() && TodoAction::Update.writes()
        );
        assert!(
            !TodoAction::List.writes() && !TodoAction::Get.writes() && !TodoAction::Help.writes()
        );
    }
}
