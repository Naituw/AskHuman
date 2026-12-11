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

use super::{load_at, lock_at, store_at, Actor, DoneTodoEntry, Refusal, TodoEntry, TodoFile};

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
        Ok(match serde_json::from_value::<KnownBody>(value.clone()) {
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
    Attachment(String),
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
            Self::Attachment(message) => f.write_str(message),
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
    let before = super::list_at(path, project)
        .into_iter()
        .find(|entry| entry.id == todo_id)
        .ok_or(ThreadError::NotFound)?;
    // Refuse before copying any file: a refused note must leave no attachment behind.
    if let Some(refusal) = before.refusal_for(by, now_ms) {
        return Err(ThreadError::Refused(refusal));
    }
    if before.thread.len() >= MAX_ITEMS {
        return Err(ThreadError::Full { limit: MAX_ITEMS });
    }
    let mut files = Vec::new();
    if !raw_paths.is_empty() {
        let updated = super::update_attachment_ids_at(
            path,
            lock,
            project,
            todo_id,
            raw_paths,
            &[],
            by.is_agent().then_some(by),
            cwd,
        )
        .map_err(|error| match error {
            super::UpdateError::NotFound => ThreadError::NotFound,
            super::UpdateError::Persist => ThreadError::Persist,
            other => ThreadError::Attachment(other.to_string()),
        })?;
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

    let _guard = lock_at(lock);
    let mut data = load_at(path);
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

// ===== On the account's queue =====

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
}
