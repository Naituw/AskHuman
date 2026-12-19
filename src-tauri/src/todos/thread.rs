//! The thread of a todo: the time line of what Agents and the person wrote on it, and of the
//! questions Agents left for the person to answer later (docs/specs/todo-collaboration.md §5.3, §5.6).
//!
//! A thread belongs to its todo. It lives inside the todo's entry, so it moves into the execution
//! history with the todo and back out when the todo is restored. A todo is *waiting for the human*
//! while its thread holds a question nobody has answered; nothing is stored for that, it is derived
//! ([`TodoEntry::waiting`]).
//!
//! Items are small and written once. Only a question changes afterwards, when it gets its answer.
//! The limits (O8 of the spec) keep a thread cheap to carry: `todos.json` is rewritten whole by every
//! mutation, and every item is also a record of its own in the iCloud sync.

use std::path::Path;

use serde::ser::Serializer;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::{
    load_at, lock_at, snapshot_at, store_at, Actor, DoneTodoEntry, Refusal, TodoEntry, TodoFile,
};
use crate::models::{AskRequest, ChannelAction, ChannelResult, QuestionAnswer};

/// Items one todo's thread holds. A thread this long is a conversation that belongs in an Agent's own
/// notes or in an attached file, not on a todo.
pub const MAX_ITEMS: usize = 50;
/// Characters in one note, question or answer. Long output goes in an attached file.
pub const MAX_TEXT_CHARS: usize = 4_000;
/// Options one question offers, and characters in one option.
pub const MAX_OPTIONS: usize = 12;
pub const MAX_OPTION_CHARS: usize = 200;

/// One entry of a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadItem {
    pub id: String,
    #[serde(default)]
    pub at_ms: u64,
    pub by: Actor,
    pub body: ThreadBody,
    /// The item came in from another Mac through sync. It was asked over there, so the card that puts a
    /// question of it in front of the person is over there too; this Mac only shows it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote: bool,
}

/// What an item says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadBody {
    /// Told to whoever reads the todo next: progress, a result, a thought.
    Note(Note),
    /// Left for the person to answer, whenever they get to it.
    Question(Asked),
    /// Written by a build that knows more kinds than this one: kept as it was, shown as nothing.
    Unknown(Value),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub text: String,
    /// Files the note points at. They are attachments of the todo itself (and live and die with it);
    /// the note keeps their names so that a Mac without the files can still say what they were.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<NoteFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteFile {
    /// The attachment's id on the todo.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub size: u64,
}

/// A question with its choices (the shape of an `ask` question: text, options, a recommended one) and,
/// once somebody answered, the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    pub question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AskedOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskedOption {
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
}

impl AskedOption {
    pub fn new(text: impl Into<String>, recommended: bool) -> Self {
        Self {
            text: text.into(),
            recommended,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    #[serde(default)]
    pub at_ms: u64,
    pub by: Actor,
    /// The options picked, spelled as the question spells them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    /// What the person wrote besides (or instead of) picking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// An answer as the person gives it, before it is stamped with who gave it and when.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub selected: Vec<String>,
    pub text: Option<String>,
}

// The wire shape of an item's body: `{"kind": "note" | "question", ...}`. A body of any other kind
// (a newer build's) reads back as [`ThreadBody::Unknown`] and is written back untouched.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum KnownBody {
    Note(Note),
    Question(Asked),
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum KnownBodyRef<'a> {
    Note(&'a Note),
    Question(&'a Asked),
}

impl Serialize for ThreadBody {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Note(note) => KnownBodyRef::Note(note).serialize(serializer),
            Self::Question(asked) => KnownBodyRef::Question(asked).serialize(serializer),
            Self::Unknown(value) => value.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ThreadBody {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(match KnownBody::deserialize(&value) {
            Ok(KnownBody::Note(note)) => Self::Note(note),
            Ok(KnownBody::Question(asked)) => Self::Question(asked),
            Err(_) => Self::Unknown(value),
        })
    }
}

impl ThreadItem {
    fn new(by: &Actor, at_ms: u64, body: ThreadBody) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            at_ms,
            by: by.clone(),
            body,
            remote: false,
        }
    }

    /// The question this item asks, if it is one.
    pub fn asked(&self) -> Option<&Asked> {
        match &self.body {
            ThreadBody::Question(asked) => Some(asked),
            _ => None,
        }
    }

    /// A question nobody has answered yet.
    pub fn is_open_question(&self) -> bool {
        self.asked().is_some_and(|asked| asked.answer.is_none())
    }
}

/// What a todo is waiting for the person to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The unanswered question's item.
    pub item_id: String,
    pub asked_at_ms: u64,
    pub asked_by: Actor,
    pub question: String,
    /// Questions still open, this one included.
    pub open: usize,
}

impl TodoEntry {
    /// Whether the person has written on the thread since an Agent last did: an answer to a question
    /// or a note of their own that comes after the last thing an Agent put there. A thread no Agent
    /// wrote on has nobody to reply to. Derived like [`TodoEntry::waiting`]; nothing is stored, and
    /// the next thing an Agent writes ends it.
    pub fn has_new_reply(&self) -> bool {
        fn bump(slot: &mut Option<u64>, at_ms: u64) {
            *slot = Some(slot.map_or(at_ms, |seen| seen.max(at_ms)));
        }
        let mut last_agent: Option<u64> = None;
        let mut last_person: Option<u64> = None;
        for item in &self.thread {
            let by_agent = item.by.is_agent();
            match &item.body {
                ThreadBody::Note(_) => bump(
                    if by_agent {
                        &mut last_agent
                    } else {
                        &mut last_person
                    },
                    item.at_ms,
                ),
                ThreadBody::Question(asked) => {
                    bump(
                        if by_agent {
                            &mut last_agent
                        } else {
                            &mut last_person
                        },
                        item.at_ms,
                    );
                    if let Some(answer) = asked.answer.as_ref().filter(|a| !a.by.is_agent()) {
                        bump(&mut last_person, answer.at_ms);
                    }
                }
                ThreadBody::Unknown(_) => {}
            }
        }
        matches!((last_agent, last_person), (Some(agent), Some(person)) if person > agent)
    }

    /// The oldest question nobody has answered.
    pub fn waiting_question(&self) -> Option<&ThreadItem> {
        self.thread.iter().find(|item| item.is_open_question())
    }

    /// Whether the todo is waiting for the person to answer, and what. The state is derived from the
    /// thread: answering the last open question ends it.
    pub fn waiting(&self) -> Option<Waiting> {
        let item = self.waiting_question()?;
        Some(Waiting {
            item_id: item.id.clone(),
            asked_at_ms: item.at_ms,
            asked_by: item.by.clone(),
            question: item.asked()?.question.clone(),
            open: self
                .thread
                .iter()
                .filter(|candidate| candidate.is_open_question())
                .count(),
        })
    }
}

/// Why nothing was written to a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadError {
    /// No pending todo has that id.
    NotFound,
    /// The todo has no such thread item.
    ItemNotFound,
    /// The item is a note, or a kind this build does not know: there is nothing to answer.
    NotAQuestion,
    /// Somebody answered it first.
    AlreadyAnswered,
    /// Nothing to write.
    Empty,
    TooLong {
        limit: usize,
    },
    TooManyOptions {
        limit: usize,
    },
    /// The thread holds [`MAX_ITEMS`] items already.
    Full {
        limit: usize,
    },
    /// An answer picked something the question does not offer.
    UnknownOption(String),
    /// An answer with neither a choice nor text.
    NothingChosen,
    /// An Agent may not write on this todo.
    Refused(Refusal),
    /// A file to attach could not be prepared.
    Attachment(crate::todo_attachments::AttachmentIssue),
    Persist,
}

impl std::fmt::Display for ThreadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "todo not found"),
            Self::ItemNotFound => write!(f, "thread item not found"),
            Self::NotAQuestion => write!(f, "that thread item is not a question"),
            Self::AlreadyAnswered => write!(f, "the question was already answered"),
            Self::Empty => write!(f, "nothing to write"),
            Self::TooLong { limit } => write!(f, "longer than {limit} characters"),
            Self::TooManyOptions { limit } => write!(f, "more than {limit} options"),
            Self::Full { limit } => write!(f, "the thread already holds {limit} items"),
            Self::UnknownOption(option) => write!(f, "`{option}` is not one of the options"),
            Self::NothingChosen => write!(f, "an answer needs a choice or some text"),
            Self::Refused(_) => write!(f, "refused"),
            Self::Attachment(issue) => write!(f, "{issue}"),
            Self::Persist => write!(f, "failed to persist todos.json"),
        }
    }
}

/// An item that was appended, with the todo it went onto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appended {
    pub entry: TodoEntry,
    pub item: ThreadItem,
}

/// An answer that was recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    /// The question, with its answer.
    pub item: ThreadItem,
    /// The todo is still in the queue (not in the history).
    pub pending: bool,
}

fn clean_text(text: &str) -> Result<String, ThreadError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ThreadError::Empty);
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(ThreadError::TooLong {
            limit: MAX_TEXT_CHARS,
        });
    }
    Ok(text.to_string())
}

/// The options of a question as stored: trimmed, without blanks or repeats (a repeat that is
/// recommended makes the first one recommended).
fn clean_options(options: &[AskedOption]) -> Result<Vec<AskedOption>, ThreadError> {
    let mut cleaned: Vec<AskedOption> = Vec::new();
    for option in options {
        let text = option.text.trim();
        if text.is_empty() {
            continue;
        }
        if text.chars().count() > MAX_OPTION_CHARS {
            return Err(ThreadError::TooLong {
                limit: MAX_OPTION_CHARS,
            });
        }
        match cleaned.iter_mut().find(|kept| kept.text == text) {
            Some(kept) => kept.recommended |= option.recommended,
            None => cleaned.push(AskedOption::new(text, option.recommended)),
        }
    }
    if cleaned.len() > MAX_OPTIONS {
        return Err(ThreadError::TooManyOptions { limit: MAX_OPTIONS });
    }
    Ok(cleaned)
}

/// Appends `item` to the thread of a pending todo. An Agent is refused on a reminder for the person
/// and on a todo another conversation holds; both are checked under the lock that writes.
fn append_at(
    path: &Path,
    lock: &Path,
    project: &str,
    todo_id: &str,
    item: ThreadItem,
    now_ms: u64,
) -> Result<Appended, ThreadError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let entry = data
        .projects
        .get_mut(project.trim())
        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == todo_id))
        .ok_or(ThreadError::NotFound)?;
    if let Some(refusal) = entry.refusal_for(&item.by, now_ms) {
        return Err(ThreadError::Refused(refusal));
    }
    if entry.thread.len() >= MAX_ITEMS {
        return Err(ThreadError::Full { limit: MAX_ITEMS });
    }
    entry.thread.push(item.clone());
    let entry = entry.clone();
    if !store_at(path, data) {
        return Err(ThreadError::Persist);
    }
    Ok(Appended { entry, item })
}

/// What a failed change of a todo's attachments is for whoever wrote on its thread.
fn on_thread(error: super::UpdateError) -> ThreadError {
    match error {
        super::UpdateError::NotFound => ThreadError::NotFound,
        super::UpdateError::Persist => ThreadError::Persist,
        super::UpdateError::Refused(refusal) => ThreadError::Refused(refusal),
        super::UpdateError::Attachment(issue) => ThreadError::Attachment(issue),
        other => ThreadError::Attachment(crate::todo_attachments::AttachmentIssue::other(
            other.to_string(),
        )),
    }
}

/// Writes a note on a todo. `raw_paths` are local files to attach to the todo and mention in the note
/// (relative ones resolve against `cwd`); `by` is recorded as the one who attached them.
#[allow(clippy::too_many_arguments)]
pub fn write_note_at(
    path: &Path,
    lock: &Path,
    project: &str,
    todo_id: &str,
    by: &Actor,
    text: &str,
    raw_paths: &[String],
    cwd: &Path,
    now_ms: u64,
) -> Result<Appended, ThreadError> {
    let text = clean_text(text)?;
    let mut files = Vec::new();
    if !raw_paths.is_empty() {
        // Refuse before copying any file. Plain notes are checked by append_at under the lock.
        let before = super::pending_for_edit_at(path, lock, project, todo_id).map_err(on_thread)?;
        if let Some(refusal) = before.refusal_for(by, now_ms) {
            return Err(ThreadError::Refused(refusal));
        }
        if before.thread.len() >= MAX_ITEMS {
            return Err(ThreadError::Full { limit: MAX_ITEMS });
        }
        let updated = super::update_attachment_ids_at(
            path,
            lock,
            project,
            todo_id,
            raw_paths,
            &[],
            by.is_agent().then_some(by),
            now_ms,
            cwd,
        )
        .map_err(on_thread)?;
        files = updated
            .attachments
            .iter()
            .filter(|attachment| {
                !before
                    .attachments
                    .iter()
                    .any(|known| known.id == attachment.id)
            })
            .map(|attachment| NoteFile {
                id: attachment.id.clone(),
                name: attachment.name.clone(),
                size: attachment.size,
            })
            .collect();
    }
    let item = ThreadItem::new(by, now_ms, ThreadBody::Note(Note { text, files }));
    append_at(path, lock, project, todo_id, item, now_ms)
}

/// Leaves a question on a todo for the person to answer later. The todo is waiting for them from now
/// on, until every question on it is answered.
#[allow(clippy::too_many_arguments)]
pub fn ask_at(
    path: &Path,
    lock: &Path,
    project: &str,
    todo_id: &str,
    by: &Actor,
    question: &str,
    options: &[AskedOption],
    now_ms: u64,
) -> Result<Appended, ThreadError> {
    let question = clean_text(question)?;
    let options = clean_options(options)?;
    let item = ThreadItem::new(
        by,
        now_ms,
        ThreadBody::Question(Asked {
            question,
            options,
            answer: None,
        }),
    );
    append_at(path, lock, project, todo_id, item, now_ms)
}

/// The thread of a todo, in the queue or (when it is not there) in the history.
fn thread_mut<'a>(
    data: &'a mut TodoFile,
    project: &str,
    todo_id: &str,
) -> Option<(&'a mut Vec<ThreadItem>, bool)> {
    let pending = data
        .projects
        .get(project)
        .is_some_and(|entries| entries.iter().any(|entry| entry.id == todo_id));
    if pending {
        let entry = data
            .projects
            .get_mut(project)?
            .iter_mut()
            .find(|entry| entry.id == todo_id)?;
        return Some((&mut entry.thread, true));
    }
    let done: &mut DoneTodoEntry = data
        .history
        .get_mut(project)?
        .iter_mut()
        .find(|entry| entry.id == todo_id)?;
    Some((&mut done.thread, false))
}

/// Records the answer to a question. Whoever answers first wins: an answer to a question that has one
/// is refused. A question left on a todo that has since been completed can still be answered.
#[allow(clippy::too_many_arguments)]
pub fn answer_at(
    path: &Path,
    lock: &Path,
    project: &str,
    todo_id: &str,
    item_id: &str,
    by: &Actor,
    reply: &Reply,
    now_ms: u64,
) -> Result<Answered, ThreadError> {
    let _guard = lock_at(lock).ok_or(ThreadError::Persist)?;
    let data = super::load_checked_at(path).map_err(|_| ThreadError::Persist)?;
    answer_locked(path, data, project, todo_id, item_id, by, reply, now_ms)
}

#[allow(clippy::too_many_arguments)]
fn answer_locked(
    path: &Path,
    mut data: TodoFile,
    project: &str,
    todo_id: &str,
    item_id: &str,
    by: &Actor,
    reply: &Reply,
    now_ms: u64,
) -> Result<Answered, ThreadError> {
    let text = match reply.text.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(text) if text.chars().count() > MAX_TEXT_CHARS => {
            return Err(ThreadError::TooLong {
                limit: MAX_TEXT_CHARS,
            })
        }
        Some(text) => Some(text.to_string()),
    };
    let mut selected: Vec<String> = Vec::new();
    for option in &reply.selected {
        if !selected.contains(option) {
            selected.push(option.clone());
        }
    }
    if selected.is_empty() && text.is_none() {
        return Err(ThreadError::NothingChosen);
    }

    let (thread, pending) =
        thread_mut(&mut data, project.trim(), todo_id).ok_or(ThreadError::NotFound)?;
    let item = thread
        .iter_mut()
        .find(|item| item.id == item_id)
        .ok_or(ThreadError::ItemNotFound)?;
    let ThreadBody::Question(asked) = &mut item.body else {
        return Err(ThreadError::NotAQuestion);
    };
    if asked.answer.is_some() {
        return Err(ThreadError::AlreadyAnswered);
    }
    if let Some(unknown) = selected
        .iter()
        .find(|choice| !asked.options.iter().any(|option| &option.text == *choice))
    {
        return Err(ThreadError::UnknownOption(unknown.clone()));
    }
    asked.answer = Some(Answer {
        at_ms: now_ms,
        by: by.clone(),
        selected,
        text,
    });
    let item = item.clone();
    if !store_at(path, data) {
        return Err(ThreadError::Persist);
    }
    Ok(Answered { item, pending })
}

/// Takes an item off a thread: a person's housekeeping (an Agent cannot), for a question that no
/// longer matters or something that should not have been written. Returns the item.
pub fn remove_item_at(
    path: &Path,
    lock: &Path,
    project: &str,
    todo_id: &str,
    item_id: &str,
) -> Result<ThreadItem, ThreadError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let (thread, _) =
        thread_mut(&mut data, project.trim(), todo_id).ok_or(ThreadError::NotFound)?;
    let position = thread
        .iter()
        .position(|item| item.id == item_id)
        .ok_or(ThreadError::ItemNotFound)?;
    let item = thread.remove(position);
    if !store_at(path, data) {
        return Err(ThreadError::Persist);
    }
    Ok(item)
}

// ===== Questions that wait for the person =====

/// A question nobody has answered, on a todo that is still in the queue, with what is needed to put it
/// in front of the person (docs/specs/todo-collaboration.md D16).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenQuestion {
    pub project: String,
    pub todo_id: String,
    pub todo_text: String,
    /// The question's item on the todo's thread.
    pub item_id: String,
    pub asked_at_ms: u64,
    pub asked_by: Actor,
    pub question: String,
    pub options: Vec<AskedOption>,
}

/// Every question nobody has answered on a queued todo, oldest first. A todo that has left the queue
/// takes its questions with it: nobody is waiting on them any more.
pub fn open_questions_at(path: &Path) -> Vec<OpenQuestion> {
    let data = snapshot_at(path);
    let mut open = Vec::new();
    for (project, entries) in &data.projects {
        for entry in entries {
            for item in &entry.thread {
                let ThreadBody::Question(asked) = &item.body else {
                    continue;
                };
                // A question another Mac's Agent left is carded on that Mac (docs/specs/
                // todo-collaboration.md D16 is about asks, which never cross Macs either).
                if asked.answer.is_some() || item.remote {
                    continue;
                }
                open.push(OpenQuestion {
                    project: project.clone(),
                    todo_id: entry.id.clone(),
                    todo_text: entry.text.clone(),
                    item_id: item.id.clone(),
                    asked_at_ms: item.at_ms,
                    asked_by: item.by.clone(),
                    question: asked.question.clone(),
                    options: asked.options.clone(),
                });
            }
        }
    }
    open.sort_by(|a, b| (a.asked_at_ms, &a.item_id).cmp(&(b.asked_at_ms, &b.item_id)));
    open
}

/// The thread of a todo the way [`thread_mut`] finds it: in the queue, or when it is not there in the
/// history.
fn thread_of<'a>(data: &'a TodoFile, project: &str, todo_id: &str) -> Option<&'a [ThreadItem]> {
    data.projects
        .get(project)
        .and_then(|entries| entries.iter().find(|entry| entry.id == todo_id))
        .map(|entry| entry.thread.as_slice())
        .or_else(|| {
            data.history
                .get(project)
                .and_then(|entries| entries.iter().find(|entry| entry.id == todo_id))
                .map(|entry| entry.thread.as_slice())
        })
}

/// The project a card's answer is written in. A todo's id is not unique on this Mac: checkouts of one
/// repository are one project in todo sync, so each of them holds the same todo under its own key, and
/// a question an Agent has just asked is on one of them only until the sync catches up. So the answer
/// goes to the project the card was raised for as long as it holds the question; else to another
/// project that holds this todo with this question (the project moved); else, when the question has
/// gone, to a project that holds the todo, so that the answer is told apart from a todo that is gone.
/// The others are taken in name order, so the choice does not change between reads.
fn project_for_card(
    data: &TodoFile,
    raised_for: &str,
    todo_id: &str,
    item_id: &str,
) -> Option<String> {
    let raised_for = raised_for.trim();
    let mut projects: Vec<&str> = data
        .projects
        .keys()
        .chain(data.history.keys())
        .map(String::as_str)
        .collect();
    projects.sort_unstable();
    projects.dedup();
    projects.sort_by_key(|project| *project != raised_for);
    let holding = |with_question: bool| {
        projects.iter().copied().find(|project| {
            thread_of(data, project, todo_id).is_some_and(|thread| {
                !with_question || thread.iter().any(|item| item.id == item_id)
            })
        })
    };
    holding(true).or_else(|| holding(false)).map(str::to_string)
}

/// The words of an answer that came as attachments alone, and of the note that carries them. An answer
/// is data that every reader sees as it was written, so it says this in no language.
const ATTACHMENTS_ONLY: &str = "📎";

/// Records the answer a card collected, when the card was a thread question's: whoever answers it, on
/// whichever surface, the answer is the person's and goes onto the thread (no caller waits for it).
/// `None` when the card is no thread question's, or nobody answered it (a cancelled card leaves the
/// question open). `raised_for` is the project the card was raised for: the answer goes there while it
/// holds the question (see [`project_for_card`]).
///
/// A card cannot tell the person that their answer was refused, and the card is gone once they sent it,
/// so nothing they sent is dropped: words beyond the limit are cut where the limit is, and pasted
/// images and attached files go onto the todo in a note of the person's after the answer. Files that
/// the todo cannot take (it holds as many attachments as it may) are the one thing that cannot be kept:
/// a note says which, so that neither the person nor the next Agent takes the answer for complete.
pub fn apply_card_answer_at(
    path: &Path,
    lock: &Path,
    raised_for: &str,
    request: &AskRequest,
    result: &ChannelResult,
    now_ms: u64,
) -> Option<Result<Answered, ThreadError>> {
    let card = request.todo_question.as_ref()?;
    if result.action != ChannelAction::Send {
        return None;
    }
    let given = result.answers.first();
    let has_attachments =
        given.is_some_and(|answer| !answer.images.is_empty() || !answer.files.is_empty());
    let mut reply = Reply {
        selected: given
            .map(|answer| answer.selected_options.clone())
            .unwrap_or_default(),
        text: given.and_then(|answer| answer.user_input.clone()),
    };
    if let Some(text) = reply.text.as_mut() {
        if text.chars().count() > MAX_TEXT_CHARS {
            *text = text
                .chars()
                .take(MAX_TEXT_CHARS - 1)
                .chain(std::iter::once('…'))
                .collect();
        }
    }
    let said_nothing = reply.selected.is_empty()
        && reply
            .text
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
    if said_nothing && has_attachments {
        reply.text = Some(ATTACHMENTS_ONLY.to_string());
    }
    // Resolve replicas and record the answer in the same transaction. Files are staged afterwards.
    let (project, answered) = {
        let Some(_guard) = lock_at(lock) else {
            return Some(Err(ThreadError::Persist));
        };
        let Ok(data) = super::load_checked_at(path) else {
            return Some(Err(ThreadError::Persist));
        };
        let Some(project) = project_for_card(&data, raised_for, &card.todo_id, &card.item_id)
        else {
            return Some(Err(ThreadError::NotFound));
        };
        let answered = answer_locked(
            path,
            data,
            &project,
            &card.todo_id,
            &card.item_id,
            &Actor::Human,
            &reply,
            now_ms,
        );
        (project, answered)
    };
    if answered.is_ok() {
        if let Some(given) = given.filter(|_| has_attachments) {
            if let Err(error) = keep_attachments(path, lock, &project, &card.todo_id, given, now_ms)
            {
                eprintln!(
                    "askhuman: cannot attach what came with a todo question's answer: {error}"
                );
                // A thread too full for this note leaves only the log.
                let _ = write_note_at(
                    path,
                    lock,
                    &project,
                    &card.todo_id,
                    &Actor::Human,
                    &files_not_kept(given, &error, crate::i18n::Lang::current()),
                    &[],
                    Path::new("/"),
                    now_ms,
                );
            }
        }
    }
    Some(answered)
}

/// What the thread says, in `lang`, when the files that came with a card's answer could not be put on
/// the todo. The reason is told to the person in their language; the log keeps it as it happened.
fn files_not_kept(given: &QuestionAnswer, reason: &ThreadError, lang: crate::i18n::Lang) -> String {
    const NAMED: usize = 5;
    let mut names: Vec<String> = given
        .files
        .iter()
        .map(|file| {
            Path::new(file)
                .file_name()
                .map_or_else(|| file.clone(), |name| name.to_string_lossy().into_owned())
        })
        .chain(given.images.iter().map(|image| {
            image
                .filename
                .clone()
                .unwrap_or_else(|| "image".to_string())
        }))
        .collect();
    let more = names.len().saturating_sub(NAMED);
    names.truncate(NAMED);
    let mut named = names.join(", ");
    if more > 0 {
        named.push_str(&format!(" (+{more})"));
    }
    let reason = match reason {
        ThreadError::Attachment(issue) => issue.said_in(lang),
        other => other.to_string(),
    };
    crate::i18n::tr(lang, "todo.answerFilesNotKept")
        .replace("{names}", &named)
        .replace("{reason}", &reason)
}

/// Puts the pasted images and attached files that came with a card's answer on the todo, in a note of
/// the person's.
fn keep_attachments(
    path: &Path,
    lock: &Path,
    project: &str,
    todo_id: &str,
    given: &QuestionAnswer,
    now_ms: u64,
) -> Result<(), ThreadError> {
    let mut files = given.files.clone();
    let staging = format!("todo-answer-{}", uuid::Uuid::new_v4());
    if !given.images.is_empty() {
        files.extend(
            crate::cli::image_writer::save(
                &given.images,
                &staging,
                0,
                crate::i18n::Lang::current(),
            )
            .map_err(|error| {
                ThreadError::Attachment(crate::todo_attachments::AttachmentIssue::other(
                    error.to_string(),
                ))
            })?,
        );
    }
    // The images staged above stay in the temp directory the daemon's temp collection clears: a file
    // too big to be copied is only referenced by the todo, and must still be there to be read.
    match write_note_at(
        path,
        lock,
        project,
        todo_id,
        &Actor::Human,
        ATTACHMENTS_ONLY,
        &files,
        Path::new("/"),
        now_ms,
    ) {
        // The note that points at the files takes a place on the thread, and the files do not: a thread
        // that is full still takes what the person sent.
        Err(ThreadError::Full { .. }) => super::update_attachment_ids_at(
            path,
            lock,
            project,
            todo_id,
            &files,
            &[],
            None,
            now_ms,
            Path::new("/"),
        )
        .map(drop)
        .map_err(on_thread),
        done => done.map(drop),
    }
}

// ===== On the account's queue =====

/// A card's answer onto the account's thread (see [`apply_card_answer_at`]).
pub fn apply_card_answer(
    raised_for: &str,
    request: &AskRequest,
    result: &ChannelResult,
) -> Option<Result<Answered, ThreadError>> {
    apply_card_answer_at(
        &super::todos_file(),
        &super::todos_lock(),
        raised_for,
        request,
        result,
        super::now_ms(),
    )
}

/// A person writes on a todo (the desktop window).
pub fn write_note(
    project: &str,
    todo_id: &str,
    text: &str,
    raw_paths: &[String],
    cwd: &Path,
) -> Result<Appended, ThreadError> {
    write_note_at(
        &super::todos_file(),
        &super::todos_lock(),
        project,
        todo_id,
        &Actor::Human,
        text,
        raw_paths,
        cwd,
        super::now_ms(),
    )
}

/// A person answers a question (the desktop window, the popup, IM, the phone).
pub fn answer(
    project: &str,
    todo_id: &str,
    item_id: &str,
    reply: &Reply,
) -> Result<Answered, ThreadError> {
    answer_at(
        &super::todos_file(),
        &super::todos_lock(),
        project,
        todo_id,
        item_id,
        &Actor::Human,
        reply,
        super::now_ms(),
    )
}

/// A person takes an item off a thread.
pub fn remove_item(project: &str, todo_id: &str, item_id: &str) -> Result<ThreadItem, ThreadError> {
    remove_item_at(
        &super::todos_file(),
        &super::todos_lock(),
        project,
        todo_id,
        item_id,
    )
}

#[cfg(test)]
mod tests {
    use super::super::{
        add_at, claim_at, history_at, list_at, restore_at, set_reminder_only_at, take_at,
        DEFAULT_LEASE_MS,
    };
    use super::*;
    use serde_json::json;

    const T: u64 = 1_800_000_000_000;
    const PROJECT: &str = "/repo";

    struct Fixture {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        lock: std::path::PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                path: dir.path().join("todos.json"),
                lock: dir.path().join("todos.lock"),
                _dir: dir,
            }
        }

        fn todo(&self, text: &str) -> String {
            add_at(&self.path, &self.lock, PROJECT, text).unwrap().id
        }

        fn entry(&self, id: &str) -> TodoEntry {
            list_at(&self.path, PROJECT)
                .into_iter()
                .find(|entry| entry.id == id)
                .unwrap()
        }

        fn note(&self, id: &str, by: &Actor, text: &str) -> Result<Appended, ThreadError> {
            write_note_at(
                &self.path,
                &self.lock,
                PROJECT,
                id,
                by,
                text,
                &[],
                Path::new("."),
                T,
            )
        }

        fn ask(&self, id: &str, by: &Actor, question: &str) -> Result<Appended, ThreadError> {
            ask_at(
                &self.path,
                &self.lock,
                PROJECT,
                id,
                by,
                question,
                &[AskedOption::new("Yes", true), AskedOption::new("No", false)],
                T + 1,
            )
        }

        fn answer(&self, id: &str, item: &str, reply: &Reply) -> Result<Answered, ThreadError> {
            answer_at(
                &self.path,
                &self.lock,
                PROJECT,
                id,
                item,
                &Actor::Human,
                reply,
                T + 2,
            )
        }
    }

    fn agent(kind: &str, session: &str) -> Actor {
        Actor::Agent {
            agent_kind: kind.into(),
            session_id: Some(session.into()),
        }
    }

    fn pick(option: &str) -> Reply {
        Reply {
            selected: vec![option.into()],
            text: None,
        }
    }

    #[test]
    fn an_item_reads_back_the_way_it_was_written() {
        let items = vec![
            ThreadItem {
                id: "n".into(),
                at_ms: 5,
                by: agent("cursor", "s1"),
                body: ThreadBody::Note(Note {
                    text: "Done with the schema".into(),
                    files: vec![NoteFile {
                        id: "a1".into(),
                        name: "report.md".into(),
                        size: 12,
                    }],
                }),
                remote: false,
            },
            ThreadItem {
                id: "q".into(),
                at_ms: 6,
                by: Actor::Human,
                body: ThreadBody::Question(Asked {
                    question: "Which one?".into(),
                    options: vec![AskedOption::new("A", true), AskedOption::new("B", false)],
                    answer: Some(Answer {
                        at_ms: 7,
                        by: Actor::Human,
                        selected: vec!["A".into()],
                        text: Some("because".into()),
                    }),
                }),
                remote: true,
            },
        ];
        let json = serde_json::to_value(&items).unwrap();
        assert_eq!(json[0]["body"]["kind"], "note");
        assert_eq!(json[1]["body"]["kind"], "question");
        assert_eq!(json[1]["body"]["options"][0]["recommended"], true);
        assert!(json[1]["body"]["options"][1].get("recommended").is_none());
        let back: Vec<ThreadItem> = serde_json::from_value(json).unwrap();
        assert_eq!(back, items);
    }

    #[test]
    fn an_item_of_a_kind_this_build_does_not_know_is_kept_as_it_was() {
        let written = json!({
            "id": "x", "atMs": 9, "by": {"kind": "human"},
            "body": {"kind": "poll", "votes": [1, 2, 3]},
        });
        let item: ThreadItem = serde_json::from_value(written.clone()).unwrap();
        assert!(matches!(item.body, ThreadBody::Unknown(_)));
        assert!(!item.is_open_question());
        assert_eq!(serde_json::to_value(&item).unwrap(), written);
        // A known kind with a missing field is just as unreadable, and just as safe.
        let broken: ThreadItem = serde_json::from_value(json!({
            "id": "y", "by": {"kind": "human"}, "body": {"kind": "question"},
        }))
        .unwrap();
        assert!(matches!(broken.body, ThreadBody::Unknown(_)));
    }

    #[test]
    fn a_todo_without_a_thread_is_stored_as_before() {
        let fixture = Fixture::new();
        let id = fixture.todo("plain");
        let text = std::fs::read_to_string(&fixture.path).unwrap();
        assert!(!text.contains("thread"), "{text}");
        assert!(fixture.entry(&id).thread.is_empty());
    }

    #[test]
    fn notes_and_questions_are_appended_in_order() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let cursor = agent("cursor", "s1");
        fixture.note(&id, &cursor, "  started  ").unwrap();
        let asked = fixture.ask(&id, &cursor, "Release now?").unwrap();
        fixture.note(&id, &Actor::Human, "go ahead later").unwrap();

        let thread = fixture.entry(&id).thread;
        assert_eq!(thread.len(), 3);
        assert!(matches!(&thread[0].body, ThreadBody::Note(note) if note.text == "started"));
        assert_eq!(thread[1].id, asked.item.id);
        assert!(matches!(&thread[2].body, ThreadBody::Note(_)));
        assert_eq!(thread[2].by, Actor::Human);
        assert_eq!(thread[0].at_ms, T);
    }

    #[test]
    fn an_open_question_makes_the_todo_wait_until_it_is_answered() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        assert!(fixture.entry(&id).waiting().is_none());

        let first = fixture
            .ask(&id, &agent("cursor", "s1"), "Release now?")
            .unwrap();
        let second = fixture
            .ask(&id, &agent("cursor", "s1"), "Which channel?")
            .unwrap();
        let waiting = fixture.entry(&id).waiting().unwrap();
        assert_eq!(waiting.item_id, first.item.id);
        assert_eq!(waiting.question, "Release now?");
        assert_eq!(waiting.open, 2);
        assert_eq!(waiting.asked_at_ms, T + 1);

        fixture.answer(&id, &first.item.id, &pick("Yes")).unwrap();
        let waiting = fixture.entry(&id).waiting().unwrap();
        assert_eq!(waiting.item_id, second.item.id);
        assert_eq!(waiting.open, 1);

        fixture.answer(&id, &second.item.id, &pick("No")).unwrap();
        assert!(fixture.entry(&id).waiting().is_none());
    }

    #[test]
    fn an_answer_must_pick_an_option_or_say_something_and_counts_once() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        let item = asked.item.id;

        assert_eq!(
            fixture.answer(&id, &item, &Reply::default()).unwrap_err(),
            ThreadError::NothingChosen
        );
        assert_eq!(
            fixture
                .answer(
                    &id,
                    &item,
                    &Reply {
                        selected: vec![],
                        text: Some("   ".into())
                    }
                )
                .unwrap_err(),
            ThreadError::NothingChosen
        );
        assert_eq!(
            fixture.answer(&id, &item, &pick("Maybe")).unwrap_err(),
            ThreadError::UnknownOption("Maybe".into())
        );
        assert!(
            fixture.entry(&id).waiting().is_some(),
            "refusals write nothing"
        );

        let answered = fixture
            .answer(
                &id,
                &item,
                &Reply {
                    selected: vec!["Yes".into(), "Yes".into()],
                    text: Some("  after lunch ".into()),
                },
            )
            .unwrap();
        assert!(answered.pending);
        let answer = answered.item.asked().unwrap().answer.clone().unwrap();
        assert_eq!(answer.selected, vec!["Yes".to_string()]);
        assert_eq!(answer.text.as_deref(), Some("after lunch"));
        assert_eq!(answer.by, Actor::Human);
        assert_eq!(answer.at_ms, T + 2);

        assert_eq!(
            fixture.answer(&id, &item, &pick("No")).unwrap_err(),
            ThreadError::AlreadyAnswered
        );
        let kept = fixture.entry(&id).thread[0]
            .asked()
            .unwrap()
            .answer
            .clone()
            .unwrap();
        assert_eq!(
            kept.selected,
            vec!["Yes".to_string()],
            "the first answer stays"
        );
    }

    #[test]
    fn a_question_without_options_takes_text_only() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = ask_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &id,
            &agent("claude", "s9"),
            "What name should it have?",
            &[],
            T,
        )
        .unwrap();
        let item = asked.item.id;
        assert_eq!(
            fixture.answer(&id, &item, &pick("Anything")).unwrap_err(),
            ThreadError::UnknownOption("Anything".into())
        );
        fixture
            .answer(
                &id,
                &item,
                &Reply {
                    selected: vec![],
                    text: Some("Quokka".into()),
                },
            )
            .unwrap();
        assert!(fixture.entry(&id).waiting().is_none());
    }

    #[test]
    fn answering_the_wrong_thing_is_told_apart() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let note = fixture
            .note(&id, &Actor::Human, "just so you know")
            .unwrap();
        assert_eq!(
            fixture
                .answer(&id, &note.item.id, &pick("Yes"))
                .unwrap_err(),
            ThreadError::NotAQuestion
        );
        assert_eq!(
            fixture.answer(&id, "missing", &pick("Yes")).unwrap_err(),
            ThreadError::ItemNotFound
        );
        assert_eq!(
            fixture.answer("missing", "x", &pick("Yes")).unwrap_err(),
            ThreadError::NotFound
        );
    }

    #[test]
    fn what_is_written_is_checked_against_the_limits() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let human = Actor::Human;
        assert_eq!(
            fixture.note(&id, &human, "  ").unwrap_err(),
            ThreadError::Empty
        );
        assert_eq!(
            fixture
                .note(&id, &human, &"x".repeat(MAX_TEXT_CHARS + 1))
                .unwrap_err(),
            ThreadError::TooLong {
                limit: MAX_TEXT_CHARS
            }
        );
        fixture
            .note(&id, &human, &"é".repeat(MAX_TEXT_CHARS))
            .unwrap();

        let many: Vec<AskedOption> = (0..=MAX_OPTIONS)
            .map(|n| AskedOption::new(format!("option {n}"), false))
            .collect();
        assert_eq!(
            ask_at(
                &fixture.path,
                &fixture.lock,
                PROJECT,
                &id,
                &human,
                "Pick",
                &many,
                T
            )
            .unwrap_err(),
            ThreadError::TooManyOptions { limit: MAX_OPTIONS }
        );
        let long = [AskedOption::new("o".repeat(MAX_OPTION_CHARS + 1), false)];
        assert_eq!(
            ask_at(
                &fixture.path,
                &fixture.lock,
                PROJECT,
                &id,
                &human,
                "Pick",
                &long,
                T
            )
            .unwrap_err(),
            ThreadError::TooLong {
                limit: MAX_OPTION_CHARS
            }
        );
        // Blanks and repeats fold away; a repeat that is recommended recommends the first.
        let tidy = ask_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &id,
            &human,
            "Pick",
            &[
                AskedOption::new(" A ", false),
                AskedOption::new("", true),
                AskedOption::new("A", true),
                AskedOption::new("B", false),
            ],
            T,
        )
        .unwrap();
        assert_eq!(
            tidy.item.asked().unwrap().options,
            vec![AskedOption::new("A", true), AskedOption::new("B", false)]
        );
    }

    #[test]
    fn a_thread_holds_a_limited_number_of_items() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        for n in 0..MAX_ITEMS {
            fixture
                .note(&id, &Actor::Human, &format!("note {n}"))
                .unwrap();
        }
        assert_eq!(
            fixture.note(&id, &Actor::Human, "one more").unwrap_err(),
            ThreadError::Full { limit: MAX_ITEMS }
        );
        assert_eq!(fixture.entry(&id).thread.len(), MAX_ITEMS);
    }

    #[test]
    fn an_agent_may_not_write_on_a_reminder_or_on_what_another_agent_holds() {
        let fixture = Fixture::new();
        let reminder = fixture.todo("call mum");
        set_reminder_only_at(&fixture.path, &fixture.lock, PROJECT, &reminder, true).unwrap();
        let cursor = agent("cursor", "s1");
        let claude = agent("claude", "s2");

        assert_eq!(
            fixture.note(&reminder, &cursor, "on it").unwrap_err(),
            ThreadError::Refused(Refusal::ReminderOnly)
        );
        assert_eq!(
            fixture.ask(&reminder, &cursor, "When?").unwrap_err(),
            ThreadError::Refused(Refusal::ReminderOnly)
        );
        fixture
            .note(&reminder, &Actor::Human, "a person may")
            .unwrap();

        let held = fixture.todo("refactor");
        claim_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &held,
            &cursor,
            T,
            DEFAULT_LEASE_MS,
        )
        .unwrap();
        assert!(matches!(
            fixture.note(&held, &claude, "me too").unwrap_err(),
            ThreadError::Refused(Refusal::ClaimedByOther(_))
        ));
        fixture.note(&held, &cursor, "the owner may").unwrap();
        fixture.note(&held, &Actor::Human, "a person may").unwrap();
        assert_eq!(fixture.entry(&held).thread.len(), 2);

        // An unclaimed todo is open to any Agent.
        let free = fixture.todo("docs");
        fixture.note(&free, &claude, "found something").unwrap();
    }

    #[test]
    fn a_todo_waiting_for_the_person_cannot_be_claimed() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let cursor = agent("cursor", "s1");
        let asked = fixture.ask(&id, &cursor, "Release?").unwrap();
        let refused = claim_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &id,
            &agent("claude", "s2"),
            T,
            DEFAULT_LEASE_MS,
        )
        .unwrap_err();
        let super::super::ClaimError::WaitingForHuman(waiting) = refused else {
            panic!("expected a refusal because of the open question");
        };
        assert_eq!(waiting.question, "Release?");
        assert!(fixture.entry(&id).claim.is_none());

        fixture.answer(&id, &asked.item.id, &pick("Yes")).unwrap();
        claim_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &id,
            &agent("claude", "s2"),
            T,
            DEFAULT_LEASE_MS,
        )
        .unwrap();
    }

    #[test]
    fn the_thread_goes_into_the_history_and_comes_back_on_restore() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        take_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            std::slice::from_ref(&id),
            10,
        );

        assert!(list_at(&fixture.path, PROJECT).is_empty());
        let done = history_at(&fixture.path, PROJECT);
        assert_eq!(done[0].thread.len(), 1);

        // The question can still be answered from the history; the answer stays with the todo.
        let answered = fixture.answer(&id, &asked.item.id, &pick("No")).unwrap();
        assert!(!answered.pending);
        assert!(restore_at(&fixture.path, &fixture.lock, PROJECT, &id));
        let restored = fixture.entry(&id);
        assert_eq!(restored.thread.len(), 1);
        assert!(restored.waiting().is_none());
        assert_eq!(
            restored.thread[0]
                .asked()
                .unwrap()
                .answer
                .as_ref()
                .unwrap()
                .selected,
            vec!["No".to_string()]
        );
    }

    #[test]
    fn a_person_takes_items_off_a_thread() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        let note = fixture.note(&id, &Actor::Human, "keep").unwrap();
        assert!(fixture.entry(&id).waiting().is_some());

        let removed =
            remove_item_at(&fixture.path, &fixture.lock, PROJECT, &id, &asked.item.id).unwrap();
        assert_eq!(removed.id, asked.item.id);
        assert!(fixture.entry(&id).waiting().is_none());
        assert_eq!(fixture.entry(&id).thread[0].id, note.item.id);
        assert_eq!(
            remove_item_at(&fixture.path, &fixture.lock, PROJECT, &id, &asked.item.id).unwrap_err(),
            ThreadError::ItemNotFound
        );
    }

    #[test]
    fn a_note_can_attach_files_to_the_todo() {
        // Attaching a file copies it under the account's state directory: pin a sandbox so the real
        // account never sees it.
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("report.md");
        std::fs::write(&file, "# report").unwrap();
        let cursor = agent("cursor", "s1");

        let noted = write_note_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &id,
            &cursor,
            "Results are in the report",
            &[file.to_string_lossy().into_owned()],
            dir.path(),
            T,
        )
        .unwrap();
        let ThreadBody::Note(note) = &noted.item.body else {
            panic!("a note");
        };
        assert_eq!(note.files.len(), 1);
        assert_eq!(note.files[0].name, "report.md");
        let entry = fixture.entry(&id);
        assert_eq!(entry.attachments.len(), 1);
        assert_eq!(entry.attachments[0].id, note.files[0].id);
        assert_eq!(entry.attachments[0].added_by.as_ref(), Some(&cursor));

        // A refused note leaves no attachment behind.
        let other = fixture.todo("reminder");
        set_reminder_only_at(&fixture.path, &fixture.lock, PROJECT, &other, true).unwrap();
        assert!(write_note_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &other,
            &cursor,
            "x",
            &[file.to_string_lossy().into_owned()],
            dir.path(),
            T,
        )
        .is_err());
        assert!(fixture.entry(&other).attachments.is_empty());
    }

    // ----- Cards of questions -----

    use crate::models::{MessagePrompt, TodoQuestionRef};

    /// The card of a question, as the daemon builds it.
    fn card(todo: &str, item: &str) -> AskRequest {
        let mut request = AskRequest::new(MessagePrompt::default(), vec![], false);
        request.todo_question = Some(TodoQuestionRef {
            todo_id: todo.into(),
            item_id: item.into(),
        });
        request
    }

    fn sent(answer: QuestionAnswer) -> ChannelResult {
        ChannelResult {
            action: ChannelAction::Send,
            answers: vec![answer],
            source_channel_id: "popup".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        }
    }

    fn picked(option: &str, text: Option<&str>) -> QuestionAnswer {
        QuestionAnswer {
            selected_options: vec![option.into()],
            user_input: text.map(str::to_string),
            ..QuestionAnswer::default()
        }
    }

    #[test]
    fn open_questions_are_the_unanswered_ones_of_queued_todos_oldest_first() {
        let fixture = Fixture::new();
        let first = fixture.todo("first");
        let second = fixture.todo("second");
        let cursor = agent("cursor", "s1");
        let later = ask_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &second,
            &cursor,
            "Later?",
            &[],
            T + 50,
        )
        .unwrap();
        let earlier = fixture.ask(&first, &cursor, "Earlier?").unwrap();
        let answered = fixture.ask(&first, &cursor, "Answered?").unwrap();
        fixture
            .note(&first, &cursor, "a note is no question")
            .unwrap();
        fixture
            .answer(&first, &answered.item.id, &pick("Yes"))
            .unwrap();

        let open = open_questions_at(&fixture.path);
        let ids: Vec<_> = open.iter().map(|q| q.item_id.as_str()).collect();
        assert_eq!(ids, [earlier.item.id.as_str(), later.item.id.as_str()]);
        assert_eq!(open[0].todo_id, first);
        assert_eq!(open[0].todo_text, "first");
        assert_eq!(open[0].project, PROJECT);
        assert_eq!(open[0].asked_by, cursor);
        assert_eq!(open[0].question, "Earlier?");
        assert_eq!(open[0].options[0], AskedOption::new("Yes", true));
        assert!(open[1].options.is_empty());

        // A todo that left the queue takes its questions along, and brings them back when restored.
        take_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            std::slice::from_ref(&first),
            10,
        );
        let open = open_questions_at(&fixture.path);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].item_id, later.item.id);
        assert!(restore_at(&fixture.path, &fixture.lock, PROJECT, &first));
        assert_eq!(open_questions_at(&fixture.path).len(), 2);
    }

    #[test]
    fn what_a_card_collected_goes_onto_the_thread_as_the_persons_answer() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        let request = card(&id, &asked.item.id);

        super::super::replace_cached_contents(&fixture.path, TodoFile::default());
        let result = sent(picked("Yes", Some("after lunch")));
        let answered = apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &request,
            &result,
            T + 9,
        )
        .expect("a card of a question")
        .unwrap();
        assert!(answered.pending);
        let answer = fixture.entry(&id).thread[0]
            .asked()
            .unwrap()
            .answer
            .clone()
            .unwrap();
        assert_eq!(answer.by, Actor::Human);
        assert_eq!(answer.at_ms, T + 9);
        assert_eq!(answer.selected, vec!["Yes".to_string()]);
        assert_eq!(answer.text.as_deref(), Some("after lunch"));
        assert!(fixture.entry(&id).waiting().is_none());

        // The first answer stands, whichever surface gave the second.
        let again = sent(picked("No", None));
        assert_eq!(
            apply_card_answer_at(
                &fixture.path,
                &fixture.lock,
                PROJECT,
                &request,
                &again,
                T + 10
            )
            .unwrap()
            .unwrap_err(),
            ThreadError::AlreadyAnswered
        );
    }

    #[test]
    fn a_card_that_was_put_aside_or_is_no_questions_leaves_the_thread_alone() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();

        let mut cancelled = sent(picked("Yes", None));
        cancelled.action = ChannelAction::Cancel;
        assert!(apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &asked.item.id),
            &cancelled,
            T
        )
        .is_none());
        let ordinary = AskRequest::new(MessagePrompt::default(), vec![], false);
        assert!(apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &ordinary,
            &sent(picked("Yes", None)),
            T
        )
        .is_none());
        assert!(fixture.entry(&id).waiting().is_some());
    }

    #[test]
    fn a_card_whose_question_went_away_is_told_apart() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        let result = sent(picked("Yes", None));
        let apply = |todo: &str, item: &str| {
            apply_card_answer_at(
                &fixture.path,
                &fixture.lock,
                PROJECT,
                &card(todo, item),
                &result,
                T,
            )
            .unwrap()
            .unwrap_err()
        };

        assert_eq!(apply("no-such-todo", &asked.item.id), ThreadError::NotFound);
        assert_eq!(apply(&id, "no-such-item"), ThreadError::ItemNotFound);
        remove_item_at(&fixture.path, &fixture.lock, PROJECT, &id, &asked.item.id).unwrap();
        assert_eq!(apply(&id, &asked.item.id), ThreadError::ItemNotFound);
    }

    /// Checkouts of one repository are one project in todo sync, so the same todo (the same id) sits
    /// under a key of each of them. Puts a copy of the todo as it is now under each of `keys`.
    fn replicate(fixture: &Fixture, id: &str, keys: &[&str]) {
        let _guard = lock_at(&fixture.lock);
        let mut data = load_at(&fixture.path);
        let copy = data.projects[PROJECT]
            .iter()
            .find(|entry| entry.id == id)
            .unwrap()
            .clone();
        for key in keys {
            data.projects
                .entry((*key).to_string())
                .or_default()
                .push(copy.clone());
        }
        assert!(store_at(&fixture.path, data));
    }

    fn answered_in(fixture: &Fixture, project: &str, id: &str) -> bool {
        list_at(&fixture.path, project)
            .into_iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.thread.iter().find_map(|item| item.asked().cloned()))
            .is_some_and(|asked| asked.answer.is_some())
    }

    #[test]
    fn a_card_is_answered_in_the_project_it_was_raised_for_whatever_order_replicas_come_in() {
        // The projects are a hash map, read back in a different order each time. With eight replicas
        // that never saw the question, a lookup by todo id alone lands on the right one one time in
        // nine, so a few rounds make this fail for as long as it is looked up that way.
        let others: Vec<String> = (0..8).map(|n| format!("/replica-{n}")).collect();
        let others: Vec<&str> = others.iter().map(String::as_str).collect();
        for _ in 0..6 {
            let fixture = Fixture::new();
            let id = fixture.todo("ship it");
            replicate(&fixture, &id, &others);
            let asked = fixture
                .ask(&id, &agent("cursor", "s1"), "Release?")
                .unwrap();

            let answered = apply_card_answer_at(
                &fixture.path,
                &fixture.lock,
                PROJECT,
                &card(&id, &asked.item.id),
                &sent(picked("Yes", None)),
                T,
            )
            .unwrap();
            assert!(answered.is_ok(), "{answered:?}");
            assert!(answered_in(&fixture, PROJECT, &id));
            for other in &others {
                assert!(
                    list_at(&fixture.path, other)[0].thread.is_empty(),
                    "{other} never saw the question"
                );
            }
        }
    }

    #[test]
    fn the_answer_of_a_card_lands_in_its_own_project_when_replicas_hold_the_same_question() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        // Both ends have the question (the sync caught up) and no name order is the card's.
        replicate(&fixture, &id, &["/aaa-replica", "/zzz-replica"]);
        let request = card(&id, &asked.item.id);

        for (raised_for, others) in [
            (PROJECT, ["/aaa-replica", "/zzz-replica"]),
            ("/zzz-replica", [PROJECT, "/aaa-replica"]),
        ] {
            let fixture_copy = Fixture::new();
            std::fs::copy(&fixture.path, &fixture_copy.path).unwrap();
            apply_card_answer_at(
                &fixture_copy.path,
                &fixture_copy.lock,
                raised_for,
                &request,
                &sent(picked("Yes", None)),
                T,
            )
            .unwrap()
            .unwrap();
            assert!(answered_in(&fixture_copy, raised_for, &id));
            for other in others {
                assert!(
                    !answered_in(&fixture_copy, other, &id),
                    "{other} is not the card's project"
                );
            }
        }
    }

    #[test]
    fn a_card_whose_project_no_longer_holds_the_question_finds_the_replica_that_does() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        // A replica that has the todo but never saw the question, and sorts before the one that has it.
        replicate(&fixture, &id, &["/aaa-bare"]);
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();

        // The project the card was raised for holds nothing now.
        let result = sent(picked("Yes", None));
        let answered = apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            "/moved-away",
            &card(&id, &asked.item.id),
            &result,
            T,
        )
        .unwrap();
        assert!(answered.is_ok(), "{answered:?}");
        assert!(answered_in(&fixture, PROJECT, &id));
        assert!(!answered_in(&fixture, "/aaa-bare", &id));

        // A question no replica holds is told apart from a todo no replica holds.
        let gone = |todo: &str, item: &str| {
            apply_card_answer_at(
                &fixture.path,
                &fixture.lock,
                "/moved-away",
                &card(todo, item),
                &result,
                T,
            )
            .unwrap()
            .unwrap_err()
        };
        assert_eq!(gone(&id, "no-such-item"), ThreadError::ItemNotFound);
        assert_eq!(gone("no-such-todo", &asked.item.id), ThreadError::NotFound);
    }

    #[test]
    fn a_todo_waits_until_its_last_question_is_answered_through_a_card() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let first = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        let second = fixture.ask(&id, &agent("cursor", "s1"), "Tag it?").unwrap();
        replicate(&fixture, &id, &["/aaa-replica"]);
        let answer = |item: &str| {
            apply_card_answer_at(
                &fixture.path,
                &fixture.lock,
                PROJECT,
                &card(&id, item),
                &sent(picked("Yes", None)),
                T,
            )
            .unwrap()
            .unwrap()
        };

        assert!(answer(&first.item.id).pending);
        assert!(fixture.entry(&id).waiting().is_some());
        answer(&second.item.id);
        assert!(fixture.entry(&id).waiting().is_none());
    }

    #[test]
    fn a_card_answered_after_its_todo_was_finished_still_lands_on_the_thread() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        take_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            std::slice::from_ref(&id),
            10,
        );

        let answered = apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &asked.item.id),
            &sent(picked("Yes", None)),
            T,
        )
        .unwrap()
        .unwrap();
        assert!(!answered.pending);
        assert!(history_at(&fixture.path, PROJECT)[0].thread[0]
            .asked()
            .unwrap()
            .answer
            .is_some());
    }

    #[test]
    fn a_card_answer_longer_than_the_limit_is_cut_rather_than_refused() {
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Release?")
            .unwrap();
        let long = "x".repeat(MAX_TEXT_CHARS + 500);

        apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &asked.item.id),
            &sent(picked("Yes", Some(&long))),
            T,
        )
        .unwrap()
        .unwrap();
        let text = fixture.entry(&id).thread[0]
            .asked()
            .unwrap()
            .answer
            .clone()
            .unwrap()
            .text
            .unwrap();
        assert_eq!(text.chars().count(), MAX_TEXT_CHARS);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn pasted_images_and_files_sent_with_a_card_answer_stay_on_the_todo() {
        // Attaching copies files under the account's state directory: pin a sandbox so the real
        // account never sees them.
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Which design?")
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("design.md");
        std::fs::write(&file, "# design").unwrap();
        let mut answer = picked("Yes", Some("see the files"));
        answer.files = vec![file.to_string_lossy().into_owned()];
        answer.images = vec![crate::models::ImageAttachment {
            data: "data:image/png;base64,aGVsbG8=".into(),
            media_type: "image/png".into(),
            filename: Some("shot.png".into()),
        }];

        apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &asked.item.id),
            &sent(answer),
            T + 5,
        )
        .unwrap()
        .unwrap();

        let entry = fixture.entry(&id);
        let names: Vec<_> = entry.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["design.md", "shot.png"]);
        assert!(entry
            .attachments
            .iter()
            .all(|attachment| attachment.added_by.is_none()));
        assert_eq!(entry.thread.len(), 2);
        assert!(entry.thread[0].asked().unwrap().answer.is_some());
        let ThreadBody::Note(note) = &entry.thread[1].body else {
            panic!("a note after the answer");
        };
        assert_eq!(entry.thread[1].by, Actor::Human);
        assert_eq!(note.text, ATTACHMENTS_ONLY);
        assert_eq!(note.files.len(), 2);
    }

    #[test]
    fn an_answer_that_is_attachments_alone_is_an_answer() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Which design?")
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("design.md");
        std::fs::write(&file, "# design").unwrap();
        let answer = QuestionAnswer {
            files: vec![file.to_string_lossy().into_owned()],
            ..QuestionAnswer::default()
        };

        apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &asked.item.id),
            &sent(answer),
            T,
        )
        .unwrap()
        .unwrap();
        let entry = fixture.entry(&id);
        let given = entry.thread[0].asked().unwrap().answer.clone().unwrap();
        assert!(given.selected.is_empty());
        assert_eq!(given.text.as_deref(), Some(ATTACHMENTS_ONLY));
        assert_eq!(entry.attachments.len(), 1);

        // Nothing at all is no answer, and the question stays open.
        let other = fixture
            .ask(&id, &agent("cursor", "s1"), "Anything else?")
            .unwrap();
        let empty = apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &other.item.id),
            &sent(QuestionAnswer::default()),
            T,
        )
        .unwrap();
        assert_eq!(empty.unwrap_err(), ThreadError::NothingChosen);
        assert!(fixture.entry(&id).waiting().is_some());
    }

    fn answer_with_a_file(path: &Path) -> QuestionAnswer {
        QuestionAnswer {
            files: vec![path.to_string_lossy().into_owned()],
            ..QuestionAnswer::default()
        }
    }

    #[test]
    fn the_files_of_a_card_answer_stay_on_the_todo_when_its_thread_is_full() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Which design?")
            .unwrap();
        for n in 1..MAX_ITEMS {
            fixture
                .note(&id, &agent("cursor", "s1"), &format!("step {n}"))
                .unwrap();
        }
        assert_eq!(fixture.entry(&id).thread.len(), MAX_ITEMS);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("design.md");
        std::fs::write(&file, "# design").unwrap();

        apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &asked.item.id),
            &sent(answer_with_a_file(&file)),
            T,
        )
        .unwrap()
        .unwrap();

        // There is no room for the note that points at the file; the file is on the todo all the same.
        let entry = fixture.entry(&id);
        assert_eq!(entry.thread.len(), MAX_ITEMS);
        let given = entry.thread[0].asked().unwrap().answer.clone().unwrap();
        assert_eq!(given.text.as_deref(), Some(ATTACHMENTS_ONLY));
        let names: Vec<_> = entry.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["design.md"]);
        assert!(entry.attachments[0].available());
        assert!(entry.attachments[0].added_by.is_none());
    }

    #[test]
    fn a_card_answer_that_comes_again_does_not_attach_its_files_again() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Which design?")
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("design.md");
        std::fs::write(&file, "# design").unwrap();
        let request = card(&id, &asked.item.id);
        let result = sent(answer_with_a_file(&file));

        // A decision that was saved comes by again when the daemon restarts.
        apply_card_answer_at(&fixture.path, &fixture.lock, PROJECT, &request, &result, T)
            .unwrap()
            .unwrap();
        let again =
            apply_card_answer_at(&fixture.path, &fixture.lock, PROJECT, &request, &result, T)
                .unwrap();
        assert_eq!(again.unwrap_err(), ThreadError::AlreadyAnswered);

        let entry = fixture.entry(&id);
        assert_eq!(entry.attachments.len(), 1);
        assert_eq!(entry.thread.len(), 2);
    }

    /// Saves the interface language of the sandbox account; without one it follows the system's.
    fn speak(language: &str) {
        let mut config = crate::config::AppConfig::default();
        config.general.language = language.into();
        config.save_to(&crate::paths::config_file()).unwrap();
    }

    /// A card's answer comes with `file`, to a todo that holds all the attachments it may. What the
    /// thread says about it, once the answer is on it.
    fn note_on_a_full_todo_for(
        language: &str,
        file: impl FnOnce(&Path) -> std::path::PathBuf,
    ) -> String {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        speak(language);
        let fixture = Fixture::new();
        let id = fixture.todo("ship it");
        let asked = fixture
            .ask(&id, &agent("cursor", "s1"), "Which design?")
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let held: Vec<String> = (0..crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO)
            .map(|n| {
                let file = dir.path().join(format!("held-{n}.txt"));
                std::fs::write(&file, "held").unwrap();
                file.to_string_lossy().into_owned()
            })
            .collect();
        super::super::update_attachment_ids_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &id,
            &held,
            &[],
            None,
            T,
            dir.path(),
        )
        .unwrap();
        let file = file(dir.path());

        // The limit of a todo's attachments is a limit: the file does not go on and the answer does,
        // with a note that says which file was left out and why.
        apply_card_answer_at(
            &fixture.path,
            &fixture.lock,
            PROJECT,
            &card(&id, &asked.item.id),
            &sent(answer_with_a_file(&file)),
            T,
        )
        .unwrap()
        .unwrap();
        let entry = fixture.entry(&id);
        assert_eq!(
            entry.attachments.len(),
            crate::todo_attachments::MAX_ATTACHMENTS_PER_TODO
        );
        assert!(entry.thread[0].asked().unwrap().answer.is_some());
        assert_eq!(entry.thread.len(), 2);
        let ThreadBody::Note(note) = &entry.thread[1].body else {
            panic!("{:?}", entry.thread[1]);
        };
        assert_eq!(entry.thread[1].by, Actor::Human);
        assert!(note.files.is_empty());
        note.text.clone()
    }

    fn a_file_that_exists(directory: &Path) -> std::path::PathBuf {
        let file = directory.join("one-too-many.md");
        std::fs::write(&file, "# design").unwrap();
        file
    }

    #[test]
    fn a_todo_that_holds_all_the_attachments_it_may_still_gets_the_answer() {
        assert_eq!(
            note_on_a_full_todo_for("en", a_file_that_exists),
            "📎 Could not attach one-too-many.md: a todo can have at most 20 attachments"
        );
    }

    #[test]
    fn the_note_about_a_file_left_out_tells_a_chinese_reader_why_in_chinese() {
        assert_eq!(
            note_on_a_full_todo_for("zh", a_file_that_exists),
            "📎 未能附上 one-too-many.md：每条待办最多 20 个附件"
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_is_named_in_the_note_with_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let ghost = dir.path().join("ghost.md");
        assert_eq!(
            note_on_a_full_todo_for("zh", |_| ghost.clone()),
            format!(
                "📎 未能附上 ghost.md：文件不存在，或不是可读的普通文件：{}",
                ghost.display()
            )
        );
        assert_eq!(
            note_on_a_full_todo_for("en", |_| ghost.clone()),
            format!(
                "📎 Could not attach ghost.md: attachment does not exist or is not a readable \
                 regular file: {}",
                ghost.display()
            )
        );
    }

    #[test]
    fn a_chinese_note_leaves_the_raw_detail_of_an_unexpected_failure_to_the_log() {
        use crate::i18n::Lang;
        use crate::todo_attachments::AttachmentIssue;
        let given = answer_with_a_file(Path::new("/tmp/a.png"));
        let failed = ThreadError::Attachment(AttachmentIssue::other(
            "failed to prepare attachment /tmp/a.png: Permission denied (os error 13)",
        ));
        assert_eq!(
            files_not_kept(&given, &failed, Lang::Zh),
            "📎 未能附上 a.png：处理文件时出错，详情见 AskHuman daemon logs"
        );
        assert_eq!(
            files_not_kept(&given, &failed, Lang::En),
            "📎 Could not attach a.png: failed to prepare attachment /tmp/a.png: Permission denied \
             (os error 13)"
        );
        // A reason that is no trouble with the files is still said as it is.
        assert_eq!(
            files_not_kept(&given, &ThreadError::Persist, Lang::Zh),
            "📎 未能附上 a.png：failed to persist todos.json"
        );
    }
}
