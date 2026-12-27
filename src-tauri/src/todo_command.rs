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
//! The desktop window, the phone and IM still call `todos.rs` directly: they are people's surfaces,
//! which no rule restricts. What they do is recorded all the same (a todo a person ticks off is
//! `Completion::checked()` in the history) and they read claims through the same `todos` functions.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::agents::AgentKind;
use crate::i18n::Lang;
use crate::todo_attachments::{TodoAttachment, TodoAttachmentStorage};
use crate::todos::{
    self, Actor, AddError, AskedOption, Claim, ClaimError, CompleteError, DoneTodoEntry, Refusal,
    ThreadBody, ThreadError, ThreadItem, TodoEntry, UpdateError, Waiting,
};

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
    Claim,
    Release,
    Note,
    AskLater,
    Done,
    Help,
}

impl TodoAction {
    /// Whether the action changes the queue.
    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::Add
                | Self::Update
                | Self::Claim
                | Self::Release
                | Self::Note
                | Self::AskLater
                | Self::Done
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Get => "get",
            Self::Add => "add",
            Self::Update => "update",
            Self::Claim => "claim",
            Self::Release => "release",
            Self::Note => "note",
            Self::AskLater => "ask_later",
            Self::Done => "done",
            Self::Help => "help",
        }
    }
}

/// Shortest leading part of a todo id the CLI accepts: fewer characters match too many todos by
/// accident (and a short run of digits is a todo number anyway).
const MIN_ID_PREFIX_LEN: usize = 4;

/// Whether the CLI reads `raw` as a position in `todo list`: a run of digits shorter than an id
/// prefix can be. From [`MIN_ID_PREFIX_LEN`] characters on, digits are the start of an id (about one id
/// in seven begins with four of them), so they can never be a position; that also means the
/// 1000th todo of a queue is reached by its id.
pub fn is_cli_position(raw: &str) -> bool {
    raw.len() < MIN_ID_PREFIX_LEN && raw.parse::<usize>().is_ok()
}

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
        let raw = crate::todo_refs::id_of_reference(raw).unwrap_or_else(|| raw.trim());
        uuid::Uuid::parse_str(raw)
            .map(|id| Self::Id(id.hyphenated().to_string()))
            .map_err(|_| TodoError::InvalidTodoId(raw.to_string()))
    }

    /// The terminal form: a short number is a position in `todo list`; anything else is a todo id or
    /// the start of one (see [`is_cli_position`]).
    pub fn from_cli(raw: &str) -> Result<Self, TodoError> {
        let raw = crate::todo_refs::id_of_reference(raw).unwrap_or_else(|| raw.trim());
        if let Some(index) = raw.parse::<usize>().ok().filter(|_| is_cli_position(raw)) {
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
    /// `add`: the todo text. `note`: the note. `ask_later`: the question.
    pub text: Option<String>,
    /// `add`, `update` and `note`: local files to attach (relative paths resolve against
    /// [`Caller::cwd`]).
    pub files: Vec<String>,
    /// `get`, `update`, `claim`, `release`, `note`, `ask_later`, `done`: the todo the action works on.
    pub todo: Option<TodoRef>,
    /// `update`: attachments to take off the todo.
    pub remove_attachments: Vec<AttachmentRef>,
    /// `ask_later`: the choices the question offers.
    pub options: Vec<AskedOption>,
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
            options: Vec::new(),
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
        /// When the queue was read: a claim whose lease ended before it is not shown.
        now_ms: u64,
    },
    Got {
        /// 1-based position in the pending queue.
        index: usize,
        entry: TodoEntry,
        now_ms: u64,
    },
    GotCompleted {
        entry: DoneTodoEntry,
    },
    Added {
        index: usize,
        entry: TodoEntry,
    },
    Updated {
        index: usize,
        entry: TodoEntry,
        /// Number of newly appended attachments, excluding paths already present.
        added: usize,
    },
    Claimed {
        index: usize,
        entry: TodoEntry,
        claim: Claim,
        /// The caller already held it: only the lease was extended.
        renewed: bool,
        now_ms: u64,
    },
    Released {
        index: usize,
        entry: TodoEntry,
        /// A claim that was let go; `None` when the todo was not claimed (or its claim had lapsed).
        released: Option<Claim>,
    },
    /// A note went onto the todo's thread.
    Noted {
        /// Completed todos have no position in the queue.
        index: Option<usize>,
        entry: TodoEntry,
        item: ThreadItem,
    },
    /// A question was left on the todo's thread: the todo now waits for the person.
    Asked {
        index: usize,
        entry: TodoEntry,
        item: ThreadItem,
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
    /// `note` without text.
    MissingNote,
    /// `ask_later` without the question.
    MissingQuestion,
    /// An action that works on one todo got none.
    MissingTodo(TodoAction),
    /// `update` with nothing to attach or remove.
    NothingToUpdate,
    /// The todo id is malformed (MCP callers must pass a full id).
    InvalidTodoId(String),
    /// No todo matches the reference.
    TodoNotFound(String),
    /// The action requires a pending todo, but its id points into this project's history.
    AlreadyCompleted(String),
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
    /// An Agent tried to claim or complete a todo the person marked as a reminder for themself.
    ReminderOnly { text: String },
    /// The todo is held by another conversation, whose claim has not lapsed.
    ClaimedByOther { claim: Claim, action: TodoAction },
    /// An Agent tried to claim a todo that waits for the person to answer a question.
    // Boxed: the question and who asked it would make every `Result` of this module large.
    WaitingForHuman { text: String, waiting: Box<Waiting> },
    /// A note or question the thread cannot take (too long, too many options, thread full).
    Thread(ThreadError),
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
    /// Only an Agent takes a todo: "in progress" says which Agent is working on it.
    OnlyAgentsClaim,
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
    /// The clock claims are read and written by; tests pin it.
    clock: Option<u64>,
}

enum Found {
    Pending(usize, TodoEntry),
    Completed(DoneTodoEntry),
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
            clock: None,
        }
    }

    #[cfg(test)]
    pub fn at(path: &std::path::Path, lock: &std::path::Path, history_limit: usize) -> Self {
        Self {
            path: path.to_path_buf(),
            lock: lock.to_path_buf(),
            history_limit,
            clock: None,
        }
    }

    /// The same store with the clock stopped at `now_ms`.
    #[cfg(test)]
    pub fn at_time(mut self, now_ms: u64) -> Self {
        self.clock = Some(now_ms);
        self
    }

    fn now_ms(&self) -> u64 {
        self.clock.unwrap_or_else(todos::now_ms)
    }

    fn find(&self, project: &str, reference: &TodoRef) -> Result<Found, TodoError> {
        let file = todos::snapshot_at(&self.path);
        let project = project.trim();
        let pending = file
            .projects
            .get(project)
            .map(Vec::as_slice)
            .unwrap_or_default();
        match resolve(pending, reference, |e| &e.id) {
            Ok((index, entry)) => Ok(Found::Pending(index, entry.clone())),
            Err(TodoError::TodoNotFound(_)) if !matches!(reference, TodoRef::Index(_)) => {
                // Keep only the newest completion per todo id so restore-and-recomplete history
                // matches write_completed_note_at and never causes false prefix ambiguity.
                let mut seen = std::collections::HashSet::new();
                let latest_history: Vec<&DoneTodoEntry> = file
                    .history
                    .get(project)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .rev()
                    .filter(|entry| seen.insert(entry.id.to_ascii_lowercase()))
                    .collect();
                let (_, &entry) = resolve(&latest_history, reference, |e| &e.id)?;
                Ok(Found::Completed(entry.clone()))
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn pending(
        &self,
        project: &str,
        reference: &TodoRef,
    ) -> Result<(usize, TodoEntry), TodoError> {
        match self.find(project, reference)? {
            Found::Pending(index, entry) => Ok((index, entry)),
            Found::Completed(entry) => Err(TodoError::AlreadyCompleted(entry.id)),
        }
    }
}

/// Runs a request against the account's queue.
pub fn execute(caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    match request.action {
        TodoAction::Help => {}
        // An Agent about to decide what to do reads what the other Macs know, too (within a
        // second and a half; a slow cloud is not waited for).
        TodoAction::List | TodoAction::Get | TodoAction::Claim => {
            crate::todo_sync::service::before_agent_read(&caller.project);
        }
        // iCloud todo sync: a worktree that has none of its todos yet gets them before anything reads.
        _ => crate::todo_sync::service::before_read(&caller.project),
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
            now_ms: store.now_ms(),
        }),
        TodoAction::Get => match store.find(&caller.project, required_todo(request)?)? {
            Found::Pending(index, entry) => Ok(TodoOutcome::Got {
                index,
                entry,
                now_ms: store.now_ms(),
            }),
            Found::Completed(entry) => Ok(TodoOutcome::GotCompleted { entry }),
        },
        TodoAction::Add => add(store, caller, request),
        TodoAction::Update => update(store, caller, request),
        TodoAction::Claim => claim(store, caller, request),
        TodoAction::Release => release(store, caller, request),
        TodoAction::Note => note(store, caller, request),
        TodoAction::AskLater => ask_later(store, caller, request),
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
        AddError::Attachment(issue) => TodoError::Attachment(issue.to_string()),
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
    let (index, entry) = store.pending(&caller.project, reference)?;
    // Changing a todo's attachments is working on it: the rules of writing on it apply (the store
    // checks again under the lock that writes). This comes first, so that an Agent learns why it may
    // not touch the todo before it learns which attachments it may not remove.
    if let Some(refusal) = entry.refusal_for(&caller.actor, store.now_ms()) {
        return Err(refused(refusal, &entry, TodoAction::Update));
    }
    let remove_ids = attachment_ids(&entry, &request.remove_attachments)?;
    authorize_removal(&caller.actor, &entry, &remove_ids)?;
    let updated = todos::update_attachment_ids_at(
        &store.path,
        &store.lock,
        &caller.project,
        &entry.id,
        &request.files,
        &remove_ids,
        provenance(&caller.actor),
        store.now_ms(),
        &caller.cwd,
    )
    .map_err(|error| match error {
        UpdateError::NotFound => TodoError::TodoNotFound(reference.describe()),
        UpdateError::Refused(refusal) => refused(refusal, &entry, TodoAction::Update),
        // The checks above found the attachments on the todo, so one that is gone now was removed by
        // somebody else in between.
        UpdateError::UnknownAttachment | UpdateError::Conflict => TodoError::Conflict,
        UpdateError::Persist => TodoError::Persist,
        UpdateError::Attachment(issue) => TodoError::Attachment(issue.to_string()),
        UpdateError::EmptyText => TodoError::Other(error.to_string()),
    })?;
    keep_claim_alive(store, caller, &updated.id);
    Ok(TodoOutcome::Updated {
        index,
        added: updated
            .attachments
            .iter()
            .filter(|file| !entry.attachments.iter().any(|old| old.id == file.id))
            .count(),
        entry: updated,
    })
}

/// Working on a todo is a sign of life: it keeps the caller's claim on it.
fn keep_claim_alive(store: &Store, caller: &Caller, todo_id: &str) {
    if caller.actor.is_agent() {
        todos::touch_claim_at(
            &store.path,
            &store.lock,
            &caller.project,
            todo_id,
            &caller.actor,
            store.now_ms(),
            todos::DEFAULT_LEASE_MS,
        );
    }
}

/// A refusal of the rules about working on a todo, as the request's error.
fn refused(refusal: Refusal, entry: &TodoEntry, action: TodoAction) -> TodoError {
    match refusal {
        Refusal::ReminderOnly => TodoError::ReminderOnly {
            text: entry.text.clone(),
        },
        Refusal::ClaimedByOther(claim) => TodoError::ClaimedByOther { claim, action },
    }
}

/// What went wrong on a thread, as the request's error.
fn thread_error(
    error: ThreadError,
    entry: &TodoEntry,
    reference: &TodoRef,
    action: TodoAction,
) -> TodoError {
    match error {
        ThreadError::NotFound => TodoError::TodoNotFound(reference.describe()),
        ThreadError::Refused(refusal) => refused(refusal, entry, action),
        ThreadError::Empty if action == TodoAction::AskLater => TodoError::MissingQuestion,
        ThreadError::Empty => TodoError::MissingNote,
        ThreadError::Attachment(issue) => TodoError::Attachment(issue.to_string()),
        ThreadError::Persist => TodoError::Persist,
        other => TodoError::Thread(other),
    }
}

/// Writes a note on the todo's thread: progress, a result, a thought for whoever reads it next. Files
/// named in the request are attached to the todo and mentioned in the note.
fn note(store: &Store, caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    let reference = required_todo(request)?;
    let text = request.text.as_deref().unwrap_or("").trim();
    if text.is_empty() {
        return Err(TodoError::MissingNote);
    }
    let (index, entry) = match store.find(&caller.project, reference)? {
        Found::Pending(index, entry) => (Some(index), entry),
        Found::Completed(entry) => (None, entry.into()),
    };
    let appended = if index.is_some() {
        todos::write_note_at(
            &store.path,
            &store.lock,
            &caller.project,
            &entry.id,
            &caller.actor,
            text,
            &request.files,
            &caller.cwd,
            store.now_ms(),
        )
    } else {
        todos::write_completed_note_at(
            &store.path,
            &store.lock,
            &caller.project,
            &entry,
            &caller.actor,
            text,
            &request.files,
            &caller.cwd,
            store.now_ms(),
        )
    }
    .map_err(|error| thread_error(error, &entry, reference, TodoAction::Note))?;
    if index.is_some() {
        keep_claim_alive(store, caller, &appended.entry.id);
    }
    Ok(TodoOutcome::Noted {
        index,
        entry: appended.entry,
        item: appended.item,
    })
}

/// Leaves a question for the person on the todo's thread without waiting for the answer. The todo
/// waits for them from now on; whoever claims or reads it after they answered finds the answer there.
fn ask_later(
    store: &Store,
    caller: &Caller,
    request: &TodoRequest,
) -> Result<TodoOutcome, TodoError> {
    let reference = required_todo(request)?;
    let question = request.text.as_deref().unwrap_or("").trim();
    if question.is_empty() {
        return Err(TodoError::MissingQuestion);
    }
    let (index, entry) = store.pending(&caller.project, reference)?;
    let appended = todos::ask_at(
        &store.path,
        &store.lock,
        &caller.project,
        &entry.id,
        &caller.actor,
        question,
        &request.options,
        store.now_ms(),
    )
    .map_err(|error| thread_error(error, &entry, reference, TodoAction::AskLater))?;
    keep_claim_alive(store, caller, &appended.entry.id);
    Ok(TodoOutcome::Asked {
        index,
        entry: appended.entry,
        item: appended.item,
    })
}

/// An Agent takes a todo (or extends the lease on one it holds).
fn claim(store: &Store, caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    let reference = required_todo(request)?;
    // "In progress" names the Agent working on the todo: a person has nothing to claim it as.
    if !caller.actor.is_agent() {
        return Err(TodoError::Denied(Denial::OnlyAgentsClaim));
    }
    let (index, entry) = store.pending(&caller.project, reference)?;
    let now_ms = store.now_ms();
    let claimed = todos::claim_at(
        &store.path,
        &store.lock,
        &caller.project,
        &entry.id,
        &caller.actor,
        now_ms,
        todos::DEFAULT_LEASE_MS,
    )
    .map_err(|error| match error {
        ClaimError::NotFound => TodoError::TodoNotFound(reference.describe()),
        ClaimError::ReminderOnly => TodoError::ReminderOnly {
            text: entry.text.clone(),
        },
        ClaimError::WaitingForHuman(waiting) => TodoError::WaitingForHuman {
            text: entry.text.clone(),
            waiting: Box::new(waiting),
        },
        ClaimError::Taken(claim) => TodoError::ClaimedByOther {
            claim,
            action: TodoAction::Claim,
        },
        ClaimError::Persist => TodoError::Persist,
    })?;
    Ok(TodoOutcome::Claimed {
        index,
        entry: claimed.entry,
        claim: claimed.claim,
        renewed: claimed.renewed,
        now_ms,
    })
}

/// The claim's owner gives the todo back; a person may take any claim off.
fn release(
    store: &Store,
    caller: &Caller,
    request: &TodoRequest,
) -> Result<TodoOutcome, TodoError> {
    let reference = required_todo(request)?;
    let (index, mut entry) = store.pending(&caller.project, reference)?;
    let released = todos::release_at(
        &store.path,
        &store.lock,
        &caller.project,
        &entry.id,
        &caller.actor,
        store.now_ms(),
    )
    .map_err(|error| match error {
        todos::ReleaseError::NotFound => TodoError::TodoNotFound(reference.describe()),
        todos::ReleaseError::HeldByOther(claim) => TodoError::ClaimedByOther {
            claim,
            action: TodoAction::Release,
        },
        todos::ReleaseError::Persist => TodoError::Persist,
    })?;
    entry.claim = None;
    Ok(TodoOutcome::Released {
        index,
        entry,
        released: match released {
            todos::Released::Released(claim) => Some(claim),
            todos::Released::NotClaimed => None,
        },
    })
}

fn done(store: &Store, caller: &Caller, request: &TodoRequest) -> Result<TodoOutcome, TodoError> {
    let reference = required_todo(request)?;
    let (index, entry) = store.pending(&caller.project, reference)?;
    // A todo marked as a reminder for the person, or one another conversation is working on, is not
    // an Agent's to complete; a person ticking one off in a terminal is not held to either.
    let entry = if caller.actor.is_agent() {
        todos::complete_for_agent_at(
            &store.path,
            &store.lock,
            &caller.project,
            &entry.id,
            &caller.actor,
            store.now_ms(),
            store.history_limit,
        )
        .map_err(|error| match error {
            CompleteError::NotPending => TodoError::NotPending { index },
            CompleteError::Refused(refusal) => refused(refusal, &entry, TodoAction::Done),
            CompleteError::Persist => TodoError::Persist,
        })?
    } else {
        todos::take_checked_by_person_at(
            &store.path,
            &store.lock,
            &caller.project,
            &entry.id,
            store.history_limit,
        )
        .map_err(|_| TodoError::Persist)?
        .ok_or(TodoError::NotPending { index })?
    };
    Ok(TodoOutcome::Done { index, entry })
}

/// Finds the todo a reference names, with its 1-based position.
fn resolve<'a, T>(
    entries: &'a [T],
    reference: &TodoRef,
    id_of: fn(&T) -> &str,
) -> Result<(usize, &'a T), TodoError> {
    match reference {
        TodoRef::Id(id) => entries
            .iter()
            .rposition(|entry| id_of(entry).eq_ignore_ascii_case(id))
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
                .filter(|(_, entry)| {
                    id_of(entry)
                        .to_ascii_lowercase()
                        .starts_with(prefix.as_str())
                })
                .map(|(position, _)| position)
                .collect();
            match matches.as_slice() {
                [] => Err(TodoError::TodoNotFound(reference.describe())),
                [position] => Ok((position + 1, &entries[*position])),
                several => Err(TodoError::AmbiguousTodo {
                    prefix: prefix.clone(),
                    matches: several
                        .iter()
                        .map(|position| id_of(&entries[*position]).to_string())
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
        TodoOutcome::Listed { entries, now_ms } => render_list(entries, viewer, *now_ms),
        TodoOutcome::Got {
            index,
            entry,
            now_ms,
        } => render_entry(*index, entry, viewer, *now_ms),
        TodoOutcome::GotCompleted { entry } => {
            // The MCP todo tool returns text blocks. Keep the completed record machine-readable.
            let thread: Vec<_> = recent_thread(&entry.thread)
                .iter()
                .filter(|item| !matches!(item.body, ThreadBody::Unknown(_)))
                .collect();
            let files: Vec<_> = entry.attachments.iter().map(|file| serde_json::json!({
                "id": file.id, "name": file.name, "size": file.size, "storage": file.storage,
                "path": file.path, "available": file.available(), "removable": false,
            })).collect();
            serde_json::json!({
                "status": "completed",
                "id": entry.id, "text": entry.text,
                "ref": crate::todo_refs::link(&entry.text, &entry.id),
                "createdAtMs": entry.created_at_ms, "agentKind": entry.agent_kind,
                "doneAtMs": entry.done_at_ms, "doneBy": entry.done_by, "doneHow": entry.done_how,
                "thread": thread, "attachments": files,
            }).to_string()
        }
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
        TodoOutcome::Claimed {
            index,
            entry,
            claim,
            renewed,
            now_ms,
        } => {
            let lead = if *renewed {
                format!(
                    "You already hold todo #{index} (id: {}); the lease now runs",
                    entry.id
                )
            } else {
                format!("Claimed todo #{index} (id: {}); the claim holds", entry.id)
            };
            format!(
                "{lead} until {} and is renewed whenever you update the todo or call AskHuman. \
It ends when you call `done` or `release`, when this conversation ends, or when the lease runs out.\n{}",
                absolute_time(claim.lease_until_ms),
                render_entry(*index, entry, viewer, *now_ms)
            )
        }
        TodoOutcome::Released {
            index,
            entry,
            released,
        } => match released {
            Some(_) => format!(
                "Released todo #{index} (id: {}): {}. It is back in the queue for anyone to claim.",
                entry.id, entry.text
            ),
            None => format!(
                "Todo #{index} (id: {}) was not claimed, so there was nothing to release.",
                entry.id
            ),
        },
        TodoOutcome::Noted { index, entry, item } => {
            let files = match &item.body {
                ThreadBody::Note(note) if !note.files.is_empty() => format!(
                    "; attached: {}",
                    note.files
                        .iter()
                        .map(|file| format!("{} (id: {})", file.name, file.id))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                _ => String::new(),
            };
            let target = match index {
                Some(index) => format!("todo #{index}"),
                None => "completed todo".to_string(),
            };
            format!(
                "Wrote a note on {target} (id: {}); its thread now has {} item(s){files}.",
                entry.id,
                entry.thread.len()
            )
        }
        TodoOutcome::Asked { index, entry, item } => format!(
            "Left your question on todo #{index} (id: {}, question id: {}). Nothing is blocked: carry \
on with other work. The todo now waits for the human's reply and cannot be claimed until they answer; \
the answer will be in its thread when you or another agent `get` or `claim` it. To get an answer right \
now, use `ask` instead.",
            entry.id, item.id
        ),
        TodoOutcome::Done { entry, .. } => {
            format!("Completed todo (id: {}): {}", entry.id, entry.text)
        }
        TodoOutcome::Help { topic } => help_text(topic.as_deref(), Lang::En),
    }
}

/// How many of a thread's newest items an Agent is shown at once (`MAX_ITEMS` of them can exist).
const RENDERED_ITEMS: usize = 20;

fn recent_thread(thread: &[ThreadItem]) -> &[ThreadItem] {
    &thread[thread.len().saturating_sub(RENDERED_ITEMS)..]
}

/// Who wrote an item, for a reader of that language.
pub fn actor_label(actor: &Actor, lang: Lang) -> String {
    match (actor, lang) {
        (Actor::Human, Lang::Zh) => "用户".to_string(),
        _ => describe_actor(actor),
    }
}

/// The first line of `text`, cut to `max` characters.
fn shorten(text: &str, max: usize) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.chars().count() > max || text.trim().lines().nth(1).is_some() {
        let cut: String = first.chars().take(max).collect();
        format!("{cut}…")
    } else {
        first.to_string()
    }
}

/// Text under a heading line, every line indented to sit under it.
fn indented(text: &str, pad: &str) -> String {
    text.lines()
        .map(|line| format!("{pad}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A thread as lines of text, oldest first, for an Agent or the terminal. Only the newest
/// [`RENDERED_ITEMS`] items are written out; a note says how many came before.
pub fn thread_lines(thread: &[ThreadItem], lang: Lang) -> Vec<String> {
    let recent = recent_thread(thread);
    let hidden = thread.len() - recent.len();
    let mut lines = Vec::new();
    if hidden > 0 {
        lines.push(match lang {
            Lang::En => format!("  ({hidden} earlier item(s) not shown)"),
            Lang::Zh => format!("  （更早的 {hidden} 条未显示）"),
        });
    }
    for item in recent {
        let who = actor_label(&item.by, lang);
        let when = absolute_time(item.at_ms);
        match &item.body {
            ThreadBody::Note(note) => {
                let kind = match lang {
                    Lang::En => "note",
                    Lang::Zh => "留言",
                };
                lines.push(format!("  [{when}] {who}, {kind}:"));
                lines.push(indented(&note.text, "      "));
                if !note.files.is_empty() {
                    let names = note
                        .files
                        .iter()
                        .map(|file| format!("{} (attachment id: {})", file.name, file.id))
                        .collect::<Vec<_>>()
                        .join(", ");
                    lines.push(match lang {
                        Lang::En => format!("      files: {names}"),
                        Lang::Zh => format!("      文件：{names}"),
                    });
                }
            }
            ThreadBody::Question(asked) => {
                let kind = match lang {
                    Lang::En => "question",
                    Lang::Zh => "提问",
                };
                lines.push(format!("  [{when}] {who}, {kind}:"));
                lines.push(indented(&asked.question, "      "));
                if !asked.options.is_empty() {
                    let options = asked
                        .options
                        .iter()
                        .map(|option| match (option.recommended, lang) {
                            (true, Lang::En) => format!("{} (recommended)", option.text),
                            (true, Lang::Zh) => format!("{}（推荐）", option.text),
                            (false, _) => option.text.clone(),
                        })
                        .collect::<Vec<_>>()
                        .join(" / ");
                    lines.push(match lang {
                        Lang::En => format!("      options: {options}"),
                        Lang::Zh => format!("      选项：{options}"),
                    });
                }
                match &asked.answer {
                    None => lines.push(match lang {
                        Lang::En => {
                            "      answer: none yet; the todo is waiting for the human".to_string()
                        }
                        Lang::Zh => "      回答：还没有；这条待办在等人回复".to_string(),
                    }),
                    Some(answer) => {
                        let mut said: Vec<String> = Vec::new();
                        if !answer.selected.is_empty() {
                            said.push(answer.selected.join(", "));
                        }
                        if let Some(text) = &answer.text {
                            said.push(text.clone());
                        }
                        let by = actor_label(&answer.by, lang);
                        let at = absolute_time(answer.at_ms);
                        lines.push(match lang {
                            Lang::En => format!("      answer by {by} at {at}:"),
                            Lang::Zh => format!("      {by} 于 {at} 回答："),
                        });
                        lines.push(indented(&said.join(" — "), "          "));
                    }
                }
            }
            ThreadBody::Unknown(_) => {}
        }
    }
    lines
}

/// A moment as the reader's clock shows it, or the raw timestamp when it cannot be shown.
pub fn absolute_time(ms: u64) -> String {
    i64::try_from(ms / 1000)
        .ok()
        .filter(|seconds| *seconds > 0)
        .and_then(crate::local_time::absolute)
        .unwrap_or_else(|| ms.to_string())
}

/// Who an Agent is, for another Agent to read: its family, and the start of its conversation id.
pub fn describe_actor(actor: &Actor) -> String {
    match actor {
        Actor::Human => "the human".to_string(),
        Actor::Agent {
            agent_kind,
            session_id,
        } => match session_id {
            Some(session) => format!(
                "{agent_kind} session {}",
                session.chars().take(8).collect::<String>()
            ),
            None => agent_kind.clone(),
        },
    }
}

/// Where a todo stands for one reader (an Agent reads which todos it may take).
#[derive(Debug, Clone, PartialEq)]
pub enum TodoStatus {
    /// Nobody is working on it.
    Pending,
    /// The person marked it as a reminder for themself: no Agent claims or completes it.
    ReminderOnly,
    /// A question on its thread waits for the person's answer: it cannot go on until they give it.
    /// This shows before any claim does (docs/specs/todo-collaboration.md I16).
    WaitingForHuman(Waiting),
    /// The reader holds the claim.
    ClaimedByYou(Claim),
    /// Another Agent holds the claim.
    ClaimedByOther(Claim),
}

/// The status of `entry` for `viewer` at `now_ms`: a claim whose lease ran out no longer counts.
pub fn status_of(entry: &TodoEntry, viewer: &Actor, now_ms: u64) -> TodoStatus {
    if entry.reminder_only {
        return TodoStatus::ReminderOnly;
    }
    if let Some(waiting) = entry.waiting() {
        return TodoStatus::WaitingForHuman(waiting);
    }
    match entry.live_claim(now_ms) {
        Some(claim) if claim.by.is_same_claimant(viewer) => TodoStatus::ClaimedByYou(claim.clone()),
        Some(claim) => TodoStatus::ClaimedByOther(claim.clone()),
        None => TodoStatus::Pending,
    }
}

/// A status in the words an Agent reads: what it may do with the todo.
fn status_text(entry: &TodoEntry, viewer: &Actor, now_ms: u64) -> String {
    match status_of(entry, viewer, now_ms) {
        TodoStatus::Pending => "pending".to_string(),
        TodoStatus::ReminderOnly => {
            "reminder for the human, do not claim or complete it".to_string()
        }
        TodoStatus::WaitingForHuman(waiting) => format!(
            "waiting for the human's reply since {} to \"{}\"; it cannot be worked on until they \
answer (`get` shows the thread)",
            absolute_time(waiting.asked_at_ms),
            shorten(&waiting.question, 80)
        ),
        TodoStatus::ClaimedByYou(claim) => format!(
            "in progress, claimed by you, lease until {}",
            absolute_time(claim.lease_until_ms)
        ),
        TodoStatus::ClaimedByOther(claim) => format!(
            "in progress, claimed by {}, lease until {}; do not work on it",
            describe_actor(&claim.by),
            absolute_time(claim.lease_until_ms)
        ),
    }
}

/// Whether a list should tell `viewer` that the person has written back on `entry`: the viewer is an
/// Agent, nobody holds the todo, and the person wrote on its thread after an Agent last did. The reply
/// hint of an away reply no longer counts such todos, so the list is where an Agent sees which of them
/// someone waits on (docs/specs/todo-collaboration.md D26). `get` and `claim` show the thread itself,
/// so the status they print stays as it is.
pub fn person_replied(entry: &TodoEntry, viewer: &Actor, now_ms: u64) -> bool {
    viewer.is_agent()
        && matches!(status_of(entry, viewer, now_ms), TodoStatus::Pending)
        && entry.has_new_reply()
}

/// The status a list line shows: [`status_text`], with a note that the person replied when
/// [`person_replied`] says so.
fn list_status_text(entry: &TodoEntry, viewer: &Actor, now_ms: u64) -> String {
    let status = status_text(entry, viewer, now_ms);
    if person_replied(entry, viewer, now_ms) {
        format!("{status}, the human replied after the last Agent note (`get` shows the thread)")
    } else {
        status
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

fn render_list(entries: &[TodoEntry], viewer: &Actor, now_ms: u64) -> String {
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
            "{}. {} (todo id: {}{origin}, status: {})",
            position + 1,
            entry.text,
            entry.id,
            list_status_text(entry, viewer, now_ms)
        ));
        lines.push(format!(
            "   ref: {}",
            crate::todo_refs::link(&entry.text, &entry.id)
        ));
        // The list is a summary: where the files are, and what is in them, comes with `get`.
        let may_change = entry.refusal_for(viewer, now_ms).is_none();
        for attachment in &entry.attachments {
            lines.push(attachment_line(attachment, viewer, may_change, false));
        }
    }
    lines.join("\n")
}

fn render_entry(index: usize, entry: &TodoEntry, viewer: &Actor, now_ms: u64) -> String {
    let mut lines = vec![
        format!("Todo #{index} (id: {})", entry.id),
        entry.text.clone(),
        format!("Status: {}", status_text(entry, viewer, now_ms)),
        format!("Ref: {}", crate::todo_refs::link(&entry.text, &entry.id)),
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
        let may_change = entry.refusal_for(viewer, now_ms).is_none();
        for attachment in &entry.attachments {
            lines.push(attachment_line(attachment, viewer, may_change, true));
        }
    }
    if !entry.thread.is_empty() {
        lines.push(format!("Thread ({} item(s)):", entry.thread.len()));
        lines.extend(thread_lines(&entry.thread, Lang::En));
    }
    lines.join("\n")
}

/// One attachment as an Agent reads it. `may_change` is whether the viewer may work on the todo at all
/// (claimed by another conversation, or a reminder for the person, it may not); `with_path` adds where
/// the file is, for an Agent that took the todo and has to read it (I11).
fn attachment_line(
    attachment: &TodoAttachment,
    viewer: &Actor,
    may_change: bool,
    with_path: bool,
) -> String {
    let storage = match attachment.storage {
        TodoAttachmentStorage::Managed => "managed",
        TodoAttachmentStorage::Reference => "reference",
    };
    // An Agent is told which attachments are its to remove (D21), so it does not have to find out by
    // being refused.
    let removable = if viewer.is_agent() {
        format!(
            ", removable: {}",
            may_change && attachment.added_by.as_ref().is_some_and(Actor::is_agent)
        )
    } else {
        String::new()
    };
    let mut line = format!(
        "   - {} (attachment id: {}, {} bytes, storage: {}, available: {}{})",
        attachment.name,
        attachment.id,
        attachment.size,
        storage,
        attachment.available(),
        removable
    );
    if with_path {
        line.push_str(&format!("\n     path: {}", attachment.path));
    }
    line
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
        TodoError::AlreadyCompleted(id) => format!("Todo {id} is already completed."),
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
        TodoError::Denied(Denial::OnlyAgentsClaim) => {
            "Only an agent claims a todo: \"in progress\" says which agent is working on it. A person \
works on a todo without claiming it."
                .to_string()
        }
        TodoError::ReminderOnly { text } => format!(
            "Refused: \"{text}\" is a reminder the human set for themself, so no agent may claim, \
complete, write on or change the attachments of it. Leave it for them."
        ),
        TodoError::MissingNote => "`note` requires non-empty `text`".to_string(),
        TodoError::MissingQuestion => {
            "`ask_later` requires `text`: the question for the human".to_string()
        }
        TodoError::WaitingForHuman { text, waiting } => format!(
            "Refused: \"{text}\" is waiting for the human's reply to \"{}\" (asked {}), so it cannot \
be worked on yet. Use `get` to read the thread, and pick another todo meanwhile.",
            shorten(&waiting.question, 120),
            absolute_time(waiting.asked_at_ms)
        ),
        TodoError::Thread(error) => match error {
            ThreadError::TooLong { limit } => format!(
                "Too long: a note, question or answer holds at most {limit} characters. Put longer \
output in a file and attach it with `files`."
            ),
            ThreadError::TooManyOptions { limit } => {
                format!("A question offers at most {limit} options.")
            }
            ThreadError::Full { limit } => format!(
                "This todo's thread already holds {limit} items, which is the most it takes. Finish \
the todo, or ask the human to clear some of them."
            ),
            other => other.to_string(),
        },
        TodoError::ClaimedByOther { claim, action } => {
            let who = describe_actor(&claim.by);
            let since = absolute_time(claim.at_ms);
            let until = absolute_time(claim.lease_until_ms);
            match action {
                TodoAction::Claim => format!(
                    "Refused: this todo is already in progress, claimed by {who} since {since} \
(lease until {until}). Pick another todo, or ask the human to release it."
                ),
                TodoAction::Release => format!(
                    "Refused: this todo is claimed by {who} since {since} (lease until {until}). Only \
that conversation, or the human, can release it."
                ),
                TodoAction::Note | TodoAction::AskLater => format!(
                    "Refused: this todo is in progress, claimed by {who} since {since} (lease until \
{until}), so you cannot write on it. Ask the human, or wait until it is released."
                ),
                TodoAction::Update => format!(
                    "Refused: this todo is in progress, claimed by {who} since {since} (lease until \
{until}), so you cannot change its attachments. Ask the human, or wait until it is released."
                ),
                _ => format!(
                    "Refused: this todo is in progress, claimed by {who} since {since} (lease until \
{until}), so you cannot complete it. Ask the human, or wait until it is released."
                ),
            }
        }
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
const HELP_TOPICS: &[&str] = &["attachments", "claims", "threads", "refs"];

/// What `todo help [topic]` says. The overview is the default; an unknown topic gets the list of
/// topics with the overview.
pub fn help_text(topic: Option<&str>, lang: Lang) -> String {
    let topic = topic.map(|topic| topic.trim().to_ascii_lowercase());
    match topic.as_deref() {
        None | Some("") | Some("actions") | Some("overview") => overview(lang),
        Some("attachments") => attachments_help(lang).to_string(),
        Some("claims") => claims_help(lang).to_string(),
        Some("threads") => threads_help(lang).to_string(),
        Some("refs") => refs_help(lang).to_string(),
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

/// How many terminal columns `text` takes: a CJK character is two wide.
fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| if (c as u32) >= 0x2E80 { 2 } else { 1 })
        .sum()
}

/// One row per action: its name, what it does, and the CLI verb that does the same. The middle
/// column is padded so the CLI column lines up.
fn action_rows(rows: &[(&str, &str, &str)], cli: &str) -> Vec<String> {
    let widest = rows
        .iter()
        .map(|(_, what, _)| display_width(what))
        .max()
        .unwrap_or(0);
    rows.iter()
        .map(|(action, what, verb)| {
            let pad = " ".repeat(widest - display_width(what));
            format!("  {action:<10}{what}{pad}  ({cli}: {verb})")
        })
        .collect()
}

fn overview(lang: Lang) -> String {
    let mut lines: Vec<String> = Vec::new();
    match lang {
        Lang::En => {
            lines.push(
                "Todo actions (MCP `todo` tool: pass `action`; CLI: `AskHuman todo <verb>`):"
                    .into(),
            );
            lines.extend(action_rows(
                &[
                    (
                        "list",
                        "pending todos with their stable ids, status, origin and attachments",
                        "list [--ids]",
                    ),
                    ("get", "one todo in full; needs `todoId`", "show <todo>"),
                    (
                        "add",
                        "append a todo; needs `text`, optional `files` to attach",
                        "add [-f path] <text>",
                    ),
                    (
                        "update",
                        "attach `files` to a todo and/or remove `removeAttachmentIds`",
                        "attach / detach <todo>",
                    ),
                    (
                        "claim",
                        "take a todo you will work on, so no other agent does; needs `todoId`",
                        "claim <todo>",
                    ),
                    (
                        "release",
                        "give a claimed todo back to the queue; needs `todoId`",
                        "release <todo>",
                    ),
                    (
                        "note",
                        "write progress or a result on a todo's thread; needs `todoId`, `text`",
                        "note <todo> [-f path] <text>",
                    ),
                    (
                        "ask_later",
                        "leave the human a question, no waiting; needs `todoId`, `text`",
                        "ask-later <todo> -q <question> [-o <option>]",
                    ),
                    ("done", "complete a todo; needs `todoId`", "done <todo>"),
                    (
                        "help",
                        "this text, or one topic: attachments, claims, threads, refs",
                        "help [topic]",
                    ),
                ],
                "CLI",
            ));
            lines.push("A todo is named by its stable id, which `list` and `add` return. On the CLI <todo> may also be its number in `todo list`, or the first characters of its id.".into());
            lines.push("Use an id to read or annotate a completed todo with `get` (CLI `show`) or `note`. Numbers refer only to the pending queue.".into());
        }
        Lang::Zh => {
            lines.push(
                "待办动作（MCP `todo` 工具传 `action`；CLI 用 `AskHuman todo <动词>`）：".into(),
            );
            lines.extend(action_rows(
                &[
                    (
                        "list",
                        "列出待办，带稳定 id、状态、来源和附件",
                        "list [--ids]",
                    ),
                    (
                        "get",
                        "查看一条待办的全部内容；需要 `todoId`",
                        "show <待办>",
                    ),
                    (
                        "add",
                        "追加一条待办；需要 `text`，可选 `files` 作为附件",
                        "add [-f 路径] <文本>",
                    ),
                    (
                        "update",
                        "给待办加附件 `files`，和/或移除 `removeAttachmentIds`",
                        "attach / detach <待办>",
                    ),
                    (
                        "claim",
                        "认领一条你要做的待办，别的 Agent 就不会去做；需要 `todoId`",
                        "claim <待办>",
                    ),
                    (
                        "release",
                        "把认领着的待办还回队列；需要 `todoId`",
                        "release <待办>",
                    ),
                    (
                        "note",
                        "在待办讨论中记录进度或结果；需要 `todoId`、`text`",
                        "note <待办> [-f 路径] <文本>",
                    ),
                    (
                        "ask_later",
                        "给人留一个问题、不等回答；需要 `todoId`、`text`",
                        "ask-later <待办> -q <问题> [-o <选项>]",
                    ),
                    ("done", "完成一条待办；需要 `todoId`", "done <待办>"),
                    (
                        "help",
                        "本说明，或某个主题：attachments、claims、threads、refs",
                        "help [主题]",
                    ),
                ],
                "CLI",
            ));
            lines.push("待办用稳定 id 指代，`list` 与 `add` 会返回。CLI 里 <待办> 也可以是它在 `todo list` 中的编号，或 id 的开头几位。".into());
            lines.push("已完成的待办可用 id 通过 `get`（CLI `show`）查看或用 `note` 留言。编号仅适用于待办队列。".into());
        }
    }
    lines.join("\n")
}

fn attachments_help(lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            "Attachments: `add` and `update` copy local files into AskHuman's managed storage (up to 10 MiB \
each, at most 20 per todo); larger files stay where they are and the todo keeps a reference to the path. \
Paths may be absolute or relative to the working directory. An agent can remove only attachments an agent \
added (`list` and `get` mark them `removable`); the human removes the rest. It cannot change the \
attachments of a todo another agent holds, or of a reminder meant for the human. Removing an attachment \
never deletes the original file. To read an attachment, `get` and `claim` (CLI: `show`, `claim`) give its \
`path`; through MCP they also return images and small text files (up to 16 KiB each) in the result itself, \
for hosts that cannot open the path."
        }
        Lang::Zh => {
            "附件：`add` 与 `update` 会把本地文件复制进 AskHuman 的托管存储（单个最大 10 MiB，每条待办最多 20 个）；\
更大的文件留在原处，待办只保存路径引用。路径可以是绝对路径，也可以相对于当前工作目录。Agent 只能移除 Agent \
自己加的附件（`list` 与 `get` 会标出 `removable`），其余由人来移除；别的 Agent 认领着的待办、给人本人的提醒，\
Agent 都不能改它的附件。移除附件不会删除原文件。要读附件：`get` 与 `claim`（CLI：`show`、`claim`）会给出它的 \
`path`；走 MCP 时，图片和小文本文件（每个最大 16 KiB）还会直接放在结果里，给打不开路径的宿主用。"
        }
    }
}

fn refs_help(lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            "References: to mention a todo in a message you show the human (the text of `ask`, a note), paste \
the `ref` that `list`, `get` and `claim` give you, a link like `[label](askhuman://todo/<id>)`. The human \
sees a chip that opens the todo, with its thread, beside your message, so link a todo instead of copying \
its text. Copy the link as it is; the label may be changed. A link of that form from the human points at a \
todo: read it with `get` (it also works as `todoId`); it carries neither the todo's text nor its files. Only \
the todos of the current project can be read."
        }
        Lang::Zh => {
            "引用：想在给人看的消息（`ask` 的正文、留言）里提到一条待办，就把 `list`、`get`、`claim` 给你的 `ref` \
原样贴进去，形如 `[标签](askhuman://todo/<id>)`。人会看到一个可点开的标签，点开就能在你的消息旁看到这条待办和相关\
讨论，所以请引用待办，而不是把正文抄一遍。链接原样复制，标签可以改。人发给你的这种链接指向一条待办：用 `get` \
读它（它也可以直接当 `todoId`），里面不带待办的正文和文件。只能读当前项目的待办。"
        }
    }
}

fn threads_help(lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            "Threads: every todo has a thread, the time line of what was written on it. `note` adds progress, \
a result or a thought for whoever reads the todo next (`files` are attached to the todo and named in the \
note); `ask_later` leaves the human a question (`text`, with optional `options`; mark the one you \
recommend with `recommended: true`) and does not wait for the answer. A todo with an unanswered question \
is waiting for the human's reply: `list` shows it, and it cannot be claimed until they answer, so carry on \
with something else. A pending todo the human has written on since the last agent note is marked in `list` \
too. The answer is in the thread when you or another agent `get` or `claim` the todo. Use \
`ask_later` also when you are stuck on something only the human can do (\"authorize this on your computer\"), \
with options like \"done\" and \"cannot do it\". To get an answer right now, use `ask` instead. A note, \
question or answer holds at most 4000 characters, a question at most 12 options, a thread at most 50 \
items; put longer output in a file. You cannot write on a reminder meant for the human or on a todo \
another agent holds."
        }
        Lang::Zh => {
            "讨论：每条待办的留言和问答按时间排列。`note` 写进度、结果或给下一个读这条待办的人的话\
（`files` 会作为附件挂到待办上，并在留言里写出名字）；`ask_later` 给人留一个问题（`text`，可带 `options`；推荐项标 \
`recommended: true`），不等回答。有未回答问题的待办处于「等待人类回复」：`list` 会标出，在人回答之前不能认领，\
你先去做别的。尚未被认领、而人在上一条 Agent 留言之后写过内容的待办，`list` 也会标出。\
答案在讨论里，你或别的 Agent `get` 或 `claim` 这条待办时就能看到。卡在只有人才能做的事上\
（比如「请在你的电脑上授权」）时也用 `ask_later`，选项写成「已完成」「做不到」。要当场拿答案，请改用 `ask`。\
一条留言、问题或回答最多 4000 个字符，一个问题最多 12 个选项，每条待办的讨论最多 50 条；更长的内容请放进文件。\
「仅提醒我」的待办和别的 Agent 认领着的待办，你不能往上面写。"
        }
    }
}

fn claims_help(lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            "Claims: `claim` marks a pending todo as in progress by you, so no other agent picks it up. It \
stays in the queue and `list` shows who holds it. The claim lasts 2 hours and starts again whenever you \
update that todo or call AskHuman; it ends when you `done` or `release` the todo, when your conversation \
ends, or when the lease runs out, and the human can release it at any time. You cannot claim or complete a \
todo another agent holds. A todo marked as a reminder for the human (`status: reminder for the human`) can \
be neither claimed nor completed by an agent. `done` does not need a claim first. If AskHuman is not told \
which conversation you are, you are told apart from other agents by agent type only."
        }
        Lang::Zh => {
            "认领：`claim` 把一条待办标成「由你进行中」，别的 Agent 就不会去接；它仍留在队列里，`list` 会显示是谁在做。\
认领有效期 2 小时，你每次更新这条待办或调用 AskHuman 都会重新计时；你 `done` 或 `release` 它、你的会话结束、\
或租约到期，认领就结束，人也可以随时释放。别的 Agent 认领着的待办你既不能认领也不能完成。被标成「仅提醒我」\
（`status: reminder for the human`）的待办，Agent 既不能认领也不能完成。`done` 不要求先认领。如果 AskHuman \
不知道你是哪个会话，就只能按 Agent 类型把你和其他 Agent 区分开。"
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
            ..Default::default()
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
    fn digits_are_a_position_only_while_too_short_to_be_the_start_of_an_id() {
        assert_eq!(TodoRef::from_cli("999").unwrap(), TodoRef::Index(999));
        // An id can begin with digits only: that is its start, not a position.
        assert_eq!(
            TodoRef::from_cli("1234").unwrap(),
            TodoRef::Prefix("1234".into())
        );
        assert_eq!(
            TodoRef::from_cli("85223750").unwrap(),
            TodoRef::Prefix("85223750".into())
        );
        assert!(is_cli_position("12") && !is_cli_position("1234") && !is_cli_position("ab"));
        let entries = vec![entry("85223750-aaaa-4bbb-8ccc-0123456789ab", "digits")];
        let reference = TodoRef::from_cli("85223750").unwrap();
        assert_eq!(
            resolve(&entries, &reference, |e| &e.id).map(|(i, e)| (i, e.text.clone())),
            Ok((1, "digits".into()))
        );
    }

    #[test]
    fn a_reference_resolves_by_id_position_or_prefix() {
        let entries = vec![entry(ID_A, "first"), entry(ID_B, "second")];
        let by = |reference: &TodoRef| {
            resolve(&entries, reference, |e| &e.id).map(|(i, e)| (i, e.text.clone()))
        };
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
            TodoError::AlreadyCompleted(finished.id)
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
            now_ms: 0,
        };
        let for_agent = render_text(&outcome, &agent());
        assert!(
            for_agent.starts_with(&format!(
                "1. write docs (todo id: {ID_A}, origin: cursor, status: pending)\n"
            )),
            "{for_agent}"
        );
        assert!(for_agent.contains("mine.txt (attachment id: mine, 3 bytes, storage: reference, available: false, removable: true)"));
        assert!(for_agent.contains("theirs.txt (attachment id: theirs, 3 bytes, storage: reference, available: false, removable: false)"));
        // A person reading the same list is not told about the rule.
        assert!(!render_text(&outcome, &Actor::Human).contains("removable"));
        assert_eq!(
            render_text(
                &TodoOutcome::Listed {
                    entries: vec![],
                    now_ms: 0
                },
                &agent()
            ),
            "No pending todos for this project."
        );
    }

    #[test]
    fn a_todo_comes_with_its_reference_and_a_reference_names_a_todo() {
        let todo = entry(ID_A, "write [the] docs");
        let link = format!("[write (the) docs](askhuman://todo/{ID_A})");
        let listed = render_text(
            &TodoOutcome::Listed {
                entries: vec![todo.clone()],
                now_ms: 0,
            },
            &agent(),
        );
        assert!(listed.contains(&format!("\n   ref: {link}")), "{listed}");
        let got = render_text(
            &TodoOutcome::Got {
                index: 1,
                entry: todo,
                now_ms: 0,
            },
            &agent(),
        );
        assert!(got.contains(&format!("\nRef: {link}")), "{got}");

        // The link, or just its target, stands where an id is expected: a person's reply carries one.
        for form in [link.as_str(), &format!("askhuman://todo/{ID_A}")] {
            assert_eq!(TodoRef::from_id(form).unwrap(), TodoRef::Id(ID_A.into()));
            assert_eq!(TodoRef::from_cli(form).unwrap(), TodoRef::Id(ID_A.into()));
        }
        // Anything else is read as before.
        assert!(TodoRef::from_id("[x](https://example.com)").is_err());
        assert_eq!(TodoRef::from_cli("3").unwrap(), TodoRef::Index(3));
    }

    #[test]
    fn help_explains_references() {
        let en = help_text(Some("refs"), Lang::En);
        assert!(en.contains("[label](askhuman://todo/<id>)"), "{en}");
        assert!(en.contains("`todoId`"));
        let zh = help_text(Some("refs"), Lang::Zh);
        assert!(zh.contains("askhuman://todo/<id>"), "{zh}");
        assert!(help_text(None, Lang::En).contains("refs"));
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
                    added: 0,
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
            assert!(overview.contains(&format!("  {action} ")), "{action}");
            assert!(
                help_text(None, Lang::Zh).contains(&format!("  {action} ")),
                "{action}"
            );
        }
        assert_eq!(help_text(Some(" Actions "), Lang::En), overview);
        assert!(help_text(Some("attachments"), Lang::En).contains("10 MiB"));
        let unknown = help_text(Some("wat"), Lang::En);
        assert!(unknown
            .starts_with("Unknown help topic `wat`. Topics: attachments, claims, threads, refs."));
        assert!(unknown.ends_with(&overview));
        assert!(help_text(Some("attachments"), Lang::Zh).contains("10 MiB"));
    }

    #[test]
    fn the_claims_topic_says_what_a_claim_is_and_when_it_ends() {
        let text = help_text(Some("Claims"), Lang::En);
        for part in [
            "2 hours",
            "`release`",
            "another agent holds",
            "reminder for the human",
            "agent type only",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let zh = help_text(Some("claims"), Lang::Zh);
        assert!(zh.contains("2 小时") && zh.contains("仅提醒我"), "{zh}");
    }

    #[test]
    fn the_overview_lines_up_its_cli_column() {
        for lang in [Lang::En, Lang::Zh] {
            let overview = help_text(None, lang);
            let columns: Vec<usize> = overview
                .lines()
                .filter(|line| line.starts_with("  ") && line.contains("(CLI"))
                .map(|line| {
                    let before = &line[..line.rfind("(CLI").unwrap()];
                    display_width(before)
                })
                .collect();
            assert!(columns.len() >= 10, "{overview}");
            assert!(
                columns.windows(2).all(|pair| pair[0] == pair[1]),
                "{overview}"
            );
        }
    }

    #[test]
    fn every_action_is_named_by_its_wire_value() {
        for action in [
            TodoAction::List,
            TodoAction::Get,
            TodoAction::Add,
            TodoAction::Update,
            TodoAction::Claim,
            TodoAction::Release,
            TodoAction::Note,
            TodoAction::AskLater,
            TodoAction::Done,
            TodoAction::Help,
        ] {
            assert_eq!(
                serde_json::to_value(action).unwrap(),
                serde_json::json!(action.as_str())
            );
        }
        assert!(
            TodoAction::Add.writes()
                && TodoAction::Done.writes()
                && TodoAction::Update.writes()
                && TodoAction::Claim.writes()
                && TodoAction::Release.writes()
        );
        assert!(
            !TodoAction::List.writes() && !TodoAction::Get.writes() && !TodoAction::Help.writes()
        );
    }

    // ===== Claims, reminders and who completed (docs/specs/todo-collaboration.md D3, D6, D18) =====

    const T0: u64 = 1_800_000_000_000;

    fn other_agent() -> Actor {
        Actor::Agent {
            agent_kind: "claude".into(),
            session_id: Some("s2".into()),
        }
    }

    fn as_actor(caller: &Caller, actor: Actor) -> Caller {
        Caller {
            actor,
            ..caller.clone()
        }
    }

    /// One pending todo in a scratch store, and its id.
    fn one_todo(store: &Store, caller: &Caller) -> String {
        let Ok(TodoOutcome::Added { entry, .. }) = execute_in(
            store,
            caller,
            &request(TodoAction::Add, Some("write docs"), None),
        ) else {
            panic!("add");
        };
        entry.id
    }

    fn by_id(action: TodoAction, id: &str) -> TodoRequest {
        request(action, None, Some(TodoRef::Id(id.to_string())))
    }

    fn only_entry(store: &Store, caller: &Caller) -> TodoEntry {
        todos::list_at(&store.path, &caller.project)
            .into_iter()
            .next()
            .expect("one pending todo")
    }

    #[test]
    fn claiming_marks_a_todo_in_progress_and_keeps_another_agent_off_it() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);
        let other = as_actor(&caller, other_agent());

        let claimed = execute_in(&store, &caller, &by_id(TodoAction::Claim, &id));
        let Ok(TodoOutcome::Claimed {
            index: 1,
            claim,
            renewed: false,
            ..
        }) = claimed
        else {
            panic!("{claimed:?}");
        };
        assert_eq!(claim.by, agent());
        assert_eq!(claim.lease_until_ms, T0 + todos::DEFAULT_LEASE_MS);
        assert!(only_entry(&store, &caller).claim.is_some());

        // The todo stays in the queue; another Agent sees who holds it and cannot take or finish it.
        let Ok(TodoOutcome::Listed { entries, now_ms }) =
            execute_in(&store, &other, &TodoRequest::new(TodoAction::List))
        else {
            panic!("list");
        };
        let listing = render_text(
            &TodoOutcome::Listed {
                entries: entries.clone(),
                now_ms,
            },
            &other_agent(),
        );
        assert!(
            listing.contains("status: in progress, claimed by cursor session s1")
                && listing.contains("do not work on it"),
            "{listing}"
        );
        let own = render_text(&TodoOutcome::Listed { entries, now_ms }, &agent());
        assert!(own.contains("claimed by you"), "{own}");

        for action in [TodoAction::Claim, TodoAction::Done, TodoAction::Release] {
            let refused = execute_in(&store, &other, &by_id(action, &id));
            assert!(
                matches!(&refused, Err(TodoError::ClaimedByOther { claim, action: refused_action })
                    if claim.by == agent() && *refused_action == action),
                "{action:?}: {refused:?}"
            );
        }
        assert!(only_entry(&store, &caller).claim.is_some());

        // Claiming again is a renewal, not a conflict.
        let later = Store::at(&store.path, &store.lock, 50).at_time(T0 + 600_000);
        let Ok(TodoOutcome::Claimed {
            renewed: true,
            claim: renewed,
            ..
        }) = execute_in(&later, &caller, &by_id(TodoAction::Claim, &id))
        else {
            panic!("renew");
        };
        assert_eq!(renewed.at_ms, T0, "the claim keeps its start");
        assert_eq!(
            renewed.lease_until_ms,
            T0 + 600_000 + todos::DEFAULT_LEASE_MS
        );
    }

    #[test]
    fn a_lapsed_claim_counts_as_none_and_a_released_one_can_be_taken() {
        let (_dir, store, caller) = scratch();
        let id = one_todo(&store, &caller);
        let other = as_actor(&caller, other_agent());
        let at = |ms: u64| Store::at(&store.path, &store.lock, 50).at_time(ms);

        execute_in(&at(T0), &caller, &by_id(TodoAction::Claim, &id)).unwrap();
        let during = at(T0 + todos::DEFAULT_LEASE_MS - 1);
        assert!(matches!(
            execute_in(&during, &other, &by_id(TodoAction::Claim, &id)),
            Err(TodoError::ClaimedByOther { .. })
        ));
        // The lease ran out: nothing was swept, the claim is simply not there any more.
        let after = at(T0 + todos::DEFAULT_LEASE_MS);
        let Ok(TodoOutcome::Listed { entries, now_ms }) =
            execute_in(&after, &other, &TodoRequest::new(TodoAction::List))
        else {
            panic!("list");
        };
        assert!(
            render_text(&TodoOutcome::Listed { entries, now_ms }, &other_agent())
                .contains("status: pending")
        );
        let Ok(TodoOutcome::Claimed { claim, .. }) =
            execute_in(&after, &other, &by_id(TodoAction::Claim, &id))
        else {
            panic!("take over");
        };
        assert_eq!(claim.by, other_agent());

        // The owner lets go; another Agent may then take it.
        let released = execute_in(&after, &other, &by_id(TodoAction::Release, &id));
        let Ok(TodoOutcome::Released {
            released: Some(held),
            ..
        }) = released
        else {
            panic!("{released:?}");
        };
        assert_eq!(held.by, other_agent());
        assert!(only_entry(&after, &caller).claim.is_none());
        let nothing = execute_in(&after, &other, &by_id(TodoAction::Release, &id));
        assert!(
            matches!(nothing, Ok(TodoOutcome::Released { released: None, .. })),
            "{nothing:?}"
        );
        assert!(execute_in(&after, &caller, &by_id(TodoAction::Claim, &id)).is_ok());
    }

    #[test]
    fn only_an_agent_claims_and_a_person_can_take_any_claim_off() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);
        let person = as_actor(&caller, Actor::Human);

        assert_eq!(
            execute_in(&store, &person, &by_id(TodoAction::Claim, &id)).unwrap_err(),
            TodoError::Denied(Denial::OnlyAgentsClaim)
        );
        execute_in(&store, &caller, &by_id(TodoAction::Claim, &id)).unwrap();
        let forced = execute_in(&store, &person, &by_id(TodoAction::Release, &id));
        assert!(
            matches!(
                forced,
                Ok(TodoOutcome::Released {
                    released: Some(_),
                    ..
                })
            ),
            "{forced:?}"
        );
        assert!(only_entry(&store, &caller).claim.is_none());
    }

    #[test]
    fn a_reminder_for_the_human_is_neither_claimed_nor_completed_by_an_agent() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);
        execute_in(&store, &caller, &by_id(TodoAction::Claim, &id)).unwrap();

        // Marking it drops the claim: no Agent is to work on it.
        assert_eq!(
            todos::set_reminder_only_at(&store.path, &store.lock, &caller.project, &id, true),
            Ok(true)
        );
        assert!(only_entry(&store, &caller).claim.is_none());
        for action in [TodoAction::Claim, TodoAction::Done] {
            let refused = execute_in(&store, &caller, &by_id(action, &id));
            assert_eq!(
                refused.unwrap_err(),
                TodoError::ReminderOnly {
                    text: "write docs".into()
                },
                "{action:?}"
            );
        }
        let text = render_text(
            &TodoOutcome::Got {
                index: 1,
                entry: only_entry(&store, &caller),
                now_ms: T0,
            },
            &agent(),
        );
        assert!(
            text.contains("Status: reminder for the human, do not claim or complete it"),
            "{text}"
        );
        // The person it is meant for may tick it off.
        let person = as_actor(&caller, Actor::Human);
        assert!(execute_in(&store, &person, &by_id(TodoAction::Done, &id)).is_ok());
    }

    #[test]
    fn the_history_records_who_completed_a_todo_and_how() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let first = one_todo(&store, &caller);
        execute_in(&store, &caller, &by_id(TodoAction::Claim, &first)).unwrap();
        execute_in(&store, &caller, &by_id(TodoAction::Done, &first)).unwrap();
        let second = one_todo(&store, &caller);
        let person = as_actor(&caller, Actor::Human);
        execute_in(&store, &person, &by_id(TodoAction::Done, &second)).unwrap();

        let history = todos::history_at(&store.path, &caller.project);
        let by = |id: &str| history.iter().find(|done| done.id == id).unwrap();
        assert_eq!(by(&first).done_by, Some(agent()));
        assert_eq!(by(&first).done_how, Some(todos::DoneHow::Agent));
        assert_eq!(by(&second).done_by, Some(Actor::Human));
        assert_eq!(by(&second).done_how, Some(todos::DoneHow::Checked));
    }

    #[test]
    fn completed_todos_keep_their_thread_and_accept_notes_and_files_by_id_or_prefix() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let (dir, store, caller) = scratch();
        let id = one_todo(&store, &caller);
        let prefix = TodoRef::from_cli(&id[..8]).unwrap();
        execute_in(&store, &caller, &with_text(TodoAction::Note, &id, "Before")).unwrap();
        execute_in(&store, &caller, &by_id(TodoAction::Done, &id)).unwrap();
        let done = todos::history_at(&store.path, &caller.project).remove(0);
        let before = std::fs::read(&store.path).unwrap();
        for reference in [TodoRef::from_id(&id).unwrap(), prefix.clone()] {
            let got = execute_in(
                &store,
                &caller,
                &request(TodoAction::Get, None, Some(reference)),
            )
            .unwrap();
            assert!(matches!(got, TodoOutcome::GotCompleted { entry } if entry == done));
        }
        assert_eq!(std::fs::read(&store.path).unwrap(), before);

        let other = as_actor(&caller, other_agent());
        let noted = execute_in(&store, &other, &with_text(TodoAction::Note, &id, "After")).unwrap();
        assert!(matches!(noted, TodoOutcome::Noted { index: None, .. }));
        assert!(render_text(&noted, &other.actor).contains("completed todo"));
        std::fs::write(dir.path().join("result.txt"), "results").unwrap();
        let mut note = request(TodoAction::Note, Some("  Report  "), Some(prefix));
        note.files.push("result.txt".into());
        execute_in(&store, &other, &note).unwrap();
        assert!(todos::list_at(&store.path, &caller.project).is_empty());
        let got = execute_in(&store, &caller, &by_id(TodoAction::Get, &id)).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&render_text(&got, &caller.actor)).unwrap();
        assert_eq!(json["status"], "completed");
        assert_eq!(json["id"], id);
        assert_eq!(json["doneAtMs"], done.done_at_ms);
        assert_eq!(json["doneBy"], serde_json::json!(caller.actor));
        assert_eq!(json["thread"][0]["body"]["text"], "Before");
        assert_eq!(json["thread"][1]["body"]["text"], "After");
        assert_eq!(json["thread"][2]["body"]["text"], "Report");
        assert_eq!(
            json["thread"][2]["body"]["files"][0]["id"],
            json["attachments"][0]["id"]
        );
        assert_eq!(json["attachments"][0]["name"], "result.txt");
        assert_eq!(json["attachments"][0]["available"], true);
        assert_eq!(json["attachments"][0]["removable"], false);
        assert!(todos::restore_at(
            &store.path,
            &store.lock,
            &caller.project,
            &id
        ));
        let restored = only_entry(&store, &caller);
        assert_eq!(restored.thread.len(), 3);
        assert_eq!(restored.thread[2].by, other.actor);
        assert_eq!(
            restored.attachments[0].added_by.as_ref(),
            Some(&other.actor)
        );
    }

    #[test]
    fn history_prefixes_are_project_local_and_pending_matches_win() {
        let (_dir, store, caller) = scratch();
        {
            let session = todos::Session::open(&store.path, &store.lock);
            let mut file = session.read().unwrap();
            file.projects.insert(
                caller.project.clone(),
                vec![entry(ID_A, "pending"), entry(ID_B, "second")],
            );
            assert!(session.write(file));
        }
        let get = |raw: &str| request(TodoAction::Get, None, Some(TodoRef::from_cli(raw).unwrap()));
        execute_in(&store, &caller, &by_id(TodoAction::Done, ID_A)).unwrap();
        for raw in ["1", "a1b2"] {
            assert!(matches!(execute_in(&store, &caller, &get(raw)),
                Ok(TodoOutcome::Got { index: 1, entry, .. }) if entry.id == ID_B));
        }
        execute_in(&store, &caller, &by_id(TodoAction::Done, ID_B)).unwrap();
        for action in [TodoAction::Get, TodoAction::Note] {
            let run = |raw: &str| {
                execute_in(
                    &store,
                    &caller,
                    &request(
                        action,
                        Some("ambiguous"),
                        Some(TodoRef::from_cli(raw).unwrap()),
                    ),
                )
                .unwrap_err()
            };
            assert_eq!(
                run("a1b2"),
                TodoError::AmbiguousTodo {
                    prefix: "a1b2".into(),
                    matches: vec![ID_B.into(), ID_A.into()]
                }
            );
            assert_eq!(run("1"), TodoError::TodoNotFound("1".into()));
        }
        let other = Caller {
            project: "/w/other".into(),
            ..caller.clone()
        };
        assert_eq!(
            execute_in(&store, &other, &get(ID_A)).unwrap_err(),
            TodoError::TodoNotFound(ID_A.into())
        );
        assert!(todos::history_at(&store.path, &caller.project)
            .iter()
            .all(|e| e.thread.is_empty()));
    }

    #[test]
    fn a_recompleted_todo_resolves_once_to_its_newest_completion() {
        let (_dir, store, caller) = scratch();
        // A history retaining both completions of the same restored todo, oldest first.
        let completed = |when| DoneTodoEntry {
            id: ID_A.into(),
            done_at_ms: when,
            ..Default::default()
        };
        {
            let session = todos::Session::open(&store.path, &store.lock);
            let mut file = session.read().unwrap();
            file.history.insert(
                caller.project.clone(),
                vec![completed(T0), completed(T0 + 1)],
            );
            assert!(session.write(file));
        }
        for raw in [ID_A, "a1b2"] {
            let get = request(TodoAction::Get, None, Some(TodoRef::from_cli(raw).unwrap()));
            assert!(matches!(execute_in(&store, &caller, &get),
                Ok(TodoOutcome::GotCompleted { entry }) if entry.done_at_ms == T0 + 1));
        }
        let note = request(
            TodoAction::Note,
            Some("latest"),
            Some(TodoRef::from_cli("a1b2").unwrap()),
        );
        execute_in(&store, &caller, &note).unwrap();
        let history = todos::history_at(&store.path, &caller.project);
        assert_eq!(history[0].thread.len(), 1);
        assert!(history[1].thread.is_empty());
        assert!(todos::restore_at(
            &store.path,
            &store.lock,
            &caller.project,
            ID_A
        ));
        let restored = todos::list_at(&store.path, &caller.project);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].thread.len(), 1);
    }

    #[test]
    fn active_only_commands_explain_a_completed_todo() {
        let (_dir, store, caller) = scratch();
        let id = one_todo(&store, &caller);
        execute_in(&store, &caller, &by_id(TodoAction::Done, &id)).unwrap();
        let expected = TodoError::AlreadyCompleted(id.clone());
        let prefix = TodoRef::from_cli(&id[..8]).unwrap();
        assert_eq!(
            store.pending(&caller.project, &prefix).unwrap_err(),
            expected
        );
        let mut attach = by_id(TodoAction::Update, &id);
        attach.files.push("missing.txt".into());
        let mut detach = by_id(TodoAction::Update, &id);
        detach.remove_attachments.push(AttachmentRef::Number(1));
        for req in [
            request(TodoAction::Claim, None, Some(prefix)),
            by_id(TodoAction::Release, &id),
            by_id(TodoAction::Done, &id),
            ask_with_options(&id, "Continue?"),
            attach,
            detach,
        ] {
            assert_eq!(execute_in(&store, &caller, &req).unwrap_err(), expected);
        }
        assert!(error_text(&expected).contains("already completed"));
    }

    #[test]
    fn working_on_a_todo_keeps_its_owners_claim_and_nobody_elses() {
        // Attaching a file copies it under the account's state directory: pin a sandbox so the real
        // account never sees it.
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let (dir, store, caller) = scratch();
        let id = one_todo(&store, &caller);
        let at = |ms: u64| Store::at(&store.path, &store.lock, 50).at_time(ms);
        execute_in(&at(T0), &caller, &by_id(TodoAction::Claim, &id)).unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        let attach = |actor: Actor, ms: u64| {
            let mut request = by_id(TodoAction::Update, &id);
            request.files = vec![file.to_string_lossy().into_owned()];
            execute_in(&at(ms), &as_actor(&caller, actor), &request)
        };

        // Another Agent may not touch the attachments of a todo that is held, so it is no sign of life.
        let refused = attach(other_agent(), T0 + 1_000);
        assert!(
            matches!(
                &refused,
                Err(TodoError::ClaimedByOther {
                    action: TodoAction::Update,
                    ..
                })
            ),
            "{refused:?}"
        );
        let lease = |entry: TodoEntry| entry.claim.unwrap().lease_until_ms;
        assert_eq!(
            lease(only_entry(&store, &caller)),
            T0 + todos::DEFAULT_LEASE_MS
        );
        attach(agent(), T0 + 60_000).unwrap();
        assert_eq!(
            lease(only_entry(&store, &caller)),
            T0 + 60_000 + todos::DEFAULT_LEASE_MS
        );
    }

    // ===== Attachments follow the rules of working on a todo (docs/specs/todo-collaboration.md D3, D18) =====

    /// A todo of the scratch store with one attachment that `adder` put on it, in a pinned sandbox.
    /// Returns the todo's id and the attachment's id.
    fn todo_with_an_attachment(
        store: &Store,
        caller: &Caller,
        dir: &std::path::Path,
        adder: &Actor,
    ) -> (String, String) {
        let id = one_todo(store, caller);
        let file = dir.join("owner.txt");
        std::fs::write(&file, "owner").unwrap();
        let mut request = by_id(TodoAction::Update, &id);
        request.files = vec![file.to_string_lossy().into_owned()];
        execute_in(store, &as_actor(caller, adder.clone()), &request).unwrap();
        let attachment = only_entry(store, caller).attachments[0].id.clone();
        (id, attachment)
    }

    fn change_attachments(
        store: &Store,
        caller: &Caller,
        actor: &Actor,
        id: &str,
        add: Option<&std::path::Path>,
        remove: Option<&str>,
    ) -> Result<TodoOutcome, TodoError> {
        let mut request = by_id(TodoAction::Update, id);
        request.files = add
            .map(|file| vec![file.to_string_lossy().into_owned()])
            .unwrap_or_default();
        request.remove_attachments = remove
            .map(|attachment| vec![AttachmentRef::Id(attachment.to_string())])
            .unwrap_or_default();
        execute_in(store, &as_actor(caller, actor.clone()), &request)
    }

    /// What is on the only todo, and whether each managed copy is still on disk.
    fn what_is_attached(store: &Store, caller: &Caller) -> Vec<(String, bool)> {
        only_entry(store, caller)
            .attachments
            .iter()
            .map(|attachment| (attachment.name.clone(), attachment.available()))
            .collect()
    }

    #[test]
    fn another_agent_cannot_change_the_attachments_of_a_todo_that_is_held() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let (dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let (id, owned) = todo_with_an_attachment(&store, &caller, dir.path(), &agent());
        execute_in(&store, &caller, &by_id(TodoAction::Claim, &id)).unwrap();
        let before = what_is_attached(&store, &caller);
        let more = dir.path().join("other.txt");
        std::fs::write(&more, "other").unwrap();

        // Neither adding nor removing, and nothing is left behind by the refusal.
        for (add, remove) in [(Some(more.as_path()), None), (None, Some(owned.as_str()))] {
            let refused = change_attachments(&store, &caller, &other_agent(), &id, add, remove);
            assert!(
                matches!(&refused, Err(TodoError::ClaimedByOther { claim, action: TodoAction::Update })
                    if claim.by == agent()),
                "{refused:?}"
            );
            assert!(error_text(&refused.unwrap_err()).contains("cannot change its attachments"));
        }
        assert_eq!(what_is_attached(&store, &caller), before);
        assert_eq!(before, [("owner.txt".to_string(), true)]);

        // The one holding it, and a person, may.
        change_attachments(&store, &caller, &agent(), &id, Some(&more), None).unwrap();
        assert_eq!(what_is_attached(&store, &caller).len(), 2);
        change_attachments(&store, &caller, &Actor::Human, &id, None, Some(&owned)).unwrap();
        assert_eq!(
            what_is_attached(&store, &caller),
            [("other.txt".to_string(), true)]
        );

        // Once the claim has run out nobody holds it.
        let after = Store::at(&store.path, &store.lock, 50).at_time(T0 + todos::DEFAULT_LEASE_MS);
        let attached = only_entry(&after, &caller).attachments[0].id.clone();
        change_attachments(&after, &caller, &other_agent(), &id, None, Some(&attached)).unwrap();
        assert!(what_is_attached(&after, &caller).is_empty());
    }

    #[test]
    fn no_agent_changes_the_attachments_of_a_reminder_for_the_person() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let (dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let (id, owned) = todo_with_an_attachment(&store, &caller, dir.path(), &agent());
        todos::set_reminder_only_at(&store.path, &store.lock, &caller.project, &id, true).unwrap();
        let before = what_is_attached(&store, &caller);
        let more = dir.path().join("other.txt");
        std::fs::write(&more, "other").unwrap();

        // Not even the Agent that put the file there.
        for actor in [agent(), other_agent()] {
            for (add, remove) in [(Some(more.as_path()), None), (None, Some(owned.as_str()))] {
                let refused = change_attachments(&store, &caller, &actor, &id, add, remove);
                assert!(
                    matches!(&refused, Err(TodoError::ReminderOnly { .. })),
                    "{refused:?}"
                );
            }
        }
        assert_eq!(what_is_attached(&store, &caller), before);

        change_attachments(
            &store,
            &caller,
            &Actor::Human,
            &id,
            Some(&more),
            Some(&owned),
        )
        .unwrap();
        assert_eq!(
            what_is_attached(&store, &caller),
            [("other.txt".to_string(), true)]
        );
    }

    #[test]
    fn the_store_refuses_an_agent_that_lost_the_todo_between_the_check_and_the_write() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let (dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let (id, owned) = todo_with_an_attachment(&store, &caller, dir.path(), &other_agent());
        execute_in(
            &store,
            &as_actor(&caller, other_agent()),
            &by_id(TodoAction::Claim, &id),
        )
        .unwrap();

        // The command layer's own check is skipped by going to the store, which checks under its lock.
        let refused = todos::update_attachment_ids_at(
            &store.path,
            &store.lock,
            &caller.project,
            &id,
            &[],
            &[owned],
            Some(&agent()),
            T0,
            dir.path(),
        );
        assert!(
            matches!(
                refused,
                Err(todos::UpdateError::Refused(todos::Refusal::ClaimedByOther(
                    _
                )))
            ),
            "{refused:?}"
        );
        assert_eq!(
            what_is_attached(&store, &caller),
            [("owner.txt".to_string(), true)]
        );
    }

    #[test]
    fn get_and_claim_give_the_path_of_each_attachment_and_list_does_not() {
        let mut todo = entry(ID_A, "read these");
        todo.attachments = vec![attachment("one", None)];
        let text = |outcome: TodoOutcome| render_text(&outcome, &agent());
        let got = text(TodoOutcome::Got {
            index: 1,
            entry: todo.clone(),
            now_ms: T0,
        });
        assert!(
            got.contains("path: /nonexistent/askhuman-test/one.txt"),
            "{got}"
        );
        let claimed = text(TodoOutcome::Claimed {
            index: 1,
            entry: todo.clone(),
            claim: Claim {
                by: agent(),
                at_ms: T0,
                lease_until_ms: T0 + todos::DEFAULT_LEASE_MS,
            },
            renewed: false,
            now_ms: T0,
        });
        assert!(claimed.contains("path: /nonexistent/askhuman-test/one.txt"));
        let listed = text(TodoOutcome::Listed {
            entries: vec![todo],
            now_ms: T0,
        });
        assert!(listed.contains("one.txt (attachment id: one"), "{listed}");
        assert!(!listed.contains("path:"), "{listed}");
    }

    #[test]
    fn an_agent_is_only_told_it_may_remove_an_attachment_when_it_may_work_on_the_todo() {
        let listing = |todo: &TodoEntry, viewer: &Actor| {
            render_text(
                &TodoOutcome::Listed {
                    entries: vec![todo.clone()],
                    now_ms: T0 + 1,
                },
                viewer,
            )
        };
        let mut todo = entry(ID_A, "held");
        todo.attachments = vec![attachment("mine", Some(agent()))];
        todo.claim = Some(Claim {
            by: other_agent(),
            at_ms: T0,
            lease_until_ms: T0 + todos::DEFAULT_LEASE_MS,
        });
        // The one that added the file is not the one holding the todo: it may not work on it.
        assert!(listing(&todo, &agent()).contains("removable: false"));
        assert!(listing(&todo, &other_agent()).contains("removable: true"));
        todo.claim = None;
        assert!(listing(&todo, &agent()).contains("removable: true"));
    }

    #[test]
    fn claims_are_worded_for_an_agent_to_act_on() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);
        let claimed = execute_in(&store, &caller, &by_id(TodoAction::Claim, &id)).unwrap();
        let text = render_text(&claimed, &agent());
        assert!(
            text.contains("Claimed todo #1") && text.contains("`done` or `release`"),
            "{text}"
        );
        let other = as_actor(&caller, other_agent());
        let refused = execute_in(&store, &other, &by_id(TodoAction::Claim, &id)).unwrap_err();
        let text = error_text(&refused);
        assert!(
            text.contains("already in progress")
                && text.contains("cursor session s1")
                && text.contains("Pick another todo"),
            "{text}"
        );
        let refused = execute_in(&store, &other, &by_id(TodoAction::Done, &id)).unwrap_err();
        assert!(error_text(&refused).contains("cannot complete it"));
        assert!(error_text(&TodoError::Denied(Denial::OnlyAgentsClaim)).contains("Only an agent"));
        assert!(error_text(&TodoError::ReminderOnly {
            text: "call".into()
        })
        .contains("Leave it for them"));
    }

    // ===== Threads (docs/specs/todo-collaboration.md D4, D5, D17, D20) =====

    fn with_text(action: TodoAction, id: &str, text: &str) -> TodoRequest {
        let mut request = by_id(action, id);
        request.text = Some(text.to_string());
        request
    }

    fn ask_with_options(id: &str, question: &str) -> TodoRequest {
        let mut request = with_text(TodoAction::AskLater, id, question);
        request.options = vec![AskedOption::new("Yes", true), AskedOption::new("No", false)];
        request
    }

    fn the_thread(store: &Store, caller: &Caller) -> Vec<ThreadItem> {
        only_entry(store, caller).thread
    }

    #[test]
    fn a_note_and_a_question_go_on_the_thread_and_get_reads_them_back() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);

        let noted = execute_in(
            &store,
            &caller,
            &with_text(TodoAction::Note, &id, "  Schema is done  "),
        );
        assert!(
            matches!(&noted, Ok(TodoOutcome::Noted { index: Some(1), .. })),
            "{noted:?}"
        );
        let asked = execute_in(&store, &caller, &ask_with_options(&id, "Release now?"));
        let Ok(TodoOutcome::Asked { index: 1, item, .. }) = asked else {
            panic!("{asked:?}");
        };
        assert!(item.is_open_question());
        assert_eq!(item.by, agent());

        let thread = the_thread(&store, &caller);
        assert_eq!(thread.len(), 2);
        assert!(matches!(&thread[0].body, ThreadBody::Note(note) if note.text == "Schema is done"));
        assert_eq!(thread[0].at_ms, T0);

        let got = execute_in(&store, &caller, &by_id(TodoAction::Get, &id)).unwrap();
        let text = render_text(&got, &agent());
        for part in [
            "Thread (2 item(s)):",
            "cursor session s1, note:",
            "Schema is done",
            "cursor session s1, question:",
            "Release now?",
            "options: Yes (recommended) / No",
            "answer: none yet; the todo is waiting for the human",
            "Status: waiting for the human's reply since",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn a_todo_waiting_for_the_human_is_marked_so_in_the_list_and_cannot_be_claimed() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);
        let other = as_actor(&caller, other_agent());
        execute_in(&store, &caller, &ask_with_options(&id, "Release now?")).unwrap();

        let Ok(TodoOutcome::Listed { entries, now_ms }) =
            execute_in(&store, &other, &TodoRequest::new(TodoAction::List))
        else {
            panic!("list");
        };
        let listing = render_text(&TodoOutcome::Listed { entries, now_ms }, &other_agent());
        assert!(
            listing.contains("status: waiting for the human's reply since")
                && listing.contains("\"Release now?\"")
                && listing.contains("cannot be worked on until they answer"),
            "{listing}"
        );

        let refused = execute_in(&store, &other, &by_id(TodoAction::Claim, &id)).unwrap_err();
        assert!(
            matches!(&refused, TodoError::WaitingForHuman { waiting, .. } if waiting.question == "Release now?"),
            "{refused:?}"
        );
        let words = error_text(&refused);
        assert!(
            words.contains("waiting for the human's reply to \"Release now?\"")
                && words.contains("`get`"),
            "{words}"
        );
        // Reading it is always possible.
        assert!(execute_in(&store, &other, &by_id(TodoAction::Get, &id)).is_ok());
        assert!(only_entry(&store, &caller).claim.is_none());

        // The person answers; the todo is claimable again and the answer comes with it.
        let item = the_thread(&store, &caller)[0].id.clone();
        todos::answer_at(
            &store.path,
            &store.lock,
            &caller.project,
            &id,
            &item,
            &Actor::Human,
            &todos::Reply {
                selected: vec!["Yes".into()],
                text: Some("after lunch".into()),
            },
            T0 + 1000,
        )
        .unwrap();
        let claimed = execute_in(&store, &other, &by_id(TodoAction::Claim, &id)).unwrap();
        let text = render_text(&claimed, &other_agent());
        assert!(
            text.contains("answer by the human") && text.contains("Yes — after lunch"),
            "{text}"
        );
        assert!(!text.contains("waiting for the human"), "{text}");
    }

    #[test]
    fn a_todo_the_human_wrote_back_on_says_so_in_the_list_an_agent_reads() {
        const MARK: &str = "the human replied after the last Agent note (`get` shows the thread)";
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);
        let other = as_actor(&caller, other_agent());
        let listing = |viewer: &Actor| {
            let Ok(TodoOutcome::Listed { entries, now_ms }) =
                execute_in(&store, &other, &TodoRequest::new(TodoAction::List))
            else {
                panic!("list");
            };
            render_text(&TodoOutcome::Listed { entries, now_ms }, viewer)
        };

        // Nobody has written anything, and a question the person has not answered is not a reply.
        assert!(listing(&other_agent()).contains("status: pending)"));
        execute_in(&store, &caller, &ask_with_options(&id, "Release now?")).unwrap();
        assert!(!listing(&other_agent()).contains(MARK));

        // The person answers: the todo can be claimed again and the list says someone waits on it.
        let item = the_thread(&store, &caller)[0].id.clone();
        todos::answer_at(
            &store.path,
            &store.lock,
            &caller.project,
            &id,
            &item,
            &Actor::Human,
            &todos::Reply {
                selected: vec!["Yes".into()],
                text: None,
            },
            T0 + 1000,
        )
        .unwrap();
        let text = listing(&other_agent());
        assert!(text.contains(&format!("status: pending, {MARK}")), "{text}");
        // A person reading the list is not told what an Agent is, and `get` shows the thread itself.
        assert!(!listing(&Actor::Human).contains(MARK));
        let got = render_text(
            &execute_in(&store, &other, &by_id(TodoAction::Get, &id)).unwrap(),
            &other_agent(),
        );
        assert!(
            got.contains("Status: pending\n") && !got.contains(MARK),
            "{got}"
        );

        // An Agent that writes on it has taken the reply up: nobody waits any more.
        let later = Store::at(&store.path, &store.lock, 50).at_time(T0 + 2000);
        execute_in(&later, &other, &with_text(TodoAction::Note, &id, "on it")).unwrap();
        assert!(!listing(&other_agent()).contains(MARK));
    }

    #[test]
    fn writing_on_a_todo_is_held_to_the_rules_of_working_on_it() {
        let (_dir, store, caller) = scratch();
        let store = store.at_time(T0);
        let id = one_todo(&store, &caller);
        let other = as_actor(&caller, other_agent());
        let human = as_actor(&caller, Actor::Human);

        // The owner may; its note keeps the lease alive; another Agent may not; a person may.
        execute_in(&store, &caller, &by_id(TodoAction::Claim, &id)).unwrap();
        let later = Store::at(&store.path, &store.lock, 50).at_time(T0 + 3_600_000 + 1);
        execute_in(
            &later,
            &caller,
            &with_text(TodoAction::Note, &id, "halfway"),
        )
        .unwrap();
        let held_until = only_entry(&store, &caller).claim.unwrap().lease_until_ms;
        assert_eq!(held_until, T0 + 3_600_000 + 1 + todos::DEFAULT_LEASE_MS);
        for action in [TodoAction::Note, TodoAction::AskLater] {
            let refused =
                execute_in(&later, &other, &with_text(action, &id, "me too")).unwrap_err();
            assert!(
                matches!(&refused, TodoError::ClaimedByOther { action: refused_action, .. } if *refused_action == action),
                "{action:?}: {refused:?}"
            );
            assert!(error_text(&refused).contains("cannot write on it"));
        }
        execute_in(
            &later,
            &human,
            &with_text(TodoAction::Note, &id, "fine by me"),
        )
        .unwrap();
        assert_eq!(the_thread(&store, &caller).len(), 2);

        // A reminder for the person is closed to Agents, writing included.
        todos::set_reminder_only_at(&store.path, &store.lock, &caller.project, &id, true).unwrap();
        for action in [TodoAction::Note, TodoAction::AskLater] {
            let refused = execute_in(&later, &caller, &with_text(action, &id, "x")).unwrap_err();
            assert!(
                matches!(refused, TodoError::ReminderOnly { .. }),
                "{action:?}"
            );
        }
        assert_eq!(the_thread(&store, &caller).len(), 2);
    }

    #[test]
    fn a_note_or_question_needs_its_text_and_stays_within_the_limits() {
        let (_dir, store, caller) = scratch();
        let id = one_todo(&store, &caller);
        let run = |request: TodoRequest| execute_in(&store, &caller, &request).unwrap_err();

        assert_eq!(run(by_id(TodoAction::Note, &id)), TodoError::MissingNote);
        assert_eq!(
            run(with_text(TodoAction::Note, &id, "   ")),
            TodoError::MissingNote
        );
        assert_eq!(
            run(by_id(TodoAction::AskLater, &id)),
            TodoError::MissingQuestion
        );
        assert_eq!(
            run(request(TodoAction::Note, Some("x"), None)),
            TodoError::MissingTodo(TodoAction::Note)
        );
        // The limits are the spec's (O8): 4000 characters a text, 12 options a question.
        let too_long = run(with_text(TodoAction::Note, &id, &"x".repeat(4_001)));
        assert_eq!(
            too_long,
            TodoError::Thread(ThreadError::TooLong { limit: 4_000 })
        );
        assert!(error_text(&too_long).contains("Put longer output in a file"));
        let mut many = with_text(TodoAction::AskLater, &id, "Which?");
        many.options = (0..13)
            .map(|n| AskedOption::new(format!("o{n}"), false))
            .collect();
        assert!(error_text(&run(many)).contains("at most 12 options"));
        assert!(
            the_thread(&store, &caller).is_empty(),
            "refusals write nothing"
        );
        let missing = "5f3c9a1e-0000-4000-8000-000000000001";
        assert_eq!(
            run(with_text(TodoAction::Note, missing, "x")),
            TodoError::TodoNotFound(missing.into())
        );
    }

    #[test]
    fn what_an_agent_is_told_after_leaving_a_question_says_it_is_not_blocked() {
        let (_dir, store, caller) = scratch();
        let id = one_todo(&store, &caller);
        let asked = execute_in(&store, &caller, &ask_with_options(&id, "Release now?")).unwrap();
        let text = render_text(&asked, &agent());
        for part in [
            "Nothing is blocked",
            "waits for the human's reply",
            "cannot be claimed until they answer",
            "use `ask` instead",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let noted = execute_in(&store, &caller, &with_text(TodoAction::Note, &id, "hi")).unwrap();
        assert!(render_text(&noted, &agent()).contains("its thread now has 2 item(s)"));
    }

    #[test]
    fn the_thread_reads_in_both_languages_and_shows_only_the_newest_items() {
        let (_dir, store, caller) = scratch();
        let id = one_todo(&store, &caller);
        execute_in(&store, &caller, &ask_with_options(&id, "Release now?")).unwrap();
        let thread = the_thread(&store, &caller);
        let en = thread_lines(&thread, Lang::En).join("\n");
        let zh = thread_lines(&thread, Lang::Zh).join("\n");
        assert!(
            en.contains("question:") && en.contains("answer: none yet"),
            "{en}"
        );
        assert!(zh.contains("提问:") && zh.contains("回答：还没有"), "{zh}");
        assert!(zh.contains("选项：Yes（推荐） / No"), "{zh}");

        let many: Vec<ThreadItem> = (0..RENDERED_ITEMS + 5)
            .map(|n| ThreadItem {
                id: n.to_string(),
                at_ms: T0 + n as u64,
                by: Actor::Human,
                body: ThreadBody::Note(todos::Note {
                    text: format!("note {n}"),
                    files: vec![],
                }),
                remote: false,
            })
            .collect();
        let shown = thread_lines(&many, Lang::En).join("\n");
        assert!(shown.contains("(5 earlier item(s) not shown)"), "{shown}");
        assert!(
            !shown.contains("note 4\n") && shown.contains("note 5"),
            "{shown}"
        );
        assert!(shown.contains(&format!("note {}", RENDERED_ITEMS + 4)));

        let mut completed = DoneTodoEntry {
            id,
            thread: many,
            ..Default::default()
        };
        completed.thread[6].body = ThreadBody::Unknown(serde_json::json!({"opaque": "hidden"}));
        let outcome = TodoOutcome::GotCompleted { entry: completed };
        let text = render_text(&outcome, &caller.actor);
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let shown = json["thread"].as_array().unwrap();
        assert_eq!(shown.len(), RENDERED_ITEMS - 1);
        assert_eq!(shown[0]["id"], "5");
        assert_eq!(shown[1]["id"], "7");
        assert_eq!(
            shown.last().unwrap()["id"],
            (RENDERED_ITEMS + 4).to_string()
        );
        assert!(!text.contains("opaque"));
    }

    #[test]
    fn the_threads_topic_explains_notes_questions_and_waiting() {
        let text = help_text(Some("threads"), Lang::En);
        for part in [
            "`note`",
            "`ask_later`",
            "waiting for the human's reply",
            "4000",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(help_text(Some("threads"), Lang::Zh).contains("等待人类回复"));
        assert!(TodoAction::Note.writes() && TodoAction::AskLater.writes());
    }
}
