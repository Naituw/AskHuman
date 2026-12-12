//! Live conversation source for Cursor 3.33+ sessions hosted by `agent-host-daemon` ("Molten").
//!
//! A host-native session keeps its whole conversation in
//! `<daemon-root>/sessions/<sid>/session.sqlite` (table `cursorDiskKV`). The ordered list
//! `agentHost:prompt:<12-digit sequence>` holds the SHA-256 of a message and
//! `agentKv:blob:<hex>` holds that message as JSON in the AI SDK shape: roles `user`,
//! `assistant` and `tool`; parts `text`, `reasoning`, `tool-call` and `tool-result`. A row is
//! committed once its message is complete (before the Stop hooks run) and rows are appended, not
//! rewritten, while the session grows. Messages carry no timestamps.
//!
//! Neither older source can show a running session. Molten writes no `state.vscdb` rows, and its
//! engine writes `agent-transcripts/<sid>/<sid>.jsonl` only when a turn settles (`turnEnded`), so
//! a session whose turn never ends (the normal state under the AskHuman protocol) has no
//! transcript file at all. This module reads the database instead and produces the same event
//! model as the jsonl and `state.vscdb` readers, so the Agents windows, the phone and the IM cards
//! show a running Cursor session like any other agent.
//!
//! Access is read-only and best effort, like every other Cursor source: a missing store, an
//! unreadable database or a message of an unknown shape yields `None`/`Err` so the caller falls
//! back to the next source, and never affects existing behaviour.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use super::activity::{self, Activity, Ev};
use super::observation::LatestText;
use super::transcript_full::{self, TranscriptDoc, TranscriptEvent};
use crate::cursor_desktop::molten_rpc;

/// Newest messages one activity refresh reads. This bounds the replayed TODO ledger and the
/// count of omitted steps, like the look-back of the `state.vscdb` reader.
const ACTIVITY_ROWS: usize = 600;
/// Upper bound of message bytes one activity refresh reads.
const ACTIVITY_BYTES: usize = 16 * 1024 * 1024;
/// Newest messages a full replay reads; about `transcript_full::MAX_EVENTS` events fit in them.
const REPLAY_ROWS: usize = 1600;
/// Upper bound of message bytes one full replay reads.
const REPLAY_BYTES: usize = 24 * 1024 * 1024;
/// How many of the newest user messages `recent_user_events` returns.
const USER_ROWS: usize = 8;
/// Upper bound of message bytes `recent_user_events` reads.
const USER_BYTES: usize = 4 * 1024 * 1024;
/// A message stored larger than this is skipped, matching the other `session.sqlite` readers.
const MAX_BLOB_BYTES: i64 = 2 * 1024 * 1024;
/// Cached activities kept at once; the cache is cleared when it grows past this.
const MAX_MEMOS: usize = 64;

const PROMPT_PREFIX: &str = "agentHost:prompt:";
/// The first key after every prompt key (`:` + 1), so an index range scan covers exactly them.
const PROMPT_END: &str = "agentHost:prompt;";

/// The newest messages, newest first. A message whose blob is missing or too large comes back as
/// NULL so the caller can count it as unreadable instead of silently losing the row.
const TAIL_SQL: &str = r#"
    SELECT p.key, CASE WHEN length(b.value) <= ?1 THEN CAST(b.value AS BLOB) END
    FROM cursorDiskKV p
    LEFT JOIN cursorDiskKV b ON b.key = 'agentKv:blob:' || lower(hex(p.value))
    WHERE p.key >= 'agentHost:prompt:' AND p.key < 'agentHost:prompt;' AND length(p.value) = 32
    ORDER BY p.key DESC
    LIMIT ?2
"#;

/// The newest user messages however long ago they were sent. A session driven through AskHuman
/// has one user message at its start and thousands of messages after it, far outside any tail.
/// The host writes `role` as the first key of every message (all stored messages of the live
/// sessions do), so the role is read from the first bytes without parsing the whole blob. Should
/// that ever change the query finds nothing and the caller falls back to the next source.
const USER_SQL: &str = r#"
    SELECT p.key, CAST(b.value AS BLOB)
    FROM cursorDiskKV p
    JOIN cursorDiskKV b ON b.key = 'agentKv:blob:' || lower(hex(p.value))
    WHERE p.key >= 'agentHost:prompt:' AND p.key < 'agentHost:prompt;' AND length(p.value) = 32
      AND length(b.value) <= ?1
      AND instr(substr(CAST(b.value AS BLOB), 1, 64), CAST('"role":"user"' AS BLOB)) > 0
    ORDER BY p.key DESC
    LIMIT ?2
"#;

/// One committed message of a session.
struct Row {
    seq: u64,
    /// The parsed message; `None` when its blob is missing, too large or not JSON.
    message: Option<Value>,
}

/// A bounded suffix of a session's messages.
struct Window {
    /// Oldest first.
    rows: Vec<Row>,
    /// Whether messages older than the window exist.
    older: bool,
}

/// `agentHost:prompt:000000000226` → 226.
fn seq_of_key(key: &str) -> Option<u64> {
    key.strip_prefix(PROMPT_PREFIX)?.parse().ok()
}

/// AI SDK messages may carry a bare string as content; treat it as a single text part.
fn normalize(message: &mut Value) {
    if let Some(text) = message
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        message["content"] = serde_json::json!([{ "type": "text", "text": text }]);
    }
}

/// Reads up to `limit` messages with `sql` (newest first, parameters `?1` blob cap and `?2` row
/// limit), stopping early once `byte_budget` bytes were read. The newest message is always kept.
fn read_rows(
    conn: &Connection,
    sql: &str,
    limit: usize,
    byte_budget: usize,
) -> rusqlite::Result<Window> {
    let mut stmt = conn.prepare(sql)?;
    // One more row than asked for tells whether older messages exist.
    let fetch = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    let mut query = stmt.query(rusqlite::params![MAX_BLOB_BYTES, fetch])?;
    let mut rows = Vec::new();
    let mut spent = 0usize;
    let mut older = false;
    while let Some(row) = query.next()? {
        if rows.len() >= limit || spent > byte_budget {
            older = true;
            break;
        }
        let key: String = row.get(0)?;
        let Some(seq) = seq_of_key(&key) else {
            continue;
        };
        let blob: Option<Vec<u8>> = row.get(1)?;
        spent = spent.saturating_add(blob.as_ref().map_or(0, Vec::len));
        let message = blob
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|mut message| {
                normalize(&mut message);
                message
            });
        rows.push(Row { seq, message });
    }
    rows.reverse();
    Ok(Window { rows, older })
}

/// The newest message sequence of the session, `None` when it has no messages yet.
fn max_seq(conn: &Connection) -> rusqlite::Result<Option<u64>> {
    let key: Option<String> = conn
        .query_row(
            "SELECT key FROM cursorDiskKV WHERE key >= ?1 AND key < ?2 AND length(value) = 32 \
             ORDER BY key DESC LIMIT 1",
            [PROMPT_PREFIX, PROMPT_END],
            |row| row.get(0),
        )
        .optional()?;
    Ok(key.as_deref().and_then(seq_of_key))
}

fn session_db_in(roots: impl IntoIterator<Item = PathBuf>, session_id: &str) -> Option<PathBuf> {
    molten_rpc::find_session_sqlite_in(roots, session_id)
}

fn session_db(session_id: &str) -> Option<PathBuf> {
    session_db_in(crate::paths::cursor_agent_host_dirs(), session_id)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// When the session store was last written: the newer of the database and its write-ahead log
/// (a commit lands in the log first). The store belongs to one session, so unlike the global
/// `state.vscdb` its modification time moves only when that session changes.
fn store_mtime(db: &Path) -> Option<SystemTime> {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    match (modified(db), modified(Path::new(&wal))) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

fn unix_secs(time: Option<SystemTime>) -> Option<u64> {
    Some(time?.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

// ── message decoding (shared by the activity frame and the full replay) ──

fn role(message: &Value) -> &str {
    message.get("role").and_then(Value::as_str).unwrap_or("")
}

fn parts(message: &Value) -> &[Value] {
    message
        .get("content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn part_type(part: &Value) -> &str {
    part.get("type").and_then(Value::as_str).unwrap_or("")
}

/// The non-empty text of a `text` or `reasoning` part.
fn text_of(part: &Value) -> Option<&str> {
    part.get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn call_id(part: &Value) -> Option<&str> {
    part.get("toolCallId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

fn call_name(part: &Value) -> &str {
    part.get("toolName").and_then(Value::as_str).unwrap_or("")
}

/// The arguments of a `tool-call` part (`args` in AI SDK 4, `input` in 5).
fn call_args(part: &Value) -> Option<&Value> {
    part.get("args").or_else(|| part.get("input"))
}

/// Whether Cursor itself marked the tool message as failed. Only a rejected or failing call is
/// marked: a shell command that exits non-zero is a normal result and is not.
fn tool_message_failed(message: &Value) -> bool {
    message
        .pointer("/providerOptions/cursor/highLevelToolCallResult/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn result_failed(part: &Value, message_failed: bool) -> bool {
    message_failed
        || part
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

/// The output of a finished call. A shell result carries its raw stdout beside the `result`
/// string, which the host frames with an exit code and timing; the answers of an AskHuman call
/// are parsed from the stdout so none of that framing ends up inside an answer.
fn result_output(part: &Value, message: &Value) -> String {
    message
        .pointer("/providerOptions/cursor/highLevelToolCallResult/output/success/stdout")
        .and_then(Value::as_str)
        .or_else(|| part.get("result").and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

/// Every tool-result in the window by call id → whether the call failed. Results arrive in later
/// messages than their calls, so the calls are paired with them before the events are built.
fn tool_outcomes(rows: &[Row]) -> HashMap<&str, bool> {
    let mut outcomes = HashMap::new();
    for message in rows
        .iter()
        .filter_map(|row| row.message.as_ref())
        .filter(|message| role(message) == "tool")
    {
        let message_failed = tool_message_failed(message);
        for part in parts(message)
            .iter()
            .filter(|part| part_type(part) == "tool-result")
        {
            if let Some(id) = call_id(part) {
                outcomes.insert(id, result_failed(part, message_failed));
            }
        }
    }
    outcomes
}

// ── activity frame ──

fn push_call_events(part: &Value, outcomes: &HashMap<&str, bool>, events: &mut Vec<Ev>) {
    let name = call_name(part);
    if name.is_empty() {
        return;
    }
    let args = call_args(part);
    if activity::is_todo_tool(name) {
        if let Some(todos) = activity::parse_todos(args) {
            events.push(todos);
        }
        return;
    }
    events.push(Ev::Tool(activity::classify_tool(name, args)));
    // A call whose result is already stored is closed right away; one without is still running.
    if let Some(failed) = call_id(part).and_then(|id| outcomes.get(id)) {
        events.push(Ev::ToolResult(*failed));
    }
}

fn activity_from_rows(
    session_id: &str,
    rows: &[Row],
    turn_ended: bool,
    at: Option<u64>,
) -> Option<Activity> {
    let outcomes = tool_outcomes(rows);
    let mut events: Vec<Ev> = Vec::new();
    let mut latest: Option<(String, &'static str, String)> = None;
    for row in rows {
        let Some(message) = row
            .message
            .as_ref()
            .filter(|message| role(message) == "assistant")
        else {
            continue;
        };
        let mut prose: Option<(usize, &str)> = None;
        let mut thought: Option<(usize, &str)> = None;
        for (index, part) in parts(message).iter().enumerate() {
            match part_type(part) {
                "text" => {
                    if let Some(text) = text_of(part) {
                        events.push(Ev::Text(text.to_string()));
                        prose = Some((index, text));
                    }
                }
                "reasoning" => {
                    if let Some(text) = text_of(part) {
                        thought = Some((index, text));
                    }
                }
                "tool-call" => push_call_events(part, &outcomes, &mut events),
                _ => {}
            }
        }
        // What a message says outranks its reasoning, which only stands in when it said nothing.
        let candidate = prose
            .map(|(index, text)| (index, "assistant", text))
            .or_else(|| thought.map(|(index, text)| (index, "thinking", text)));
        if let Some((index, kind, text)) = candidate {
            latest = Some((
                format!("{session_id}:{}:{index}", row.seq),
                kind,
                text.to_string(),
            ));
        }
    }
    // Messages are committed whole, so a call without a result is really still running; once the
    // turn is over nothing can be running any more.
    let mut activity = activity::aggregate(&events, turn_ended).unwrap_or(Activity {
        latest_text: None,
        text: None,
        steps: Vec::new(),
        steps_omitted: 0,
        todos: Vec::new(),
        at: None,
    });
    activity.latest_text =
        latest.and_then(|(id, kind, text)| LatestText::new(id, kind, &text, None));
    activity.at = at;
    let has_content = activity.latest_text.is_some()
        || activity.text.is_some()
        || !activity.steps.is_empty()
        || !activity.todos.is_empty();
    has_content.then_some(activity)
}

/// What the last refresh of a session was computed from, and its result. A session that is idle
/// (the common state while an agent waits for a human) is served from here without reading any
/// message: the store is only reread when its newest message or modification time moved.
struct Memo {
    db: PathBuf,
    mtime: Option<SystemTime>,
    last_seq: u64,
    turn_ended: bool,
    activity: Option<Activity>,
}

fn memos() -> &'static Mutex<HashMap<String, Memo>> {
    static MEMOS: OnceLock<Mutex<HashMap<String, Memo>>> = OnceLock::new();
    MEMOS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The activity of a Molten session, for the watch frame. `None` when the session has no Molten
/// store or no message with anything to show, so the caller falls back to the next source.
pub fn resolve_activity(session_id: &str, turn_ended: bool) -> Option<Activity> {
    resolve_activity_in(
        crate::paths::cursor_agent_host_dirs(),
        session_id,
        turn_ended,
    )
}

fn resolve_activity_in(
    roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
    turn_ended: bool,
) -> Option<Activity> {
    let db = session_db_in(roots, session_id)?;
    let mtime = store_mtime(&db);
    match refresh(&db, mtime, session_id, turn_ended) {
        Some(activity) => activity,
        // The store was busy or unreadable this time: keep showing the last good frame rather
        // than dropping the content for a tick.
        None => memos()
            .lock()
            .ok()?
            .get(session_id)
            .filter(|memo| memo.db == db)
            .and_then(|memo| memo.activity.clone()),
    }
}

/// `Some` when the store could be read, holding the activity (`None` inside when there is nothing
/// to show); `None` when it could not be read this time.
fn refresh(
    db: &Path,
    mtime: Option<SystemTime>,
    session_id: &str,
    turn_ended: bool,
) -> Option<Option<Activity>> {
    let conn = molten_rpc::open_session_sqlite_ro(db)?;
    let Some(last_seq) = max_seq(&conn).ok()? else {
        return Some(None);
    };
    let cached = memos().lock().ok().and_then(|memos| {
        memos
            .get(session_id)
            .filter(|memo| {
                memo.db == db
                    && memo.mtime == mtime
                    && memo.last_seq == last_seq
                    && memo.turn_ended == turn_ended
            })
            .map(|memo| memo.activity.clone())
    });
    if cached.is_some() {
        return cached;
    }
    let window = read_rows(&conn, TAIL_SQL, ACTIVITY_ROWS, ACTIVITY_BYTES).ok()?;
    let activity = activity_from_rows(session_id, &window.rows, turn_ended, unix_secs(mtime));
    if let Ok(mut memos) = memos().lock() {
        if memos.len() >= MAX_MEMOS {
            memos.clear();
        }
        memos.insert(
            session_id.to_string(),
            Memo {
                db: db.to_path_buf(),
                mtime,
                last_seq,
                turn_ended,
                activity: activity.clone(),
            },
        );
    }
    Some(activity)
}

// ── full replay ──

/// A call that has not seen its result yet.
struct OpenCall {
    /// Index of its event in the replay.
    index: usize,
    /// Name and arguments, kept only for an AskHuman call so its answers can be read from the
    /// result once it arrives.
    ask: Option<(String, Option<Value>)>,
}

fn push_user_events(message: &Value, events: &mut Vec<TranscriptEvent>) {
    for part in parts(message) {
        if part_type(part) != "text" {
            continue;
        }
        let Some(text) = text_of(part) else {
            continue;
        };
        let (cleaned, at_label) = transcript_full::clean_user(text);
        if !cleaned.is_empty() {
            events.push(TranscriptEvent::UserText {
                text: transcript_full::trunc(&cleaned, transcript_full::MAX_TEXT_CHARS),
                at: None,
                at_label,
            });
        }
    }
}

fn push_assistant_events(
    message: &Value,
    events: &mut Vec<TranscriptEvent>,
    open: &mut HashMap<String, OpenCall>,
) {
    for part in parts(message) {
        match part_type(part) {
            "reasoning" => {
                if let Some(text) = text_of(part) {
                    events.push(TranscriptEvent::Thinking {
                        text: transcript_full::trunc(text, transcript_full::MAX_TEXT_CHARS),
                        at: None,
                        at_label: None,
                    });
                }
            }
            "text" => {
                if let Some(text) = text_of(part) {
                    events.push(TranscriptEvent::AssistantText {
                        text: transcript_full::trunc(text, transcript_full::MAX_TEXT_CHARS),
                        at: None,
                        at_label: None,
                    });
                }
            }
            "tool-call" => {
                let name = call_name(part);
                // TODO updates stay out of the behaviour timeline, as in the other readers.
                if name.is_empty() || activity::is_todo_tool(name) {
                    continue;
                }
                let args = call_args(part);
                let ask_human = transcript_full::detect_askhuman(name, args, None);
                let tool = activity::classify_tool(name, args);
                events.push(TranscriptEvent::ToolCall {
                    name: name.to_string(),
                    args_summary: transcript_full::format_tool_line(&tool),
                    result_summary: None,
                    is_error: false,
                    ask_human: ask_human.clone(),
                    at: None,
                    at_label: None,
                });
                if let Some(id) = call_id(part) {
                    open.insert(
                        id.to_string(),
                        OpenCall {
                            index: events.len() - 1,
                            ask: ask_human.map(|_| (name.to_string(), args.cloned())),
                        },
                    );
                }
            }
            _ => {}
        }
    }
}

/// Applies the results of a tool message to the calls they answer.
fn close_calls(
    message: &Value,
    events: &mut [TranscriptEvent],
    open: &mut HashMap<String, OpenCall>,
) {
    let message_failed = tool_message_failed(message);
    for part in parts(message)
        .iter()
        .filter(|part| part_type(part) == "tool-result")
    {
        let Some(call) = call_id(part).and_then(|id| open.remove(id)) else {
            continue;
        };
        let Some(TranscriptEvent::ToolCall {
            is_error,
            ask_human,
            ..
        }) = events.get_mut(call.index)
        else {
            continue;
        };
        *is_error = result_failed(part, message_failed);
        if let Some((name, args)) = call.ask {
            let output = result_output(part, message);
            if let Some(answered) =
                transcript_full::detect_askhuman(&name, args.as_ref(), Some(&output))
            {
                *ask_human = Some(answered);
            }
        }
    }
}

fn doc_from_rows(rows: &[Row], older: bool) -> TranscriptDoc {
    let mut events = Vec::new();
    let mut open = HashMap::new();
    let mut partial = false;
    for row in rows {
        let Some(message) = row.message.as_ref() else {
            partial = true;
            continue;
        };
        match role(message) {
            "user" => push_user_events(message, &mut events),
            "assistant" => push_assistant_events(message, &mut events, &mut open),
            "tool" => close_calls(message, &mut events, &mut open),
            _ => {}
        }
    }
    let mut truncated_head = older;
    if events.len() > transcript_full::MAX_EVENTS {
        let skip = events.len() - transcript_full::MAX_EVENTS;
        events.drain(..skip);
        truncated_head = true;
    }
    TranscriptDoc {
        events,
        truncated_head,
        partial,
    }
}

/// The conversation of a Molten session as replay events (oldest first). `Err` when the session
/// has no readable Molten store or no message yet, so the caller falls back to the next source.
pub fn load_events(session_id: &str) -> Result<TranscriptDoc, String> {
    load_events_in(crate::paths::cursor_agent_host_dirs(), session_id)
}

fn load_events_in(
    roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
) -> Result<TranscriptDoc, String> {
    let db = session_db_in(roots, session_id).ok_or("session not in the cursor agent host")?;
    let conn =
        molten_rpc::open_session_sqlite_ro(&db).ok_or("cursor session store is unreadable")?;
    let window =
        read_rows(&conn, TAIL_SQL, REPLAY_ROWS, REPLAY_BYTES).map_err(|error| error.to_string())?;
    if window.rows.is_empty() {
        return Err("cursor session store has no messages".into());
    }
    Ok(doc_from_rows(&window.rows, window.older))
}

/// The newest user messages of a Molten session (oldest first), however long ago they were sent.
/// `None` when the session has no readable Molten store.
pub fn recent_user_events(session_id: &str) -> Option<Vec<TranscriptEvent>> {
    recent_user_events_in(crate::paths::cursor_agent_host_dirs(), session_id)
}

fn recent_user_events_in(
    roots: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
) -> Option<Vec<TranscriptEvent>> {
    let db = session_db_in(roots, session_id)?;
    let conn = molten_rpc::open_session_sqlite_ro(&db)?;
    let window = read_rows(&conn, USER_SQL, USER_ROWS, USER_BYTES).ok()?;
    let mut events = Vec::new();
    for message in window.rows.iter().filter_map(|row| row.message.as_ref()) {
        push_user_events(message, &mut events);
    }
    Some(events)
}

/// When the session store was last written; the replay cache key of the console.
pub fn last_updated(session_id: &str) -> Option<SystemTime> {
    store_mtime(&session_db(session_id)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::activity::StepState;
    use crate::agents::AgentKind;
    use sha2::{Digest, Sha256};

    /// A throwaway daemon root with one session store shaped like the real one.
    struct Store {
        _root: tempfile::TempDir,
        roots: Vec<PathBuf>,
        sid: String,
        conn: Connection,
        next: u64,
    }

    impl Store {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let sid = uuid::Uuid::new_v4().to_string();
            let dir = root.path().join("sessions").join(&sid);
            std::fs::create_dir_all(&dir).unwrap();
            let conn = Connection::open(dir.join("session.sqlite")).unwrap();
            conn.execute(
                "CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
                [],
            )
            .unwrap();
            Store {
                roots: vec![root.path().to_path_buf()],
                _root: root,
                sid,
                conn,
                next: 0,
            }
        }

        fn put_blob(&self, bytes: &[u8]) -> Vec<u8> {
            let digest = Sha256::digest(bytes);
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            self.conn
                .execute(
                    "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                    rusqlite::params![format!("agentKv:blob:{hex}"), bytes],
                )
                .unwrap();
            digest.to_vec()
        }

        fn push(&mut self, message: Value) {
            let digest = self.put_blob(&role_first(&message));
            self.link(digest);
        }

        /// A row whose message blob was never stored.
        fn push_dangling(&mut self) {
            self.link(Sha256::digest(b"never stored").to_vec());
        }

        fn link(&mut self, digest: Vec<u8>) {
            self.conn
                .execute(
                    "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                    rusqlite::params![format!("{PROMPT_PREFIX}{:012}", self.next), digest],
                )
                .unwrap();
            self.next += 1;
        }

        fn user(&mut self, text: &str) {
            self.push(serde_json::json!({
                "role": "user",
                "content": [{ "type": "text", "text": text }],
                "providerOptions": { "cursor": { "requestId": "r" } }
            }));
        }

        fn assistant(&mut self, parts: Vec<Value>) {
            self.push(serde_json::json!({
                "role": "assistant", "content": parts, "id": self.next.to_string()
            }));
        }

        fn result(
            &mut self,
            call: &str,
            tool: &str,
            text: &str,
            failed: bool,
            stdout: Option<&str>,
        ) {
            let mut success = serde_json::Map::new();
            if let Some(stdout) = stdout {
                success.insert("stdout".into(), stdout.into());
            }
            self.push(serde_json::json!({
                "role": "tool",
                "content": [{
                    "type": "tool-result", "toolCallId": call, "toolName": tool, "result": text
                }],
                "id": call,
                "providerOptions": { "cursor": { "highLevelToolCallResult": {
                    "output": { "success": success }, "isError": failed
                }}}
            }));
        }
    }

    /// A message serialized the way the host writes it, `role` first: serde_json sorts keys, and
    /// the user-message query reads the role from the first bytes of the blob.
    fn role_first(message: &Value) -> Vec<u8> {
        let object = message.as_object().unwrap();
        let mut json = format!("{{\"role\":{}", object["role"]);
        for (key, value) in object.iter().filter(|(key, _)| key.as_str() != "role") {
            json.push_str(&format!(",{}:{}", Value::from(key.as_str()), value));
        }
        json.push('}');
        json.into_bytes()
    }

    fn text(text: &str) -> Value {
        serde_json::json!({ "type": "text", "text": text })
    }

    fn reasoning(text: &str) -> Value {
        serde_json::json!({ "type": "reasoning", "text": text, "signature": "sig" })
    }

    fn call(id: &str, tool: &str, args: Value) -> Value {
        serde_json::json!({ "type": "tool-call", "toolCallId": id, "toolName": tool, "args": args })
    }

    fn activity_of(store: &Store, turn_ended: bool) -> Option<Activity> {
        resolve_activity_in(store.roots.clone(), &store.sid, turn_ended)
    }

    fn states(activity: &Activity) -> Vec<StepState> {
        activity.steps.iter().map(|step| step.state).collect()
    }

    #[test]
    fn a_call_without_a_result_is_the_running_step_until_its_result_is_stored() {
        let mut store = Store::new();
        store.user("<timestamp>Friday, Dec 11, 2026, 10:40 AM (UTC+8)</timestamp>\n<user_query>\nlook\n</user_query>");
        store.assistant(vec![
            reasoning("Let me read it"),
            text("Reading the file"),
            call(
                "c1",
                "Read",
                serde_json::json!({ "path": "/repo/src/lib.rs" }),
            ),
        ]);
        let running = activity_of(&store, false).unwrap();
        assert_eq!(running.text.as_deref(), Some("Reading the file"));
        assert_eq!(states(&running), [StepState::Running]);
        let latest = running.latest_text.unwrap();
        assert_eq!(
            (latest.kind, latest.text.as_str()),
            ("assistant", "Reading the file")
        );

        // A finished turn leaves nothing running, whatever the store still lacks.
        assert_eq!(
            states(&activity_of(&store, true).unwrap()),
            [StepState::Done]
        );

        store.result("c1", "Read", "fn main() {}", false, None);
        assert_eq!(
            states(&activity_of(&store, false).unwrap()),
            [StepState::Done]
        );
    }

    #[test]
    fn parallel_calls_run_until_their_own_results_arrive() {
        let mut store = Store::new();
        store.assistant(vec![
            call("a", "Read", serde_json::json!({ "path": "/a.rs" })),
            call("b", "Grep", serde_json::json!({ "pattern": "needle" })),
            call("c", "Shell", serde_json::json!({ "command": "sleep 60" })),
        ]);
        store.result("a", "Read", "a", false, None);
        store.result("b", "Grep", "b", true, None);
        let activity = activity_of(&store, false).unwrap();
        assert_eq!(
            states(&activity),
            [StepState::Done, StepState::Failed, StepState::Running]
        );
        store.result("c", "Shell", "Exit code: 1", false, None);
        assert_eq!(
            states(&activity_of(&store, false).unwrap()),
            [StepState::Done, StepState::Failed, StepState::Done]
        );
    }

    #[test]
    fn prose_clears_the_steps_before_it_and_older_steps_are_counted() {
        let mut store = Store::new();
        let calls: Vec<Value> = (0..5)
            .map(|i| {
                call(
                    &format!("c{i}"),
                    "Read",
                    serde_json::json!({ "path": format!("/f{i}.rs") }),
                )
            })
            .collect();
        store.assistant(calls);
        for i in 0..5 {
            store.result(&format!("c{i}"), "Read", "ok", false, None);
        }
        let activity = activity_of(&store, false).unwrap();
        assert_eq!(activity.steps.len(), 3);
        assert_eq!(activity.steps_omitted, 2);

        store.assistant(vec![text("Done reading")]);
        let activity = activity_of(&store, false).unwrap();
        assert!(activity.steps.is_empty());
        assert_eq!(activity.text.as_deref(), Some("Done reading"));
    }

    #[test]
    fn the_latest_text_is_the_newest_message_and_its_prose_outranks_its_reasoning() {
        let mut store = Store::new();
        store.assistant(vec![text("Old prose")]);
        store.assistant(vec![
            reasoning("Now thinking"),
            call("c", "Shell", serde_json::json!({ "command": "ls" })),
        ]);
        let activity = activity_of(&store, false).unwrap();
        // The reasoning of the newest message is newer than the prose before it.
        let latest = activity.latest_text.as_ref().unwrap();
        assert_eq!(
            (latest.kind, latest.text.as_str()),
            ("thinking", "Now thinking")
        );
        assert_eq!(activity.text.as_deref(), Some("Old prose"));

        store.assistant(vec![reasoning("Weighing"), text("Here is the answer")]);
        let latest = activity_of(&store, false).unwrap().latest_text.unwrap();
        assert_eq!(
            (latest.kind, latest.text.as_str()),
            ("assistant", "Here is the answer")
        );
    }

    #[test]
    fn todo_writes_replay_into_the_current_list() {
        let mut store = Store::new();
        store.assistant(vec![call(
            "t1",
            "TodoWrite",
            serde_json::json!({ "merge": false, "todos": [
                { "id": "1", "content": "Find the cause", "status": "in_progress" },
                { "id": "2", "content": "Fix it", "status": "pending" },
            ]}),
        )]);
        store.assistant(vec![call(
            "t2",
            "TodoWrite",
            serde_json::json!({ "merge": true, "todos": [
                { "id": "1", "content": "Find the cause", "status": "completed" },
            ]}),
        )]);
        let activity = activity_of(&store, false).unwrap();
        let todos: Vec<_> = activity
            .todos
            .iter()
            .map(|todo| (todo.content.as_str(), todo.state))
            .collect();
        assert_eq!(
            todos,
            [
                ("Find the cause", activity::TodoState::Completed),
                ("Fix it", activity::TodoState::Pending)
            ]
        );
        assert!(
            activity.steps.is_empty(),
            "a TODO update is not a footprint step"
        );
    }

    #[test]
    fn a_new_message_replaces_the_cached_activity() {
        let mut store = Store::new();
        store.assistant(vec![text("First")]);
        assert_eq!(
            activity_of(&store, false).unwrap().text.as_deref(),
            Some("First")
        );
        // Same store state: served from the cache, same answer.
        assert_eq!(
            activity_of(&store, false).unwrap().text.as_deref(),
            Some("First")
        );
        store.assistant(vec![text("Second")]);
        assert_eq!(
            activity_of(&store, false).unwrap().text.as_deref(),
            Some("Second")
        );
    }

    #[test]
    fn a_store_without_messages_or_content_has_no_activity() {
        let mut store = Store::new();
        assert!(activity_of(&store, false).is_none());
        store.user("<user_query>hello</user_query>");
        assert!(activity_of(&store, false).is_none());
        assert!(resolve_activity_in(Vec::new(), &store.sid, false).is_none());
    }

    #[test]
    fn the_replay_keeps_the_conversation_in_order_with_results_and_askhuman_answers() {
        let mut store = Store::new();
        store.user("<timestamp>Friday, Dec 11, 2026, 10:40 AM (UTC+8)</timestamp>\n<user_query>\nwhy blank?\n</user_query>");
        store.assistant(vec![
            reasoning("Start with the code"),
            text("I will look"),
            call("r", "Read", serde_json::json!({ "path": "/repo/a.rs" })),
            call(
                "todo",
                "TodoWrite",
                serde_json::json!({ "todos": [{ "content": "x", "status": "pending" }] }),
            ),
            call(
                "ask",
                "Shell",
                serde_json::json!({ "command": "AskHuman -q \"Proceed?\" -o Yes -o No" }),
            ),
        ]);
        store.result("r", "Read", "missing", true, None);
        store.result(
            "ask",
            "Shell",
            "Exit code: 0\n\nCommand output:\n\n```\n# Q1\n[selected_options]\nYes\n```\n\nCommand completed in 3 ms.",
            false,
            Some("# Q1\n[selected_options]\nYes\n"),
        );
        let doc = load_events_in(store.roots.clone(), &store.sid).unwrap();
        assert!(!doc.partial && !doc.truncated_head);
        let kinds: Vec<&str> = doc
            .events
            .iter()
            .map(|event| match event {
                TranscriptEvent::UserText { .. } => "user",
                TranscriptEvent::Thinking { .. } => "thinking",
                TranscriptEvent::AssistantText { .. } => "assistant",
                TranscriptEvent::ToolCall {
                    ask_human: Some(_), ..
                } => "ask",
                TranscriptEvent::ToolCall { .. } => "tool",
                TranscriptEvent::Meta(_) => "meta",
            })
            .collect();
        assert_eq!(kinds, ["user", "thinking", "assistant", "tool", "ask"]);
        match &doc.events[0] {
            TranscriptEvent::UserText { text, at_label, .. } => {
                assert_eq!(text, "why blank?");
                assert_eq!(
                    at_label.as_deref(),
                    Some("Friday, Dec 11, 2026, 10:40 AM (UTC+8)")
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        match &doc.events[3] {
            TranscriptEvent::ToolCall {
                args_summary,
                is_error,
                ..
            } => {
                assert_eq!(args_summary, "读取: a.rs");
                assert!(is_error);
            }
            other => panic!("unexpected {other:?}"),
        }
        match &doc.events[4] {
            TranscriptEvent::ToolCall {
                ask_human: Some(ask),
                is_error,
                ..
            } => {
                assert!(!is_error, "a shell command that ran is not a failed call");
                assert_eq!(ask.questions[0].text, "Proceed?");
                assert_eq!(ask.questions[0].answer.as_deref(), Some("Yes"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn an_askhuman_call_still_waiting_has_no_answer_yet() {
        let mut store = Store::new();
        store.assistant(vec![call(
            "ask",
            "Shell",
            serde_json::json!({ "command": "AskHuman -q \"Proceed?\"" }),
        )]);
        let doc = load_events_in(store.roots.clone(), &store.sid).unwrap();
        match &doc.events[0] {
            TranscriptEvent::ToolCall {
                ask_human: Some(ask),
                ..
            } => {
                assert_eq!(ask.questions[0].answer, None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn an_unreadable_message_makes_the_replay_partial_but_keeps_the_rest() {
        let mut store = Store::new();
        store.assistant(vec![text("before")]);
        store.push_dangling();
        store.assistant(vec![text("after")]);
        let doc = load_events_in(store.roots.clone(), &store.sid).unwrap();
        assert!(doc.partial);
        assert_eq!(doc.events.len(), 2);
    }

    #[test]
    fn the_replay_is_an_error_when_there_is_nothing_to_replay() {
        let store = Store::new();
        assert!(load_events_in(store.roots.clone(), &store.sid).is_err());
        assert!(load_events_in(Vec::new(), &store.sid).is_err());
        assert!(load_events_in(store.roots.clone(), "../escape").is_err());
    }

    #[test]
    fn the_replay_drops_the_oldest_events_past_the_limit_and_says_so() {
        let rows: Vec<Row> = (0..transcript_full::MAX_EVENTS + 5)
            .map(|i| Row {
                seq: i as u64,
                message: Some(serde_json::json!({
                    "role": "assistant",
                    "content": [{ "type": "text", "text": format!("message {i}") }],
                })),
            })
            .collect();
        let doc = doc_from_rows(&rows, false);
        assert_eq!(doc.events.len(), transcript_full::MAX_EVENTS);
        assert!(doc.truncated_head);
        match &doc.events[0] {
            TranscriptEvent::AssistantText { text, .. } => assert_eq!(text, "message 5"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_replay_that_starts_after_older_messages_is_marked_truncated() {
        let rows = vec![Row {
            seq: 40,
            message: Some(serde_json::json!({
                "role": "assistant",
                "content": [{ "type": "text", "text": "newest" }],
            })),
        }];
        assert!(doc_from_rows(&rows, true).truncated_head);
        assert!(!doc_from_rows(&rows, false).truncated_head);
    }

    #[test]
    fn a_plain_string_content_is_read_like_a_single_text_part() {
        let mut store = Store::new();
        store.push(serde_json::json!({
            "role": "user",
            "content": "<timestamp>Friday, Dec 11, 2026, 10:40 AM (UTC+8)</timestamp>\n<user_query>\nplain\n</user_query>",
        }));
        let users = recent_user_events_in(store.roots.clone(), &store.sid).unwrap();
        match &users[0] {
            TranscriptEvent::UserText { text, .. } => assert_eq!(text, "plain"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn the_newest_user_messages_are_found_beyond_any_tail_window() {
        let mut store = Store::new();
        store.user("<timestamp>Friday, Dec 11, 2026, 10:40 AM (UTC+8)</timestamp>\n<user_query>\nthe only ask\n</user_query>");
        for i in 0..(ACTIVITY_ROWS + 50) {
            store.assistant(vec![text(&format!("work {i}"))]);
        }
        // Neither the activity nor the replay window reaches the first message...
        let window = read_rows(&store.conn, TAIL_SQL, ACTIVITY_ROWS, ACTIVITY_BYTES).unwrap();
        assert!(window.older);
        assert!(window
            .rows
            .iter()
            .all(|row| role(row.message.as_ref().unwrap()) != "user"));
        // ...but the user query finds it.
        let users = recent_user_events_in(store.roots.clone(), &store.sid).unwrap();
        assert_eq!(users.len(), 1);
        match &users[0] {
            TranscriptEvent::UserText { text, at_label, .. } => {
                assert_eq!(text, "the only ask");
                assert!(at_label.is_some());
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(recent_user_events_in(Vec::new(), &store.sid).is_none());
    }

    #[test]
    fn a_message_larger_than_the_cap_is_skipped_not_fatal() {
        let mut store = Store::new();
        store.assistant(vec![text("small")]);
        let huge = "x".repeat(MAX_BLOB_BYTES as usize + 1);
        store.assistant(vec![text(&huge)]);
        let window = read_rows(&store.conn, TAIL_SQL, 10, ACTIVITY_BYTES).unwrap();
        assert_eq!(window.rows.len(), 2);
        assert!(window.rows[1].message.is_none());
        assert!(window.rows[0].message.is_some());
    }

    #[test]
    fn the_byte_budget_stops_the_read_and_reports_older_messages() {
        let mut store = Store::new();
        for i in 0..6 {
            store.assistant(vec![text(&format!("{i}{}", "y".repeat(2000)))]);
        }
        let window = read_rows(&store.conn, TAIL_SQL, 100, 3000).unwrap();
        assert!(window.older);
        assert!(window.rows.len() < 6);
        // The newest message is always kept.
        assert_eq!(window.rows.last().unwrap().seq, 5);
    }

    #[test]
    fn the_store_modification_time_follows_the_session_and_vanishes_with_it() {
        let mut store = Store::new();
        store.assistant(vec![text("hello")]);
        let db = session_db_in(store.roots.clone(), &store.sid).unwrap();
        assert!(store_mtime(&db).is_some());
        assert!(session_db_in(Vec::new(), &store.sid).is_none());
        assert!(session_db_in(store.roots.clone(), "nope").is_none());
    }

    #[test]
    fn the_standard_entry_points_prefer_the_session_store_over_a_stale_jsonl() {
        let mut store = Store::new();
        store.user("<timestamp>Friday, Dec 11, 2026, 10:40 AM (UTC+8)</timestamp>\n<user_query>\nask\n</user_query>");
        store.assistant(vec![text("live answer")]);
        // The daemon root layout under a Cursor profile root: `<root>/agent-host-daemon/...`.
        let profile = tempfile::tempdir().unwrap();
        let daemon = profile.path().join("agent-host-daemon");
        std::fs::create_dir_all(daemon.join("sessions")).unwrap();
        let session_dir = store.roots[0].join("sessions").join(&store.sid);
        drop(store.conn);
        std::fs::rename(&session_dir, daemon.join("sessions").join(&store.sid)).unwrap();
        // A jsonl snapshot from an earlier turn, which must not shadow the live store.
        let jsonl = daemon
            .join("projects")
            .join("repo")
            .join("agent-transcripts")
            .join(&store.sid)
            .join(format!("{}.jsonl", store.sid));
        std::fs::create_dir_all(jsonl.parent().unwrap()).unwrap();
        std::fs::write(
            &jsonl,
            "{\"role\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"stale snapshot\"}]}}\n",
        )
        .unwrap();

        let db = daemon
            .join("sessions")
            .join(&store.sid)
            .join("session.sqlite");
        crate::paths::with_agent_root(AgentKind::Cursor, profile.path(), || {
            let activity =
                activity::resolve_activity(AgentKind::Cursor, &store.sid, false).unwrap();
            assert_eq!(activity.text.as_deref(), Some("live answer"));
            let doc = transcript_full::load_events(AgentKind::Cursor, &store.sid).unwrap();
            assert!(matches!(
                doc.events.last(),
                Some(TranscriptEvent::AssistantText { text, .. }) if text == "live answer"
            ));
            assert_eq!(
                transcript_full::transcript_mtime(AgentKind::Cursor, &store.sid),
                store_mtime(&db)
            );
            let prompt =
                transcript_full::last_timestamped_user_prompt(AgentKind::Cursor, &store.sid)
                    .unwrap();
            assert_eq!(prompt.text, "ask");
        });
    }
}
