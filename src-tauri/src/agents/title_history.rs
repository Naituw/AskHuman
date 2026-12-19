//! Per-session title history: every change of the title a session shows, kept so a session can be
//! found by any name it ever had (`docs/specs/session-title-sync.md` §6).
//!
//! The store is an append-only JSONL file whose first line is a header. The daemon records
//! changes; the GUI host and the CLI only read. Everything that writes does so under an exclusive
//! file lock, and a reader parses the file once per change of its stat stamp, so no IPC is
//! involved. Compaction, the first backfill and clearing rewrite the file by rename.
//!
//! A title is filed at the moment the display title of a session changes, under the party that
//! made the change ([`TitleSource`]). What an Agent shows before the session has a name of its
//! own (the first request) is not a title and is never filed.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::session_titles::{FileStamp, StoredTitle};
use super::title::{clean_title, SavedTitleOrigin, TieredTitle, TitleTier};
use super::AgentKind;
use crate::file_lock::FileLock;

/// File format version; a file written by a newer format is never touched.
const VERSION: u32 = 1;
/// Events kept per session by compaction: the first one plus the newest ones.
const SESSION_EVENT_CAP: usize = 200;
/// A session this long gets compacted. Above the cap, so that one compaction leaves room and the
/// next append does not trigger another.
const SESSION_COMPACT_TRIGGER: usize = 240;
/// Events kept in all by compaction; whole least recently active sessions go first.
const TOTAL_EVENT_CAP: usize = 50_000;
const TOTAL_COMPACT_TRIGGER: usize = 60_000;
/// Two changes from the same source this close are one: the later one is what the session was
/// settling on, the earlier one a draft of it.
const COLLAPSE_WINDOW_MS: i64 = 120_000;
/// How many files the in-process cache holds. Production reads one; tests use many.
const MAX_CACHED_FILES: usize = 8;
/// How many declined titles are remembered so they are not classified again.
const MAX_SKIPPED: usize = 4096;

/// Who made a change of title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TitleSource {
    /// The Agent set it with `AskHuman agents title`.
    Agent,
    /// The user renamed the session in the Agent.
    Manual,
    /// The Agent (or its summarizer) named the session by itself.
    Auto,
    /// Rebuilt from older records on the first start.
    Backfill,
}

/// One change of a session's title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TitleEvent {
    /// When the change was noticed, in milliseconds since the epoch.
    pub t: i64,
    /// Agent family, as on the wire (`claude`, `codex`, ...). Kept as text so a family this build
    /// does not know survives a rewrite.
    pub k: String,
    /// The Agent's session id.
    pub s: String,
    pub title: String,
    pub src: TitleSource,
    /// A Desktop tool result can correct a name first seen through the native store.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    codex_confirmed: bool,
    /// The session's project when the change was noticed, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HeaderLine {
    header: Header,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    version: u32,
    /// When the store was seeded from older records. Absent until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backfilled_at: Option<i64>,
}

/// One stretch of time in which a session showed one title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TitlePeriod {
    pub title: String,
    pub src: TitleSource,
    pub from_ms: i64,
    /// When the next title replaced this one; `None` for the title in force now.
    pub to_ms: Option<i64>,
    /// How many requests the session sent in this stretch, when they were counted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests: Option<usize>,
}

/// A session that had a title matching a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FindHit {
    pub agent_kind: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The latest title on record.
    pub current_title: String,
    /// The later of the last title change and the last request.
    pub last_active_ms: i64,
    /// How many titles the session has had.
    pub title_count: usize,
    /// The stretches whose title matched, oldest first.
    pub matches: Vec<TitlePeriod>,
}

/// What the backfill and the request counts need to know about one request of request history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequestMark {
    pub t: i64,
    pub kind: String,
    pub session_id: String,
    /// The title the session showed when the request was recorded.
    pub title: Option<String>,
    pub project: String,
}

type SessionKey = (String, String);
type Sessions = HashMap<SessionKey, Vec<TitleEvent>>;

/// Owned by the request history snapshot, so changing its revision replaces every index together.
#[derive(Default)]
pub(crate) struct RequestIndex {
    marks: Vec<RequestMark>,
    sessions: HashMap<SessionKey, SessionRequests>,
}

struct SessionRequests {
    times: Vec<i64>,
    latest: usize,
}

impl RequestIndex {
    pub(crate) fn new(entries: &[crate::history::HistoryEntry]) -> Self {
        Self::from_marks(request_marks(entries))
    }

    fn from_marks(marks: Vec<RequestMark>) -> Self {
        let mut sessions = HashMap::new();
        for (i, mark) in marks.iter().enumerate() {
            let requests = sessions
                .entry((mark.kind.clone(), mark.session_id.clone()))
                .or_insert_with(|| SessionRequests {
                    times: Vec::new(),
                    latest: i,
                });
            requests.times.push(mark.t);
            if mark.t >= marks[requests.latest].t {
                requests.latest = i;
            }
        }
        for requests in sessions.values_mut() {
            requests.times.sort_unstable();
        }
        Self { marks, sessions }
    }

    fn times(&self, key: &SessionKey) -> &[i64] {
        self.sessions
            .get(key)
            .map_or(&[], |requests| &requests.times)
    }

    fn latest(&self, key: &SessionKey) -> Option<&RequestMark> {
        self.sessions
            .get(key)
            .map(|requests| &self.marks[requests.latest])
    }
}

/// Where the history lives.
#[derive(Debug, Clone)]
struct Store {
    file: PathBuf,
    lock: PathBuf,
}

/// The parse of one version of the file.
#[derive(Default)]
struct Snapshot {
    stamp: Option<FileStamp>,
    /// The file was read in full; a missing file counts as read.
    readable: bool,
    /// Format version of the header; 0 when there is none.
    version: u32,
    backfilled_at: Option<i64>,
    /// Oldest first within each session.
    sessions: Sessions,
    total: usize,
    /// The file is empty or ends in a line break, so an append starts a fresh line.
    ends_with_newline: bool,
}

impl Snapshot {
    fn writable(&self) -> bool {
        self.readable && self.version <= VERSION
    }

    fn last(&self, key: &SessionKey) -> Option<&TitleEvent> {
        self.sessions.get(key).and_then(|events| events.last())
    }

    fn all_events(&self) -> Vec<TitleEvent> {
        self.sessions.values().flatten().cloned().collect()
    }
}

#[derive(Default)]
struct State {
    files: HashMap<PathBuf, Snapshot>,
    /// Titles a classifier declined, per session: a first request the Agent filed as the name.
    skipped: HashMap<SessionKey, String>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State::default()))
}

fn lock_state() -> MutexGuard<'static, State> {
    state().lock().unwrap_or_else(PoisonError::into_inner)
}

/// The cached parse of the file, parsed again when the file changed since.
fn fresh<'a>(state: &'a mut State, store: &Store) -> &'a mut Snapshot {
    let stamp = FileStamp::of(&store.file);
    let stale = state
        .files
        .get(&store.file)
        .is_none_or(|snapshot| snapshot.stamp != stamp);
    if stale {
        if state.files.len() >= MAX_CACHED_FILES {
            state.files.clear();
        }
        state.files.insert(store.file.clone(), load(&store.file));
    }
    state
        .files
        .get_mut(&store.file)
        .expect("the snapshot was inserted above")
}

fn load(path: &Path) -> Snapshot {
    let mut snapshot = Snapshot {
        stamp: FileStamp::of(path),
        readable: true,
        ends_with_newline: true,
        ..Snapshot::default()
    };
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return snapshot,
        Err(_) => {
            snapshot.readable = false;
            return snapshot;
        }
    };
    snapshot.ends_with_newline = bytes.last().is_none_or(|byte| *byte == b'\n');
    // One damaged line must not hide the rest, so bytes that are not UTF-8 are replaced, not fatal.
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("{\"header\"") {
            if let Ok(parsed) = serde_json::from_str::<HeaderLine>(line) {
                snapshot.version = snapshot.version.max(parsed.header.version);
                snapshot.backfilled_at = snapshot.backfilled_at.or(parsed.header.backfilled_at);
            }
            continue;
        }
        let Ok(event) = serde_json::from_str::<TitleEvent>(line) else {
            continue;
        };
        if event.k.is_empty() || event.s.is_empty() || event.title.is_empty() {
            continue;
        }
        snapshot.total += 1;
        snapshot
            .sessions
            .entry((event.k.clone(), event.s.clone()))
            .or_default()
            .push(event);
    }
    for events in snapshot.sessions.values_mut() {
        events.sort_by_key(|event| event.t);
    }
    snapshot
}

fn render(header: &Header, events: &[TitleEvent]) -> io::Result<String> {
    let mut text = serde_json::to_string(&HeaderLine {
        header: header.clone(),
    })
    .map_err(io::Error::other)?;
    text.push('\n');
    for event in events {
        text.push_str(&serde_json::to_string(event).map_err(io::Error::other)?);
        text.push('\n');
    }
    Ok(text)
}

fn rewrite(store: &Store, header: &Header, events: &[TitleEvent]) -> io::Result<()> {
    write_atomic(&store.file, render(header, events)?.as_bytes())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("jsonl.tmp-{}", uuid::Uuid::new_v4()));
    let written = fs::write(&tmp, bytes).and_then(|()| {
        harden(&tmp);
        fs::rename(&tmp, path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    harden(path);
    Ok(())
}

/// Restrict the file to its owner (0600) on Unix; titles are as private as the requests they name.
#[cfg(unix)]
fn harden(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        if meta.permissions().mode() & 0o777 != 0o600 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(not(unix))]
fn harden(_path: &Path) {}

fn append(store: &Store, snapshot: &mut Snapshot, event: TitleEvent) -> io::Result<()> {
    let mut payload = String::new();
    if !snapshot.ends_with_newline {
        // The last line was cut short; end it so this one is not lost with it.
        payload.push('\n');
    }
    payload.push_str(&serde_json::to_string(&event).map_err(io::Error::other)?);
    payload.push('\n');
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&store.file)?;
    file.write_all(payload.as_bytes())?;
    drop(file);
    snapshot.total += 1;
    snapshot.ends_with_newline = true;
    snapshot
        .sessions
        .entry((event.k.clone(), event.s.clone()))
        .or_default()
        .push(event);
    snapshot.stamp = FileStamp::of(&store.file);
    Ok(())
}

/// What a title looks like in the history: control characters gone, whitespace collapsed, clipped
/// like every other bounded title, so the full popup title and the clipped list title of one
/// session are one title here.
fn canonical(title: &str) -> Option<String> {
    let cleaned: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let title = clean_title(&cleaned);
    (!title.is_empty()).then_some(title)
}

fn normalize_kind(kind: &str) -> String {
    AgentKind::parse(kind)
        .map(|kind| kind.as_str().to_string())
        .unwrap_or_else(|| kind.trim().to_ascii_lowercase())
}

/// Order events by time and drop every event that repeats the title of its session's previous one.
fn normalize(mut events: Vec<TitleEvent>) -> Vec<TitleEvent> {
    events.sort_by_key(|event| event.t);
    let mut last: HashMap<SessionKey, String> = HashMap::new();
    events.retain(|event| {
        let key = (event.k.clone(), event.s.clone());
        if last.get(&key).is_some_and(|title| *title == event.title) {
            return false;
        }
        last.insert(key, event.title.clone());
        true
    });
    events
}

/// Seed events from what was recorded before this store existed: the title each request of the
/// request history saw, and the explicit titles still in force.
pub(crate) fn backfill_events(marks: &[RequestMark], explicit: &[StoredTitle]) -> Vec<TitleEvent> {
    let mut events = Vec::new();
    for mark in marks {
        let Some(title) = mark.title.as_deref().and_then(canonical) else {
            continue;
        };
        events.push(TitleEvent {
            t: mark.t,
            k: mark.kind.clone(),
            s: mark.session_id.clone(),
            title,
            src: TitleSource::Backfill,
            codex_confirmed: false,
            p: Some(mark.project.trim().to_string()).filter(|project| !project.is_empty()),
        });
    }
    for stored in explicit {
        let Some(title) = canonical(&stored.title) else {
            continue;
        };
        events.push(TitleEvent {
            t: i64::try_from(stored.updated_at_ms).unwrap_or(i64::MAX),
            k: stored.kind.as_str().to_string(),
            s: stored.session_id.clone(),
            title,
            src: TitleSource::Agent,
            codex_confirmed: false,
            p: None,
        });
    }
    normalize(events)
}

/// The requests of request history that name an Agent session, this Mac's own only.
pub(crate) fn request_marks(entries: &[crate::history::HistoryEntry]) -> Vec<RequestMark> {
    entries
        .iter()
        .filter(|entry| crate::history::is_own(entry))
        .filter_map(|entry| {
            let kind = AgentKind::parse(entry.agent_kind.as_deref()?)?;
            let session_id = entry
                .agent_session_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())?;
            Some(RequestMark {
                t: entry.timestamp_ms,
                kind: kind.as_str().to_string(),
                session_id: session_id.to_string(),
                title: entry.session_title.clone(),
                project: entry.project.clone(),
            })
        })
        .collect()
}

/// Thin one session down to its first event and its newest ones.
fn thin(mut events: Vec<TitleEvent>, cap: usize) -> Vec<TitleEvent> {
    if events.len() > cap {
        let newest = events.split_off(events.len() - (cap - 1));
        events.truncate(1);
        events.extend(newest);
    }
    events
}

/// Bound the store: every session keeps its first title and its newest ones, then whole sessions
/// go, least recently active first, until the whole fits. Emits events oldest first.
fn compact(sessions: Sessions, session_cap: usize, total_cap: usize) -> Vec<TitleEvent> {
    let mut kept: Vec<Vec<TitleEvent>> = sessions
        .into_values()
        .map(|events| thin(events, session_cap))
        .collect();
    let mut total: usize = kept.iter().map(Vec::len).sum();
    if total > total_cap {
        kept.sort_by_key(|events| events.last().map_or(i64::MIN, |event| event.t));
        let mut evict = 0;
        while total > total_cap && evict < kept.len() {
            total -= kept[evict].len();
            evict += 1;
        }
        kept.drain(..evict);
    }
    let mut all: Vec<TitleEvent> = kept.into_iter().flatten().collect();
    all.sort_by_key(|event| event.t);
    all
}

fn needs_compaction(total: usize, session_len: usize) -> bool {
    total > TOTAL_COMPACT_TRIGGER || session_len > SESSION_COMPACT_TRIGGER
}

/// Drop the changes that were only a session settling on a title. A repeat of the previous title is
/// not a change. A run of changes from one source, each within [`COLLAPSE_WINDOW_MS`] of the one
/// before, counts as a single change to where the run ends. A run that ends on the title standing
/// before it changes nothing, and one that ends on the title it started with keeps its first event.
fn collapse(events: &[TitleEvent]) -> Vec<&TitleEvent> {
    let mut distinct: Vec<&TitleEvent> = Vec::new();
    for event in events {
        match distinct.last_mut() {
            Some(previous) if previous.title == event.title => {
                if event.codex_confirmed {
                    *previous = event;
                }
            }
            _ => distinct.push(event),
        }
    }
    let mut kept: Vec<&TitleEvent> = Vec::new();
    let mut start = 0;
    while start < distinct.len() {
        let mut end = start;
        while end + 1 < distinct.len()
            && distinct[end + 1].src == distinct[end].src
            && distinct[end + 1].t - distinct[end].t <= COLLAPSE_WINDOW_MS
        {
            end += 1;
        }
        let (first, last) = (distinct[start], distinct[end]);
        if kept.last().is_none_or(|before| before.title != last.title) {
            kept.push(if first.title == last.title {
                first
            } else {
                last
            });
        }
        start = end + 1;
    }
    kept
}

/// Claude and Grok distinguish automatic titles from custom ones. Cursor's shared
/// name field cannot tell us whether the opening title was chosen by the user.
fn automatic_opening_name(event: &TitleEvent) -> bool {
    if matches!(event.k.as_str(), "claude" | "grok") {
        return event.src == TitleSource::Auto;
    }
    if event.k != "codex" || event.codex_confirmed {
        return false;
    }
    if event.src == TitleSource::Auto {
        return true;
    }
    if event.src != TitleSource::Manual {
        return false;
    }
    // Older builds called every Codex name manual. Only reinterpret an unconfirmed
    // first name observed at thread creation, using the Codex UUIDv7 timestamp.
    let Some(stamp) = uuid::Uuid::parse_str(&event.s)
        .ok()
        .filter(|id| id.get_version_num() == 7)
        .and_then(|id| id.get_timestamp())
    else {
        return false;
    };
    let (seconds, nanos) = stamp.to_unix();
    let created = (seconds * 1000 + u64::from(nanos / 1_000_000)) as i64;
    (0..=COLLAPSE_WINDOW_MS).contains(&(event.t - created))
}

/// The stretches of time the events divide a session's life into.
pub(crate) fn periods_of(events: &[TitleEvent]) -> Vec<TitlePeriod> {
    let mut kept = collapse(events);
    let mut initial = None;
    if let [first, next, ..] = kept.as_slice() {
        if automatic_opening_name(first)
            && next.src == TitleSource::Agent
            && next.t - first.t <= COLLAPSE_WINDOW_MS
        {
            initial = Some(first.t);
            kept.remove(0);
        }
    }
    kept.iter()
        .enumerate()
        .map(|(index, event)| TitlePeriod {
            title: event.title.clone(),
            src: event.src,
            from_ms: if index == 0 {
                initial.unwrap_or(event.t)
            } else {
                event.t
            },
            to_ms: kept.get(index + 1).map(|next| next.t),
            requests: None,
        })
        .collect()
}

/// Count requests in each half-open stretch using the session's ascending timestamps.
fn count_requests(periods: &mut [TitlePeriod], times: &[i64]) {
    for period in periods {
        let start = times.partition_point(|&t| t < period.from_ms);
        let end = period
            .to_ms
            .map_or(times.len(), |to| times.partition_point(|&t| t < to));
        period.requests = Some(end - start);
    }
}

fn find_in(
    sessions: &Sessions,
    requests: &RequestIndex,
    query: &str,
    limit: usize,
) -> Vec<FindHit> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if tokens.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (key, events) in sessions {
        let periods = periods_of(events);
        let title_count = periods.len();
        let Some(current) = periods.last().map(|period| period.title.clone()) else {
            continue;
        };
        let mut matches: Vec<TitlePeriod> = periods
            .into_iter()
            .filter(|period| {
                let title = period.title.to_lowercase();
                tokens.iter().all(|token| title.contains(token.as_str()))
            })
            .collect();
        if matches.is_empty() {
            continue;
        }
        count_requests(&mut matches, requests.times(key));
        let latest = requests.latest(key);
        let last_change = events.last().map_or(i64::MIN, |event| event.t);
        let last_request = latest.map_or(i64::MIN, |mark| mark.t);
        let project = events
            .iter()
            .rev()
            .find_map(|event| event.p.clone())
            .or_else(|| {
                latest
                    .map(|mark| mark.project.trim().to_string())
                    .filter(|project| !project.is_empty())
            });
        hits.push(FindHit {
            agent_kind: key.0.clone(),
            session_id: key.1.clone(),
            project,
            current_title: current,
            last_active_ms: last_change.max(last_request),
            title_count,
            matches,
        });
    }
    hits.sort_by(|a, b| {
        b.last_active_ms
            .cmp(&a.last_active_ms)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    hits.truncate(limit);
    hits
}

// ===== Recording =====

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// File one title for a session if it differs from the one on record. Returns whether an event
/// was written. `classify` is asked only once there is something to write, and may decline.
#[allow(clippy::too_many_arguments)]
fn observe_in(
    store: &Store,
    kind: AgentKind,
    session_id: &str,
    title: &str,
    project: Option<&str>,
    confirmed: bool,
    classify: impl FnOnce(&str, bool) -> Option<TitleSource>,
    now: i64,
    recording: impl FnOnce() -> bool,
    backfill: impl FnOnce() -> Vec<TitleEvent>,
) -> bool {
    let session_id = session_id.trim();
    let Some(title) = canonical(title).filter(|_| !session_id.is_empty()) else {
        return false;
    };
    let key: SessionKey = (kind.as_str().to_string(), session_id.to_string());
    let first = {
        let mut state = lock_state();
        let last = fresh(&mut state, store).last(&key);
        let first = last.is_none();
        if !confirmed
            && (last.is_some_and(|last| last.title == title)
                || state
                    .skipped
                    .get(&key)
                    .is_some_and(|skipped| *skipped == title))
        {
            return false;
        }
        first
    };
    if !recording() {
        return false;
    }
    let Some(src) = classify(&title, first) else {
        let mut state = lock_state();
        if state.skipped.len() >= MAX_SKIPPED {
            state.skipped.clear();
        }
        state.skipped.insert(key, title);
        return false;
    };
    let Ok(_lock) = FileLock::exclusive(&store.lock) else {
        return false;
    };
    let mut state = lock_state();
    let snapshot = fresh(&mut state, store);
    if !snapshot.writable() || !seed_locked(store, snapshot, now, backfill) {
        return false;
    }
    // Desktop can publish the name before the Agent reports success. Append a correction
    // at the original time so the displayed period and its requests stay intact.
    let t = match snapshot.last(&key) {
        Some(last) if last.title == title => {
            if !confirmed || last.src == src && last.codex_confirmed {
                return false;
            }
            last.t
        }
        Some(last) => now.max(last.t),
        None => now,
    };
    let event = TitleEvent {
        t,
        k: key.0.clone(),
        s: key.1.clone(),
        title,
        src,
        codex_confirmed: confirmed,
        p: project
            .map(str::trim)
            .filter(|project| !project.is_empty())
            .map(str::to_string),
    };
    if append(store, snapshot, event).is_err() {
        return false;
    }
    let session_len = snapshot.sessions.get(&key).map_or(0, Vec::len);
    if needs_compaction(snapshot.total, session_len) {
        let header = Header {
            version: VERSION,
            backfilled_at: snapshot.backfilled_at,
        };
        let events = compact(
            std::mem::take(&mut snapshot.sessions),
            SESSION_EVENT_CAP,
            TOTAL_EVENT_CAP,
        );
        let _ = rewrite(store, &header, &events);
        *snapshot = load(&store.file);
    }
    true
}

/// Rebuild the history from older records unless that was done before, keeping whatever the store
/// already holds. The caller holds the write lock and the snapshot is fresh. Returns `false` when
/// the store could not be written, and leaves it as it was.
fn seed_locked(
    store: &Store,
    snapshot: &mut Snapshot,
    now: i64,
    backfill: impl FnOnce() -> Vec<TitleEvent>,
) -> bool {
    if snapshot.backfilled_at.is_some() {
        return true;
    }
    let mut events = snapshot.all_events();
    events.extend(backfill());
    let header = Header {
        version: VERSION,
        backfilled_at: Some(now),
    };
    if rewrite(store, &header, &normalize(events)).is_err() {
        return false;
    }
    *snapshot = load(&store.file);
    true
}

/// Seed the history the first time anything looks at it, so that a search works before the first
/// title change is noticed. Does nothing once seeded, while recording is off, or for a file of a
/// newer format.
fn ensure_seeded_in(
    store: &Store,
    now: i64,
    recording: impl FnOnce() -> bool,
    backfill: impl FnOnce() -> Vec<TitleEvent>,
) {
    {
        let mut state = lock_state();
        let snapshot = fresh(&mut state, store);
        if snapshot.backfilled_at.is_some() || !snapshot.writable() {
            return;
        }
    }
    if !recording() {
        return;
    }
    let Ok(_lock) = FileLock::exclusive(&store.lock) else {
        return;
    };
    let mut state = lock_state();
    let snapshot = fresh(&mut state, store);
    if snapshot.writable() {
        seed_locked(store, snapshot, now, backfill);
    }
}

/// Forget every recorded title. The store keeps a header that says it was seeded, so the next
/// start does not rebuild what was just cleared from older records. Returns how many events went.
fn clear_in(store: &Store, now: i64) -> io::Result<usize> {
    let _lock = FileLock::exclusive(&store.lock)?;
    let mut state = lock_state();
    let removed = load(&store.file).total;
    let header = Header {
        version: VERSION,
        backfilled_at: Some(now),
    };
    rewrite(store, &header, &[])?;
    state.files.remove(&store.file);
    state.skipped.clear();
    Ok(removed)
}

#[cfg(test)]
#[derive(Clone)]
struct TestStore {
    store: Store,
    recording: bool,
}

#[cfg(test)]
thread_local! {
    static TEST_STORE: std::cell::RefCell<Option<TestStore>> = const { std::cell::RefCell::new(None) };
}

/// Run a test closure with the history in `dir` on the current thread. Without it the history is
/// switched off under test, so no test writes to the real state directory.
#[cfg(test)]
pub(crate) fn with_test_store<T>(dir: &Path, recording: bool, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<TestStore>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_STORE.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let _reset = Reset(TEST_STORE.with(|slot| {
        slot.borrow_mut().replace(TestStore {
            store: Store {
                file: dir.join("session-title-history.jsonl"),
                lock: dir.join("session-title-history.lock"),
            },
            recording,
        })
    }));
    f()
}

/// What the store a test installed in `dir` holds for one session, oldest first and before any
/// settling of quick changes.
#[cfg(test)]
pub(crate) fn recorded_events(dir: &Path, kind: &str, session_id: &str) -> Vec<TitleEvent> {
    load(&dir.join("session-title-history.jsonl"))
        .sessions
        .remove(&(kind.to_string(), session_id.to_string()))
        .unwrap_or_default()
}

/// The history of this account.
fn production_store() -> Store {
    Store {
        file: crate::paths::session_title_history_file(),
        lock: crate::paths::session_title_history_lock(),
    }
}

/// Where to record and read: the account's history, or under test the one a test installed with
/// [`with_test_store`] (none switches the history off, so no test reaches the real state directory).
fn active_store() -> Option<Store> {
    #[cfg(test)]
    return TEST_STORE.with(|slot| slot.borrow().as_ref().map(|test| test.store.clone()));
    #[cfg(not(test))]
    Some(production_store())
}

fn recording_enabled() -> bool {
    #[cfg(test)]
    if let Some(recording) =
        TEST_STORE.with(|slot| slot.borrow().as_ref().map(|test| test.recording))
    {
        return recording;
    }
    crate::config::AppConfig::load_without_secrets()
        .session_title
        .record_history
}

fn ensure_seeded(store: &Store) {
    ensure_seeded_in(store, now_ms(), recording_enabled, seed_events);
}

fn request_history_path() -> PathBuf {
    #[cfg(test)]
    return active_store().unwrap().file.with_file_name("history.jsonl");
    #[cfg(not(test))]
    crate::paths::history_file()
}

fn request_snapshot() -> std::sync::Arc<crate::history::HistorySnapshot> {
    crate::history::snapshot_for_window(&request_history_path())
}

/// What the first start rebuilds the history from.
fn seed_events() -> Vec<TitleEvent> {
    // Never seed a test store with explicit titles from the real account.
    #[cfg(test)]
    let explicit = Vec::new();
    #[cfg(not(test))]
    let explicit = super::session_titles::entries_snapshot();
    backfill_events(&request_snapshot().requests.marks, &explicit)
}

/// File `title` as the title of the session now, made by `src`.
pub(crate) fn observe(
    kind: AgentKind,
    session_id: &str,
    title: &str,
    src: TitleSource,
    project: Option<&str>,
) -> bool {
    observe_lazy(kind, session_id, title, project, false, |_, _| Some(src))
}

pub(crate) fn confirm_codex_title(
    session_id: &str,
    title: &str,
    src: TitleSource,
    project: Option<&str>,
) -> bool {
    observe_lazy(
        AgentKind::Codex,
        session_id,
        title,
        project,
        true,
        |_, _| Some(src),
    )
}

/// [`observe`] where who made the change is worked out only if the title is new. `classify`
/// gets the canonical title and whether this is the first observation. It may decline.
fn observe_lazy(
    kind: AgentKind,
    session_id: &str,
    title: &str,
    project: Option<&str>,
    confirmed: bool,
    classify: impl FnOnce(&str, bool) -> Option<TitleSource>,
) -> bool {
    let Some(store) = active_store() else {
        return false;
    };
    observe_in(
        &store,
        kind,
        session_id,
        title,
        project,
        confirmed,
        classify,
        now_ms(),
        recording_enabled,
        seed_events,
    )
}

/// File what a resolution returned, under the party its tier names.
pub(crate) fn observe_resolved(
    kind: AgentKind,
    session_id: &str,
    resolved: &TieredTitle,
    project: Option<&str>,
    codex_config: &crate::codex_desktop::Config,
) -> bool {
    match resolved.tier {
        TitleTier::ExplicitAgent => observe(
            kind,
            session_id,
            &resolved.title,
            TitleSource::Agent,
            project,
        ),
        TitleTier::ManualNative => observe(
            kind,
            session_id,
            &resolved.title,
            TitleSource::Manual,
            project,
        ),
        TitleTier::NativeSaved => observe_saved(kind, session_id, &resolved.title, project, || {
            codex_config.clone()
        }),
        TitleTier::Cached | TitleTier::FirstPrompt | TitleTier::Dev => false,
    }
}

/// File a name an Agent saved for the session, once it is known who gave it: the user, the Agent,
/// or (for a name that is just the session's first request) nobody, which files nothing.
/// `codex_config` is asked for only when the title is new.
pub(crate) fn observe_saved(
    kind: AgentKind,
    session_id: &str,
    title: &str,
    project: Option<&str>,
    codex_config: impl FnOnce() -> crate::codex_desktop::Config,
) -> bool {
    observe_lazy(kind, session_id, title, project, false, |title, first| {
        match super::title::saved_title_origin(kind, session_id, title, &codex_config()) {
            SavedTitleOrigin::CodexName
                if first && !super::session_titles::codex_title_protected(session_id) =>
            {
                Some(TitleSource::Auto)
            }
            SavedTitleOrigin::CodexName => Some(TitleSource::Manual),
            SavedTitleOrigin::Manual => Some(TitleSource::Manual),
            SavedTitleOrigin::Automatic => Some(TitleSource::Auto),
            SavedTitleOrigin::FirstPrompt => None,
        }
    })
}

/// [`super::title::resolve_popup_title`] that also files the title it resolved.
pub(crate) fn resolve_popup_title_recorded(
    kind: AgentKind,
    session_id: &str,
    cached: Option<String>,
    codex_config: &crate::codex_desktop::Config,
    project: Option<&str>,
) -> Option<String> {
    let resolved =
        super::title::resolve_popup_title_tiered(kind, session_id, cached, codex_config)?;
    observe_resolved(kind, session_id, &resolved, project, codex_config);
    Some(resolved.title)
}

/// [`super::title::resolve_list_title_tiered`] that also files the title it resolved.
pub(crate) fn resolve_list_title_recorded(
    kind: AgentKind,
    session_id: &str,
    cached: Option<String>,
    codex_config: &crate::codex_desktop::Config,
    project: Option<&str>,
) -> Option<String> {
    let resolved = super::title::resolve_list_title_tiered(kind, session_id, cached, codex_config)?;
    observe_resolved(kind, session_id, &resolved, project, codex_config);
    Some(resolved.title)
}

/// Forget every recorded title (see [`clear_in`]).
pub(crate) fn clear_all() -> io::Result<usize> {
    let Some(store) = active_store() else {
        return Ok(0);
    };
    let removed = clear_in(&store, now_ms())?;
    // The request index lives in the immutable history snapshot. Drop it with the title periods.
    crate::history::invalidate_snapshot(&request_history_path());
    Ok(removed)
}

// ===== Reading =====

/// The stretches of time a session showed each of its titles, oldest first.
pub(crate) fn periods(kind: &str, session_id: &str) -> Vec<TitlePeriod> {
    periods_for(&[(kind.to_string(), session_id.to_string())])
        .pop()
        .unwrap_or_default()
}

/// [`periods`] for several sessions at once, in the order asked.
pub(crate) fn periods_for(sessions: &[(String, String)]) -> Vec<Vec<TitlePeriod>> {
    let Some(store) = active_store() else {
        return vec![Vec::new(); sessions.len()];
    };
    ensure_seeded(&store);
    let mut state = lock_state();
    let snapshot = fresh(&mut state, &store);
    sessions
        .iter()
        .map(|(kind, session_id)| {
            let key = (normalize_kind(kind), session_id.trim().to_string());
            snapshot
                .sessions
                .get(&key)
                .map(|events| periods_of(events))
                .unwrap_or_default()
        })
        .collect()
}

/// [`periods`] with the number of requests the session sent under each title.
pub(crate) fn timeline(kind: &str, session_id: &str) -> Vec<TitlePeriod> {
    let mut periods = periods(kind, session_id);
    if periods.is_empty() {
        return periods;
    }
    let key = (normalize_kind(kind), session_id.trim().to_string());
    count_requests(&mut periods, request_snapshot().requests.times(&key));
    periods
}

/// The sessions with a title, now or once, that holds every word of `query` (any case), most
/// recently active first.
pub(crate) fn find(query: &str, limit: usize) -> Vec<FindHit> {
    let Some(store) = active_store() else {
        return Vec::new();
    };
    ensure_seeded(&store);
    let history = request_snapshot();
    let mut state = lock_state();
    let snapshot = fresh(&mut state, &store);
    find_in(&snapshot.sessions, &history.requests, query, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn store_in(dir: &Path) -> Store {
        Store {
            file: dir.join("history.jsonl"),
            lock: dir.join("history.lock"),
        }
    }

    fn event(t: i64, session: &str, title: &str, src: TitleSource) -> TitleEvent {
        TitleEvent {
            t,
            k: "codex".into(),
            s: session.into(),
            title: title.into(),
            src,
            codex_confirmed: false,
            p: None,
        }
    }

    fn observe_at(store: &Store, session: &str, title: &str, src: TitleSource, now: i64) -> bool {
        observe_in(
            store,
            AgentKind::Codex,
            session,
            title,
            None,
            false,
            |_, _| Some(src),
            now,
            || true,
            Vec::new,
        )
    }

    fn stored(store: &Store) -> Vec<TitleEvent> {
        let mut events: Vec<TitleEvent> =
            load(&store.file).sessions.into_values().flatten().collect();
        events.sort_by_key(|event| event.t);
        events
    }

    #[test]
    fn canonical_strips_controls_collapses_whitespace_and_clips() {
        assert_eq!(
            canonical("  a \t b\n\u{1b}[31mc  ").as_deref(),
            Some("a b [31mc")
        );
        assert_eq!(canonical(" \n\u{7} "), None);
        let long = "x".repeat(120);
        let clipped = canonical(&long).unwrap();
        assert_eq!(clipped.chars().count(), 81);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn observe_files_changes_and_skips_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(observe_at(
            &store,
            "s1",
            "Fix login",
            TitleSource::Agent,
            1_000
        ));
        assert!(!observe_at(
            &store,
            "s1",
            "Fix  login ",
            TitleSource::Agent,
            2_000
        ));
        assert!(observe_at(
            &store,
            "s1",
            "Fix signup",
            TitleSource::Manual,
            3_000
        ));
        assert!(observe_at(
            &store,
            "s1",
            "Fix login",
            TitleSource::Agent,
            4_000
        ));
        let titles: Vec<(&str, TitleSource)> = vec![
            ("Fix login", TitleSource::Agent),
            ("Fix signup", TitleSource::Manual),
            ("Fix login", TitleSource::Agent),
        ];
        let events = stored(&store);
        assert_eq!(
            events
                .iter()
                .map(|event| (event.title.as_str(), event.src))
                .collect::<Vec<_>>(),
            titles
        );
        let snapshot = load(&store.file);
        assert_eq!(snapshot.version, VERSION);
        assert_eq!(snapshot.backfilled_at, Some(1_000));
    }

    #[test]
    fn titles_of_other_sessions_and_families_do_not_collide() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(observe_at(&store, "s1", "Same", TitleSource::Auto, 1));
        assert!(observe_at(&store, "s2", "Same", TitleSource::Auto, 2));
        assert!(observe_in(
            &store,
            AgentKind::Claude,
            "s1",
            "Same",
            None,
            false,
            |_, _| Some(TitleSource::Auto),
            3,
            || true,
            Vec::new,
        ));
        assert_eq!(stored(&store).len(), 3);
    }

    #[test]
    fn empty_titles_and_ids_are_not_filed() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(!observe_at(&store, "s1", "  \n ", TitleSource::Agent, 1));
        assert!(!observe_at(&store, "  ", "A title", TitleSource::Agent, 2));
        assert!(!store.file.exists());
    }

    #[test]
    fn the_first_write_seeds_from_older_records_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let seeded = Cell::new(0);
        let seed = || {
            seeded.set(seeded.get() + 1);
            vec![
                event(10, "s1", "Old name", TitleSource::Backfill),
                event(20, "s1", "Older name", TitleSource::Backfill),
            ]
        };
        assert!(observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "New name",
            None,
            false,
            |_, _| Some(TitleSource::Auto),
            1_000,
            || true,
            seed,
        ));
        assert!(observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "Newer name",
            None,
            false,
            |_, _| Some(TitleSource::Auto),
            2_000,
            || true,
            || panic!("the store is already seeded"),
        ));
        assert_eq!(seeded.get(), 1);
        let titles: Vec<String> = stored(&store)
            .into_iter()
            .map(|event| event.title)
            .collect();
        assert_eq!(titles, ["Old name", "Older name", "New name", "Newer name"]);
        assert_eq!(load(&store.file).backfilled_at, Some(1_000));
    }

    #[test]
    fn the_first_look_seeds_from_older_records_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let seeded = Cell::new(0);
        ensure_seeded_in(
            &store,
            1_000,
            || true,
            || {
                seeded.set(seeded.get() + 1);
                vec![event(10, "s1", "Old name", TitleSource::Backfill)]
            },
        );
        ensure_seeded_in(
            &store,
            2_000,
            || true,
            || panic!("the store is already seeded"),
        );
        assert_eq!(seeded.get(), 1);
        assert_eq!(stored(&store).len(), 1);
        assert_eq!(load(&store.file).backfilled_at, Some(1_000));
        // The first write after the look has nothing left to seed.
        assert!(observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "New name",
            None,
            false,
            |_, _| Some(TitleSource::Auto),
            3_000,
            || true,
            || panic!("the store is already seeded"),
        ));
        assert_eq!(stored(&store).len(), 2);
    }

    #[test]
    fn looking_seeds_nothing_while_recording_is_off_or_for_a_newer_format() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        ensure_seeded_in(
            &store,
            1,
            || false,
            || panic!("no seeding while recording is off"),
        );
        assert!(!store.file.exists());
        let content = "{\"header\":{\"version\":99}}\n";
        fs::write(&store.file, content).unwrap();
        ensure_seeded_in(
            &store,
            2,
            || true,
            || panic!("a file of a newer format is not written"),
        );
        assert_eq!(fs::read_to_string(&store.file).unwrap(), content);
    }

    #[test]
    fn a_title_the_seed_already_ended_on_is_not_filed_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(!observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "Known",
            None,
            false,
            |_, _| Some(TitleSource::Auto),
            5_000,
            || true,
            || vec![event(10, "s1", "Known", TitleSource::Backfill)],
        ));
        assert_eq!(stored(&store).len(), 1);
    }

    #[test]
    fn nothing_is_filed_or_seeded_while_recording_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(!observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "A title",
            None,
            false,
            |_, _| Some(TitleSource::Agent),
            1,
            || false,
            || panic!("no seeding while recording is off"),
        ));
        assert!(!store.file.exists());
    }

    #[test]
    fn a_declined_title_is_remembered_and_never_classified_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let asked = Cell::new(0);
        for _ in 0..3 {
            assert!(!observe_in(
                &store,
                AgentKind::Codex,
                "s-declined",
                "Please fix the login page",
                None,
                false,
                |_, _| {
                    asked.set(asked.get() + 1);
                    None
                },
                1,
                || true,
                Vec::new,
            ));
        }
        assert_eq!(asked.get(), 1);
        assert!(!store.file.exists());
    }

    #[test]
    fn the_project_of_a_change_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "With project",
            Some(" /work/app "),
            false,
            |_, _| Some(TitleSource::Agent),
            1,
            || true,
            Vec::new,
        ));
        assert_eq!(stored(&store)[0].p.as_deref(), Some("/work/app"));
    }

    #[test]
    fn backfill_merges_requests_and_explicit_titles_in_time_order() {
        let marks = vec![
            RequestMark {
                t: 100,
                kind: "codex".into(),
                session_id: "s1".into(),
                title: Some("First".into()),
                project: "/work/app".into(),
            },
            RequestMark {
                t: 200,
                kind: "codex".into(),
                session_id: "s1".into(),
                title: Some("First".into()),
                project: "/work/app".into(),
            },
            RequestMark {
                t: 300,
                kind: "codex".into(),
                session_id: "s1".into(),
                title: Some("Second".into()),
                project: "/work/app".into(),
            },
            RequestMark {
                t: 150,
                kind: "codex".into(),
                session_id: "s1".into(),
                title: None,
                project: String::new(),
            },
        ];
        let explicit = vec![StoredTitle {
            kind: AgentKind::Codex,
            session_id: "s1".into(),
            title: "Explicit".into(),
            updated_at_ms: 250,
        }];
        let events = backfill_events(&marks, &explicit);
        assert_eq!(
            events
                .iter()
                .map(|e| (e.t, e.title.as_str(), e.src))
                .collect::<Vec<_>>(),
            [
                (100, "First", TitleSource::Backfill),
                (250, "Explicit", TitleSource::Agent),
                (300, "Second", TitleSource::Backfill),
            ]
        );
        assert_eq!(events[0].p.as_deref(), Some("/work/app"));
    }

    #[test]
    fn request_marks_name_only_own_requests_of_known_sessions() {
        let entry = |json: serde_json::Value| -> crate::history::HistoryEntry {
            serde_json::from_value(json).unwrap()
        };
        let entries = vec![
            entry(serde_json::json!({
                "id": "a", "timestampMs": 10, "action": "send", "project": "/p",
                "agentKind": "Codex", "agentSessionId": " s1 ", "sessionTitle": "T"
            })),
            entry(serde_json::json!({
                "id": "b", "timestampMs": 20, "action": "send",
                "agentKind": "nope", "agentSessionId": "s2"
            })),
            entry(serde_json::json!({
                "id": "c", "timestampMs": 30, "action": "send", "agentKind": "codex"
            })),
        ];
        let marks = request_marks(&entries);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].kind, "codex");
        assert_eq!(marks[0].session_id, "s1");
        assert_eq!(marks[0].title.as_deref(), Some("T"));
        assert_eq!(marks[0].project, "/p");
    }

    #[test]
    fn title_history_keeps_the_first_request_in_the_initial_agent_period() {
        let mut events = vec![
            event(1000, "c", "Generated", TitleSource::Auto),
            event(121_000, "c", "Task", TitleSource::Agent),
            event(122_000, "c", "My name", TitleSource::Manual),
            event(123_000, "c", "Another task", TitleSource::Agent),
        ];
        for kind in ["codex", "claude", "grok"] {
            for event in &mut events {
                event.k = kind.into();
            }
            let mut periods = periods_of(&events);
            count_requests(&mut periods, &[1000, 10_000, 121_000, 122_000]);
            assert_eq!(periods.len(), 3);
            assert_eq!(periods[0].src, TitleSource::Agent);
            assert_eq!(periods[0].title, "Task");
            assert_eq!(periods[0].from_ms, 1000);
            assert_eq!(periods[0].to_ms, Some(122_000));
            assert_eq!(periods[0].requests, Some(3));
            assert_eq!(periods[1].requests, Some(1));
            events[1].t += 1;
            assert_eq!(periods_of(&events).len(), 4);
            events[1].t -= 1;
            events[0].src = TitleSource::Manual;
            assert_eq!(periods_of(&events).len(), 4);
            events[0].src = TitleSource::Auto;
        }
        for kind in ["cursor", "pi", "antigravity", "dsh"] {
            for event in &mut events {
                event.k = kind.into();
            }
            assert_eq!(periods_of(&events).len(), 4, "{kind}");
        }
    }

    #[test]
    fn codex_title_history_folds_only_unconfirmed_legacy_names_near_creation() {
        // The UUIDv7 encodes 1_700_000_000_000 ms.
        let id = "018bcfe5-6800-7000-8000-000000000001";
        let mut events = [
            event(1_700_000_018_000, id, "First", TitleSource::Manual),
            event(1_700_000_019_000, id, "Second", TitleSource::Agent),
        ];
        let periods = periods_of(&events);
        assert_eq!(periods.len(), 1);
        assert_eq!(periods[0].from_ms, events[0].t);
        assert_eq!(periods[0].title, "Second");
        events[0].codex_confirmed = true;
        assert_eq!(periods_of(&events).len(), 2);
        events[0].codex_confirmed = false;
        for event in &mut events {
            event.t += 180_000;
        }
        assert_eq!(periods_of(&events).len(), 2);
    }

    #[test]
    fn codex_title_confirmation_corrects_a_native_observation_without_a_new_period() {
        let dir = tempfile::tempdir().unwrap();
        let db = rusqlite::Connection::open(dir.path().join("state_5.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE threads(id TEXT, name TEXT, title TEXT);
            INSERT INTO threads VALUES ('cid', 'Generated', 'Request')",
        )
        .unwrap();
        let config = crate::codex_desktop::Config {
            codex_home: dir.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        with_test_store(dir.path(), true, || {
            super::super::session_titles::with_test_file(&dir.path().join("titles.json"), || {
                let saved =
                    |title| observe_saved(AgentKind::Codex, "cid", title, None, || config.clone());
                assert!(saved("Generated"));
                assert_eq!(periods("codex", "cid")[0].src, TitleSource::Auto);
                db.execute_batch("UPDATE threads SET name='Task'").unwrap();
                assert!(saved("Task"));
                assert!(confirm_codex_title("cid", "Task", TitleSource::Agent, None));
                assert!(!confirm_codex_title(
                    "cid",
                    "Task",
                    TitleSource::Agent,
                    None
                ));
                let timeline = periods("codex", "cid");
                assert_eq!(timeline.len(), 1);
                assert_eq!(timeline[0].src, TitleSource::Agent);
                assert_eq!(timeline[0].title, "Task");
                assert_eq!(
                    recorded_events(dir.path(), "codex", "cid")[0].title,
                    "Generated"
                );
                db.execute_batch("UPDATE threads SET name='My name'")
                    .unwrap();
                assert!(saved("My name"));
                assert_eq!(periods("codex", "cid")[1].src, TitleSource::Manual);
            });
        });
    }

    #[test]
    fn quick_changes_from_one_source_settle_on_the_last() {
        let events = [
            event(0, "s", "Draft", TitleSource::Agent),
            event(60_000, "s", "Better draft", TitleSource::Agent),
            event(110_000, "s", "Final", TitleSource::Agent),
        ];
        let periods = periods_of(&events);
        assert_eq!(periods.len(), 1);
        assert_eq!(periods[0].title, "Final");
        assert_eq!(periods[0].from_ms, 110_000);
    }

    #[test]
    fn changes_further_apart_or_from_different_sources_stay_apart() {
        let events = [
            event(0, "s", "One", TitleSource::Agent),
            event(200_000, "s", "Two", TitleSource::Agent),
            event(250_000, "s", "Three", TitleSource::Manual),
        ];
        let titles: Vec<String> = periods_of(&events).into_iter().map(|p| p.title).collect();
        assert_eq!(titles, ["One", "Two", "Three"]);
    }

    #[test]
    fn flipping_back_to_the_title_before_a_quick_change_is_one_stretch() {
        let events = [
            event(0, "s", "Steady", TitleSource::Agent),
            event(30_000, "s", "Blip", TitleSource::Agent),
            event(60_000, "s", "Steady", TitleSource::Agent),
        ];
        let periods = periods_of(&events);
        assert_eq!(periods.len(), 1);
        assert_eq!(periods[0].title, "Steady");
        assert_eq!(periods[0].from_ms, 0);
        assert_eq!(periods[0].to_ms, None);
    }

    #[test]
    fn a_stretch_ends_where_the_next_title_starts_and_the_last_stays_open() {
        let events = [
            event(1_000, "s", "One", TitleSource::Auto),
            event(900_000, "s", "Two", TitleSource::Manual),
        ];
        let periods = periods_of(&events);
        assert_eq!(periods[0].to_ms, Some(900_000));
        assert_eq!(periods[1].to_ms, None);
        assert_eq!(periods[1].src, TitleSource::Manual);
    }

    #[test]
    fn requests_are_counted_into_the_stretch_they_were_sent_in() {
        let events = [
            event(1_000, "s", "One", TitleSource::Auto),
            event(900_000, "s", "Two", TitleSource::Manual),
        ];
        let mut periods = periods_of(&events);
        count_requests(
            &mut periods,
            &[500, 1_000, 5_000, 899_999, 900_000, 2_000_000],
        );
        assert_eq!(periods[0].requests, Some(3));
        assert_eq!(periods[1].requests, Some(2));
    }

    #[test]
    fn compaction_keeps_the_first_title_and_the_newest_of_a_long_session() {
        let events: Vec<TitleEvent> = (0..10)
            .map(|i| event(i, "s", &format!("T{i}"), TitleSource::Auto))
            .collect();
        let mut sessions = Sessions::new();
        sessions.insert(("codex".into(), "s".into()), events);
        let kept = compact(sessions, 4, 100);
        assert_eq!(
            kept.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(),
            ["T0", "T7", "T8", "T9"]
        );
    }

    #[test]
    fn compaction_drops_least_recently_active_sessions_over_the_total_cap() {
        let mut sessions = Sessions::new();
        for (name, times) in [("old", [1, 2, 3]), ("mid", [4, 5, 6]), ("new", [7, 8, 9])] {
            sessions.insert(
                ("codex".into(), name.into()),
                times
                    .iter()
                    .map(|&t| event(t, name, &format!("{name}{t}"), TitleSource::Auto))
                    .collect(),
            );
        }
        let kept = compact(sessions, 10, 6);
        let mut names: Vec<&str> = kept.iter().map(|e| e.s.as_str()).collect();
        names.dedup();
        assert_eq!(names, ["mid", "new"]);
        assert!(kept.windows(2).all(|pair| pair[0].t <= pair[1].t));
    }

    #[test]
    fn compaction_triggers_leave_room_so_one_pass_settles() {
        assert!(!needs_compaction(
            TOTAL_COMPACT_TRIGGER,
            SESSION_COMPACT_TRIGGER
        ));
        assert!(needs_compaction(TOTAL_COMPACT_TRIGGER + 1, 1));
        assert!(needs_compaction(1, SESSION_COMPACT_TRIGGER + 1));
        const {
            assert!(SESSION_EVENT_CAP < SESSION_COMPACT_TRIGGER);
            assert!(TOTAL_EVENT_CAP < TOTAL_COMPACT_TRIGGER);
        }
    }

    #[test]
    fn a_session_that_grows_past_the_trigger_is_compacted_on_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        for i in 0..=SESSION_COMPACT_TRIGGER {
            let title = format!("Title {i}");
            assert!(observe_at(
                &store,
                "s",
                &title,
                TitleSource::Auto,
                (i as i64 + 1) * 1_000
            ));
        }
        let events = stored(&store);
        assert_eq!(events.len(), SESSION_EVENT_CAP);
        assert_eq!(events[0].title, "Title 0");
        assert_eq!(
            events.last().unwrap().title,
            format!("Title {SESSION_COMPACT_TRIGGER}")
        );
        assert_eq!(load(&store.file).backfilled_at, Some(1_000));
    }

    #[test]
    fn clearing_leaves_a_seeded_header_so_older_records_do_not_return() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "Before",
            None,
            false,
            |_, _| Some(TitleSource::Agent),
            1_000,
            || true,
            || vec![event(10, "s1", "Older", TitleSource::Backfill)],
        ));
        assert_eq!(clear_in(&store, 2_000).unwrap(), 2);
        let cleared = load(&store.file);
        assert_eq!(cleared.total, 0);
        assert_eq!(cleared.backfilled_at, Some(2_000));
        assert!(observe_in(
            &store,
            AgentKind::Codex,
            "s1",
            "After",
            None,
            false,
            |_, _| Some(TitleSource::Agent),
            3_000,
            || true,
            || panic!("a cleared store is not seeded again"),
        ));
        let titles: Vec<String> = stored(&store)
            .into_iter()
            .map(|event| event.title)
            .collect();
        assert_eq!(titles, ["After"]);
    }

    #[test]
    fn a_change_made_by_another_process_shows_up_without_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(observe_at(&store, "s1", "Mine", TitleSource::Auto, 1_000));
        // Prime this process's cache, then let "another process" append behind its back.
        let mut state = lock_state();
        assert_eq!(fresh(&mut state, &store).total, 1);
        drop(state);
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&store.file)
            .unwrap();
        writeln!(
            file,
            "{}",
            serde_json::to_string(&event(2_000, "s1", "Theirs", TitleSource::Agent)).unwrap()
        )
        .unwrap();
        drop(file);
        let mut state = lock_state();
        let snapshot = fresh(&mut state, &store);
        assert_eq!(
            snapshot.last(&("codex".into(), "s1".into())).unwrap().title,
            "Theirs"
        );
        drop(state);
        // And a title another process already filed is not filed twice.
        assert!(!observe_at(
            &store,
            "s1",
            "Theirs",
            TitleSource::Agent,
            3_000
        ));
    }

    #[test]
    fn damaged_lines_are_skipped_and_a_cut_line_does_not_swallow_the_next_event() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let good = serde_json::to_string(&event(1_000, "s1", "Kept", TitleSource::Agent)).unwrap();
        let header = r#"{"header":{"version":1,"backfilledAt":5}}"#;
        let mut bytes = format!("{header}\nnot json\n{{\"t\":1}}\n{good}\n{{\"t\":2000,\"k\":\"co")
            .into_bytes();
        bytes.extend_from_slice(&[0xff, 0xfe]);
        fs::write(&store.file, bytes).unwrap();
        let snapshot = load(&store.file);
        assert_eq!(snapshot.total, 1);
        assert!(!snapshot.ends_with_newline);
        assert!(observe_at(
            &store,
            "s1",
            "After the cut",
            TitleSource::Auto,
            9_000
        ));
        let titles: Vec<String> = stored(&store)
            .into_iter()
            .map(|event| event.title)
            .collect();
        assert_eq!(titles, ["Kept", "After the cut"]);
    }

    #[test]
    fn a_file_of_a_newer_format_is_read_but_never_written() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let line =
            serde_json::to_string(&event(1_000, "s1", "Theirs", TitleSource::Agent)).unwrap();
        let content = format!("{{\"header\":{{\"version\":99,\"backfilledAt\":1}}}}\n{line}\n");
        fs::write(&store.file, &content).unwrap();
        assert!(!observe_at(&store, "s1", "Mine", TitleSource::Agent, 2_000));
        assert_eq!(fs::read_to_string(&store.file).unwrap(), content);
        assert_eq!(load(&store.file).total, 1);
    }

    #[test]
    fn files_are_private_to_the_owner() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        assert!(observe_at(&store, "s1", "Private", TitleSource::Agent, 1));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&store.file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    fn sessions_with(events: Vec<TitleEvent>) -> Sessions {
        let mut sessions = Sessions::new();
        for event in events {
            sessions
                .entry((event.k.clone(), event.s.clone()))
                .or_default()
                .push(event);
        }
        sessions
    }

    fn mark(t: i64, session: &str, project: &str) -> RequestMark {
        RequestMark {
            t,
            kind: "codex".into(),
            session_id: session.into(),
            title: None,
            project: project.into(),
        }
    }

    #[test]
    fn find_matches_a_title_the_session_once_had_with_every_word_in_any_case() {
        let sessions = sessions_with(vec![
            event(
                1_000,
                "s1",
                "Land mcpx managed Hopper",
                TitleSource::Backfill,
            ),
            event(
                900_000,
                "s1",
                "Rename the settings page",
                TitleSource::Agent,
            ),
            event(2_000, "s2", "Hopper notes", TitleSource::Auto),
        ]);
        let marks = RequestIndex::from_marks(vec![
            mark(1_500, "s1", "/work/app"),
            mark(1_600, "s1", "/work/app"),
            mark(1_000_000, "s1", "/work/app"),
        ]);
        let hits = find_in(&sessions, &marks, "hopper MANAGED", 10);
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit.session_id, "s1");
        assert_eq!(hit.current_title, "Rename the settings page");
        assert_eq!(hit.title_count, 2);
        assert_eq!(hit.project.as_deref(), Some("/work/app"));
        assert_eq!(hit.last_active_ms, 1_000_000);
        assert_eq!(hit.matches.len(), 1);
        assert_eq!(hit.matches[0].title, "Land mcpx managed Hopper");
        assert_eq!(hit.matches[0].requests, Some(2));
        assert_eq!(hit.matches[0].to_ms, Some(900_000));
    }

    #[test]
    fn find_does_not_match_words_spread_over_different_titles() {
        let sessions = sessions_with(vec![
            event(1_000, "s1", "Alpha work", TitleSource::Auto),
            event(900_000, "s1", "Beta work", TitleSource::Auto),
        ]);
        let requests = RequestIndex::default();
        assert!(find_in(&sessions, &requests, "alpha beta", 10).is_empty());
        assert_eq!(find_in(&sessions, &requests, "work", 10).len(), 1);
    }

    #[test]
    fn find_lists_the_most_recently_active_sessions_first_and_honors_the_limit() {
        let sessions = sessions_with(vec![
            event(1_000, "a", "Topic one", TitleSource::Auto),
            event(3_000, "b", "Topic two", TitleSource::Auto),
            event(2_000, "c", "Topic three", TitleSource::Auto),
        ]);
        let marks = RequestIndex::from_marks(vec![mark(9_000, "a", "")]);
        let ids: Vec<String> = find_in(&sessions, &marks, "topic", 10)
            .into_iter()
            .map(|hit| hit.session_id)
            .collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert_eq!(find_in(&sessions, &marks, "topic", 2).len(), 2);
        assert!(find_in(&sessions, &marks, "   ", 10).is_empty());
    }

    #[test]
    fn the_account_history_sits_in_the_state_directory_with_its_lock_beside_it() {
        let store = production_store();
        assert_eq!(
            store.file.file_name().and_then(|name| name.to_str()),
            Some("session-title-history.jsonl")
        );
        assert_eq!(store.lock.parent(), store.file.parent());
        assert_eq!(
            store.lock.file_name().and_then(|name| name.to_str()),
            Some("session-title-history.lock")
        );
    }

    #[test]
    fn nothing_is_read_or_written_without_a_store_under_test() {
        assert!(!observe(
            AgentKind::Codex,
            "s-no-store",
            "Never filed",
            TitleSource::Agent,
            None
        ));
        assert!(periods("codex", "s-no-store").is_empty());
        assert!(find("never", 5).is_empty());
        assert_eq!(clear_all().unwrap(), 0);
    }

    #[test]
    fn resolving_a_title_files_who_named_the_session() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("recorded-claude.jsonl");
        fs::write(
            &transcript,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello there\"}}\n",
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Claude,
            "recorded-claude",
            &transcript.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();
        let append = |line: &str| {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&transcript)
                .unwrap();
            writeln!(file, "{line}").unwrap();
        };
        let config = Default::default();
        let history = dir.path().join("history");
        let filed = || {
            let snapshot = load(&history.join("session-title-history.jsonl"));
            let events = snapshot
                .sessions
                .get(&("claude".to_string(), "recorded-claude".to_string()))
                .cloned()
                .unwrap_or_default();
            events
                .into_iter()
                .map(|event| (event.title, event.src, event.p))
                .collect::<Vec<_>>()
        };
        let named = |title: &str, src: TitleSource| (title.to_string(), src, Some("/work".into()));
        with_test_store(&history, true, || {
            super::super::session_titles::with_test_file(&dir.path().join("titles.json"), || {
                let popup = |held: Option<&str>| {
                    resolve_popup_title_recorded(
                        AgentKind::Claude,
                        "recorded-claude",
                        held.map(str::to_string),
                        &config,
                        Some("/work"),
                    )
                };
                // The first request and a name merely held are not names anyone gave.
                assert_eq!(popup(None).as_deref(), Some("hello there"));
                assert_eq!(popup(Some("Held")).as_deref(), Some("Held"));
                assert!(filed().is_empty());

                // The Agent's own name for the session.
                append(r#"{"type":"ai-title","aiTitle":"Auto name"}"#);
                assert_eq!(popup(None).as_deref(), Some("Auto name"));
                // A title set with `agents title`, filed once however often it is resolved.
                super::super::session_titles::set_with_baseline(
                    AgentKind::Claude,
                    "recorded-claude",
                    "Explicit task",
                    None,
                )
                .unwrap();
                assert_eq!(popup(None).as_deref(), Some("Explicit task"));
                assert_eq!(popup(None).as_deref(), Some("Explicit task"));
                // A rename by hand takes the title back, and stays the title when the explicit
                // one is gone.
                append(r#"{"type":"custom-title","customTitle":"Renamed by hand"}"#);
                assert_eq!(popup(None).as_deref(), Some("Renamed by hand"));
                assert!(super::super::session_titles::clear(
                    AgentKind::Claude,
                    "recorded-claude"
                ));
                assert_eq!(
                    resolve_list_title_recorded(
                        AgentKind::Claude,
                        "recorded-claude",
                        None,
                        &config,
                        Some("/work")
                    )
                    .as_deref(),
                    Some("Renamed by hand")
                );
            });
        });
        assert_eq!(
            filed(),
            vec![
                named("Auto name", TitleSource::Auto),
                named("Explicit task", TitleSource::Agent),
                named("Renamed by hand", TitleSource::Manual),
            ]
        );
    }

    #[test]
    fn seed_timeline_and_search_share_requests_until_history_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let first = serde_json::json!({
            "id": "a", "timestampMs": 100, "action": "send", "project": "/first",
            "agentKind": "Codex", "agentSessionId": " s1 ", "sessionTitle": "Review"
        });
        let other = serde_json::json!({
            "id": "b", "timestampMs": 200, "action": "send",
            "agentKind": "codex", "agentSessionId": "s1", "sessionTitle": "Remote",
            "remote": {"hostId": "other", "hostName": "Other Mac", "outcome": "answered"}
        });
        fs::write(&path, format!("{first}\n{other}\n")).unwrap();
        with_test_store(dir.path(), true, || {
            let before = crate::history::PARSES.get();
            let history = crate::history::snapshot_for_window(&path);
            assert_eq!(history.entries.len(), 2);
            let periods = timeline("CODEX", " s1 ");
            assert_eq!(periods.len(), 1);
            assert_eq!(periods[0].requests, Some(1));
            assert_eq!(find("review", 5)[0].matches, periods);
            assert!(find("remote", 5).is_empty());
            assert_eq!(crate::history::PARSES.get() - before, 1);

            let later = serde_json::json!({
                "id": "c", "timestampMs": 300, "action": "cancel",
                "agentKind": "codex", "agentSessionId": "s1"
            });
            fs::write(&path, format!("{first}\n{other}\n{later}\n")).unwrap();
            let hits = find("review", 5);
            assert_eq!(hits[0].last_active_ms, 300);
            assert_eq!(hits[0].matches[0].requests, Some(2));
            assert_eq!(timeline("codex", "s1"), hits[0].matches);
            assert_ne!(request_snapshot().revision, history.revision);
            assert_eq!(crate::history::PARSES.get() - before, 2);

            let before_clear = request_snapshot();
            assert_eq!(clear_all().unwrap(), 1);
            assert!(timeline("codex", "s1").is_empty());
            assert!(find("review", 5).is_empty());
            let after_clear = request_snapshot();
            assert!(!std::sync::Arc::ptr_eq(&before_clear, &after_clear));
            assert_eq!(before_clear.revision, after_clear.revision);
        });
    }

    #[test]
    fn reading_through_the_public_surface_seeds_a_new_history() {
        let on = tempfile::tempdir().unwrap();
        let file = on.path().join("session-title-history.jsonl");
        with_test_store(on.path(), true, || {
            assert!(periods("claude", "nobody").is_empty());
            assert!(load(&file).backfilled_at.is_some());
            assert!(find("anything", 5).is_empty());
        });
        let off = tempfile::tempdir().unwrap();
        with_test_store(off.path(), false, || {
            assert!(find("anything", 5).is_empty());
            assert!(periods("claude", "nobody").is_empty());
        });
        assert!(!off.path().join("session-title-history.jsonl").exists());
    }

    #[test]
    fn the_public_surface_files_and_reads_through_the_test_store() {
        let dir = tempfile::tempdir().unwrap();
        with_test_store(dir.path(), true, || {
            assert!(observe(
                AgentKind::Claude,
                "sid",
                "Plan the release",
                TitleSource::Agent,
                None
            ));
            let periods = periods("Claude", "sid");
            assert_eq!(periods.len(), 1);
            assert_eq!(periods[0].title, "Plan the release");
            assert_eq!(periods_for(&[("claude".into(), "sid".into())]).len(), 1);
            assert_eq!(clear_all().unwrap(), 1);
            assert!(super::periods("claude", "sid").is_empty());
        });
        with_test_store(dir.path(), false, || {
            assert!(!observe(
                AgentKind::Claude,
                "sid",
                "Not recorded",
                TitleSource::Agent,
                None
            ));
        });
    }
}
