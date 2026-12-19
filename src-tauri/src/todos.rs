//! Project-scoped todo queue (spec `docs/specs/todo-whats-next.md` D1).
//!
//! `~/.askhuman/state/todos.json` is the single source of truth. Each process shares an immutable
//! snapshot between unlocked reads while the file fingerprint stays the same. Mutations
//! take an exclusive advisory lock (`todos.lock`, same pattern as the history write lock;
//! best-effort no-op off Unix) around the read-modify-write, and the file itself is written
//! atomically (tmp + rename). Empty project keys are pruned on write.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

mod offer;
pub use offer::{offer, Offer};
pub mod status;
mod thread;
pub use thread::{
    answer, apply_card_answer, ask_at, open_questions_at, remove_item, write_note, write_note_at,
    Answer, AskedOption, OpenQuestion, Reply, ThreadBody, ThreadError, ThreadItem, Waiting,
    MAX_TEXT_CHARS,
};
#[cfg(test)]
pub use thread::{answer_at, remove_item_at, Asked, Note};

/// Who did something to a todo: a person, or an Agent session. What a caller may do can depend on it
/// (an Agent removes only the attachments an Agent added).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Actor {
    Human,
    #[serde(rename_all = "camelCase")]
    Agent {
        /// The Agent family, as `AgentKind::as_str` spells it (kept a string so a family this build
        /// does not know still reads back).
        agent_kind: String,
        /// The conversation, when the host told us which one it was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
}

impl Actor {
    pub fn is_agent(&self) -> bool {
        matches!(self, Self::Agent { .. })
    }

    /// Whether `other` is the same claimant: the same Agent family and conversation. An Agent whose
    /// host did not say which conversation it was is told apart by its family alone.
    pub fn is_same_claimant(&self, other: &Actor) -> bool {
        match (self, other) {
            (Actor::Human, Actor::Human) => true,
            (
                Actor::Agent {
                    agent_kind,
                    session_id,
                },
                Actor::Agent {
                    agent_kind: other_kind,
                    session_id: other_session,
                },
            ) => agent_kind == other_kind && session_id == other_session,
            _ => false,
        }
    }
}

/// How long a claim holds without a sign of life from its owner (docs/specs/todo-collaboration.md I4).
pub const DEFAULT_LEASE_MS: u64 = 2 * 60 * 60 * 1000;

/// "I am working on this": an Agent's hold on a pending todo. It stays in the queue, labeled with who
/// holds it, and lapses by itself: the lease runs out, or the owner's conversation ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    pub by: Actor,
    #[serde(default)]
    pub at_ms: u64,
    /// The claim counts only until this moment. Nothing sweeps expired claims away: every reader
    /// asks [`Claim::is_live`], so an expired one is simply not there.
    #[serde(default)]
    pub lease_until_ms: u64,
}

impl Claim {
    pub fn is_live(&self, now_ms: u64) -> bool {
        self.lease_until_ms > now_ms
    }
}

/// How a todo left the queue (recorded in the execution history).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoneHow {
    /// An Agent reported it finished (`todo done`).
    Agent,
    /// A snapshot was dispatched, including handoffs recorded by older versions.
    Dispatched,
    /// A person ticked it in the window, in IM or on the phone.
    Checked,
}

/// Who completed a todo and how, as the history records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub by: Option<Actor>,
    pub how: DoneHow,
}

impl Completion {
    /// A person picked it as the next task.
    pub fn dispatched() -> Self {
        Self {
            by: Some(Actor::Human),
            how: DoneHow::Dispatched,
        }
    }

    /// A person ticked it off.
    pub fn checked() -> Self {
        Self {
            by: Some(Actor::Human),
            how: DoneHow::Checked,
        }
    }

    /// An Agent reported it done.
    pub fn by_agent(actor: Actor) -> Self {
        Self {
            by: Some(actor),
            how: DoneHow::Agent,
        }
    }
}

/// One pending todo entry. FIFO order is the `Vec` order in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoEntry {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub created_at_ms: u64,
    /// Agent family that invoked CLI `todo add`; absent for human/GUI/IM additions and old data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// Files and images owned by or referenced from this todo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::todo_attachments::TodoAttachment>,
    /// The Agent conversation that added it; absent when a person did (and in old data).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<Actor>,
    /// The Agent working on it now. May have lapsed: read it through [`TodoEntry::live_claim`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<Claim>,
    /// The person marked it as a reminder for themself: no Agent may claim or complete it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reminder_only: bool,
    /// What was written on it and asked about it, oldest first (see [`thread`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thread: Vec<ThreadItem>,
}

impl TodoEntry {
    /// The claim on this todo at `now_ms`, ignoring one whose lease has run out.
    pub fn live_claim(&self, now_ms: u64) -> Option<&Claim> {
        self.claim.as_ref().filter(|claim| claim.is_live(now_ms))
    }
}

/// 一条已执行的历史待办（第 16 轮定案：仅「执行出队」进历史，手动删除/清空不记）。
/// 文件内按完成时间正序追加，展示端倒序。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoneTodoEntry {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub created_at_ms: u64,
    /// Preserved from the pending entry so execution history retains its origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    #[serde(default)]
    pub done_at_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::todo_attachments::TodoAttachment>,
    /// Kept from the pending entry so a restored todo is the one that was completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<Actor>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reminder_only: bool,
    /// Who completed it; absent in history recorded before this was kept, and for completions that
    /// reached this Mac from another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_by: Option<Actor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_how: Option<DoneHow>,
    /// Kept from the pending entry: the thread goes into the history with its todo and back out when
    /// the todo is restored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thread: Vec<ThreadItem>,
}

/// 选项类展示点（whats-next 卡 / Stop 卡 / IM `/todo-rm` 删除卡）最多列出的待办条数
/// （第 14 轮定案：前 10 条 + 溢出提示；TG 键盘 ≤100、Slack actions ≤25 等渠道硬限制的安全值）。
/// 顺序靠 GUI 待办窗口拖拽调整，头部优先展示。
pub const MAX_OPTION_TODOS: usize = 10;

/// Overflow note for IM surfaces when `omitted` todos did not fit within the option limit.
pub fn overflow_note_for_omitted(omitted: usize, lang: crate::i18n::Lang) -> Option<String> {
    (omitted > 0)
        .then(|| crate::i18n::tr(lang, "todo.moreNote").replace("{n}", &omitted.to_string()))
}

/// 溢出提示（第 14 轮定案）：附在问题/卡片正文尾部；`total` ≤ 上限时 None。
pub fn overflow_note(total: usize, lang: crate::i18n::Lang) -> Option<String> {
    overflow_note_for_omitted(total.saturating_sub(MAX_OPTION_TODOS), lang)
}

pub fn attachment_badge(lang: crate::i18n::Lang, count: usize) -> String {
    crate::i18n::tr(lang, "todo.attachmentBadge").replace("{n}", &count.to_string())
}

/// Split a generated attachment badge from a todo option label for rich channel rendering.
/// Requiring the exact localized count shape avoids treating arbitrary bracket text as a badge.
pub fn split_attachment_badge(text: &str) -> (&str, Option<&str>) {
    let Some(badge_start) = text.rfind(" 【") else {
        return (text, None);
    };
    let body = &text[..badge_start];
    let badge = &text[badge_start + 1..];
    let Some(inner) = badge
        .strip_prefix('【')
        .and_then(|value| value.strip_suffix('】'))
    else {
        return (text, None);
    };
    let count = inner
        .strip_suffix(" 个附件")
        .or_else(|| inner.strip_suffix(" attachments"));
    if count.is_some_and(|value| value.parse::<usize>().is_ok()) {
        (body, Some(badge))
    } else {
        (text, None)
    }
}

pub fn option_label(lang: crate::i18n::Lang, entry: &TodoEntry) -> String {
    let badge = if entry.attachments.is_empty() {
        String::new()
    } else {
        format!(" {}", attachment_badge(lang, entry.attachments.len()))
    };
    format!(
        "{}{}{badge}",
        crate::i18n::tr(lang, "whatsNext.todoPrefix"),
        entry.text
    )
}

/// On-disk shape: project key (git root path) → FIFO entries, plus per-project execution
/// history (round 16; capped by the `todo_history_limit` setting at record time).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TodoFile {
    #[serde(default)]
    pub(crate) projects: HashMap<String, Vec<TodoEntry>>,
    #[serde(default)]
    pub(crate) history: HashMap<String, Vec<DoneTodoEntry>>,
}

impl TodoFile {
    fn pending_entry(&self, project: &str, id: &str) -> Option<&TodoEntry> {
        self.projects
            .get(project.trim())?
            .iter()
            .find(|entry| entry.id == id)
    }

    /// Drop empty queues / histories, exactly like [`store_at`] does on write.
    pub(crate) fn pruned(mut self) -> TodoFile {
        self.projects.retain(|_, entries| !entries.is_empty());
        self.history.retain(|_, entries| !entries.is_empty());
        self
    }
}

pub(crate) fn todos_file() -> PathBuf {
    crate::paths::state_dir().join("todos.json")
}

pub(crate) fn todos_lock() -> PathBuf {
    crate::paths::state_dir().join("todos.lock")
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The inode identifies replacements and Unix ctime catches in-place edits that restore mtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileFingerprint {
    len: u64,
    modified_ns: u128,
    changed_ns: i128,
    dev: u64,
    ino: u64,
}

impl FileFingerprint {
    pub(crate) fn of(path: &Path) -> Option<Self> {
        Self::from_metadata(&std::fs::metadata(path).ok()?)
    }

    fn from_metadata(meta: &std::fs::Metadata) -> Option<Self> {
        #[cfg(unix)]
        let (dev, ino, changed_ns) = {
            use std::os::unix::fs::MetadataExt;
            let changed_ns =
                i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
            (meta.dev(), meta.ino(), changed_ns)
        };
        #[cfg(not(unix))]
        let (dev, ino, changed_ns) = (
            0,
            0,
            meta.created()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_nanos() as i128,
        );
        Some(Self {
            len: meta.len(),
            modified_ns: meta
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_nanos(),
            changed_ns,
            dev,
            ino,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StoreRevision(FileFingerprint, u64);

impl std::fmt::Display for StoreRevision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(stamp, generation) = self;
        write!(
            f,
            "{}-{}-{}-{}-{}-{generation}",
            stamp.len, stamp.modified_ns, stamp.changed_ns, stamp.dev, stamp.ino
        )
    }
}

struct TodoStoreSnapshot {
    revision: StoreRevision,
    file: Arc<TodoFile>,
}

#[derive(Default)]
struct StoreCache {
    generation: u64,
    snapshot: Option<TodoStoreSnapshot>,
}

static STORES: LazyLock<Mutex<HashMap<PathBuf, StoreCache>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A poisoned cache can be discarded and rebuilt from the authoritative store.
pub(crate) fn lock_cache<T>(
    cache: &Mutex<HashMap<PathBuf, T>>,
) -> MutexGuard<'_, HashMap<PathBuf, T>> {
    cache.lock().unwrap_or_else(|error| {
        let mut guard = error.into_inner();
        guard.clear();
        cache.clear_poison();
        guard
    })
}

/// Serialize cache fills so concurrent requests for one revision share a single parse.
/// Take the fingerprint before reading, so an intervening rename always misses on the next read.
fn cached_file_at(path: &Path) -> Result<Arc<TodoFile>, ReadError> {
    let mut stores = lock_cache(&STORES);
    let store = match stores.get_mut(path) {
        Some(store) => store,
        None => stores.entry(path.to_owned()).or_default(),
    };
    let Some(fingerprint) = FileFingerprint::of(path) else {
        store.snapshot = None;
        return load_checked_at(path).map(Arc::new);
    };
    let revision = StoreRevision(fingerprint, store.generation);
    if let Some(snapshot) = &store.snapshot {
        if snapshot.revision == revision {
            return Ok(Arc::clone(&snapshot.file));
        }
    }
    store.snapshot = None;
    let file = Arc::new(load_checked_at(path)?);
    store.snapshot = Some(TodoStoreSnapshot {
        revision,
        file: Arc::clone(&file),
    });
    Ok(file)
}

pub(crate) fn snapshot_at(path: &Path) -> Arc<TodoFile> {
    cached_file_at(path).unwrap_or_default()
}

/// Always read from disk for locked mutations and read-back verification.
fn load_at(path: &Path) -> TodoFile {
    load_checked_at(path).unwrap_or_default()
}

/// Atomic write; prunes projects with no entries.
/// Returns `true` only when the file was fully replaced (tmp write + rename both ok).
/// Callers that must not report a false success (CLI / MCP `todo_add`) should surface
/// `false` as a hard error; other mutators keep best-effort behavior.
fn store_at(path: &Path, mut data: TodoFile) -> bool {
    data.projects.retain(|_, entries| !entries.is_empty());
    data.history.retain(|_, entries| !entries.is_empty());
    let Ok(json) = serde_json::to_string_pretty(&data) else {
        return false;
    };
    if let Some(dir) = path.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
    }
    let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4()));
    let Ok(mut file) = std::fs::File::create(&tmp) else {
        return false;
    };
    if file.write_all(json.as_bytes()).is_err() {
        return false;
    }
    // Rename changes ctime. Stamp our open file after the rename, while publication is serialized
    // with readers, so another writer's replacement cannot be paired with our data.
    let mut stores = lock_cache(&STORES);
    if std::fs::rename(&tmp, path).is_ok() {
        let store = stores.entry(path.to_owned()).or_default();
        store.generation += 1;
        let fingerprint = file
            .metadata()
            .ok()
            .and_then(|meta| FileFingerprint::from_metadata(&meta));
        store.snapshot = fingerprint.map(|stamp| TodoStoreSnapshot {
            revision: StoreRevision(stamp, store.generation),
            file: Arc::new(data),
        });
        true
    } else {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}

// ===== Cross-process write lock (same pattern as history.rs) =====

fn lock_at(path: &Path) -> Option<crate::file_lock::FileLock> {
    crate::file_lock::FileLock::exclusive(path).ok()
}

// ===== Whole-file access for the iCloud sync core (docs/specs/todo-sync.md) =====
//
// The sync core diffs and rewrites several projects in one read-modify-write, which none of the
// per-project mutators above can express. It goes through a [`Session`]: the same advisory lock the
// mutators take, held for the session's lifetime, plus a *checked* read — a corrupt file must never be
// mistaken for "the user deleted everything" (that would tombstone every todo in the cloud). The
// existing mutators are untouched.

/// Why [`Session::read`] could not produce a trustworthy view of `todos.json`.
#[derive(Debug)]
pub(crate) enum ReadError {
    Unreadable(std::io::Error),
    Corrupt(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Unreadable(e) => write!(f, "todos.json is unreadable: {e}"),
            ReadError::Corrupt(e) => write!(f, "todos.json is corrupt: {e}"),
        }
    }
}

#[cfg(test)]
static PARSES: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(test)]
pub(crate) fn parse_count(path: &Path) -> usize {
    lock_cache(&PARSES).get(path).copied().unwrap_or_default()
}

/// Simulate a cache hit whose contents disagree with the authoritative file.
#[cfg(test)]
fn replace_cached_contents(path: &Path, file: TodoFile) {
    let mut stores = lock_cache(&STORES);
    let store = stores.get_mut(path).unwrap();
    store.snapshot.as_mut().unwrap().file = Arc::new(file);
}

/// Only a successfully parsed file supplies the references needed for orphan cleanup.
fn read_store_at(path: &Path) -> Result<Option<TodoFile>, ReadError> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(None),
        Ok(text) => {
            #[cfg(test)]
            {
                *lock_cache(&PARSES).entry(path.to_owned()).or_default() += 1;
            }
            serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| ReadError::Corrupt(e.to_string()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ReadError::Unreadable(e)),
    }
}

/// A missing or blank file is an empty store; anything else that does not parse is an error.
fn load_checked_at(path: &Path) -> Result<TodoFile, ReadError> {
    Ok(read_store_at(path)?.unwrap_or_default())
}

/// `todos.lock` held for as long as the session lives (best effort, like every mutator).
pub(crate) struct Session {
    path: PathBuf,
    _guard: Option<crate::file_lock::FileLock>,
}

impl Session {
    pub(crate) fn open(path: &Path, lock: &Path) -> Session {
        Session {
            path: path.to_path_buf(),
            _guard: lock_at(lock),
        }
    }

    pub(crate) fn read(&self) -> Result<TodoFile, ReadError> {
        load_checked_at(&self.path)
    }

    /// Atomic replace; `false` when the file could not be fully written.
    pub(crate) fn write(&self, data: TodoFile) -> bool {
        store_at(&self.path, data)
    }
}

/// Unlocked, checked read for display paths.
pub(crate) fn read_checked_at(path: &Path) -> Result<TodoFile, ReadError> {
    cached_file_at(path).map(Arc::unwrap_or_clone)
}

/// Normalize a project key/text pair for storage; `None` when unusable.
fn normalized(project: &str, text: &str) -> Option<(String, String)> {
    let project = project.trim();
    let text = text.trim();
    (!project.is_empty() && !text.is_empty()).then(|| (project.to_string(), text.to_string()))
}

// ===== Public API (default paths) =====

/// Pending todos of a project (FIFO). Missing file / unknown project → empty.
pub fn list(project: &str) -> Vec<TodoEntry> {
    list_at(&todos_file(), project)
}

/// Full snapshot: project key → entries (GUI window / project selector).
pub fn all() -> HashMap<String, Vec<TodoEntry>> {
    snapshot_at(&todos_file()).projects.clone()
}

/// Read pending todos and execution history together from the local store.
pub(crate) fn snapshot() -> TodoFile {
    Arc::unwrap_or_clone(snapshot_at(&todos_file()))
}

/// A todo found by its id alone. A reference in a message names a todo, not the project directory it
/// sits under on this Mac (after a sync the same todo may sit under several).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    Pending {
        project: String,
        entry: TodoEntry,
    },
    Done {
        project: String,
        entry: DoneTodoEntry,
    },
}

/// How a referenced todo looks right now: what the chip standing for it in a message shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RefState {
    /// In the queue, nobody on it.
    Pending,
    /// An Agent holds it.
    Claimed,
    /// A question on it waits for the person's answer.
    Waiting,
    /// Finished: in the execution history.
    Done,
    /// Not on this Mac: removed, or not synced here yet.
    Gone,
}

impl Located {
    pub fn project(&self) -> &str {
        match self {
            Located::Pending { project, .. } | Located::Done { project, .. } => project,
        }
    }

    pub fn state(&self, now_ms: u64) -> RefState {
        match self {
            Located::Done { .. } => RefState::Done,
            Located::Pending { entry, .. } if entry.waiting().is_some() => RefState::Waiting,
            // A reminder meant for the person shows as plain pending even when an Agent's claim
            // is still on its record: the claim is not displayed there either.
            Located::Pending { entry, .. }
                if !entry.reminder_only && entry.live_claim(now_ms).is_some() =>
            {
                RefState::Claimed
            }
            Located::Pending { .. } => RefState::Pending,
        }
    }
}

/// Project keys in name order, the one called `near` (when there is one) first.
fn near_first<'a>(mut keys: Vec<&'a String>, near: Option<&str>) -> Vec<&'a String> {
    keys.sort_by(|a, b| {
        (Some(a.as_str()) != near)
            .cmp(&(Some(b.as_str()) != near))
            .then_with(|| a.cmp(b))
    });
    keys
}

impl TodoFile {
    /// The todo with this id. A pending one wins over a finished one, and several projects holding it
    /// are taken in name order so the answer does not change between reads.
    pub(crate) fn locate(&self, id: &str) -> Option<Located> {
        self.locate_near(id, None)
    }

    /// [`Self::locate`] that takes the copy `near` holds first. A panel opened from a project reads that
    /// project's own copy of a todo that replicas hold under several keys, so the todo is not taken for
    /// another project's.
    pub(crate) fn locate_near(&self, id: &str, near: Option<&str>) -> Option<Located> {
        let near = near.map(str::trim).filter(|near| !near.is_empty());
        let projects = near_first(self.projects.keys().collect(), near);
        for project in projects {
            if let Some(entry) = self.projects[project].iter().find(|entry| entry.id == id) {
                return Some(Located::Pending {
                    project: project.clone(),
                    entry: entry.clone(),
                });
            }
        }
        let histories = near_first(self.history.keys().collect(), near);
        for project in histories {
            // Newest completion first: a restored and finished-again todo has more than one record.
            if let Some(entry) = self.history[project]
                .iter()
                .rev()
                .find(|entry| entry.id == id)
            {
                return Some(Located::Done {
                    project: project.clone(),
                    entry: entry.clone(),
                });
            }
        }
        None
    }
}

/// The todo a reference names, wherever it sits on this Mac; the copy of the project `near` (the one
/// whose message names it) comes first.
pub fn locate_near(id: &str, near: Option<&str>) -> Option<Located> {
    snapshot_at(&todos_file()).locate_near(id, near)
}

pub fn cleanup_attachment_orphans() {
    // Keep the lock through deletion so a writer cannot add a reference during the sweep.
    let _guard = match crate::file_lock::FileLock::exclusive(&todos_lock()) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("askhuman: skipping todo attachment cleanup: cannot lock store: {error}");
            return;
        }
    };
    let data = match read_store_at(&todos_file()) {
        Ok(Some(data)) => data,
        Ok(None) => return,
        Err(error) => {
            eprintln!("askhuman: skipping todo attachment cleanup: {error}");
            return;
        }
    };
    let mut referenced = std::collections::HashSet::new();
    for attachment in data
        .projects
        .values()
        .flatten()
        .flat_map(|entry| entry.attachments.iter())
        .chain(
            data.history
                .values()
                .flatten()
                .flat_map(|entry| entry.attachments.iter()),
        )
    {
        referenced.insert(PathBuf::from(&attachment.path));
        if let Some(thumbnail) = &attachment.thumbnail_path {
            referenced.insert(PathBuf::from(thumbnail));
        }
    }
    crate::todo_attachments::cleanup_orphans(&referenced);
}

/// Why [`add`] / [`add_with_attachments`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddError {
    /// Project key or text empty after trim.
    EmptyInput,
    /// Could not persist `todos.json` (permissions, sandbox, disk full, …).
    Persist,
    /// One or more attachment paths could not be prepared.
    Attachment(crate::todo_attachments::AttachmentIssue),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    NotFound,
    EmptyText,
    Conflict,
    UnknownAttachment,
    Persist,
    Attachment(crate::todo_attachments::AttachmentIssue),
    /// The Agent changing the attachments may not work on this todo (see [`Refusal`]).
    Refused(Refusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationError {
    Persist,
}

impl std::fmt::Display for MutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Persist => write!(f, "failed to persist todos.json"),
        }
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "todo not found"),
            Self::EmptyText => write!(f, "todo text must not be empty"),
            Self::Conflict => write!(f, "todo changed while it was being edited"),
            Self::UnknownAttachment => write!(f, "attachment does not belong to this todo"),
            Self::Persist => write!(f, "failed to persist todos.json"),
            Self::Attachment(issue) => write!(f, "{issue}"),
            Self::Refused(_) => write!(f, "this todo is not an agent's to change"),
        }
    }
}

/// Append one entry. Errors when input is empty or the write did not land on disk.
pub fn add(project: &str, text: &str) -> Result<TodoEntry, AddError> {
    add_at(&todos_file(), &todos_lock(), project, text)
}

/// Append a todo from the desktop window, with files resolved relative to `cwd`. Agents go through
/// `todo_command`, which records them as the ones who attached the files.
pub fn add_with_attachments(
    project: &str,
    text: &str,
    agent_kind: Option<crate::agents::AgentKind>,
    raw_paths: &[String],
    cwd: &Path,
) -> Result<TodoEntry, AddError> {
    add_with_attachments_at(
        &todos_file(),
        &todos_lock(),
        project,
        text,
        agent_kind.map(|agent| agent.as_str()),
        None,
        raw_paths,
        cwd,
    )
}

/// Take a fresh preflight under the lock, then release it before staging files.
fn pending_for_edit_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
) -> Result<TodoEntry, UpdateError> {
    let _guard = lock_at(lock).ok_or(UpdateError::Persist)?;
    load_checked_at(path)
        .map_err(|_| UpdateError::Persist)?
        .pending_entry(project, id)
        .cloned()
        .ok_or(UpdateError::NotFound)
}

/// Atomically save GUI text and attachment edits with optimistic concurrency checks.
#[allow(clippy::too_many_arguments)]
pub fn update_with_attachments(
    project: &str,
    id: &str,
    expected_text: &str,
    expected_attachment_ids: &[String],
    text: &str,
    keep_attachment_ids: &[String],
    add_paths: &[String],
    cwd: &Path,
) -> Result<TodoEntry, UpdateError> {
    let (path, lock) = (todos_file(), todos_lock());
    let current = pending_for_edit_at(&path, &lock, project, id)?;
    update_with_attachments_at(
        &path,
        &lock,
        project,
        &current,
        expected_text,
        expected_attachment_ids,
        text,
        keep_attachment_ids,
        add_paths,
        None,
        now_ms(),
        cwd,
    )
}

/// Add/remove attachments by stable ids on behalf of a person (desktop window). The existing text is
/// preserved.
pub fn update_attachment_ids(
    project: &str,
    id: &str,
    add_paths: &[String],
    remove_attachment_ids: &[String],
    cwd: &Path,
) -> Result<TodoEntry, UpdateError> {
    update_attachment_ids_at(
        &todos_file(),
        &todos_lock(),
        project,
        id,
        add_paths,
        remove_attachment_ids,
        None,
        now_ms(),
        cwd,
    )
}

/// [`update_attachment_ids`] on the given store. `added_by` is the Agent that does it, recorded on every
/// attachment this call stages and held to the rules of working on a todo as of `now_ms` (`None`: a
/// person did it, whom no rule restricts).
#[allow(clippy::too_many_arguments)]
pub fn update_attachment_ids_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    add_paths: &[String],
    remove_attachment_ids: &[String],
    added_by: Option<&Actor>,
    now_ms: u64,
    cwd: &Path,
) -> Result<TodoEntry, UpdateError> {
    let current = pending_for_edit_at(path, lock, project, id)?;
    let remove: std::collections::HashSet<&str> =
        remove_attachment_ids.iter().map(String::as_str).collect();
    if remove.iter().any(|id| {
        !current
            .attachments
            .iter()
            .any(|attachment| attachment.id == *id)
    }) {
        return Err(UpdateError::UnknownAttachment);
    }
    let expected_ids: Vec<String> = current
        .attachments
        .iter()
        .map(|attachment| attachment.id.clone())
        .collect();
    let keep_ids: Vec<String> = current
        .attachments
        .iter()
        .filter(|attachment| !remove.contains(attachment.id.as_str()))
        .map(|attachment| attachment.id.clone())
        .collect();
    update_with_attachments_at(
        path,
        lock,
        project,
        &current,
        &current.text,
        &expected_ids,
        &current.text,
        &keep_ids,
        add_paths,
        added_by,
        now_ms,
        cwd,
    )
}

/// 1-based list index of `id` in the project's pending queue, if present.
pub fn index_of(project: &str, id: &str) -> Option<usize> {
    snapshot_at(&todos_file())
        .projects
        .get(project.trim())?
        .iter()
        .position(|e| e.id == id)
        .map(|i| i + 1)
}

/// Remove one entry by id. Returns whether it existed.
pub fn remove(project: &str, id: &str) -> bool {
    remove_at(&todos_file(), &todos_lock(), project, id)
}

/// User-facing remove variant that distinguishes a missing entry from a failed disk commit.
pub fn remove_checked(project: &str, id: &str) -> Result<bool, MutationError> {
    remove_checked_at(&todos_file(), &todos_lock(), project, id)
}

/// User-facing clear variant that never reports removed entries when the disk commit failed.
pub fn clear_checked(project: &str) -> Result<usize, MutationError> {
    clear_checked_at(&todos_file(), &todos_lock(), project)
}

/// Archive snapshot dispatches after launch. An assignment by link leaves the entry in the queue.
pub fn take(project: &str, ids: &[String]) -> Vec<TodoEntry> {
    take_as(project, ids, &Completion::dispatched())
}

/// [`take`] with the completion recorded as the caller says: a person ticking a todo off in the
/// window is `Completion::checked()`, whereas picking it as the next task is the default.
pub fn take_as(project: &str, ids: &[String], completion: &Completion) -> Vec<TodoEntry> {
    let limit = crate::config::AppConfig::load_without_secrets()
        .general
        .todo_history_limit as usize;
    take_as_at(
        &todos_file(),
        &todos_lock(),
        project,
        ids,
        limit,
        completion,
    )
}

/// Execution history of a project, newest first (GUI history section).
pub fn history(project: &str) -> Vec<DoneTodoEntry> {
    history_at(&todos_file(), project)
}

/// Move a history entry back to the end of the pending queue (GUI "restore", round 16).
/// Returns whether the entry existed in history.
pub fn restore(project: &str, id: &str) -> bool {
    restore_at(&todos_file(), &todos_lock(), project, id)
}

pub fn clear_history_checked(project: &str) -> Result<usize, MutationError> {
    clear_history_checked_at(&todos_file(), &todos_lock(), project)
}

/// Reorder a project's queue to match `ids` (GUI drag handle, round 14). Best-effort under
/// concurrent add/remove: unknown ids are ignored, entries missing from `ids` keep their
/// relative order after the listed ones. Returns whether the stored order changed.
pub fn reorder(project: &str, ids: &[String]) -> bool {
    reorder_at(&todos_file(), &todos_lock(), project, ids)
}

/// Prepare outside `todos.lock`, then briefly revalidate attachment membership under the lock.
/// A mutation that commits first forces a retry; a mutation that acquires the lock after a
/// successful revalidation cannot retract the already-created delivery copy.
pub fn prepare_delivery_consistent(
    project: &str,
    todo_id: &str,
    expected: &[crate::todo_attachments::TodoAttachmentSnapshot],
    request_id: &str,
) -> crate::todo_attachments::TodoDelivery {
    const MAX_ATTEMPTS: usize = 3;

    for _ in 0..MAX_ATTEMPTS {
        let file = load_at(&todos_file());
        let snapshot = file
            .pending_entry(project, todo_id)
            .map(|entry| entry.attachments.as_slice());
        let delivery =
            crate::todo_attachments::prepare_delivery(todo_id, expected, snapshot, request_id);

        let _guard = lock_at(&todos_lock());
        let latest = load_at(&todos_file());
        if latest
            .pending_entry(project, todo_id)
            .map(|entry| entry.attachments.as_slice())
            == snapshot
        {
            return delivery;
        }
        drop(_guard);
        crate::todo_attachments::cleanup_delivery(request_id);
    }

    crate::todo_attachments::TodoDelivery {
        files: Vec::new(),
        warnings: expected
            .iter()
            .map(|attachment| {
                format!(
                    "Todo attachment changed while delivery was being prepared: {} ({})",
                    attachment.name, attachment.source_path
                )
            })
            .collect(),
    }
}

// ===== Path-parameterized implementations (unit-testable without touching the real home) =====

pub fn list_at(path: &Path, project: &str) -> Vec<TodoEntry> {
    snapshot_at(path)
        .projects
        .get(project.trim())
        .cloned()
        .unwrap_or_default()
}

pub fn add_at(path: &Path, lock: &Path, project: &str, text: &str) -> Result<TodoEntry, AddError> {
    add_impl(path, lock, project, text, None)
}

fn add_impl(
    path: &Path,
    lock: &Path,
    project: &str,
    text: &str,
    agent_kind: Option<&str>,
) -> Result<TodoEntry, AddError> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    add_with_attachments_at(path, lock, project, text, agent_kind, None, &[], &cwd)
}

/// [`add_with_attachments`] on the given store. `added_by` is recorded as the creator of the todo and
/// on every attachment this call stages (`None`: a person did it).
#[allow(clippy::too_many_arguments)]
pub fn add_with_attachments_at(
    path: &Path,
    lock: &Path,
    project: &str,
    text: &str,
    agent_kind: Option<&str>,
    added_by: Option<&Actor>,
    raw_paths: &[String],
    cwd: &Path,
) -> Result<TodoEntry, AddError> {
    let (project, text) = normalized(project, text).ok_or(AddError::EmptyInput)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut staged = crate::todo_attachments::stage_attachments(&id, raw_paths, &[], cwd)
        .map_err(|error| AddError::Attachment((&error).into()))?;
    staged.record_added_by(added_by);
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let entry = TodoEntry {
        id,
        text,
        created_at_ms: now_ms(),
        agent_kind: agent_kind.map(str::to_string),
        attachments: staged.attachments.clone(),
        created_by: added_by.cloned(),
        ..TodoEntry::default()
    };
    staged
        .commit_files()
        .map_err(|error| AddError::Attachment((&error).into()))?;
    data.projects
        .entry(project.clone())
        .or_default()
        .push(entry.clone());
    if !store_at(path, data) {
        staged.rollback_committed();
        return Err(AddError::Persist);
    }
    // Verify the bytes on disk independently of the snapshot published by store_at.
    if load_at(path).pending_entry(&project, &entry.id).is_none() {
        return Err(AddError::Persist);
    }
    Ok(entry)
}

#[allow(clippy::too_many_arguments)]
fn update_with_attachments_at(
    path: &Path,
    lock: &Path,
    project: &str,
    snapshot: &TodoEntry,
    expected_text: &str,
    expected_attachment_ids: &[String],
    text: &str,
    keep_attachment_ids: &[String],
    add_paths: &[String],
    added_by: Option<&Actor>,
    now_ms: u64,
    cwd: &Path,
) -> Result<TodoEntry, UpdateError> {
    let id = snapshot.id.as_str();
    let text = text.trim();
    if text.is_empty() {
        return Err(UpdateError::EmptyText);
    }
    // Refuse before copying any file; the check is repeated under the lock that writes.
    if let Some(refusal) = added_by.and_then(|actor| snapshot.refusal_for(actor, now_ms)) {
        return Err(UpdateError::Refused(refusal));
    }
    let matches_edit = |entry: &TodoEntry| {
        entry.text == expected_text
            && entry
                .attachments
                .iter()
                .map(|attachment| &attachment.id)
                .eq(expected_attachment_ids)
    };
    if !matches_edit(snapshot) {
        return Err(UpdateError::Conflict);
    }
    let keep: std::collections::HashSet<&str> =
        keep_attachment_ids.iter().map(String::as_str).collect();
    if keep.iter().any(|id| {
        !snapshot
            .attachments
            .iter()
            .any(|attachment| attachment.id == *id)
    }) {
        return Err(UpdateError::UnknownAttachment);
    }
    let kept: Vec<crate::todo_attachments::TodoAttachment> = snapshot
        .attachments
        .iter()
        .filter(|attachment| keep.contains(attachment.id.as_str()))
        .cloned()
        .collect();
    let mut staged = crate::todo_attachments::stage_attachments(id, add_paths, &kept, cwd)
        .map_err(|error| UpdateError::Attachment((&error).into()))?;
    staged.record_added_by(added_by);

    let _guard = lock_at(lock).ok_or(UpdateError::Persist)?;
    let mut data = load_checked_at(path).map_err(|_| UpdateError::Persist)?;
    let entry = data
        .projects
        .get_mut(project.trim())
        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        .ok_or(UpdateError::NotFound)?;
    if let Some(refusal) = added_by.and_then(|actor| entry.refusal_for(actor, now_ms)) {
        return Err(UpdateError::Refused(refusal));
    }
    if !matches_edit(entry) {
        return Err(UpdateError::Conflict);
    }
    if let Some(actor) = added_by {
        let removed_ids: Vec<_> = expected_attachment_ids
            .iter()
            .filter(|id| !keep.contains(id.as_str()))
            .cloned()
            .collect();
        crate::todo_command::authorize_removal(actor, entry, &removed_ids)
            .map_err(|_| UpdateError::Conflict)?;
    }

    staged
        .commit_files()
        .map_err(|error| UpdateError::Attachment((&error).into()))?;
    entry.text = text.to_string();
    // IDs can stay the same while metadata changes. Retain and clean up the locked versions.
    let removed: Vec<_> = entry
        .attachments
        .extract_if(.., |attachment| !keep.contains(attachment.id.as_str()))
        .collect();
    entry.attachments.extend(staged.attachments.clone());
    let updated = entry.clone();
    if !store_at(path, data) {
        staged.rollback_committed();
        return Err(UpdateError::Persist);
    }
    crate::todo_attachments::cleanup_attachments(&removed);
    Ok(updated)
}

pub fn set_text_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    text: &str,
) -> Option<String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return None;
    }
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let entry = data
        .projects
        .get_mut(project.trim())?
        .iter_mut()
        .find(|e| e.id == id)?;
    if entry.text == text {
        return Some(text);
    }
    entry.text = text.clone();
    if !store_at(path, data) {
        return None;
    }
    Some(text)
}

pub fn remove_at(path: &Path, lock: &Path, project: &str, id: &str) -> bool {
    remove_checked_at(path, lock, project, id).unwrap_or(false)
}

pub fn remove_checked_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
) -> Result<bool, MutationError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let Some(entries) = data.projects.get_mut(project.trim()) else {
        return Ok(false);
    };
    let before = entries.len();
    let removed_entries: Vec<TodoEntry> = entries.iter().filter(|e| e.id == id).cloned().collect();
    entries.retain(|e| e.id != id);
    let removed = entries.len() != before;
    if !removed {
        return Ok(false);
    }
    if !store_at(path, data) {
        return Err(MutationError::Persist);
    }
    for entry in removed_entries {
        crate::todo_attachments::cleanup_attachments(&entry.attachments);
    }
    Ok(true)
}

/// Clear a project's queue without reporting persistence failures (simulation and test helper;
/// production callers use [`clear_checked`]).
#[cfg(test)]
pub fn clear_at(path: &Path, lock: &Path, project: &str) -> usize {
    clear_checked_at(path, lock, project).unwrap_or(0)
}

fn clear_checked_at(path: &Path, lock: &Path, project: &str) -> Result<usize, MutationError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let removed_entries = data.projects.remove(project.trim()).unwrap_or_default();
    let removed = removed_entries.len();
    if removed == 0 {
        return Ok(0);
    }
    if !store_at(path, data) {
        return Err(MutationError::Persist);
    }
    for entry in removed_entries {
        crate::todo_attachments::cleanup_attachments(&entry.attachments);
    }
    Ok(removed)
}

/// Clear a project's execution history without reporting persistence failures (simulation and
/// test helper; production callers use [`clear_history_checked`]).
#[cfg(test)]
pub fn clear_history_at(path: &Path, lock: &Path, project: &str) -> usize {
    clear_history_checked_at(path, lock, project).unwrap_or(0)
}

fn clear_history_checked_at(
    path: &Path,
    lock: &Path,
    project: &str,
) -> Result<usize, MutationError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let removed_entries = data.history.remove(project.trim()).unwrap_or_default();
    let removed = removed_entries.len();
    if removed == 0 {
        return Ok(0);
    }
    if !store_at(path, data) {
        return Err(MutationError::Persist);
    }
    for entry in removed_entries {
        crate::todo_attachments::cleanup_attachments(&entry.attachments);
    }
    Ok(removed)
}

pub fn reorder_at(path: &Path, lock: &Path, project: &str, ids: &[String]) -> bool {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let Some(entries) = data.projects.get_mut(project.trim()) else {
        return false;
    };
    let before: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
    let mut rest = std::mem::take(entries);
    let mut listed: Vec<TodoEntry> = Vec::with_capacity(rest.len());
    for id in ids {
        if let Some(pos) = rest.iter().position(|e| &e.id == id) {
            listed.push(rest.remove(pos));
        }
    }
    // `ids` 之外的条目（并发新增等）按原相对顺序压后。
    listed.append(&mut rest);
    let changed = !listed.iter().map(|e| &e.id).eq(before.iter());
    *entries = listed;
    if changed {
        store_at(path, data);
    }
    changed
}

/// Dequeue entries by id from the store at `path`, recorded as taken up for execution.
#[cfg(test)]
pub fn take_at(
    path: &Path,
    lock: &Path,
    project: &str,
    ids: &[String],
    history_limit: usize,
) -> Vec<TodoEntry> {
    take_as_at(
        path,
        lock,
        project,
        ids,
        history_limit,
        &Completion::dispatched(),
    )
}

/// [`take_at`] with the completion recorded as the caller says (a person ticking a todo off, say).
pub fn take_as_at(
    path: &Path,
    lock: &Path,
    project: &str,
    ids: &[String],
    history_limit: usize,
    completion: &Completion,
) -> Vec<TodoEntry> {
    let allow = |_: &TodoEntry| -> Result<(), std::convert::Infallible> { Ok(()) };
    match take_impl(path, lock, project, ids, history_limit, completion, &allow) {
        Ok((taken, _)) => taken,
        Err(never) => match never {},
    }
}

/// Why an Agent may not work on a todo (complete it, or write on its thread).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The person marked it as a reminder for themself.
    ReminderOnly,
    /// Another conversation holds it and its claim has not lapsed.
    ClaimedByOther(Claim),
}

impl TodoEntry {
    /// Why `actor` may not work on this todo at `now_ms`, if it may not. A person is never refused: no
    /// rule restricts what a person does with their own todos.
    pub fn refusal_for(&self, actor: &Actor, now_ms: u64) -> Option<Refusal> {
        if !actor.is_agent() {
            return None;
        }
        if self.reminder_only {
            return Some(Refusal::ReminderOnly);
        }
        match self.live_claim(now_ms) {
            Some(claim) if !claim.by.is_same_claimant(actor) => {
                Some(Refusal::ClaimedByOther(claim.clone()))
            }
            _ => None,
        }
    }
}

/// Why [`complete_for_agent_at`] completed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompleteError {
    /// No such pending todo: finished, removed or never there.
    NotPending,
    Refused(Refusal),
    Persist,
}

/// An Agent reports a todo done: it leaves the queue for the restorable history, recorded as
/// completed by that Agent. Whether it may is decided under the same lock that dequeues it, so two
/// Agents cannot both win.
pub fn complete_for_agent_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    actor: &Actor,
    now_ms: u64,
    history_limit: usize,
) -> Result<TodoEntry, CompleteError> {
    let gate = |entry: &TodoEntry| match entry.refusal_for(actor, now_ms) {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    };
    match take_impl(
        path,
        lock,
        project,
        std::slice::from_ref(&id.to_string()),
        history_limit,
        &Completion::by_agent(actor.clone()),
        &gate,
    ) {
        Err(refusal) => Err(CompleteError::Refused(refusal)),
        Ok((taken, true)) => taken.into_iter().next().ok_or(CompleteError::NotPending),
        Ok((_, false)) => Err(CompleteError::Persist),
    }
}

/// The entries dequeued, and whether the queue on disk now agrees (nothing to write counts as
/// agreeing). A refusal from `gate` for any of the entries leaves the queue as it was.
fn take_impl<E>(
    path: &Path,
    lock: &Path,
    project: &str,
    ids: &[String],
    history_limit: usize,
    completion: &Completion,
    gate: &dyn Fn(&TodoEntry) -> Result<(), E>,
) -> Result<(Vec<TodoEntry>, bool), E> {
    if ids.is_empty() {
        return Ok((Vec::new(), true));
    }
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let Some(entries) = data.projects.get_mut(project.trim()) else {
        return Ok((Vec::new(), true));
    };
    for entry in entries.iter().filter(|e| ids.iter().any(|id| id == &e.id)) {
        gate(entry)?;
    }
    let mut taken = Vec::new();
    entries.retain(|e| {
        if ids.iter().any(|id| id == &e.id) {
            taken.push(e.clone());
            false
        } else {
            true
        }
    });
    if !taken.is_empty() {
        let mut cleanup_after_store: Vec<crate::todo_attachments::TodoAttachment> = Vec::new();
        // Record execution history (chronological append; trim oldest beyond the cap).
        if history_limit > 0 {
            let done_at = now_ms();
            let hist = data.history.entry(project.trim().to_string()).or_default();
            for e in &taken {
                hist.push(DoneTodoEntry {
                    id: e.id.clone(),
                    text: e.text.clone(),
                    created_at_ms: e.created_at_ms,
                    agent_kind: e.agent_kind.clone(),
                    done_at_ms: done_at,
                    attachments: e.attachments.clone(),
                    created_by: e.created_by.clone(),
                    reminder_only: e.reminder_only,
                    done_by: completion.by.clone(),
                    done_how: Some(completion.how),
                    thread: e.thread.clone(),
                });
            }
            if hist.len() > history_limit {
                let overflow = hist.len() - history_limit;
                for entry in hist.drain(..overflow) {
                    cleanup_after_store.extend(entry.attachments);
                }
            }
        } else {
            for entry in &taken {
                cleanup_after_store.extend(entry.attachments.clone());
            }
        }
        if store_at(path, data) {
            crate::todo_attachments::cleanup_attachments(&cleanup_after_store);
        } else {
            return Ok((taken, false));
        }
    }
    Ok((taken, true))
}

pub fn history_at(path: &Path, project: &str) -> Vec<DoneTodoEntry> {
    let mut entries = snapshot_at(path)
        .history
        .get(project.trim())
        .cloned()
        .unwrap_or_default();
    entries.reverse(); // newest first
    entries
}

/// Stage files outside the lock, then append the note and its attachments in one history write.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_completed_note_at(
    path: &Path,
    lock: &Path,
    project: &str,
    snapshot: &TodoEntry,
    by: &Actor,
    text: &str,
    raw_paths: &[String],
    cwd: &Path,
    now_ms: u64,
) -> Result<thread::Appended, ThreadError> {
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(ThreadError::TooLong {
            limit: MAX_TEXT_CHARS,
        });
    }
    let check_note = |reminder_only: bool, thread_len: usize| {
        if reminder_only && by.is_agent() {
            return Err(ThreadError::Refused(Refusal::ReminderOnly));
        }
        if thread_len >= thread::MAX_ITEMS {
            return Err(ThreadError::Full {
                limit: thread::MAX_ITEMS,
            });
        }
        Ok(())
    };
    check_note(snapshot.reminder_only, snapshot.thread.len())?;
    let mut staged = crate::todo_attachments::stage_attachments(
        &snapshot.id,
        raw_paths,
        &snapshot.attachments,
        cwd,
    )
    .map_err(|error| ThreadError::Attachment((&error).into()))?;
    staged.record_added_by(by.is_agent().then_some(by));
    let _guard = lock_at(lock).ok_or(ThreadError::Persist)?;
    let mut data = load_checked_at(path).map_err(|_| ThreadError::Persist)?;
    let entry = data
        .history
        .get_mut(project.trim())
        .and_then(|entries| {
            entries
                .iter_mut()
                .rev()
                .find(|entry| entry.id == snapshot.id)
        })
        .ok_or(ThreadError::NotFound)?;
    check_note(entry.reminder_only, entry.thread.len())?;
    if !raw_paths.is_empty() && entry.attachments != snapshot.attachments {
        return Err(ThreadError::Attachment(
            crate::todo_attachments::AttachmentIssue::other(
                "Todo attachments changed. Read the todo again before retrying.",
            ),
        ));
    }
    let files = staged
        .attachments
        .iter()
        .map(|file| thread::NoteFile {
            id: file.id.clone(),
            name: file.name.clone(),
            size: file.size,
        })
        .collect();
    let item = ThreadItem {
        id: uuid::Uuid::new_v4().to_string(),
        at_ms: now_ms,
        by: by.clone(),
        body: ThreadBody::Note(thread::Note {
            text: text.to_string(),
            files,
        }),
        remote: false,
    };
    staged
        .commit_files()
        .map_err(|error| ThreadError::Attachment((&error).into()))?;
    entry.attachments.extend(staged.attachments.clone());
    entry.thread.push(item.clone());
    let entry = entry.clone().into();
    if !store_at(path, data) {
        staged.rollback_committed();
        return Err(ThreadError::Persist);
    }
    Ok(thread::Appended { entry, item })
}

pub fn restore_at(path: &Path, lock: &Path, project: &str, id: &str) -> bool {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let Some(hist) = data.history.get_mut(project.trim()) else {
        return false;
    };
    let Some(pos) = hist.iter().rposition(|e| e.id == id) else {
        return false;
    };
    let done = hist.remove(pos);
    data.projects
        .entry(project.trim().to_string())
        .or_default()
        .push(done.into());
    store_at(path, data);
    true
}

impl From<DoneTodoEntry> for TodoEntry {
    fn from(done: DoneTodoEntry) -> Self {
        Self {
            id: done.id,
            text: done.text,
            created_at_ms: done.created_at_ms,
            agent_kind: done.agent_kind,
            attachments: done.attachments,
            created_by: done.created_by,
            claim: None,
            reminder_only: done.reminder_only,
            thread: done.thread,
        }
    }
}

// ===== Claims (docs/specs/todo-collaboration.md D3, I4) =====
//
// A claim is advisory and lapses on its own. These functions read it with `now_ms` passed in, so a
// claim whose lease ran out is never reported; none of them sweeps the file for expired ones.

/// Why [`claim_at`] did not take the todo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    NotFound,
    /// The person marked it as a reminder for themself.
    ReminderOnly,
    /// Its thread holds a question the person has not answered: it cannot go on until they do.
    WaitingForHuman(Waiting),
    /// Another conversation holds it and its claim has not lapsed.
    Taken(Claim),
    Persist,
}

/// A todo an Agent now holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    pub entry: TodoEntry,
    pub claim: Claim,
    /// The Agent already held it: only the lease was extended.
    pub renewed: bool,
}

/// Take a pending todo for `by`, or extend the lease if `by` already holds it. An expired claim of
/// someone else counts as no claim. The check and the write happen under one lock, so of two
/// Agents claiming at once exactly one wins.
pub fn claim_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    by: &Actor,
    now_ms: u64,
    lease_ms: u64,
) -> Result<Claimed, ClaimError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let entry = data
        .projects
        .get_mut(project.trim())
        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        .ok_or(ClaimError::NotFound)?;
    if entry.reminder_only {
        return Err(ClaimError::ReminderOnly);
    }
    if let Some(waiting) = entry.waiting() {
        return Err(ClaimError::WaitingForHuman(waiting));
    }
    let (claim, renewed) = match entry.live_claim(now_ms) {
        Some(held) if !held.by.is_same_claimant(by) => {
            return Err(ClaimError::Taken(held.clone()));
        }
        Some(held) => (
            Claim {
                by: held.by.clone(),
                at_ms: held.at_ms,
                lease_until_ms: held.lease_until_ms.max(now_ms.saturating_add(lease_ms)),
            },
            true,
        ),
        None => (
            Claim {
                by: by.clone(),
                at_ms: now_ms,
                lease_until_ms: now_ms.saturating_add(lease_ms),
            },
            false,
        ),
    };
    entry.claim = Some(claim.clone());
    let entry = entry.clone();
    if !store_at(path, data) {
        return Err(ClaimError::Persist);
    }
    Ok(Claimed {
        entry,
        claim,
        renewed,
    })
}

/// Why [`release_at`] did not release the todo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseError {
    NotFound,
    /// Another conversation holds it; only that one, or a person, may let it go.
    HeldByOther(Claim),
    Persist,
}

/// What [`release_at`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Released {
    /// The claim that was let go.
    Released(Claim),
    /// There was nothing to let go: the todo is not claimed, or its claim had already lapsed.
    NotClaimed,
}

/// Let go of a claim. The claim's owner may, and so may a person (`by` is `Actor::Human`: the
/// "force release" in the window); another Agent may not.
pub fn release_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    by: &Actor,
    now_ms: u64,
) -> Result<Released, ReleaseError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let entry = data
        .projects
        .get_mut(project.trim())
        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        .ok_or(ReleaseError::NotFound)?;
    let Some(held) = entry.claim.clone() else {
        return Ok(Released::NotClaimed);
    };
    let live = held.is_live(now_ms);
    if live && !matches!(by, Actor::Human) && !held.by.is_same_claimant(by) {
        return Err(ReleaseError::HeldByOther(held));
    }
    entry.claim = None;
    if !store_at(path, data) {
        return Err(ReleaseError::Persist);
    }
    Ok(if live {
        Released::Released(held)
    } else {
        Released::NotClaimed
    })
}

/// Let go of every claim `matches` picks (a conversation ended, say). Returns how many.
pub fn release_claims_where(path: &Path, lock: &Path, matches: impl Fn(&Claim) -> bool) -> usize {
    let Some(_guard) = lock_at(lock) else {
        return 0;
    };
    let mut data = load_at(path);
    let mut released = 0;
    for entry in data.projects.values_mut().flatten() {
        if entry.claim.as_ref().is_some_and(&matches) {
            entry.claim = None;
            released += 1;
        }
    }
    if released > 0 && !store_at(path, data) {
        return 0;
    }
    released
}

/// Extend the lease of every live claim `matches` picks, as a sign of life from its owner. A lease
/// with more than half of `lease_ms` left is left alone, so a busy Agent does not rewrite the file
/// with every call. Returns how many leases were extended.
pub fn renew_claims_where(
    path: &Path,
    lock: &Path,
    matches: impl Fn(&Claim) -> bool,
    now_ms: u64,
    lease_ms: u64,
) -> usize {
    let due = |claim: &Claim| {
        claim.is_live(now_ms)
            && matches(claim)
            && claim.lease_until_ms.saturating_sub(now_ms) < lease_ms / 2
    };
    let Some(_guard) = lock_at(lock) else {
        return 0;
    };
    let mut data = load_at(path);
    let mut renewed = 0;
    for claim in data
        .projects
        .values_mut()
        .flatten()
        .filter_map(|entry| entry.claim.as_mut())
    {
        if due(claim) {
            claim.lease_until_ms = now_ms.saturating_add(lease_ms);
            renewed += 1;
        }
    }
    if renewed > 0 && !store_at(path, data) {
        return 0;
    }
    renewed
}

/// Sign of life on one todo: when `by` is the owner of its claim, the lease runs from now again, and a
/// claim that lapsed comes back if nobody else took the todo in the meantime. Does nothing for
/// anyone else. Returns whether the claim changed.
pub fn touch_claim_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    by: &Actor,
    now_ms: u64,
    lease_ms: u64,
) -> bool {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let Some(claim) = data
        .projects
        .get_mut(project.trim())
        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        .and_then(|entry| entry.claim.as_mut())
    else {
        return false;
    };
    let lease_until_ms = claim.lease_until_ms.max(now_ms.saturating_add(lease_ms));
    if !claim.by.is_same_claimant(by) || claim.lease_until_ms == lease_until_ms {
        return false;
    }
    claim.lease_until_ms = lease_until_ms;
    store_at(path, data)
}

/// A person completes one todo from a terminal: recorded as ticked off by a person. `None` when it is
/// no longer pending.
pub fn take_checked_by_person_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    history_limit: usize,
) -> Result<Option<TodoEntry>, MutationError> {
    let allow = |_: &TodoEntry| -> Result<(), std::convert::Infallible> { Ok(()) };
    match take_impl(
        path,
        lock,
        project,
        std::slice::from_ref(&id.to_string()),
        history_limit,
        &Completion::checked(),
        &allow,
    ) {
        Ok((taken, true)) => Ok(taken.into_iter().next()),
        Ok((_, false)) => Err(MutationError::Persist),
        Err(never) => match never {},
    }
}

/// Why [`set_reminder_only_at`] changed nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderError {
    NotFound,
    Persist,
}

/// Mark a todo as a reminder for the person (or take the mark off). Marking it drops any claim, since
/// no Agent is to work on it. Returns whether anything changed.
pub fn set_reminder_only_at(
    path: &Path,
    lock: &Path,
    project: &str,
    id: &str,
    reminder_only: bool,
) -> Result<bool, ReminderError> {
    let _guard = lock_at(lock);
    let mut data = load_at(path);
    let entry = data
        .projects
        .get_mut(project.trim())
        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        .ok_or(ReminderError::NotFound)?;
    let claim_dropped = reminder_only && entry.claim.take().is_some();
    if entry.reminder_only == reminder_only && !claim_dropped {
        return Ok(false);
    }
    entry.reminder_only = reminder_only;
    if !store_at(path, data) {
        return Err(ReminderError::Persist);
    }
    Ok(true)
}

/// [`release_at`] on the account's queue, for a person (the window's "release" action).
pub fn release_by_person(project: &str, id: &str) -> Result<Released, ReleaseError> {
    release_at(
        &todos_file(),
        &todos_lock(),
        project,
        id,
        &Actor::Human,
        now_ms(),
    )
}

/// [`set_reminder_only_at`] on the account's queue.
pub fn set_reminder_only(
    project: &str,
    id: &str,
    reminder_only: bool,
) -> Result<bool, ReminderError> {
    set_reminder_only_at(&todos_file(), &todos_lock(), project, id, reminder_only)
}

/// Let go of the claims a finished conversation held, on the account's queue.
pub fn release_claims_of_session(kind: &str, session_id: &str) -> usize {
    release_claims_where(&todos_file(), &todos_lock(), |claim| {
        claim_is_of_session(claim, kind, session_id)
    })
}

/// Sign of life from a conversation: extend the leases it holds, on the account's queue.
pub fn renew_claims_of_session(kind: &str, session_id: &str) -> usize {
    renew_claims_where(
        &todos_file(),
        &todos_lock(),
        |claim| claim_is_of_session(claim, kind, session_id),
        now_ms(),
        DEFAULT_LEASE_MS,
    )
}

fn claim_is_of_session(claim: &Claim, kind: &str, session_id: &str) -> bool {
    matches!(
        &claim.by,
        Actor::Agent { agent_kind, session_id: Some(held) }
            if agent_kind == kind && held == session_id
    )
}

/// Sign of life from conversations that wait for a person's answer, on the account's queue: a
/// question can stay open for hours, and the claims behind it must not lapse meanwhile.
pub fn renew_claims_of_sessions(sessions: &[String]) -> usize {
    if sessions.is_empty() {
        return 0;
    }
    renew_claims_where(
        &todos_file(),
        &todos_lock(),
        |claim| claim_is_of_any_session(claim, sessions),
        now_ms(),
        DEFAULT_LEASE_MS,
    )
}

/// Let go of the claims of conversations the registry saw end, on the account's queue: one that was
/// killed or crashed never lets go of its claims itself. A conversation the registry never tracked
/// (its host reports no lifecycle), or one that never named itself, is not among `ended` and keeps
/// its claims until the lease runs out.
pub fn release_claims_of_ended_sessions(ended: &[String]) -> usize {
    if ended.is_empty() {
        return 0;
    }
    release_claims_where(&todos_file(), &todos_lock(), |claim| {
        claim_is_of_any_session(claim, ended)
    })
}

fn claim_is_of_any_session(claim: &Claim, sessions: &[String]) -> bool {
    matches!(
        &claim.by,
        Actor::Agent { session_id: Some(held), .. } if sessions.contains(held)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempStore {
        dir: PathBuf,
    }

    impl TempStore {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("ah-todos-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
        fn file(&self) -> PathBuf {
            self.dir.join("todos.json")
        }
        fn lock(&self) -> PathBuf {
            self.dir.join("todos.lock")
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn unlocked_readers_share_one_parse_and_keep_disconnected_projects() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _target = crate::development::testkit::pin_isolated_target(sandbox.path());
        let path = todos_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"projects":{"/p":[{"id":"a","text":"pending"}],
                            "/disconnected":[{"id":"b","text":"local"}]},
                "history":{"/p":[{"id":"c","text":"first"},{"id":"d","text":"last"}]}}"#,
        )
        .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| assert_eq!(list_at(&path, "/p")[0].id, "a"));
            scope.spawn(|| assert_eq!(history_at(&path, "/p")[0].id, "d"));
        });
        for _ in 0..2 {
            assert_eq!(list_at(&path, "/p")[0].id, "a");
            assert_eq!(history_at(&path, "/p")[0].id, "d");
            let mut owned = snapshot();
            assert_eq!(owned.history["/p"][0].id, "c");
            owned.projects.clear();
            assert_eq!(all()["/disconnected"][0].id, "b");
            assert_eq!(locate_near("b", None).unwrap().project(), "/disconnected");
            assert!(open_questions_at(&path).is_empty());
        }
        assert_eq!(parse_count(&path), 1);
    }

    #[test]
    fn local_commits_publish_immediately_but_writers_and_sync_read_the_disk() {
        let t = TempStore::new();
        let path = t.file();
        let entry = add_at(&path, &t.lock(), "/p", "one").unwrap();
        let first = snapshot_at(&path);
        assert_eq!(first.projects["/p"][0].text, "one");
        assert_eq!(parse_count(&path), 1, "add read-back");

        set_text_at(&path, &t.lock(), "/p", &entry.id, "two").unwrap();
        assert_eq!(list_at(&path, "/p")[0].text, "two");
        assert_eq!(first.projects["/p"][0].text, "one");
        assert_eq!(parse_count(&path), 2, "fresh locked mutation");

        {
            let session = Session::open(&path, &t.lock());
            let mut file = session.read().unwrap();
            assert_eq!(parse_count(&path), 3, "fresh sync read");
            file.projects.get_mut("/p").unwrap()[0].text = "new".into();
            assert!(session.write(file));
        }
        assert_eq!(list_at(&path, "/p")[0].text, "new");
        assert_eq!(parse_count(&path), 3);
    }

    #[test]
    fn a_poisoned_cache_is_discarded_once_and_can_be_repopulated() {
        let cache = Mutex::new(HashMap::from([(PathBuf::from("file"), 1)]));
        let panic = std::panic::catch_unwind(|| {
            let _guard = lock_cache(&cache);
            panic!("interrupted cache fill");
        });
        assert!(panic.is_err() && cache.is_poisoned());
        assert!(lock_cache(&cache).is_empty());
        assert!(!cache.is_poisoned());
        lock_cache(&cache).insert(PathBuf::from("file"), 2);
        assert_eq!(lock_cache(&cache)[Path::new("file")], 2);
    }

    #[test]
    fn a_change_in_ctime_or_generation_alone_invalidates_the_revision() {
        let t = TempStore::new();
        let path = t.file();
        std::fs::write(&path, r#"{"projects":{"/p":[{"id":"a","text":"disk"}]}}"#).unwrap();
        assert_eq!(list_at(&path, "/p")[0].text, "disk");
        let fingerprint = FileFingerprint::of(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(
                fingerprint.changed_ns,
                i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec())
            );
        }
        // Model a one-nanosecond difference without depending on the filesystem clock resolution.
        let older = FileFingerprint {
            changed_ns: fingerprint.changed_ns - 1,
            ..fingerprint
        };
        let current = StoreRevision(fingerprint, 0);
        for stale in [StoreRevision(older, 0), StoreRevision(fingerprint, 1)] {
            assert_ne!(stale.to_string(), current.to_string());
            {
                let mut cache = lock_cache(&STORES);
                cache
                    .get_mut(&path)
                    .unwrap()
                    .snapshot
                    .as_mut()
                    .unwrap()
                    .revision = stale;
            }
            replace_cached_contents(&path, TodoFile::default());
            assert_eq!(list_at(&path, "/p")[0].text, "disk");
        }
        assert_eq!(parse_count(&path), 3);
    }

    #[test]
    fn claim_maintenance_and_attachment_preflight_ignore_a_stale_snapshot() {
        let t = TempStore::new();
        let path = t.file();
        let todo = claimed_todo(&t, "disk", &agent("s1"));
        replace_cached_contents(&path, TodoFile::default());
        assert!(list_at(&path, "/p").is_empty());
        assert_eq!(
            renew_claims_where(
                &path,
                &t.lock(),
                |_| true,
                T + DEFAULT_LEASE_MS - 1,
                DEFAULT_LEASE_MS
            ),
            1
        );
        replace_cached_contents(&path, TodoFile::default());
        assert_eq!(release_claims_where(&path, &t.lock(), |_| true), 1);
        replace_cached_contents(&path, TodoFile::default());
        let updated =
            update_attachment_ids_at(&path, &t.lock(), "/p", &todo.id, &[], &[], None, T, &t.dir)
                .unwrap();
        assert_eq!(updated.text, "disk");
        assert!(updated.claim.is_none());
    }

    #[test]
    fn cleanup_requires_a_readable_locked_store_and_uses_its_references() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _target = crate::development::testkit::pin_isolated_target(sandbox.path());
        let path = todos_file();
        let lock = todos_lock();
        image::RgbaImage::new(4, 4)
            .save(sandbox.path().join("photo.png"))
            .unwrap();
        let todo = add_with_attachments("/p", "photo", None, &["photo.png".into()], sandbox.path())
            .unwrap();
        take_at(&path, &lock, "/p", &[todo.id], 1);
        let attachment = &todo.attachments[0];
        let managed = Path::new(&attachment.path);
        let thumb = Path::new(attachment.thumbnail_path.as_ref().unwrap());
        let orphan = managed.with_file_name("orphan.txt");
        std::fs::write(&orphan, "old").unwrap();
        for file in [managed, thumb, &orphan] {
            std::fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH)
                .unwrap();
        }

        replace_cached_contents(&path, TodoFile::default());
        assert!(history_at(&path, "/p").is_empty());
        cleanup_attachment_orphans();
        assert!(managed.exists() && thumb.exists());
        assert!(!orphan.exists());

        for invalid in ["{broken", "  "] {
            std::fs::write(&path, invalid).unwrap();
            cleanup_attachment_orphans();
            assert!(managed.exists() && thumb.exists());
        }
        std::fs::remove_file(&path).unwrap();
        cleanup_attachment_orphans();
        assert!(managed.exists() && thumb.exists());
        std::fs::write(&path, "{}").unwrap();
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        cleanup_attachment_orphans();
        assert!(managed.exists() && thumb.exists());
    }

    #[test]
    fn an_edit_keeps_the_attachment_metadata_read_at_commit() {
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _target = crate::development::testkit::pin_isolated_target(sandbox.path());
        std::fs::write(sandbox.path().join("file.txt"), "data").unwrap();
        let mut preflight =
            add_with_attachments("/p", "task", None, &["file.txt".into()], sandbox.path()).unwrap();
        let attachment = preflight.attachments[0].clone();
        let ids = [attachment.id.clone()];
        preflight.attachments[0].name = "stale.txt".into();
        let updated = update_with_attachments_at(
            &todos_file(),
            &todos_lock(),
            "/p",
            &preflight,
            "task",
            &ids,
            "edited",
            &ids,
            &[],
            None,
            T,
            sandbox.path(),
        )
        .unwrap();
        assert_eq!(updated.attachments, [attachment]);
    }

    #[test]
    fn external_edits_replacements_and_removal_invalidate_the_snapshot() {
        let t = TempStore::new();
        let path = t.file();
        let write = |path: &Path, text: &str, seconds| {
            let json = serde_json::json!({"projects": {"/p": [{"id": "a", "text": text}]}});
            std::fs::write(path, json.to_string()).unwrap();
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
                .unwrap();
        };
        write(&path, "one", 100);
        assert_eq!(list_at(&path, "/p")[0].text, "one");
        write(&path, "two", 200);
        assert_eq!(list_at(&path, "/p")[0].text, "two");
        #[cfg(unix)]
        {
            // Same length and mtime, different inode.
            let replacement = path.with_extension("tmp");
            write(&replacement, "new", 200);
            std::fs::rename(replacement, &path).unwrap();
            assert_eq!(list_at(&path, "/p")[0].text, "new");
        }
        std::fs::write(&path, "broken").unwrap();
        assert!(list_at(&path, "/p").is_empty());
        assert!(matches!(read_checked_at(&path), Err(ReadError::Corrupt(_))));
        write(&path, "back", 300);
        assert_eq!(list_at(&path, "/p")[0].text, "back");
        std::fs::remove_file(&path).unwrap();
        assert!(list_at(&path, "/p").is_empty());
    }

    #[test]
    fn option_attachment_badge_uses_brackets_without_emoji() {
        let entry = TodoEntry {
            id: "todo-1".into(),
            text: "review".into(),
            created_at_ms: 1,
            agent_kind: None,
            attachments: vec![crate::todo_attachments::TodoAttachment {
                id: "attachment-1".into(),
                name: "brief.md".into(),
                size: 1,
                is_image: false,
                source_path: "/tmp/brief.md".into(),
                path: "/tmp/brief.md".into(),
                storage: crate::todo_attachments::TodoAttachmentStorage::Reference,
                thumbnail_path: None,
                source_modified_ms: None,
                added_by: None,
            }],
            ..Default::default()
        };
        assert_eq!(
            option_label(crate::i18n::Lang::Zh, &entry),
            "执行待办：review 【1 个附件】"
        );
        assert_eq!(
            option_label(crate::i18n::Lang::En, &entry),
            "Run todo: review 【1 attachments】"
        );
        assert!(!option_label(crate::i18n::Lang::Zh, &entry).contains('📎'));
        assert_eq!(
            split_attachment_badge("review 【1 个附件】"),
            ("review", Some("【1 个附件】"))
        );
        assert_eq!(
            split_attachment_badge("review 【user text】"),
            ("review 【user text】", None)
        );
    }

    #[test]
    fn add_list_fifo_roundtrip() {
        let t = TempStore::new();
        assert!(list_at(&t.file(), "/p").is_empty());
        let a = add_at(&t.file(), &t.lock(), "/p", "第一条").unwrap();
        let b = add_at(&t.file(), &t.lock(), "/p", "  second  ").unwrap();
        assert_eq!(b.text, "second"); // trimmed
        let entries = list_at(&t.file(), "/p");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, a.id); // FIFO order preserved
        assert_eq!(entries[0].text, "第一条");
        assert!(entries[0].created_at_ms > 0);
        // Other projects unaffected.
        assert!(list_at(&t.file(), "/q").is_empty());
    }

    #[test]
    fn agent_origin_round_trips_through_history_and_restore() {
        let t = TempStore::new();
        let agent = add_impl(&t.file(), &t.lock(), "/p", "agent task", Some("codex")).unwrap();
        let human = add_at(&t.file(), &t.lock(), "/p", "human task").unwrap();
        assert_eq!(agent.agent_kind.as_deref(), Some("codex"));
        assert_eq!(human.agent_kind, None);

        let raw = std::fs::read_to_string(t.file()).unwrap();
        assert_eq!(raw.matches("agentKind").count(), 1);
        take_at(
            &t.file(),
            &t.lock(),
            "/p",
            std::slice::from_ref(&agent.id),
            20,
        );
        assert_eq!(
            history_at(&t.file(), "/p")[0].agent_kind.as_deref(),
            Some("codex")
        );

        assert!(restore_at(&t.file(), &t.lock(), "/p", &agent.id));
        let restored = list_at(&t.file(), "/p")
            .into_iter()
            .find(|entry| entry.id == agent.id)
            .unwrap();
        assert_eq!(restored.agent_kind.as_deref(), Some("codex"));
    }

    #[test]
    fn add_rejects_empty_text_or_project() {
        let t = TempStore::new();
        assert_eq!(
            add_at(&t.file(), &t.lock(), "/p", "   "),
            Err(AddError::EmptyInput)
        );
        assert_eq!(
            add_at(&t.file(), &t.lock(), "  ", "task"),
            Err(AddError::EmptyInput)
        );
        assert!(!t.file().exists());
    }

    #[test]
    fn add_reports_persist_failure_when_path_unwritable() {
        // Parent path is a regular file → create_dir_all / write cannot succeed.
        let t = TempStore::new();
        let blocker = t.dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        let file = blocker.join("todos.json");
        let lock = t.dir.join("todos.lock");
        assert_eq!(
            add_at(&file, &lock, "/p", "should not land"),
            Err(AddError::Persist)
        );
        assert!(!file.exists());
    }

    #[test]
    fn remove_by_id_and_prune_empty_project() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "one").unwrap();
        assert!(remove_at(&t.file(), &t.lock(), "/p", &a.id));
        assert!(!remove_at(&t.file(), &t.lock(), "/p", &a.id)); // already gone
        assert!(list_at(&t.file(), "/p").is_empty());
        // Project key pruned from file.
        let raw = std::fs::read_to_string(t.file()).unwrap();
        assert!(!raw.contains("/p"));
    }

    #[test]
    fn set_text_updates_trim_keeps_id_and_rejects_empty() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "old").unwrap();
        let id = a.id.clone();
        let stored = set_text_at(&t.file(), &t.lock(), "/p", &id, "  new line\ntext  ").unwrap();
        assert_eq!(stored, "new line\ntext");
        let entries = list_at(&t.file(), "/p");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, id);
        assert_eq!(entries[0].text, "new line\ntext");
        assert_eq!(entries[0].created_at_ms, a.created_at_ms);
        assert!(set_text_at(&t.file(), &t.lock(), "/p", &id, "   ").is_none());
        assert_eq!(list_at(&t.file(), "/p")[0].text, "new line\ntext");
        assert!(set_text_at(&t.file(), &t.lock(), "/p", "missing", "x").is_none());
    }

    #[test]
    fn clear_returns_count_and_needs_entries() {
        let t = TempStore::new();
        let _ = add_at(&t.file(), &t.lock(), "/p", "a");
        let _ = add_at(&t.file(), &t.lock(), "/p", "b");
        assert_eq!(clear_at(&t.file(), &t.lock(), "/p"), 2);
        assert_eq!(clear_at(&t.file(), &t.lock(), "/p"), 0);
    }

    #[test]
    fn take_dequeues_best_effort() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let b = add_at(&t.file(), &t.lock(), "/p", "b").unwrap();
        // One real id + one stale id: only the real one is taken, no error (spec D11).
        let taken = take_at(
            &t.file(),
            &t.lock(),
            "/p",
            &[a.id.clone(), "missing".to_string()],
            20,
        );
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].text, "a");
        let left = list_at(&t.file(), "/p");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, b.id);
        // Empty ids → no-op.
        assert!(take_at(&t.file(), &t.lock(), "/p", &[], 20).is_empty());
        // Unknown project → no-op.
        assert!(take_at(&t.file(), &t.lock(), "/q", std::slice::from_ref(&b.id), 20).is_empty());
    }

    fn agent(session: &str) -> Actor {
        Actor::Agent {
            agent_kind: "claude".into(),
            session_id: Some(session.into()),
        }
    }

    #[test]
    fn an_agent_completing_a_todo_moves_it_into_the_history_as_that_agent() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let b = add_at(&t.file(), &t.lock(), "/p", "b").unwrap();
        let done =
            complete_for_agent_at(&t.file(), &t.lock(), "/p", &a.id, &agent("s1"), 1_000, 20)
                .unwrap();
        assert_eq!(done.id, a.id);
        // Out of the queue, into the history, restorable.
        let pending: Vec<_> = list_at(&t.file(), "/p").into_iter().map(|e| e.id).collect();
        assert_eq!(pending, vec![b.id.clone()]);
        let hist = history_at(&t.file(), "/p");
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].id, a.id);
        assert!(hist[0].done_at_ms > 0);
        assert_eq!(hist[0].done_by, Some(agent("s1")));
        assert_eq!(hist[0].done_how, Some(DoneHow::Agent));
        // Already gone, or in no such project: nothing to complete.
        for (project, id) in [("/p", &a.id), ("/q", &b.id)] {
            assert_eq!(
                complete_for_agent_at(&t.file(), &t.lock(), project, id, &agent("s1"), 1_000, 20),
                Err(CompleteError::NotPending)
            );
        }
        assert!(restore_at(&t.file(), &t.lock(), "/p", &a.id));
        assert_eq!(list_at(&t.file(), "/p").len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn completing_reports_a_failed_commit_and_leaves_the_entry_pending() {
        use std::os::unix::fs::PermissionsExt;
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        // A read-only directory refuses the temp file the atomic write starts with.
        std::fs::set_permissions(&t.dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let writable_anyway = std::fs::File::create(t.dir.join("probe")).is_ok();
        let result =
            complete_for_agent_at(&t.file(), &t.lock(), "/p", &a.id, &agent("s1"), 1_000, 20);
        std::fs::set_permissions(&t.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if writable_anyway {
            // root ignores directory permissions, so the failure cannot be provoked there.
            return;
        }
        assert_eq!(result, Err(CompleteError::Persist));
        assert_eq!(list_at(&t.file(), "/p").len(), 1);
        assert!(history_at(&t.file(), "/p").is_empty());
    }

    /// A pending todo in `/p`, claimed by `by` at `T` for the default lease.
    const T: u64 = 1_800_000_000_000;

    fn claimed_todo(t: &TempStore, text: &str, by: &Actor) -> TodoEntry {
        let entry = add_at(&t.file(), &t.lock(), "/p", text).unwrap();
        claim_at(
            &t.file(),
            &t.lock(),
            "/p",
            &entry.id,
            by,
            T,
            DEFAULT_LEASE_MS,
        )
        .unwrap();
        entry
    }

    #[test]
    fn of_two_agents_claiming_at_once_exactly_one_wins() {
        let t = TempStore::new();
        let todo = add_at(&t.file(), &t.lock(), "/p", "contended").unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let winners: Vec<bool> = (0..8)
            .map(|n| {
                let (file, lock, id, barrier) =
                    (t.file(), t.lock(), todo.id.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    claim_at(
                        &file,
                        &lock,
                        "/p",
                        &id,
                        &agent(&format!("s{n}")),
                        T,
                        DEFAULT_LEASE_MS,
                    )
                    .is_ok()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(winners.iter().filter(|won| **won).count(), 1, "{winners:?}");
        let held = list_at(&t.file(), "/p")[0].claim.clone().unwrap();
        assert_eq!(held.lease_until_ms, T + DEFAULT_LEASE_MS);
    }

    #[test]
    fn a_claim_belongs_to_one_conversation_and_lapses_with_its_lease() {
        let t = TempStore::new();
        let todo = claimed_todo(&t, "a", &agent("s1"));
        let taken = |by: &Actor, now: u64| {
            claim_at(
                &t.file(),
                &t.lock(),
                "/p",
                &todo.id,
                by,
                now,
                DEFAULT_LEASE_MS,
            )
        };
        // Same family, another conversation: not the same claimant.
        assert!(matches!(
            taken(&agent("s2"), T + 1),
            Err(ClaimError::Taken(_))
        ));
        // The owner renews, and the lease never shrinks.
        let renewed = taken(&agent("s1"), T + 10).unwrap();
        assert!(renewed.renewed);
        assert_eq!(renewed.claim.at_ms, T);
        assert_eq!(renewed.claim.lease_until_ms, T + 10 + DEFAULT_LEASE_MS);
        // Once the lease ran out the todo is free, whoever held it.
        let free_at = T + 10 + DEFAULT_LEASE_MS;
        let took_over = taken(&agent("s2"), free_at).unwrap();
        assert!(!took_over.renewed);
        assert_eq!(took_over.claim.by, agent("s2"));
        assert_eq!(
            claim_at(&t.file(), &t.lock(), "/p", "nope", &agent("s1"), T, 1),
            Err(ClaimError::NotFound)
        );
    }

    #[test]
    fn an_agent_without_a_session_is_told_apart_by_its_family_alone() {
        let t = TempStore::new();
        let bare = |kind: &str| Actor::Agent {
            agent_kind: kind.into(),
            session_id: None,
        };
        let todo = claimed_todo(&t, "a", &bare("cursor"));
        let again = claim_at(&t.file(), &t.lock(), "/p", &todo.id, &bare("cursor"), T, 1);
        assert!(again.unwrap().renewed);
        let other = claim_at(&t.file(), &t.lock(), "/p", &todo.id, &bare("codex"), T, 1);
        assert!(matches!(other, Err(ClaimError::Taken(_))));
        // A conversation of a family whose host said nothing is a different claimant.
        let session = claim_at(&t.file(), &t.lock(), "/p", &todo.id, &agent("s1"), T, 1);
        assert!(matches!(session, Err(ClaimError::Taken(_))));
    }

    #[test]
    fn releasing_is_for_the_owner_or_a_person() {
        let t = TempStore::new();
        let todo = claimed_todo(&t, "a", &agent("s1"));
        let release =
            |by: &Actor, now: u64| release_at(&t.file(), &t.lock(), "/p", &todo.id, by, now);
        assert!(matches!(
            release(&agent("s2"), T + 1),
            Err(ReleaseError::HeldByOther(_))
        ));
        let held = list_at(&t.file(), "/p")[0].claim.clone().unwrap();
        assert_eq!(release(&Actor::Human, T + 1), Ok(Released::Released(held)));
        assert_eq!(release(&agent("s1"), T + 2), Ok(Released::NotClaimed));
        // A lapsed claim is no obstacle to anybody and reads as "nothing to release".
        claim_at(&t.file(), &t.lock(), "/p", &todo.id, &agent("s1"), T, 10).unwrap();
        assert_eq!(release(&agent("s2"), T + 10), Ok(Released::NotClaimed));
        assert!(list_at(&t.file(), "/p")[0].claim.is_none());
    }

    #[test]
    fn a_reminder_for_the_person_refuses_agents_and_drops_the_claim() {
        let t = TempStore::new();
        let todo = claimed_todo(&t, "call her", &agent("s1"));
        assert_eq!(
            set_reminder_only_at(&t.file(), &t.lock(), "/p", &todo.id, true),
            Ok(true)
        );
        let entry = list_at(&t.file(), "/p").remove(0);
        assert!(entry.reminder_only && entry.claim.is_none());
        assert_eq!(
            set_reminder_only_at(&t.file(), &t.lock(), "/p", &todo.id, true),
            Ok(false)
        );
        assert_eq!(
            claim_at(&t.file(), &t.lock(), "/p", &todo.id, &agent("s1"), T, 1),
            Err(ClaimError::ReminderOnly)
        );
        assert_eq!(
            complete_for_agent_at(&t.file(), &t.lock(), "/p", &todo.id, &agent("s1"), T, 20),
            Err(CompleteError::Refused(Refusal::ReminderOnly))
        );
        assert_eq!(
            list_at(&t.file(), "/p").len(),
            1,
            "refusing completes nothing"
        );
        // Turned off, it is an ordinary todo again; a missing one is reported.
        assert_eq!(
            set_reminder_only_at(&t.file(), &t.lock(), "/p", &todo.id, false),
            Ok(true)
        );
        assert!(claim_at(&t.file(), &t.lock(), "/p", &todo.id, &agent("s1"), T, 1).is_ok());
        assert_eq!(
            set_reminder_only_at(&t.file(), &t.lock(), "/p", "nope", true),
            Err(ReminderError::NotFound)
        );
    }

    #[test]
    fn an_agent_may_not_complete_a_todo_another_conversation_holds() {
        let t = TempStore::new();
        let todo = claimed_todo(&t, "a", &agent("s1"));
        let done = |by: &Actor, now: u64| {
            complete_for_agent_at(&t.file(), &t.lock(), "/p", &todo.id, by, now, 20)
        };
        assert!(matches!(
            done(&agent("s2"), T + 1),
            Err(CompleteError::Refused(Refusal::ClaimedByOther(_)))
        ));
        assert_eq!(list_at(&t.file(), "/p").len(), 1);
        // Once the lease lapsed it is anyone's, and the completion names the one who did it.
        let finished = done(&agent("s2"), T + DEFAULT_LEASE_MS).unwrap();
        assert_eq!(finished.id, todo.id);
        let record = history_at(&t.file(), "/p").remove(0);
        assert_eq!(record.done_by, Some(agent("s2")));
    }

    #[test]
    fn completion_records_who_and_how_and_a_restore_leaves_no_claim() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let b = add_at(&t.file(), &t.lock(), "/p", "b").unwrap();
        let c = claimed_todo(&t, "c", &agent("s1"));
        take_at(&t.file(), &t.lock(), "/p", std::slice::from_ref(&a.id), 20);
        take_as_at(
            &t.file(),
            &t.lock(),
            "/p",
            std::slice::from_ref(&b.id),
            20,
            &Completion::checked(),
        );
        take_as_at(
            &t.file(),
            &t.lock(),
            "/p",
            std::slice::from_ref(&c.id),
            20,
            &Completion::by_agent(agent("s1")),
        );
        let history = history_at(&t.file(), "/p");
        let of = |id: &str| history.iter().find(|done| done.id == id).unwrap();
        assert_eq!(
            (of(&a.id).done_by.clone(), of(&a.id).done_how),
            (Some(Actor::Human), Some(DoneHow::Dispatched))
        );
        assert_eq!(
            (of(&b.id).done_by.clone(), of(&b.id).done_how),
            (Some(Actor::Human), Some(DoneHow::Checked))
        );
        assert_eq!(
            (of(&c.id).done_by.clone(), of(&c.id).done_how),
            (Some(agent("s1")), Some(DoneHow::Agent))
        );
        // Restored, the todo is pending again and nobody holds it.
        assert!(restore_at(&t.file(), &t.lock(), "/p", &c.id));
        assert!(list_at(&t.file(), "/p")[0].claim.is_none());
    }

    #[test]
    fn a_sign_of_life_extends_only_the_owners_lease() {
        let t = TempStore::new();
        let todo = claimed_todo(&t, "a", &agent("s1"));
        let touch = |by: &Actor, now: u64| {
            touch_claim_at(
                &t.file(),
                &t.lock(),
                "/p",
                &todo.id,
                by,
                now,
                DEFAULT_LEASE_MS,
            )
        };
        assert!(!touch(&agent("s2"), T + 5));
        assert!(touch(&agent("s1"), T + 5));
        assert_eq!(
            list_at(&t.file(), "/p")[0]
                .claim
                .as_ref()
                .unwrap()
                .lease_until_ms,
            T + 5 + DEFAULT_LEASE_MS
        );
        // Not claimed: nothing to extend.
        let free = add_at(&t.file(), &t.lock(), "/p", "free").unwrap();
        assert!(!touch_claim_at(
            &t.file(),
            &t.lock(),
            "/p",
            &free.id,
            &agent("s1"),
            T,
            1
        ));
    }

    #[test]
    fn leases_are_renewed_when_half_gone_and_claims_of_ended_conversations_let_go() {
        let t = TempStore::new();
        let lease = 1_000;
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let b = add_at(&t.file(), &t.lock(), "/p", "b").unwrap();
        claim_at(&t.file(), &t.lock(), "/p", &a.id, &agent("s1"), T, lease).unwrap();
        claim_at(&t.file(), &t.lock(), "/p", &b.id, &agent("s2"), T, lease).unwrap();
        let lease_of = |id: &str| {
            list_at(&t.file(), "/p")
                .into_iter()
                .find(|entry| entry.id == id)
                .and_then(|entry| entry.claim)
                .map(|claim| claim.lease_until_ms)
        };
        let of_s1 = |claim: &Claim| claim_is_of_any_session(claim, &["s1".to_string()]);

        // More than half of the lease left: the file is not rewritten.
        assert_eq!(
            renew_claims_where(&t.file(), &t.lock(), of_s1, T + 100, lease),
            0
        );
        assert_eq!(lease_of(&a.id), Some(T + lease));
        // Past half: the lease runs from now again, for the matching conversation only.
        assert_eq!(
            renew_claims_where(&t.file(), &t.lock(), of_s1, T + 600, lease),
            1
        );
        assert_eq!(lease_of(&a.id), Some(T + 600 + lease));
        assert_eq!(lease_of(&b.id), Some(T + lease));
        // A lapsed claim is not revived by this: only its owner's own write does that.
        assert_eq!(
            renew_claims_where(&t.file(), &t.lock(), of_s1, T + 5_000, lease),
            0
        );

        // A conversation that ended lets go; the one still running keeps its claim.
        let ended = vec!["s1".to_string()];
        assert_eq!(
            release_claims_where(&t.file(), &t.lock(), |claim| claim_is_of_any_session(
                claim, &ended
            )),
            1
        );
        assert_eq!(lease_of(&a.id), None);
        assert!(lease_of(&b.id).is_some());
        // Nothing left to let go: no rewrite, no change.
        assert_eq!(
            release_claims_where(&t.file(), &t.lock(), |claim| claim_is_of_any_session(
                claim, &ended
            )),
            0
        );
        let bare = Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: None,
        };
        let claim = Claim {
            by: bare,
            at_ms: 1,
            lease_until_ms: 2,
        };
        assert!(
            !claim_is_of_any_session(&claim, &ended),
            "no session: only the lease ends it"
        );
        assert!(!claim_is_of_session(&claim, "cursor", "s9"));
        assert!(claim_is_of_session(
            &Claim {
                by: agent("s9"),
                at_ms: 1,
                lease_until_ms: 2
            },
            "claude",
            "s9"
        ));
    }

    #[test]
    fn the_person_completing_a_todo_from_a_terminal_is_recorded_as_ticking_it() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let done = take_checked_by_person_at(&t.file(), &t.lock(), "/p", &a.id, 20).unwrap();
        assert_eq!(done.map(|entry| entry.id), Some(a.id.clone()));
        assert_eq!(
            history_at(&t.file(), "/p")[0].done_how,
            Some(DoneHow::Checked)
        );
        assert_eq!(
            take_checked_by_person_at(&t.file(), &t.lock(), "/p", &a.id, 20).unwrap(),
            None
        );
    }

    fn bare(id: &str) -> TodoEntry {
        TodoEntry {
            id: id.into(),
            text: format!("todo {id}"),
            ..Default::default()
        }
    }

    #[test]
    fn a_todo_is_found_by_id_alone_and_says_how_it_stands() {
        let mut waiting = bare("waiting");
        waiting.thread.push(ThreadItem {
            id: "q1".into(),
            at_ms: 5,
            by: agent("s1"),
            body: ThreadBody::Question(Asked {
                question: "ok?".into(),
                options: vec![],
                answer: None,
            }),
            remote: false,
        });
        let mut claimed = bare("claimed");
        claimed.claim = Some(Claim {
            by: agent("s1"),
            at_ms: T,
            lease_until_ms: T + DEFAULT_LEASE_MS,
        });
        let mut lapsed = bare("lapsed");
        lapsed.claim = Some(Claim {
            by: agent("s1"),
            at_ms: T - 10,
            lease_until_ms: T - 5,
        });
        let mut reminder = claimed.clone();
        reminder.id = "reminder".into();
        reminder.reminder_only = true;
        let done = |id: &str| DoneTodoEntry {
            id: id.into(),
            ..Default::default()
        };
        let file = TodoFile {
            projects: HashMap::from([
                (
                    "/b".to_string(),
                    vec![bare("plain"), waiting, claimed, lapsed, reminder],
                ),
                ("/a".to_string(), vec![bare("dup")]),
            ]),
            history: HashMap::from([
                ("/c".to_string(), vec![done("finished")]),
                ("/d".to_string(), vec![done("dup")]),
            ]),
        };

        let state = |id: &str| file.locate(id).map(|found| found.state(T));
        assert_eq!(state("plain"), Some(RefState::Pending));
        assert_eq!(state("waiting"), Some(RefState::Waiting));
        assert_eq!(state("claimed"), Some(RefState::Claimed));
        // A lapsed claim is not there, and a reminder for the person shows no claim.
        assert_eq!(state("lapsed"), Some(RefState::Pending));
        assert_eq!(state("reminder"), Some(RefState::Pending));
        assert_eq!(state("finished"), Some(RefState::Done));
        assert_eq!(state("nope"), None);

        // A pending todo wins over a finished one of the same id, and the project is the one found.
        let dup = file.locate("dup").unwrap();
        assert_eq!(dup.state(T), RefState::Pending);
        assert_eq!(dup.project(), "/a");
        assert_eq!(file.locate("finished").unwrap().project(), "/c");
        assert_eq!(TodoFile::default().locate("plain"), None);
    }

    #[test]
    fn a_todo_held_by_replicas_is_read_from_the_project_asking_for_it() {
        let file = TodoFile {
            projects: HashMap::from([
                ("/a".to_string(), vec![bare("same")]),
                ("/b".to_string(), vec![bare("same")]),
                ("/c".to_string(), vec![bare("same")]),
            ]),
            history: HashMap::from([
                ("/a".to_string(), vec![]),
                (
                    "/d".to_string(),
                    vec![DoneTodoEntry {
                        id: "gone-by".into(),
                        ..Default::default()
                    }],
                ),
                (
                    "/e".to_string(),
                    vec![DoneTodoEntry {
                        id: "gone-by".into(),
                        ..Default::default()
                    }],
                ),
            ]),
        };
        let found = |id: &str, near: Option<&str>| {
            file.locate_near(id, near)
                .map(|found| found.project().to_string())
        };

        // Nobody asks: the first by name, as before. A project that asks gets its own copy.
        assert_eq!(found("same", None).as_deref(), Some("/a"));
        for asking in ["/a", "/b", "/c"] {
            assert_eq!(found("same", Some(asking)).as_deref(), Some(asking));
        }
        // The same goes for the copies in the execution history; an unknown or blank project changes nothing.
        assert_eq!(found("gone-by", Some("/e")).as_deref(), Some("/e"));
        assert_eq!(found("gone-by", Some("/d")).as_deref(), Some("/d"));
        assert_eq!(found("same", Some("/elsewhere")).as_deref(), Some("/a"));
        assert_eq!(found("same", Some("  ")).as_deref(), Some("/a"));
        assert_eq!(found("nope", Some("/a")), None);
    }

    #[test]
    fn claims_and_marks_written_before_they_existed_read_back_as_none() {
        // A todos.json from before claims: no fields, so nothing is claimed or marked.
        let legacy = r#"{"projects":{"/p":[{"id":"x","text":"old","createdAtMs":1}]},
            "history":{"/p":[{"id":"y","text":"older","createdAtMs":1,"doneAtMs":2}]}}"#;
        let file: TodoFile = serde_json::from_str(legacy).unwrap();
        let entry = &file.projects["/p"][0];
        assert!(entry.claim.is_none() && !entry.reminder_only && entry.created_by.is_none());
        let done = &file.history["/p"][0];
        assert!(done.done_by.is_none() && done.done_how.is_none() && !done.reminder_only);
        // And what is written for an unmarked todo stays as small as it was.
        let json = serde_json::to_string(entry).unwrap();
        assert!(
            !json.contains("claim") && !json.contains("reminderOnly"),
            "{json}"
        );
    }

    #[test]
    fn take_records_history_and_restore_moves_back() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let b = add_at(&t.file(), &t.lock(), "/p", "b").unwrap();
        take_at(&t.file(), &t.lock(), "/p", std::slice::from_ref(&a.id), 20);
        take_at(&t.file(), &t.lock(), "/p", std::slice::from_ref(&b.id), 20);
        // 倒序（最新在前）；带完成时间。
        let hist = history_at(&t.file(), "/p");
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].id, b.id);
        assert_eq!(hist[1].id, a.id);
        assert!(hist[0].done_at_ms > 0);
        // 恢复：回到待办队列末尾并从历史移除。
        assert!(restore_at(&t.file(), &t.lock(), "/p", &a.id));
        assert!(!restore_at(&t.file(), &t.lock(), "/p", &a.id)); // already restored
        let entries = list_at(&t.file(), "/p");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, a.id);
        assert_eq!(entries[0].text, "a");
        assert_eq!(history_at(&t.file(), "/p").len(), 1);
        // 手动删除不进历史。
        remove_at(&t.file(), &t.lock(), "/p", &a.id);
        assert_eq!(history_at(&t.file(), "/p").len(), 1);
    }

    #[test]
    fn a_completed_reminder_refuses_the_agent_before_staging_files() {
        let t = TempStore::new();
        let todo = add_at(&t.file(), &t.lock(), "/p", "personal reminder").unwrap();
        set_reminder_only_at(&t.file(), &t.lock(), "/p", &todo.id, true).unwrap();
        let completed = take_at(&t.file(), &t.lock(), "/p", &[todo.id], 10).remove(0);
        let result = write_completed_note_at(
            &t.file(),
            &t.lock(),
            "/p",
            &completed,
            &agent("s1"),
            "note",
            &["missing.txt".into()],
            &t.dir,
            T,
        );
        assert_eq!(
            result.unwrap_err(),
            ThreadError::Refused(Refusal::ReminderOnly)
        );
    }

    #[test]
    fn completed_notes_append_to_the_locked_thread_and_respect_limits() {
        let t = TempStore::new();
        let todo = add_at(&t.file(), &t.lock(), "/p", "report").unwrap();
        take_at(
            &t.file(),
            &t.lock(),
            "/p",
            std::slice::from_ref(&todo.id),
            10,
        );
        let append = |text: &str| {
            write_completed_note_at(
                &t.file(),
                &t.lock(),
                "/p",
                &todo,
                &Actor::Human,
                text,
                &[],
                &t.dir,
                T,
            )
        };
        assert_eq!(
            append(&"x".repeat(MAX_TEXT_CHARS + 1)).unwrap_err(),
            ThreadError::TooLong {
                limit: MAX_TEXT_CHARS
            }
        );
        let first = append("first").unwrap();
        let second = append("second").unwrap();
        assert_eq!(second.entry.thread, [first.item, second.item.clone()]);
        {
            let session = Session::open(&t.file(), &t.lock());
            let mut data = session.read().unwrap();
            data.history.get_mut("/p").unwrap()[0]
                .thread
                .resize(thread::MAX_ITEMS, second.item);
            assert!(session.write(data));
        }
        assert_eq!(
            append("extra").unwrap_err(),
            ThreadError::Full {
                limit: thread::MAX_ITEMS
            }
        );
        assert!(restore_at(&t.file(), &t.lock(), "/p", &todo.id));
        assert_eq!(append("stale").unwrap_err(), ThreadError::NotFound);
    }

    #[test]
    fn attachments_round_trip_through_history_and_restore() {
        let t = TempStore::new();
        let mut entry = add_at(&t.file(), &t.lock(), "/p", "with file").unwrap();
        entry
            .attachments
            .push(crate::todo_attachments::TodoAttachment {
                id: uuid::Uuid::new_v4().to_string(),
                name: "brief.md".into(),
                size: 10,
                is_image: false,
                source_path: "/external/brief.md".into(),
                path: "/external/brief.md".into(),
                storage: crate::todo_attachments::TodoAttachmentStorage::Reference,
                thumbnail_path: None,
                source_modified_ms: None,
                added_by: None,
            });
        let mut data = load_at(&t.file());
        data.projects.get_mut("/p").unwrap()[0] = entry.clone();
        assert!(store_at(&t.file(), data));

        let taken = take_at(&t.file(), &t.lock(), "/p", &[entry.id.clone()], 20);
        assert_eq!(taken[0].attachments, entry.attachments);
        assert_eq!(
            history_at(&t.file(), "/p")[0].attachments,
            entry.attachments
        );
        assert!(restore_at(&t.file(), &t.lock(), "/p", &entry.id));
        assert_eq!(list_at(&t.file(), "/p")[0].attachments, entry.attachments);
    }

    #[test]
    fn history_caps_at_limit_and_zero_disables_recording() {
        let t = TempStore::new();
        for i in 0..4 {
            let e = add_at(&t.file(), &t.lock(), "/p", &format!("t{i}")).unwrap();
            take_at(&t.file(), &t.lock(), "/p", &[e.id], 3);
        }
        // 超上限丢最旧：只剩最近 3 条（t1..t3，倒序 t3 在前）。
        let hist = history_at(&t.file(), "/p");
        assert_eq!(hist.len(), 3);
        assert_eq!(hist[0].text, "t3");
        assert_eq!(hist[2].text, "t1");
        // limit=0：停止新增，但既有历史保留（与回复历史同语义）。
        let e = add_at(&t.file(), &t.lock(), "/p", "t4").unwrap();
        take_at(&t.file(), &t.lock(), "/p", &[e.id], 0);
        let hist = history_at(&t.file(), "/p");
        assert_eq!(hist.len(), 3);
        assert_eq!(hist[0].text, "t3");
    }

    #[test]
    fn clear_history_removes_project_history_only() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let _b = add_at(&t.file(), &t.lock(), "/p", "b").unwrap();
        take_at(&t.file(), &t.lock(), "/p", std::slice::from_ref(&a.id), 20);
        assert_eq!(history_at(&t.file(), "/p").len(), 1);
        assert_eq!(clear_history_at(&t.file(), &t.lock(), "/p"), 1);
        assert!(history_at(&t.file(), "/p").is_empty());
        // 待办队列不受影响；未知项目 → 0。
        assert_eq!(list_at(&t.file(), "/p").len(), 1);
        assert_eq!(clear_history_at(&t.file(), &t.lock(), "/q"), 0);
    }

    #[test]
    fn reorder_moves_listed_ids_and_keeps_unlisted_tail() {
        let t = TempStore::new();
        let a = add_at(&t.file(), &t.lock(), "/p", "a").unwrap();
        let b = add_at(&t.file(), &t.lock(), "/p", "b").unwrap();
        let c = add_at(&t.file(), &t.lock(), "/p", "c").unwrap();
        // 完整重排 b, c, a。
        assert!(reorder_at(
            &t.file(),
            &t.lock(),
            "/p",
            &[b.id.clone(), c.id.clone(), a.id.clone()]
        ));
        let ids: Vec<_> = list_at(&t.file(), "/p").into_iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![b.id.clone(), c.id.clone(), a.id.clone()]);
        // 相同顺序 → 未变化，不写盘。
        assert!(!reorder_at(
            &t.file(),
            &t.lock(),
            "/p",
            &[b.id.clone(), c.id.clone(), a.id.clone()]
        ));
        // 部分 id（含过期 id）：列出的排前，其余压后保持相对顺序；过期 id 忽略（best-effort）。
        assert!(reorder_at(
            &t.file(),
            &t.lock(),
            "/p",
            &[a.id.clone(), "missing".to_string()]
        ));
        let ids: Vec<_> = list_at(&t.file(), "/p").into_iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![a.id.clone(), b.id.clone(), c.id.clone()]);
        // 未知项目 → no-op。
        assert!(!reorder_at(&t.file(), &t.lock(), "/q", &[a.id]));
    }

    #[test]
    fn overflow_note_only_above_cap() {
        use crate::i18n::Lang;
        assert!(overflow_note_for_omitted(0, Lang::Zh).is_none());
        assert!(overflow_note_for_omitted(0, Lang::En).is_none());
        let zh = overflow_note_for_omitted(3, Lang::Zh).unwrap();
        assert!(zh.contains('3'), "{zh}");
        let en = overflow_note_for_omitted(2, Lang::En).unwrap();
        assert!(en.contains('2'), "{en}");
        assert!(overflow_note(MAX_OPTION_TODOS, Lang::Zh).is_none());
        let note = overflow_note(MAX_OPTION_TODOS + 3, Lang::Zh).unwrap();
        assert!(note.contains('3'), "{note}");
    }

    #[test]
    fn legacy_auto_flag_in_the_file_is_ignored_and_dropped_on_rewrite() {
        // The auto-run (lightning) feature was retired: a file written by an older build may still
        // carry `"auto": true`. Such an entry reads as an ordinary todo and the flag disappears the
        // next time the file is written, so nothing can dispatch it automatically any more.
        let t = TempStore::new();
        std::fs::write(
            t.file(),
            r#"{"projects":{"/p":[
                {"id":"a","text":"normal","createdAtMs":1},
                {"id":"b","text":"was auto","createdAtMs":2,"auto":true}
            ]},"history":{}}"#,
        )
        .unwrap();
        let listed = list_at(&t.file(), "/p");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[1].text, "was auto");

        add_at(&t.file(), &t.lock(), "/p", "new").unwrap();
        let raw = std::fs::read_to_string(t.file()).unwrap();
        assert!(
            !raw.contains("\"auto\""),
            "the retired flag must not survive a rewrite: {raw}"
        );
        assert_eq!(list_at(&t.file(), "/p").len(), 3);

        // Restoring from the history never brings anything back as auto-run either.
        take_at(&t.file(), &t.lock(), "/p", &["b".to_string()], 20);
        assert!(restore_at(&t.file(), &t.lock(), "/p", "b"));
        assert!(list_at(&t.file(), "/p").iter().any(|e| e.id == "b"));
    }

    #[test]
    fn corrupt_file_degrades_to_empty() {
        let t = TempStore::new();
        std::fs::write(t.file(), "not json").unwrap();
        assert!(list_at(&t.file(), "/p").is_empty());
        // Mutation on top of a corrupt file starts fresh instead of failing.
        add_at(&t.file(), &t.lock(), "/p", "x").unwrap();
        assert_eq!(list_at(&t.file(), "/p").len(), 1);
    }

    #[test]
    fn all_snapshot_groups_by_project() {
        let t = TempStore::new();
        let _ = add_at(&t.file(), &t.lock(), "/p", "a");
        let _ = add_at(&t.file(), &t.lock(), "/q", "b");
        let all = load_at(&t.file()).projects;
        assert_eq!(all.len(), 2);
        assert_eq!(all["/p"][0].text, "a");
        assert_eq!(all["/q"][0].text, "b");
    }
}
