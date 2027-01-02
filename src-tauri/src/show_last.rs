//! Recover completed AskHuman exchanges (and optional last User Prompt) after Agent context
//! compaction. Output is an indented dialogue script (see `docs/specs/show-last-multi.md`).

use crate::agents::transcript_full::LastUserPrompt;
use crate::agents::AgentKind;
use crate::daemon::recovery::{OwnedCall, Request, Task};
use crate::history::{HistoryAnswer, HistoryEntry, NoteDelivery, NoteReply, RecentSends};
use crate::models::MessagePrompt;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const MESSAGE_STDOUT_PREVIEW_CHARS: usize = 3_000;
pub const MAX_COUNT: usize = 10;

const MESSAGE_PREVIEW_OMISSION: &str = "… [middle omitted] …";

const PRIORITY_NOTE: &str = "\
priority note:
  A later AskHuman answer below is newer than the User Prompt. Use that
  AskHuman exchange as the current task — not the older User Prompt.";

#[derive(Debug, Clone)]
pub enum Scope {
    AgentSession {
        agent_kind: String,
        session_id: String,
    },
    McpInstance {
        mcp_instance_id: String,
        project: String,
    },
    Project(String),
}

impl Scope {
    fn storage_key(&self) -> String {
        match self {
            Scope::AgentSession {
                agent_kind,
                session_id,
            } => format!("session:{agent_kind}:{session_id}"),
            Scope::McpInstance {
                mcp_instance_id,
                project,
            } => format!("mcp:{mcp_instance_id}:{project}"),
            Scope::Project(project) => format!("project:{project}"),
        }
    }
}

/// Whether recovery was invoked from CLI or MCP (affects “for more” header wording).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Cli,
    Mcp,
}

/// Optional transcript session used to load the last User Prompt (independent of history scope).
#[derive(Debug, Clone)]
pub struct TranscriptHint {
    pub agent_kind: String,
    pub session_id: String,
}

#[derive(Debug)]
pub enum Error {
    HistoryDisabled,
    InvalidCount,
    InvalidNoteId(String),
    NoteNotFound(String),
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::HistoryDisabled => write!(f, "AskHuman history is disabled"),
            Error::InvalidNoteId(id) => {
                write!(f, "invalid note id \"{id}\" (expected format: note-<8hex>)")
            }
            Error::NoteNotFound(id) => write!(f, "note \"{id}\" was not found for this session"),
            Error::InvalidCount => {
                write!(f, "count must be an integer between 1 and {MAX_COUNT}")
            }
            Error::Io(error) => write!(
                f,
                "Failed to prepare the recovered AskHuman exchange: {error}"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// Parse and validate count (1..=MAX_COUNT).
pub fn parse_count(raw: Option<&str>) -> Result<usize, Error> {
    match raw {
        None => Ok(1),
        Some(s) => {
            let n: usize = s.parse().map_err(|_| Error::InvalidCount)?;
            if (1..=MAX_COUNT).contains(&n) {
                Ok(n)
            } else {
                Err(Error::InvalidCount)
            }
        }
    }
}

pub fn validate_count(n: usize) -> Result<usize, Error> {
    if (1..=MAX_COUNT).contains(&n) {
        Ok(n)
    } else {
        Err(Error::InvalidCount)
    }
}

pub fn validate_note_id(raw: &str) -> Result<String, Error> {
    crate::models::normalize_note_id(raw)
        .ok_or_else(|| Error::InvalidNoteId(raw.trim().to_string()))
}

struct Note {
    message: MessagePrompt,
    sent_ms: i64,
    away_report: bool,
    decided: bool,
    reply: Option<NoteReply>,
}

struct NoteInput<'a> {
    scope: &'a Scope,
    full: bool,
    history_limit: u32,
    recovery_db_path: &'a Path,
    storage_dir: &'a Path,
    now_ms: i64,
}

pub fn recover_note(scope: &Scope, raw_note_id: &str, full: bool) -> Result<String, Error> {
    recover_note_with(
        NoteInput {
            scope,
            full,
            history_limit: crate::config::AppConfig::load_without_secrets()
                .general
                .history_limit(),
            recovery_db_path: &crate::paths::config_dir().join("state/requests.sqlite3"),
            storage_dir: &crate::paths::show_last_dir(),
            now_ms: crate::history::now_ms(),
        },
        raw_note_id,
        |scope, id| match scope {
            Scope::AgentSession {
                agent_kind,
                session_id,
            } => crate::history::find_note_for_session(agent_kind, session_id, id),
            Scope::McpInstance {
                mcp_instance_id,
                project,
            } => crate::history::find_note_for_mcp_instance(mcp_instance_id, project, id),
            Scope::Project(project) => crate::history::find_note_for_project(project, id),
        },
    )
}

fn recover_note_with(
    input: NoteInput<'_>,
    raw_note_id: &str,
    lookup: impl FnOnce(&Scope, &str) -> Option<HistoryEntry>,
) -> Result<String, Error> {
    let id = validate_note_id(raw_note_id)?;
    let history = if input.history_limit > 0 {
        lookup(input.scope, &id).map(|entry| Note {
            message: entry.message,
            sent_ms: entry.asked_at_ms.unwrap_or(entry.timestamp_ms),
            away_report: entry.away_report,
            decided: true,
            reply: entry.note_reply,
        })
    } else {
        None
    };
    let Some(note) = history.or_else(|| recovery_note(input.recovery_db_path, input.scope, &id))
    else {
        return Err(if input.history_limit == 0 {
            Error::HistoryDisabled
        } else {
            Error::NoteNotFound(id)
        });
    };
    render_note(&input, &id, note).map_err(Error::Io)
}

fn matching_note(task: Task, scope: &Scope, id: &str, sent_ms: i64) -> Option<Note> {
    let Task::Ask(task) = task else { return None };
    if !task.r#async || task.note_id.as_deref() != Some(id) {
        return None;
    }
    let matches = match scope {
        Scope::AgentSession {
            agent_kind,
            session_id,
        } => {
            task.agent_kind.as_deref() == Some(agent_kind.as_str())
                && task.agent_session_id.as_deref() == Some(session_id.as_str())
        }
        Scope::McpInstance {
            mcp_instance_id,
            project,
        } => {
            task.agent_session_id.is_none()
                && task.mcp_instance_id.as_deref() == Some(mcp_instance_id.as_str())
                && task.project == *project
        }
        Scope::Project(project) => task.project == *project,
    };
    matches.then(|| Note {
        sent_ms,
        away_report: task
            .native_request_id
            .as_deref()
            .is_some_and(|id| id.starts_with("cursor-away-report/")),
        message: task.message,
        decided: false,
        reply: None,
    })
}

fn recovery_note(path: &Path, scope: &Scope, id: &str) -> Option<Note> {
    use rusqlite::{Connection, OpenFlags};
    if !path.exists() {
        return None;
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    db.busy_timeout(std::time::Duration::from_millis(250))
        .ok()?;
    // A decision can already be durable while the owned record still looks pending.
    let mut cancelled_request_ids = std::collections::HashSet::new();
    let mut requests = db
        .prepare("SELECT payload, decision FROM requests ORDER BY created_at_ms DESC")
        .ok()?;
    let mut rows = requests.query([]).ok()?;
    while let Some(row) = rows.next().ok()? {
        let Ok(request) = serde_json::from_str::<Request>(&row.get::<_, String>(0).ok()?) else {
            continue;
        };
        if let Some(mut note) = matching_note(request.task, scope, id, request.created_at_ms as i64)
        {
            if let Some(decision) = row.get::<_, Option<String>>(1).ok()? {
                let value = serde_json::from_str::<serde_json::Value>(&decision).ok()?;
                if value.pointer("/answer/action").and_then(|v| v.as_str()) == Some("cancel") {
                    cancelled_request_ids.insert(request.id);
                    continue;
                }
                note.decided = true;
                note.reply = value
                    .get("note_reply")
                    .and_then(|reply| serde_json::from_value(reply.clone()).ok());
            }
            return Some(note);
        }
    }
    let mut owned = db
        .prepare(
            "SELECT payload FROM metadata
         WHERE key LIKE 'owned/note/%' OR key LIKE 'owned/cursor-away-report/%'",
        )
        .ok()?;
    let mut rows = owned.query([]).ok()?;
    while let Some(row) = rows.next().ok()? {
        let Ok(record) = serde_json::from_str::<OwnedCall>(&row.get::<_, String>(0).ok()?) else {
            continue;
        };
        if !matches!(
            record.effect,
            crate::daemon::recovery::OwnedEffect::Waiting
                | crate::daemon::recovery::OwnedEffect::Submitting
        ) || cancelled_request_ids.contains(&record.call.id)
        {
            continue;
        }
        if let Some(note) = record
            .task
            .and_then(|task| matching_note(task, scope, id, record.touched_ms))
        {
            return Some(note);
        }
    }
    None
}

fn render_note(input: &NoteInput<'_>, id: &str, note: Note) -> std::io::Result<String> {
    let delivery = note.reply.as_ref().map(|reply| match reply.delivery {
        NoteDelivery::Interject => "interject",
        NoteDelivery::Wake => "wake",
    });
    let status = match delivery {
        Some(route) => format!("replied ({route})"),
        None if note.decided => "acknowledged".into(),
        None => "pending".into(),
    };
    let sent = format_answered_at(note.sent_ms, input.now_ms);
    let mut out = format!("note_id: {id}\nsent at: {sent}\nstatus: {status}");
    if note.away_report {
        out.push_str("\naway_report: true");
    }
    let storage_key = input.scope.storage_key();
    let file_id = format!("note-{id}");
    let files = note
        .message
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect::<Vec<_>>();
    out.push_str("\n\n");
    out.push_str(&render_says_block(
        "assistant (you) says",
        &note.message.text,
        &files,
        &storage_key,
        &file_id,
        input.storage_dir,
        input.full,
    )?);
    if let (Some(reply), Some(route)) = (note.reply, delivery) {
        let annotations = crate::annotations::render_show_last_combined(&reply.annotations, &[]);
        let body = [reply.text.as_str(), &annotations]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let files = reply
            .attachments
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>();
        out.push_str("\n\n");
        out.push_str(&render_says_block(
            &format!("user replied ({route})"),
            &body,
            &files,
            &storage_key,
            &file_id,
            input.storage_dir,
            true,
        )?);
    }
    out.push('\n');
    Ok(out)
}

/// Query and format recovered exchanges for `scope`.
pub fn recover(
    scope: &Scope,
    count: usize,
    surface: Surface,
    transcript: Option<&TranscriptHint>,
    full: bool,
) -> Result<String, Error> {
    let history_limit = crate::config::AppConfig::load_without_secrets()
        .general
        .history_limit();
    recover_with(
        RecoverInput {
            scope,
            count,
            surface,
            transcript,
            full,
            history_limit,
            storage_dir: &crate::paths::show_last_dir(),
            now_ms: crate::history::now_ms(),
        },
        |scope, n| match scope {
            Scope::AgentSession {
                agent_kind,
                session_id,
            } => crate::history::recent_sends_for_session(agent_kind, session_id, n),
            Scope::McpInstance {
                mcp_instance_id,
                project,
            } => crate::history::recent_sends_for_mcp_instance(mcp_instance_id, project, n),
            Scope::Project(project) => crate::history::recent_sends_for_project(project, n),
        },
        |hint| {
            let kind = AgentKind::parse(&hint.agent_kind)?;
            crate::agents::transcript_full::last_timestamped_user_prompt(kind, &hint.session_id)
        },
    )
}

struct RecoverInput<'a> {
    scope: &'a Scope,
    count: usize,
    surface: Surface,
    transcript: Option<&'a TranscriptHint>,
    full: bool,
    history_limit: u32,
    storage_dir: &'a Path,
    now_ms: i64,
}

fn recover_with(
    input: RecoverInput<'_>,
    lookup: impl FnOnce(&Scope, usize) -> RecentSends,
    load_prompt: impl FnOnce(&TranscriptHint) -> Option<LastUserPrompt>,
) -> Result<String, Error> {
    if input.history_limit == 0 {
        return Err(Error::HistoryDisabled);
    }
    let count = validate_count(input.count)?;
    let recent = lookup(input.scope, count);
    let prompt = input.transcript.and_then(load_prompt);
    if recent.entries.is_empty() && prompt.is_none() {
        return Ok("No completed AskHuman exchange was found for this session.\n".to_string());
    }
    let after_prompt_total = prompt
        .as_ref()
        .filter(|_| recent.total > recent.entries.len())
        .map(|p| count_after_prompt(input.scope, p.at_ms));
    render_timeline(TimelineInput {
        entries_newest_first: &recent.entries,
        total: recent.total,
        prompt: prompt.as_ref(),
        after_prompt_total,
        surface: input.surface,
        full: input.full,
        storage_key: &input.scope.storage_key(),
        storage_dir: input.storage_dir,
        now_ms: input.now_ms,
    })
    .map_err(Error::Io)
}

struct TimelineInput<'a> {
    entries_newest_first: &'a [HistoryEntry],
    total: usize,
    prompt: Option<&'a LastUserPrompt>,
    after_prompt_total: Option<usize>,
    surface: Surface,
    full: bool,
    storage_key: &'a str,
    storage_dir: &'a Path,
    now_ms: i64,
}

fn count_after_prompt(scope: &Scope, after_ms: i64) -> usize {
    match scope {
        Scope::AgentSession {
            agent_kind,
            session_id,
        } => crate::history::count_sends_for_session_after(agent_kind, session_id, after_ms),
        Scope::McpInstance {
            mcp_instance_id,
            project,
        } => crate::history::count_sends_for_mcp_instance_after(mcp_instance_id, project, after_ms),
        Scope::Project(project) => crate::history::count_sends_for_project_after(project, after_ms),
    }
}

#[derive(Debug)]
enum TimelineItem<'a> {
    Exchange {
        entry: &'a HistoryEntry,
        /// Stable 1-based index in the full session (oldest Send = 1, newest = total).
        absolute_n: usize,
    },
    UserPrompt(&'a LastUserPrompt),
}

fn item_time_ms(item: &TimelineItem<'_>) -> i64 {
    match item {
        TimelineItem::Exchange { entry, .. } => entry.timestamp_ms,
        TimelineItem::UserPrompt(p) => p.at_ms,
    }
}

fn render_timeline(input: TimelineInput<'_>) -> std::io::Result<String> {
    let TimelineInput {
        entries_newest_first,
        total,
        prompt,
        after_prompt_total,
        surface,
        full,
        storage_key,
        storage_dir,
        now_ms,
    } = input;
    let shown = entries_newest_first.len();
    // Absolute numbers: newest-first rank 0 → total, rank 1 → total-1, …
    let mut items: Vec<TimelineItem<'_>> = entries_newest_first
        .iter()
        .enumerate()
        .map(|(rank, entry)| TimelineItem::Exchange {
            entry,
            absolute_n: total.saturating_sub(rank),
        })
        .collect();
    if let Some(p) = prompt {
        items.push(TimelineItem::UserPrompt(p));
    }
    // Chronological output (old → new); equal times: User Prompt before Exchange.
    items.sort_by(|a, b| {
        item_time_ms(a)
            .cmp(&item_time_ms(b))
            .then_with(|| match (a, b) {
                (TimelineItem::UserPrompt(_), TimelineItem::Exchange { .. }) => {
                    std::cmp::Ordering::Less
                }
                (TimelineItem::Exchange { .. }, TimelineItem::UserPrompt(_)) => {
                    std::cmp::Ordering::Greater
                }
                _ => std::cmp::Ordering::Equal,
            })
    });

    let has_prompt = prompt.is_some();
    let use_shell = shown >= 2 || has_prompt || total > shown;
    let has_later_exchange = prompt.is_some_and(|p| {
        entries_newest_first
            .iter()
            .any(|e| e.timestamp_ms > p.at_ms)
    });
    let shown_after_prompt = prompt
        .map(|p| {
            entries_newest_first
                .iter()
                .filter(|e| e.timestamp_ms > p.at_ms)
                .count()
        })
        .unwrap_or(0);
    let omitted_after_prompt = after_prompt_total
        .map(|t| t.saturating_sub(shown_after_prompt))
        .unwrap_or(0);

    let mut sections: Vec<String> = Vec::new();
    if use_shell {
        sections.push(format_header(shown));
    }

    for item in &items {
        match item {
            TimelineItem::Exchange { entry, absolute_n } => {
                let body = render_exchange_body(entry, storage_key, storage_dir, now_ms, full)?;
                if use_shell {
                    sections.push(format!(
                        "━━━━━━━━ Exchange #{absolute_n} ━━━━━━━━\n{}",
                        body.trim_end()
                    ));
                } else {
                    sections.push(body.trim_end().to_string());
                }
            }
            TimelineItem::UserPrompt(p) => {
                let mut block = format!(
                    "━━━━━━━━ User Prompt ━━━━━━━━\nsaid at: {}\n\n{}",
                    format_answered_at(p.at_ms, now_ms),
                    render_says_block(
                        "user says",
                        &p.text,
                        &[],
                        storage_key,
                        "user-prompt",
                        storage_dir,
                        full,
                    )?
                );
                if has_later_exchange {
                    block.push_str("\n\n");
                    block.push_str(PRIORITY_NOTE);
                }
                if omitted_after_prompt > 0 {
                    block.push_str("\n\n");
                    block.push_str(&format_omitted_after_prompt(omitted_after_prompt, surface));
                }
                sections.push(block.trim_end().to_string());
            }
        }
    }

    let mut out = sections.join("\n\n");
    out.push('\n');
    Ok(out)
}

fn format_header(shown: usize) -> String {
    match shown {
        0 => "show_last: 0 exchanges\nNo completed AskHuman exchange yet for this session.".into(),
        1 => "show_last: 1 exchange".into(),
        _ => format!("show_last: {shown} exchanges"),
    }
}

fn format_omitted_after_prompt(omitted: usize, surface: Surface) -> String {
    let more = match surface {
        Surface::Cli => "use --show-last [N] for more",
        Surface::Mcp => "use count=[N] for more",
    };
    format!("… {omitted} AskHuman exchanges omitted after this prompt; {more} …")
}

fn render_exchange_body(
    entry: &HistoryEntry,
    storage_key: &str,
    storage_dir: &Path,
    now_ms: i64,
    full: bool,
) -> std::io::Result<String> {
    let mut parts = Vec::new();
    parts.push(format!(
        "answered at: {}",
        format_answered_at(entry.timestamp_ms, now_ms)
    ));

    let message_files: Vec<&str> = entry
        .message
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    if !entry.message.text.is_empty() || !message_files.is_empty() {
        parts.push(render_says_block(
            "assistant (you) says",
            &entry.message.text,
            &message_files,
            storage_key,
            &entry.id,
            storage_dir,
            full,
        )?);
    }

    for (qi, question) in entry.questions.iter().enumerate() {
        let mut qa = String::new();
        qa.push_str(&format!("qa #{}\n", qi + 1));
        qa.push_str("  assistant (you) asked:\n");
        for line in question.message.lines() {
            qa.push_str("    ");
            qa.push_str(line);
            qa.push('\n');
        }
        if question.message.ends_with('\n') || question.message.is_empty() {
            // keep structure
        }
        // trim trailing single newline from asked body handling
        if !qa.ends_with('\n') {
            qa.push('\n');
        }
        qa.push_str(&render_user_answer(entry.answers.get(qi)));
        parts.push(qa.trim_end().to_string());
    }

    // Notes the user wrote on passages of the message or attachments come last, in the same
    // indented style (spec message-annotations D23 & attachment-annotations §5.3).
    let notes = crate::annotations::render_show_last_combined(
        &entry.annotations,
        &entry.attachment_annotations,
    );
    if !notes.is_empty() {
        parts.push(notes);
    }

    Ok(parts.join("\n\n") + "\n")
}

fn render_user_answer(answer: Option<&HistoryAnswer>) -> String {
    let Some(answer) = answer else {
        return "  user did not answer\n".into();
    };
    let mut fields = Vec::new();
    if !answer.selected_options.is_empty() {
        fields.push(format!(
            "    selected_options: {}",
            answer.selected_options.join(", ")
        ));
    }
    if let Some(input) = answer
        .user_input
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let mut block = String::from("    user_input:\n");
        for line in input.lines() {
            block.push_str("      ");
            block.push_str(line);
            block.push('\n');
        }
        fields.push(block.trim_end().to_string());
    }
    let files: Vec<&str> = answer
        .images
        .iter()
        .chain(answer.files.iter())
        .map(String::as_str)
        .collect();
    if !files.is_empty() {
        let mut block = String::from("    files:\n");
        for f in files {
            block.push_str("      - ");
            block.push_str(f);
            block.push('\n');
        }
        fields.push(block.trim_end().to_string());
    }
    if fields.is_empty() {
        return "  user did not answer\n".into();
    }
    let mut out = String::from("  user answered:\n");
    out.push_str(&fields.join("\n"));
    out.push('\n');
    out
}

fn render_says_block(
    label: &str,
    text: &str,
    files: &[&str],
    storage_key: &str,
    file_id: &str,
    storage_dir: &Path,
    full: bool,
) -> std::io::Result<String> {
    let mut out = format!("{label}:\n");
    let preview = if full {
        None
    } else {
        message_preview(text, MESSAGE_STDOUT_PREVIEW_CHARS)
    };
    for line in preview.as_deref().unwrap_or(text).lines() {
        out.push_str("  ");
        out.push_str(line);
        out.push('\n');
    }
    if preview.is_some() {
        let path = write_full_message_at(storage_dir, storage_key, file_id, text)?;
        out.push_str(&format!("  full message: {}\n", path.display()));
    }
    if !files.is_empty() {
        out.push_str("  files:\n");
        for f in files {
            out.push_str("    - ");
            out.push_str(f);
            out.push('\n');
        }
    }
    Ok(out.trim_end().to_string())
}

fn write_full_message_at(
    storage_dir: &Path,
    storage_key: &str,
    entry_id: &str,
    message: &str,
) -> std::io::Result<PathBuf> {
    let mut hasher = Sha256::new();
    hasher.update(storage_key.as_bytes());
    hasher.update([0]);
    hasher.update(entry_id.as_bytes());
    let digest = hasher.finalize();
    let filename = format!("{:x}.md", digest);
    let path = storage_dir.join(filename);
    crate::integrations::hook_edit::atomic_write_private(&path, message.as_bytes())
        .map_err(std::io::Error::other)?;
    Ok(path)
}

fn char_offset(text: &str, count: usize) -> usize {
    text.char_indices()
        .nth(count)
        .map_or(text.len(), |(i, _)| i)
}

fn char_suffix(text: &str, count: usize) -> &str {
    let start = text
        .char_indices()
        .rev()
        .nth(count)
        .map_or(0, |(i, ch)| i + ch.len_utf8());
    &text[start..]
}

/// Keep both ends of a long recovery message. The latest User Prompt and AskHuman context often
/// state their subject near the beginning and the actionable request or conclusion near the end.
/// Prefer nearby paragraph, line, or sentence boundaries so Markdown is less likely to be cut
/// mid-item.
fn message_preview(text: &str, max_chars: usize) -> Option<String> {
    if text.chars().count() <= max_chars {
        return None;
    }

    let raw_head = &text[..char_offset(text, max_chars / 2)];
    let head = prefer_head_boundary(raw_head).trim_end();
    // Give the tail any characters freed by aligning the head to a boundary.
    let raw_tail = char_suffix(text, max_chars - head.chars().count());
    let tail = prefer_tail_boundary(raw_tail).trim();

    Some(format!("{head}\n\n{MESSAGE_PREVIEW_OMISSION}\n\n{tail}"))
}

fn prefer_head_boundary(text: &str) -> &str {
    for separator in ["\n\n", "\n"] {
        if let Some(boundary) = text.rfind(separator).filter(|boundary| *boundary > 0) {
            return &text[..boundary];
        }
    }
    let midpoint = char_offset(text, text.chars().count() / 2);
    if let Some((boundary, punctuation)) = text.char_indices().rfind(|(boundary, punctuation)| {
        *boundary >= midpoint && is_sentence_boundary(*punctuation)
    }) {
        return &text[..boundary + punctuation.len_utf8()];
    }
    text
}

fn prefer_tail_boundary(text: &str) -> &str {
    for separator in ["\n\n", "\n"] {
        if let Some(boundary) = text.find(separator) {
            let start = boundary + separator.len();
            if start < text.len() {
                return &text[start..];
            }
        }
    }
    let midpoint = char_offset(text, text.chars().count() / 2);
    if let Some((boundary, punctuation)) = text
        .char_indices()
        .find(|(boundary, punctuation)| *boundary <= midpoint && is_sentence_boundary(*punctuation))
    {
        let start = boundary + punctuation.len_utf8();
        if start < text.len() {
            return &text[start..];
        }
    }
    text
}

fn is_sentence_boundary(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?' | ';' | '。' | '！' | '？' | '；')
}

fn format_answered_at(at_ms: i64, now_ms: i64) -> String {
    let relative = format_relative_en(at_ms, now_ms);
    let absolute = format_absolute_local(at_ms);
    format!("{relative} ({absolute})")
}

fn format_relative_en(at_ms: i64, now_ms: i64) -> String {
    let delta = (now_ms - at_ms).max(0) as u64;
    let secs = delta / 1000;
    if secs < 5 {
        return "just now".into();
    }
    if secs < 60 {
        return format!("{secs} seconds ago");
    }
    let mins = secs / 60;
    if mins < 60 {
        return if mins == 1 {
            "1 minute ago".into()
        } else {
            format!("{mins} minutes ago")
        };
    }
    let hours = mins / 60;
    if hours < 48 {
        return if hours == 1 {
            "1 hour ago".into()
        } else {
            format!("{hours} hours ago")
        };
    }
    let days = hours / 24;
    if days == 1 {
        "1 day ago".into()
    } else {
        format!("{days} days ago")
    }
}

fn format_absolute_local(at_ms: i64) -> String {
    let secs = at_ms.div_euclid(1000);
    crate::local_time::absolute(secs).unwrap_or_else(|| format_absolute_utc(secs))
}

fn format_absolute_utc(secs: i64) -> String {
    // Minimal UTC formatter without chrono.
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400) as u32;
    let h = tod / 3600;
    let m = (tod % 3600) / 60;
    let s = tod % 60;
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02} +0000")
}

/// Howard Hinnant days_from_civil inverse: unix day count → y-m-d.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ChannelAction, FileAttachment, MessagePrompt, OptionItem, Question};

    fn sample(message: &str, ts: i64) -> HistoryEntry {
        HistoryEntry {
            winner_device: None,
            device_name: None,
            platform: None,
            id: format!("id-{ts}"),
            timestamp_ms: ts,
            asked_at_ms: None,
            project: "/p".into(),
            source: "Codex".into(),
            agent_kind: Some("codex".into()),
            agent_session_id: Some("s".into()),
            session_title: None,
            mcp_instance_id: Some("m".into()),
            channel: "popup".into(),
            action: ChannelAction::Send,
            is_markdown: true,
            message: MessagePrompt::new(message.into(), Vec::new()),
            questions: vec![Question::new(
                "Full question".into(),
                vec![OptionItem::new("Yes", true), OptionItem::new("No", false)],
            )],
            answers: vec![HistoryAnswer {
                selected_options: vec!["Yes".into()],
                user_input: Some("details".into()),
                images: vec!["/tmp/image.png".into()],
                files: vec!["/tmp/file.txt".into()],
            }],
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            draft: None,
            r#async: false,
            note_id: None,
            away_report: false,
            note_reply: None,
            remote: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        entries: &[HistoryEntry],
        total: usize,
        prompt: Option<&LastUserPrompt>,
        after_prompt_total: Option<usize>,
        surface: Surface,
        storage_key: &str,
        storage_dir: &std::path::Path,
        now_ms: i64,
    ) -> String {
        render_timeline(TimelineInput {
            entries_newest_first: entries,
            total,
            prompt,
            after_prompt_total,
            surface,
            full: false,
            storage_key,
            storage_dir,
            now_ms,
        })
        .unwrap()
    }

    const NOTE_ID: &str = "note-8632f77c";

    fn note_input<'a>(dir: &'a Path, db: &'a Path, scope: &'a Scope) -> NoteInput<'a> {
        NoteInput {
            scope,
            full: false,
            history_limit: 10,
            recovery_db_path: db,
            storage_dir: dir,
            now_ms: 10_000,
        }
    }

    fn note_entry(text: &str) -> HistoryEntry {
        HistoryEntry {
            r#async: true,
            note_id: Some(NOTE_ID.into()),
            asked_at_ms: Some(1000),
            ..sample(text, 5000)
        }
    }

    fn reply(delivery: NoteDelivery) -> NoteReply {
        NoteReply {
            delivery,
            text: "Next step\nplease".into(),
            annotations: vec![crate::annotations::UserAnnotation {
                quote: "Progress".into(),
                note: "Details?".into(),
            }],
            attachments: vec![FileAttachment {
                path: "/tmp/details.txt".into(),
                name: "details.txt".into(),
                is_image: false,
                size: 10,
            }],
        }
    }

    #[test]
    fn note_history_renders_acknowledgements_and_both_reply_routes() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("requests.sqlite3");
        let scope = Scope::Project("/p".into());
        let lookup = |entry: HistoryEntry| {
            recover_note_with(
                note_input(dir.path(), &db, &scope),
                " NOTE-8632F77C ",
                |_, id| {
                    assert_eq!(id, NOTE_ID);
                    Some(entry)
                },
            )
            .unwrap()
        };
        let mut entry = note_entry("Progress");
        let sent = format_answered_at(1000, 10000);
        assert_eq!(
            lookup(entry.clone()),
            format!("note_id: {NOTE_ID}\nsent at: {sent}\nstatus: acknowledged\n\nassistant (you) says:\n  Progress\n")
        );
        entry.note_reply = Some(reply(NoteDelivery::Interject));
        let out = lookup(entry.clone());
        assert!(out.contains("status: replied (interject)\n\n"));
        assert!(
            out.contains("user replied (interject):\n  Next step\n  please\n  user_annotations:")
        );
        assert!(out.contains("Details?"));
        assert!(out.ends_with("  files:\n    - /tmp/details.txt\n"));
        entry.away_report = true;
        entry.note_reply = Some(reply(NoteDelivery::Wake));
        let out = lookup(entry);
        assert!(out.contains("status: replied (wake)\naway_report: true\n\n"));
        assert!(out.contains("user replied (wake):"));
    }

    #[test]
    fn note_preview_spills_only_without_full() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("requests.sqlite3");
        let scope = Scope::Project("/p".into());
        let text = "字".repeat(MESSAGE_STDOUT_PREVIEW_CHARS + 1);
        let lookup = |full| {
            recover_note_with(
                NoteInput {
                    full,
                    ..note_input(dir.path(), &db, &scope)
                },
                NOTE_ID,
                |_, _| Some(note_entry(&text)),
            )
            .unwrap()
        };
        assert!(lookup(true).contains(&text));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let preview = lookup(false);
        assert!(preview.contains(MESSAGE_PREVIEW_OMISSION));
        let path = preview
            .lines()
            .find_map(|line| line.strip_prefix("  full message: "))
            .unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }

    #[test]
    fn note_lookup_rejects_invalid_ids_remote_history_and_missing_notes() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("requests.sqlite3");
        let scope = Scope::Project("/p".into());
        let input = || note_input(dir.path(), &db, &scope);
        let error = recover_note_with(input(), " bad ", |_, _| panic!()).unwrap_err();
        assert_eq!(
            error.to_string(),
            r#"invalid note id "bad" (expected format: note-<8hex>)"#
        );
        let mut entry = note_entry("Remote");
        entry.remote = Some(crate::history::RemoteRecord {
            host_id: "other".into(),
            host_name: "Other".into(),
            host_icon: None,
            outcome: crate::history::RemoteOutcome::Answered,
            by: None,
            inline_assets: Vec::new(),
            attachment_thumbs: std::collections::HashMap::new(),
        });
        let path = dir.path().join("history.jsonl");
        std::fs::write(&path, serde_json::to_vec(&entry).unwrap()).unwrap();
        let error = recover_note_with(input(), NOTE_ID, |_, id| {
            crate::history::find_note_for_project_at(&path, "/p", id)
        })
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            r#"note "note-8632f77c" was not found for this session"#
        );
        assert!(matches!(
            recover_note_with(
                NoteInput {
                    history_limit: 0,
                    ..input()
                },
                NOTE_ID,
                |_, _| panic!()
            ),
            Err(Error::HistoryDisabled)
        ));
        assert!(!db.exists());
    }

    #[test]
    fn recovery_reads_pending_then_decided_notes_before_history_flush() {
        use crate::daemon::recovery::Store;
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("requests.sqlite3");
        let store = Store::open(&db).unwrap();
        let task = serde_json::from_value(json!({
            "message": { "text": "Progress" }, "questions": [], "source": "Codex",
            "lang": "en", "isMarkdown": true, "agentKind": "codex", "agentSessionId": "s",
            "project": "/p", "mcpInstanceId": "m", "async": true, "noteId": NOTE_ID,
            "nativeRequestId": "note/one"
        }))
        .unwrap();
        let task = Task::Ask(Box::new(task));
        let owned = store.owned("note/one", &task, None).unwrap();
        let session = |id: &str| Scope::AgentSession {
            agent_kind: "codex".into(),
            session_id: id.into(),
        };
        let mcp = |id: &str, project: &str| Scope::McpInstance {
            mcp_instance_id: id.into(),
            project: project.into(),
        };
        let lookup = |scope: &Scope, history_limit| {
            recover_note_with(
                NoteInput {
                    history_limit,
                    ..note_input(dir.path(), &db, scope)
                },
                NOTE_ID,
                |_, _| {
                    assert_ne!(history_limit, 0);
                    None
                },
            )
        };
        let check_scopes = || {
            for scope in [
                session("other"),
                Scope::Project("/other".into()),
                mcp("m", "/p"),
                mcp("other", "/p"),
                mcp("m", "/other"),
            ] {
                assert!(matches!(lookup(&scope, 10), Err(Error::NoteNotFound(_))));
            }
        };
        check_scopes();
        for scope in [session("s"), Scope::Project("/p".into())] {
            let pending = lookup(&scope, 0).unwrap();
            assert!(pending.contains("status: pending"));
            assert!(pending.ends_with("  Progress\n"));
        }
        // An unbound MCP note is visible to its MCP instance scope.
        let unbound_id = "note-11223344";
        let unbound_task = Task::Ask(Box::new(
            serde_json::from_value(json!({
                "message": { "text": "Unbound note" }, "questions": [], "source": "MCP",
                "lang": "en", "isMarkdown": true, "project": "/p", "mcpInstanceId": "m",
                "async": true, "noteId": unbound_id, "nativeRequestId": "note/two"
            }))
            .unwrap(),
        ));
        store.owned("note/two", &unbound_task, None).unwrap();
        let unbound = recover_note_with(
            NoteInput {
                history_limit: 0,
                ..note_input(dir.path(), &db, &mcp("m", "/p"))
            },
            unbound_id,
            |_, _| panic!(),
        )
        .unwrap();
        assert!(unbound.contains("Unbound note"));

        // A cancelled delivery must not reappear as pending while owned metadata awaits cleanup.
        let cancelled_id = "note-55667788";
        let cancelled_task = Task::Ask(Box::new(
            serde_json::from_value(json!({
                "message": { "text": "Cancelled note" }, "questions": [], "source": "Codex",
                "lang": "en", "isMarkdown": true, "agentKind": "codex", "agentSessionId": "s",
                "project": "/p", "async": true, "noteId": cancelled_id, "nativeRequestId": "note/three"
            }))
            .unwrap(),
        ));
        let cancelled_owned = store.owned("note/three", &cancelled_task, None).unwrap();
        let cancelled_req = Request {
            id: cancelled_owned.call.id.clone(),
            task: cancelled_task,
            show: None,
            created_at_ms: 1500,
        };
        store
            .accept(&cancelled_req, &cancelled_owned.call, "hash-c")
            .unwrap();
        store
            .decide(&cancelled_req.id, &json!({"answer":{"action":"cancel"}}))
            .unwrap();
        assert!(matches!(
            recover_note_with(
                NoteInput {
                    history_limit: 10,
                    ..note_input(dir.path(), &db, &session("s"))
                },
                cancelled_id,
                |_, _| None
            ),
            Err(Error::NoteNotFound(_))
        ));

        let request = Request {
            id: owned.call.id.clone(),
            task,
            show: None,
            created_at_ms: 1000,
        };
        store.accept(&request, &owned.call, "hash").unwrap();
        assert!(lookup(&session("s"), 10)
            .unwrap()
            .contains("status: pending"));
        store
            .decide(
                &request.id,
                &json!({"note_reply":reply(NoteDelivery::Interject)}),
            )
            .unwrap();
        check_scopes();
        for limit in [0, 10] {
            let decided = lookup(&session("s"), limit).unwrap();
            assert!(decided.contains("status: replied (interject)"));
            assert!(decided.contains("Next step"));
        }
    }

    #[test]
    fn parse_count_defaults_and_bounds() {
        assert_eq!(parse_count(None).unwrap(), 1);
        assert_eq!(parse_count(Some("3")).unwrap(), 3);
        assert!(matches!(parse_count(Some("0")), Err(Error::InvalidCount)));
        assert!(matches!(parse_count(Some("11")), Err(Error::InvalidCount)));
        assert!(matches!(parse_count(Some("x")), Err(Error::InvalidCount)));
    }

    #[test]
    fn single_exchange_no_prompt_is_minimal() {
        let dir = tempfile::tempdir().unwrap();
        let entry = sample("Context", 1_000_000);
        let out = render(
            &[entry],
            1,
            None,
            None,
            Surface::Cli,
            "scope",
            dir.path(),
            1_000_000 + 120_000,
        );
        assert!(!out.contains("show_last:"));
        assert!(!out.contains("Exchange #"));
        assert!(out.contains("answered at: 2 minutes ago"));
        assert!(out.contains("assistant (you) says:\n  Context"));
        assert!(out.contains("qa #1\n  assistant (you) asked:\n    Full question"));
        assert!(out.contains("user answered:"));
        assert!(out.contains("selected_options: Yes"));
        assert!(out.contains("user_input:\n      details"));
        assert!(!out.contains("priority note"));
        assert!(!out.contains("No"));
        assert!(!out.contains("recommended"));
    }

    #[test]
    fn count_one_with_older_prompt_uses_shell_priority_note_and_omitted() {
        let dir = tempfile::tempdir().unwrap();
        let entry = sample("Context", 2_000_000);
        let prompt = LastUserPrompt {
            text: "帮我改成多条".into(),
            at_ms: 1_000_000,
        };
        // 12 total in session; 11 after prompt; showing 1 → omit 10; absolute # of newest is 12.
        let out = render(
            &[entry],
            12,
            Some(&prompt),
            Some(11),
            Surface::Cli,
            "scope",
            dir.path(),
            2_000_000 + 60_000,
        );
        assert!(out.starts_with("show_last: 1 exchange\n"));
        assert!(!out.contains("oldest first"));
        assert!(!out.contains(" of 12"));
        assert!(out.contains("━━━━━━━━ User Prompt ━━━━━━━━"));
        assert!(out.contains("user says:\n  帮我改成多条"));
        assert!(out.contains("\n\npriority note:\n"));
        assert!(out.contains(
            "… 10 AskHuman exchanges omitted after this prompt; use --show-last [N] for more …"
        ));
        assert!(out.contains("━━━━━━━━ Exchange #12 ━━━━━━━━"));
        let p = out.find("User Prompt").unwrap();
        let note = out.find("priority note:").unwrap();
        let omit = out.find("omitted after this prompt").unwrap();
        let e = out.find("Exchange #12").unwrap();
        assert!(p < note && note < omit && omit < e);
    }

    #[test]
    fn mcp_omitted_line_uses_count_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let entry = sample("x", 2_000_000);
        let prompt = LastUserPrompt {
            text: "hi".into(),
            at_ms: 1_000_000,
        };
        let out = render(
            &[entry],
            5,
            Some(&prompt),
            Some(4),
            Surface::Mcp,
            "scope",
            dir.path(),
            2_000_000,
        );
        assert!(out.starts_with("show_last: 1 exchange\n"));
        assert!(out.contains(
            "… 3 AskHuman exchanges omitted after this prompt; use count=[N] for more …"
        ));
        assert!(out.contains("Exchange #5"));
    }

    #[test]
    fn multi_exchange_uses_stable_absolute_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let older = sample("old", 1_000_000);
        let newer = sample("new", 3_000_000);
        // newest-first input; total=10 so absolute ids are #9 and #10
        let out = render(
            &[newer, older],
            10,
            None,
            None,
            Surface::Cli,
            "scope",
            dir.path(),
            3_000_000,
        );
        assert!(out.starts_with("show_last: 2 exchanges\n"));
        assert!(!out.contains("oldest first"));
        let e9 = out.find("Exchange #9").unwrap();
        let e10 = out.find("Exchange #10").unwrap();
        assert!(e9 < e10);
        assert!(out[e9..e10].contains("assistant (you) says:\n  old"));
        assert!(out[e10..].contains("assistant (you) says:\n  new"));
    }

    #[test]
    fn empty_answer_and_multi_question() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = sample("", 1_000_000);
        entry.message.files = vec![FileAttachment {
            path: "/tmp/context.pdf".into(),
            name: "context.pdf".into(),
            size: 42,
            is_image: false,
        }];
        entry.questions.push(Question::new(
            "Second?".into(),
            vec![OptionItem::new("A", false)],
        ));
        entry.answers.push(HistoryAnswer {
            selected_options: Vec::new(),
            user_input: Some("  ".into()),
            images: Vec::new(),
            files: Vec::new(),
        });
        let out = render(
            &[entry],
            1,
            None,
            None,
            Surface::Cli,
            "scope",
            dir.path(),
            1_000_000,
        );
        assert!(out.contains("assistant (you) says:\n  files:\n    - /tmp/context.pdf"));
        assert!(out.contains("qa #2\n  assistant (you) asked:\n    Second?"));
        assert!(out.contains("user did not answer"));
    }

    #[test]
    fn notes_on_the_message_close_the_exchange_in_their_own_section() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = sample("Context", 1_000_000);
        entry.annotations = vec![
            crate::annotations::UserAnnotation {
                quote: "needs three forms".into(),
                note: "Which three?\nList the files.".into(),
            },
            crate::annotations::UserAnnotation {
                quote: "字".repeat(400),
                note: "too long to repeat".into(),
            },
        ];
        let out = render(
            &[entry],
            1,
            None,
            None,
            Surface::Cli,
            "scope",
            dir.path(),
            1_000_000,
        );
        let long_quote = format!("  > {}…{}", "字".repeat(149), "字".repeat(150));
        let expected = format!(
            "user_annotations:\n  > needs three forms\n  Which three?\n  List the files.\n\n{long_quote}\n  too long to repeat\n"
        );
        assert!(out.ends_with(&expected), "{out}");
        // After the answer, never inside it.
        assert!(out.find("user_input:\n      details") < out.find("user_annotations:"));
        // An exchange without notes has no such section.
        let plain = render(
            &[sample("Context", 1_000_000)],
            1,
            None,
            None,
            Surface::Cli,
            "scope",
            dir.path(),
            1_000_000,
        );
        assert!(!plain.contains("user_annotations"));
    }

    fn recover_session(
        storage_dir: &Path,
        entries: Vec<HistoryEntry>,
        prompt: Option<LastUserPrompt>,
        full: bool,
    ) -> String {
        recover_with(
            RecoverInput {
                scope: &Scope::AgentSession {
                    agent_kind: "codex".into(),
                    session_id: "s".into(),
                },
                count: 1,
                surface: Surface::Mcp,
                transcript: Some(&TranscriptHint {
                    agent_kind: "codex".into(),
                    session_id: "s".into(),
                }),
                full,
                history_limit: 200,
                storage_dir,
                now_ms: 1,
            },
            |_, _| RecentSends {
                total: entries.len(),
                entries,
            },
            |_| prompt,
        )
        .unwrap()
    }

    #[test]
    fn ascii_and_cjk_messages_at_the_character_limit_stay_inline() {
        let dir = tempfile::tempdir().unwrap();
        for message in ["a".repeat(3_000), "字".repeat(3_000)] {
            let out = recover_session(dir.path(), vec![sample(&message, 1)], None, false);
            assert!(out.contains(&format!("assistant (you) says:\n  {message}\n")));
            assert!(!out.contains("full message:"));
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn ascii_and_cjk_messages_over_the_limit_keep_both_ends_and_spill_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        for (first, last) in [("a", "z"), ("首", "尾"), ("字", "z")] {
            let head = first.repeat(1_500);
            let tail = last.repeat(1_500);
            let message = format!("{head}X{tail}");
            let out = recover_session(dir.path(), vec![sample(&message, 1)], None, false);
            assert!(out.contains(&format!(
                "assistant (you) says:\n  {head}\n  \n  {MESSAGE_PREVIEW_OMISSION}\n  \n  {tail}\n  full message: "
            )));
            let path = out
                .lines()
                .find_map(|line| line.strip_prefix("  full message: "))
                .unwrap();
            assert!(Path::new(path).starts_with(dir.path()));
            assert_eq!(std::fs::read_to_string(path).unwrap(), message);
        }
    }

    #[test]
    fn full_keeps_long_messages_inline_without_spilling() {
        let dir = tempfile::tempdir().unwrap();
        let message = "字".repeat(3_001);
        let out = recover_session(dir.path(), vec![sample(&message, 1)], None, true);
        assert!(out.contains(&format!("assistant (you) says:\n  {message}\n")));
        assert!(!out.contains(MESSAGE_PREVIEW_OMISSION));
        assert!(!out.contains("full message:"));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn empty_history_shows_the_prompt_with_the_same_preview_and_full_modes() {
        let message = "问".repeat(3_001);
        for full in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let prompt = LastUserPrompt {
                text: message.clone(),
                at_ms: 1,
            };
            let out = recover_session(dir.path(), vec![], Some(prompt), full);
            assert!(out.starts_with(
                "show_last: 0 exchanges\nNo completed AskHuman exchange yet for this session.\n\n━━━━━━━━ User Prompt ━━━━━━━━\n"
            ));
            assert!(out.contains("user says:\n  问"));
            assert!(!out.contains("priority note"));
            assert!(!out.contains("omitted after this prompt"));
            assert_eq!(out.contains(&message), full);
            assert_eq!(out.contains(MESSAGE_PREVIEW_OMISSION), !full);
            assert_eq!(out.contains("full message:"), !full);
            assert_eq!(dir.path().read_dir().unwrap().count(), usize::from(!full));
        }
    }

    #[test]
    fn empty_history_without_a_prompt_returns_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            recover_session(dir.path(), vec![], None, false),
            "No completed AskHuman exchange was found for this session.\n"
        );
    }

    #[test]
    fn disabled_history_and_invalid_count_fail_before_lookup() {
        let scope = Scope::Project("/p".into());
        let dir = tempfile::tempdir().unwrap();
        let recover = |history_limit, count| {
            recover_with(
                RecoverInput {
                    scope: &scope,
                    count,
                    surface: Surface::Cli,
                    transcript: None,
                    full: false,
                    history_limit,
                    storage_dir: dir.path(),
                    now_ms: 1,
                },
                |_, _| unreachable!(),
                |_| unreachable!(),
            )
        };
        assert!(matches!(recover(0, 1), Err(Error::HistoryDisabled)));
        assert!(matches!(recover(200, 0), Err(Error::InvalidCount)));
    }

    #[test]
    fn scope_storage_keys_are_partitioned_and_stable() {
        let session = Scope::AgentSession {
            agent_kind: "codex".into(),
            session_id: "same".into(),
        };
        let mcp = Scope::McpInstance {
            mcp_instance_id: "same".into(),
            project: "/p".into(),
        };
        let project = Scope::Project("/p".into());
        assert_eq!(session.storage_key(), "session:codex:same");
        assert_eq!(mcp.storage_key(), "mcp:same:/p");
        assert_eq!(project.storage_key(), "project:/p");
    }

    #[test]
    fn message_preview_gives_unused_head_characters_to_the_tail() {
        let preview = message_preview("你\n中间省略abcdefgh", 8).unwrap();
        assert_eq!(
            preview,
            format!("你\n\n{MESSAGE_PREVIEW_OMISSION}\n\nbcdefgh")
        );
    }

    #[test]
    fn message_preview_prefers_line_boundaries_within_budget() {
        let head = "你".repeat(50);
        let tail = "尾".repeat(50);
        let text = format!("{head}\n{}\n{tail}", "中".repeat(3_000));
        let preview = message_preview(&text, MESSAGE_STDOUT_PREVIEW_CHARS).unwrap();
        assert_eq!(
            preview,
            format!("{head}\n\n{MESSAGE_PREVIEW_OMISSION}\n\n{tail}")
        );
    }

    #[test]
    fn message_preview_avoids_fragments_just_over_the_limit() {
        let head = "opening summary";
        let middle = "middle details ".repeat(190);
        let tail = "final conclusion ".repeat(8);
        let text = format!("{head}\n\n{middle}\n\n{tail}");
        let preview = message_preview(&text, MESSAGE_STDOUT_PREVIEW_CHARS).unwrap();
        assert!(preview.starts_with(head));
        assert!(preview.ends_with(tail.trim_end()));
        assert!(!preview.contains("middle details"));
    }

    #[test]
    fn message_preview_falls_back_to_sentence_boundaries() {
        assert_eq!(
            prefer_head_boundary("first。second。cut"),
            "first。second。"
        );
        assert_eq!(
            prefer_tail_boundary("fragment；final conclusion"),
            "final conclusion"
        );
    }

    #[test]
    fn newer_prompt_skips_priority_note() {
        let dir = tempfile::tempdir().unwrap();
        let entry = sample("Context", 1_000_000);
        let prompt = LastUserPrompt {
            text: "new task".into(),
            at_ms: 2_000_000,
        };
        let out = render(
            &[entry],
            1,
            Some(&prompt),
            Some(0),
            Surface::Cli,
            "scope",
            dir.path(),
            2_000_000,
        );
        assert!(!out.contains("priority note"));
        assert!(!out.contains("omitted after this prompt"));
        let e = out.find("Exchange #1").unwrap();
        let p = out.find("User Prompt").unwrap();
        assert!(e < p);
    }

    #[test]
    fn single_with_more_history_no_prompt_uses_singular_header_and_absolute_n() {
        let dir = tempfile::tempdir().unwrap();
        let entry = sample("only latest", 9_000_000);
        let out = render(
            &[entry],
            74,
            None,
            None,
            Surface::Cli,
            "scope",
            dir.path(),
            9_000_000,
        );
        assert!(out.starts_with("show_last: 1 exchange\n"));
        assert!(out.contains("━━━━━━━━ Exchange #74 ━━━━━━━━"));
        assert!(!out.contains("of 74"));
        assert!(!out.contains("oldest first"));
    }
}
