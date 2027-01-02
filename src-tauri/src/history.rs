//! Reply history store: append-only JSONL at `~/.askhuman/history.jsonl` (one entry per line).
//!
//! Recording is a best-effort side channel invoked from the per-request coordinator after a
//! terminal result is produced; it must never affect the main flow (stdout / exit code). Image and
//! reply-file values are stored as paths only (never base64); display is best-effort (a missing
//! file just renders a placeholder). Mutating ops hold a cross-process file lock. Rewrites use an
//! atomic temp-file rename, while full deletion removes the store. Reads tolerate malformed lines.

use crate::agents::title_history::RequestIndex;
use crate::models::{ChannelAction, FileAttachment, MessagePrompt, Question};
use crate::paths;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

/// One question's recorded answer (paths only, no base64).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryAnswer {
    #[serde(default)]
    pub selected_options: Vec<String>,
    #[serde(default)]
    pub user_input: Option<String>,
    /// Saved image file paths (already written to disk by `render_result`).
    #[serde(default)]
    pub images: Vec<String>,
    /// Reply file absolute paths (passed through, not copied).
    #[serde(default)]
    pub files: Vec<String>,
}

/// Names "the same question asked again" for the draft kept from an abandoned ask (spec
/// `popup-draft-on-cancel` D3/D6): the asking session plus the coalescing fingerprint. It is only
/// an identifier and never carries what the user typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftKey {
    /// `ask_dedup::session_key` of the asker. A draft is only ever loaded into the same session; an
    /// ask with no session key can keep a draft for the history window but never gets one back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_key: Option<String>,
    /// `ask_dedup::coalesce_fingerprint`, so a whats-next / Stop card whose todo queue changed in
    /// between still counts as the same question.
    pub fingerprint: String,
}

/// What the user had typed in an ask when its caller went away (spec `popup-draft-on-cancel`).
/// Lives on the cancel entry of that ask, never in `answers`, which keeps meaning "what was sent".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDraft {
    /// Whose question this was. Without it the draft stays readable in the history window but is
    /// never loaded into a new card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<DraftKey>,
    /// One per question, same shape as a sent answer (images and files are paths).
    #[serde(default)]
    pub answers: Vec<HistoryAnswer>,
    /// Notes on passages of the message or the questions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<crate::annotations::UserAnnotation>,
    /// Notes and visual marks on attachments, linked files, or reply images.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
    /// The request whose card loaded this draft. A draft is loaded at most once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
}

impl HistoryDraft {
    /// Whether the user typed anything worth keeping: a chosen option, text, an image, a reply
    /// file or a note. An empty draft is never stored.
    pub fn has_content(&self) -> bool {
        !self.annotations.is_empty()
            || !self.attachment_annotations.is_empty()
            || self.answers.iter().any(|answer| {
                !answer.selected_options.is_empty()
                    || answer
                        .user_input
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
                    || !answer.images.is_empty()
                    || !answer.files.is_empty()
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WinnerDevice {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

/// How a request that another Mac asked ended, as that Mac told this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteOutcome {
    /// This Mac answered it (or cancelled it): the entry holds what was sent.
    Answered,
    /// Another device answered it first; what it sent never reached this Mac.
    AnsweredElsewhere,
    /// The origin withdrew it: the Agent went away, or the question was cancelled there.
    Cancelled,
    /// It ran out of time at the origin.
    Expired,
    /// It ended while this Mac could not hear the origin; the reason is unknown.
    Ended,
}

/// Where an entry came from when the request was asked on another Mac (Mac Multiplex) and this Mac only
/// received it. Such an entry keeps the request as this Mac showed it and how it ended, like the history of
/// the iOS app; its `project` is the origin's key namespaced by the origin (`mac:{host_id}:{key}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRecord {
    /// The origin Mac's pairing id.
    pub host_id: String,
    /// The origin's name as this Mac showed it when the request ended.
    pub host_name: String,
    /// The origin's device icon as this Mac showed it when the request ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_icon: Option<String>,
    pub outcome: RemoteOutcome,
    /// The device that answered instead of this Mac (`AnsweredElsewhere`), as the origin named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline_assets: Vec<crate::ios::wire::InlineAssetRef>,
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub attachment_thumbs: std::collections::HashMap<String, String>,
}

/// One recorded reply (one per request: the winning terminal result).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner_device: Option<WinnerDevice>,
    /// The answering phone's display name and platform at the time of the reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub id: String,
    pub timestamp_ms: i64,
    /// Unix milliseconds the Agent originally asked the request; absent on legacy entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_at_ms: Option<i64>,
    #[serde(default)]
    pub project: String,
    /// Caller source name (`ASKHUMAN_ENV_SOURCE_NAME`).
    #[serde(default)]
    pub source: String,
    /// Caller agent family (claude/codex/cursor/grok). None when undetected or for
    /// entries recorded before this field existed. For MCP-originated asks the env
    /// carries nothing; the daemon's async process-tree walk backfills the value
    /// before the entry is recorded (best-effort).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// Native Agent conversation/session id. None for legacy, non-Agent, or calls where the MCP
    /// client could not provide a trustworthy per-call binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    /// Effective session title captured when this entry was recorded. Preserves task context for
    /// multi-task sessions whose title changes later; None for legacy entries or untitled sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// Random id owned by one long-lived AskHuman MCP server process. This is only a best-effort
    /// fallback partition when no true Agent session id is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_instance_id: Option<String>,
    /// Channel id that submitted / cancelled (popup / dingding / feishu / telegram).
    #[serde(default)]
    pub channel: String,
    pub action: ChannelAction,
    #[serde(default)]
    pub is_markdown: bool,
    #[serde(default)]
    pub message: MessagePrompt,
    #[serde(default)]
    pub questions: Vec<Question>,
    /// Per-question answers (empty for a cancel).
    #[serde(default)]
    pub answers: Vec<HistoryAnswer>,
    /// Notes the user wrote on passages of the message, as cleaned by the daemon (quotes whole,
    /// not shortened). Omitted when there are none, so older entries and older builds are unaffected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<crate::annotations::UserAnnotation>,
    /// Notes and visual marks on attachments, linked files, or reply images, materialized with
    /// baked paths and dimensions for `--show-last` and read-only history replay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
    /// What the user had typed when the caller went away (cancel entries only; spec
    /// `popup-draft-on-cancel`). Omitted otherwise, so older entries and older builds are unaffected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<HistoryDraft>,
    /// A non-blocking note that the user has handled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub r#async: bool,
    /// Canonical short note ID (`note-<8hex>`) assigned to this note for Agent lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    /// The note was an Agent's away report.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away_report: bool,
    /// Acknowledgements carry no reply. Replies retain their original delivery route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_reply: Option<NoteReply>,
    /// Set when another Mac asked this request and this one only received it. Omitted otherwise, so
    /// older entries and older builds are unaffected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteRecord>,
}

/// The route used when the user responded, before any later queue consumption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteDelivery {
    Interject,
    Wake,
}

/// A delivered note reply with displayable attachment metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteReply {
    pub delivery: NoteDelivery,
    pub text: String,
    pub attachments: Vec<FileAttachment>,
    pub annotations: Vec<crate::annotations::UserAnnotation>,
}

/// Aggregated project info for the history window's project picker.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub key: String,
    pub name: String,
    pub count: usize,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryListAttachmentSummary {
    pub question: usize,
    pub reply: usize,
    pub question_exts: Vec<String>,
    pub reply_exts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryListRemote {
    pub host_id: String,
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_icon: Option<String>,
    pub outcome: RemoteOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// Desktop list metadata. The full record stays in the snapshot until selected.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryListEntry {
    pub id: String,
    pub timestamp_ms: i64,
    pub project: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_instance_id: Option<String>,
    pub channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub action: ChannelAction,
    pub summary: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub r#async: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away_report: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_delivery: Option<NoteDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_claimed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<HistoryListRemote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<HistoryListAttachmentSummary>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryListResponse {
    pub revision: String,
    pub projects: Vec<ProjectInfo>,
    pub entries: Vec<HistoryListEntry>,
    pub hits_by_word: Vec<Vec<usize>>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchResponse {
    pub revision: String,
    pub stale: bool,
    pub hits_by_word: Vec<Vec<usize>>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntryResponse {
    pub revision: String,
    pub stale: bool,
    pub entry: Option<HistoryEntry>,
}

/// Current unix time in milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve the effective session title at history-recording time (best-effort).
pub fn snapshot_session_title(
    agent_kind: Option<&str>,
    agent_session_id: Option<&str>,
    codex_config: &crate::codex_desktop::Config,
) -> Option<String> {
    let kind = agent_kind.and_then(crate::agents::AgentKind::parse)?;
    let session_id = agent_session_id.map(str::trim).filter(|s| !s.is_empty())?;
    crate::agents::title::resolve_title_with_codex_config(kind, session_id, codex_config)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty())
}

// ===== Public API (locks + default file path) =====

/// Append one entry (only when `limit > 0`) and compact to the most recent `limit` once the count
/// exceeds `limit + compact_slack(limit)` (exact trimming when `limit < 100`). When `limit == 0`
/// no new entry is recorded, and any non-empty existing file is cleared. Best-effort: errors do
/// not affect the reply.
pub fn record(entry: HistoryEntry, limit: u32) {
    if let Err(error) =
        lock_strict().and_then(|_guard| record_at(&paths::history_file(), entry, limit))
    {
        eprintln!("Could not record history: {error}");
    }
}

/// Load entries (optionally filtered to one project), most recent first.
pub fn load(project: Option<&str>, all: bool) -> Vec<HistoryEntry> {
    load_at(&paths::history_file(), project, all)
}

pub fn list_projection(words: &[String]) -> HistoryListResponse {
    list_projection_at(&paths::history_file(), words)
}

pub fn search_projection(revision: &str, words: &[String]) -> HistorySearchResponse {
    search_projection_at(&paths::history_file(), revision, words)
}

pub fn entry_for_revision(revision: &str, id: &str) -> HistoryEntryResponse {
    entry_for_revision_at(&paths::history_file(), revision, id)
}

/// Borrow the cached read-only history snapshot for the default history store.
pub(crate) fn snapshot() -> Arc<HistorySnapshot> {
    snapshot_for_window(&paths::history_file())
}

/// Compact projection of one own historical Agent session (no message bodies, questions, or attachments).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnSessionSummary {
    pub agent_kind: crate::agents::AgentKind,
    pub session_id: String,
    pub session_title: Option<String>,
    pub timestamp_ms: i64,
}

impl OwnSessionSummary {
    pub(crate) fn from_entry(entry: &HistoryEntry) -> Option<Self> {
        if !is_own(entry) {
            return None;
        }
        let agent_kind = entry
            .agent_kind
            .as_deref()
            .and_then(crate::agents::AgentKind::parse)?;
        let session_id = entry
            .agent_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_string();
        let session_title = entry
            .session_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Some(Self {
            agent_kind,
            session_id,
            session_title,
            timestamp_ms: entry.timestamp_ms,
        })
    }
}

/// Deduplicated summaries of this Mac's own historical Agent sessions from the cached snapshot,
/// avoiding cloning full [`HistoryEntry`] message bodies or attachments.
pub fn own_session_summaries() -> Vec<OwnSessionSummary> {
    own_session_summaries_at(&paths::history_file())
}

pub(crate) fn own_session_summaries_at(path: &Path) -> Vec<OwnSessionSummary> {
    snapshot_for_window(path).own_sessions.clone()
}

/// Whether any recorded reply came from a real Agent (`agent_kind` set). A question typed by hand
/// in a terminal carries no Agent family, so it does not count. Used as evidence by the setup
/// wizard's "Agent domain already decided" check.
pub fn has_agent_origin() -> bool {
    has_agent_origin_at(&paths::history_file())
}

/// Recent completed Send entries for a scope: newest-first slice of length ≤ `n`, plus total.
#[derive(Debug, Clone)]
pub struct RecentSends {
    /// Newest first; length ≤ requested `n`.
    pub entries: Vec<HistoryEntry>,
    /// Total matching Send entries in the store for this partition.
    pub total: usize,
}

/// Most recent completed exchanges for one exact native Agent session.
pub fn recent_sends_for_session(agent_kind: &str, session_id: &str, n: usize) -> RecentSends {
    recent_sends_for_session_at(&paths::history_file(), agent_kind, session_id, n)
}

/// Most recent completed exchanges in one MCP-process/project fallback partition.
pub fn recent_sends_for_mcp_instance(
    mcp_instance_id: &str,
    project: &str,
    n: usize,
) -> RecentSends {
    recent_sends_for_mcp_instance_at(&paths::history_file(), mcp_instance_id, project, n)
}

/// Most recent completed exchanges for a project (non-Agent CLI fallback).
pub fn recent_sends_for_project(project: &str, n: usize) -> RecentSends {
    recent_sends_for_project_at(&paths::history_file(), project, n)
}

/// A page of one Agent session's completed exchanges, newest first.
#[derive(Debug, Clone)]
pub struct SendsPage {
    /// At most the requested count.
    pub entries: Vec<HistoryEntry>,
    /// There are matching exchanges older than the last of `entries`.
    pub more: bool,
}

/// Completed exchanges of one exact native Agent session that are older than the cursor, newest first
/// (docs/specs/ios-session-history.md §5.2). The cursor is `(before_ms, before_id)`: an exchange is older when
/// its `(timestamp, id)` is below it, and, without an id, when its timestamp is below `before_ms`. Exchanges
/// are ordered by `(timestamp, id)`, so two answers recorded in the same millisecond are neither skipped nor
/// repeated from one page to the next.
pub fn sends_for_session_before(
    agent_kind: &str,
    session_id: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_for_session_before_at(
        &paths::history_file(),
        agent_kind,
        session_id,
        before_ms,
        before_id,
        limit,
    )
}

/// Completed exchanges of one MCP instance + project that are older than the cursor, newest first.
/// Used by desktop inline session history when a local request has an MCP instance id but no native
/// Agent session identity.
pub fn sends_for_mcp_instance_before(
    mcp_instance_id: &str,
    project: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_for_mcp_instance_before_at(
        &paths::history_file(),
        mcp_instance_id,
        project,
        before_ms,
        before_id,
        limit,
    )
}

/// One recorded entry by its id, the id of the request it answered; `None` when the store has no such
/// entry (it keeps the most recent few hundred). Whatever the action: a cancelled ask is an entry too.
pub fn entry_by_id(id: &str) -> Option<HistoryEntry> {
    entry_by_id_at(&paths::history_file(), id)
}

fn entry_by_id_at(path: &Path, id: &str) -> Option<HistoryEntry> {
    snapshot_for_window(path).entry(id).cloned()
}

/// Keep what the user had typed on the cancel entry of an abandoned ask (spec
/// `popup-draft-on-cancel` D4). Only a `Cancel` entry of this id that holds no draft yet takes it:
/// no such entry (history off, trimmed away), a reply that was sent, or a draft already there leave
/// the store untouched. Best-effort like recording; returns whether the draft was stored.
pub fn attach_draft(id: &str, draft: HistoryDraft) -> bool {
    let Ok(_guard) = lock_strict() else {
        return false;
    };
    attach_draft_at(&paths::history_file(), id, draft)
}

/// Whether `attach_draft` would take a draft for this id right now: a cancel entry of it that holds
/// none yet. A read-only look, so the popup host can skip writing images that nothing would keep;
/// `attach_draft` still decides under the lock.
pub fn accepts_draft(id: &str) -> bool {
    accepts_draft_at(&paths::history_file(), id)
}

/// Take the newest unclaimed draft that an abandoned ask of the same session and question left,
/// and mark it loaded by `request_id` (spec `popup-draft-on-cancel` D6). A draft is loaded at most
/// once; asking again with the request id that already took it hands the same draft out again.
pub fn claim_draft(session_key: &str, fingerprint: &str, request_id: &str) -> Option<HistoryDraft> {
    let _guard = lock_strict().ok()?;
    claim_draft_at(&paths::history_file(), session_key, fingerprint, request_id)
}

/// Count completed Send entries in a session with `timestamp_ms` strictly after `after_ms`.
pub fn count_sends_for_session_after(agent_kind: &str, session_id: &str, after_ms: i64) -> usize {
    count_sends_after_at(&paths::history_file(), after_ms, |entry| {
        entry.agent_kind.as_deref() == Some(agent_kind)
            && entry.agent_session_id.as_deref() == Some(session_id)
    })
}

/// Count completed Send entries for an MCP instance partition after `after_ms`.
pub fn count_sends_for_mcp_instance_after(
    mcp_instance_id: &str,
    project: &str,
    after_ms: i64,
) -> usize {
    count_sends_after_at(&paths::history_file(), after_ms, |entry| {
        entry.mcp_instance_id.as_deref() == Some(mcp_instance_id) && entry.project == project
    })
}

/// Count completed Send entries for a project after `after_ms`.
pub fn count_sends_for_project_after(project: &str, after_ms: i64) -> usize {
    count_sends_after_at(&paths::history_file(), after_ms, |entry| {
        entry.project == project
    })
}

/// Distinct projects present in history, most recently active first.
pub fn projects() -> Vec<ProjectInfo> {
    projects_at(&paths::history_file())
}

/// Total number of entries.
pub fn count() -> usize {
    count_at(&paths::history_file())
}

/// Reply attachment bucket within a recorded history entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyAttachmentScope {
    Answer,
    Draft,
}

/// Reply attachment list kind within one history answer or draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyAttachmentKind {
    Image,
    File,
}

/// Message attachments recorded for one entry. `None` means the entry does not exist; an entry
/// without attachments yields an empty list. The history window's preview commands use this to
/// decide which files a window may read, so it sits on the command hot path: the parsed index is
/// reused until the file's fingerprint changes and a repeat call costs one `stat`.
pub fn attachment_files(id: &str) -> Option<Vec<FileAttachment>> {
    attachment_files_at(&paths::history_file(), id)
}

/// Reply or draft attachments recorded for one question of an entry. `None` means the entry does
/// not exist; a missing draft or out-of-range question yields an empty list.
pub fn reply_attachment_files(
    id: &str,
    scope: ReplyAttachmentScope,
    kind: ReplyAttachmentKind,
    question_index: usize,
) -> Option<Vec<FileAttachment>> {
    reply_attachment_files_at(&paths::history_file(), id, scope, kind, question_index)
}

/// Trim to the most recent `limit` entries (`limit == 0` clears all). Returns the remaining entry
/// count.
pub fn trim(limit: u32) -> usize {
    lock_strict()
        .and_then(|_guard| trim_at(&paths::history_file(), limit))
        .unwrap_or_else(|error| {
            eprintln!("Could not trim history: {error}");
            0
        })
}

/// Delete the exact entry ids selected by the history UI. Unlike best-effort recording, this is a
/// user-initiated destructive operation and therefore reports lock/read/write failures.
pub fn delete_ids(ids: &[String]) -> io::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let _guard = lock_strict()?;
    delete_ids_at(&paths::history_file(), ids)
}

/// Clear every valid history entry and return how many were removed. The record of how session
/// titles changed goes with them: it is part of the same history.
pub fn clear_all() -> io::Result<usize> {
    let _guard = lock_strict()?;
    let removed = clear_all_at(&paths::history_file())?;
    crate::agents::title_history::clear_all()?;
    Ok(removed)
}

// ===== Core logic (writers run under the caller's file lock) =====

/// Extra valid entries tolerated past `limit` before compacting via full rewrite.
/// Small limits (< 100) stay exact; larger limits compact in batches to keep appends O(1).
fn compact_slack(limit: usize) -> usize {
    if limit < 100 {
        0
    } else {
        (limit / 10).min(200)
    }
}

/// A request can take any matching unclaimed draft except one on its own entry.
#[derive(Default)]
enum UnclaimedDrafts {
    #[default]
    None,
    OnlyEntryId(String),
    MultipleDistinctIds,
}

impl UnclaimedDrafts {
    fn record(&mut self, entry_id: &str) {
        match self {
            Self::None => *self = Self::OnlyEntryId(entry_id.to_owned()),
            Self::OnlyEntryId(id) if id.as_str() != entry_id => *self = Self::MultipleDistinctIds,
            _ => {}
        }
    }

    fn has_other_than(&self, request_id: &str) -> bool {
        match self {
            Self::None => false,
            Self::OnlyEntryId(id) => id != request_id,
            Self::MultipleDistinctIds => true,
        }
    }
}

#[derive(Default)]
struct DraftBucket<C> {
    unclaimed: UnclaimedDrafts,
    claimed_by: HashMap<String, C>,
}

#[derive(Default)]
struct DraftIndex<C> {
    by_session: HashMap<String, HashMap<String, DraftBucket<C>>>,
}

impl<C: Copy + Default + Ord> DraftIndex<C> {
    fn record(&mut self, entry: &HistoryEntry, position: C) {
        let Some(draft) = &entry.draft else {
            return;
        };
        let Some(DraftKey {
            session_key: Some(session),
            fingerprint,
        }) = &draft.key
        else {
            return;
        };
        let bucket = self
            .by_session
            .entry(session.clone())
            .or_default()
            .entry(fingerprint.clone())
            .or_default();
        if let Some(id) = &draft.claimed_by {
            // Snapshots keep the last append even when timestamps run backwards.
            // Writers store only presence, so all positions there are ().
            bucket
                .claimed_by
                .entry(id.clone())
                .and_modify(|old| *old = (*old).max(position))
                .or_insert(position);
        } else {
            bucket.unclaimed.record(&entry.id);
        }
    }

    fn get(&self, session_key: &str, fingerprint: &str) -> Option<&DraftBucket<C>> {
        self.by_session.get(session_key)?.get(fingerprint)
    }
}

#[derive(Default)]
struct WriterIndex {
    fingerprint: String,
    valid_count: usize,
    ids: HashSet<String>,
    drafts: DraftIndex<()>,
    ends_with_newline: bool,
    is_empty: bool,
}

impl WriterIndex {
    fn from_entries(
        fingerprint: String,
        ends_with_newline: bool,
        is_empty: bool,
        entries: impl Iterator<Item = HistoryEntry>,
    ) -> Self {
        let mut index = Self {
            fingerprint,
            ends_with_newline,
            is_empty,
            ..Self::default()
        };
        for entry in entries {
            index.record(entry);
        }
        index
    }

    fn record(&mut self, entry: HistoryEntry) {
        self.valid_count += 1;
        self.drafts.record(&entry, ());
        self.ids.insert(entry.id);
    }
}

static WRITER_INDEX: LazyLock<Mutex<HashMap<PathBuf, WriterIndex>>> = LazyLock::new(Mutex::default);

fn lock_writer_index() -> MutexGuard<'static, HashMap<PathBuf, WriterIndex>> {
    WRITER_INDEX.lock().unwrap_or_else(|error| {
        let mut guard = error.into_inner();
        guard.clear();
        WRITER_INDEX.clear_poison();
        guard
    })
}

fn load_writer_index(path: &Path) -> io::Result<WriterIndex> {
    let generation = lock_cache(&CACHE).generation(path);
    let current_fp = match path.metadata() {
        Ok(meta) => Some(fingerprint(&meta, generation)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let Some(fp) = current_fp else {
        lock_writer_index().remove(path);
        return Ok(WriterIndex {
            ends_with_newline: true,
            is_empty: true,
            ..WriterIndex::default()
        });
    };
    if let Some(cached) = lock_writer_index().remove(path) {
        if cached.fingerprint == fp {
            return Ok(cached);
        }
    }
    let (revision, text) = read_revision(path, generation)?;
    Ok(WriterIndex::from_entries(
        revision,
        text.ends_with('\n'),
        text.is_empty(),
        parse_lines(&text).flatten(),
    ))
}

fn record_at(path: &Path, entry: HistoryEntry, limit: u32) -> io::Result<()> {
    let limit = limit as usize;
    if limit == 0 {
        // limit == 0 stops recording new entries and clears existing ones; skip touching disk
        // only when the file is already absent or empty.
        match path.metadata() {
            Ok(meta) if meta.is_file() && meta.len() == 0 => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
            Ok(_) => {
                let lines = read_for_update(path)?;
                return write_lines_at(path, &lines, 0).map(|_| ());
            }
        }
    }

    let mut index = load_writer_index(path)?;
    let is_dup = index.ids.contains(&entry.id);
    let prospective_count = index.valid_count + usize::from(!is_dup);
    if prospective_count > limit.saturating_add(compact_slack(limit)) {
        let mut lines = read_for_update(path)?;
        if !is_dup {
            lines.push(Ok(entry));
        }
        return write_lines_at(path, &lines, limit).map(|_| ());
    }
    if is_dup {
        lock_writer_index().insert(path.to_path_buf(), index);
        return Ok(());
    }

    let mut bytes = Vec::new();
    // Separate from an existing incomplete line so it cannot swallow the newly appended JSON.
    if !index.is_empty && !index.ends_with_newline {
        bytes.push(b'\n');
    }
    serde_json::to_writer(&mut bytes, &entry)?;
    bytes.push(b'\n');

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    let prev_len = file.metadata()?.len();
    if let Err(error) = io::Write::write_all(&mut file, &bytes) {
        let _ = file.set_len(prev_len);
        note_write(path);
        return Err(error);
    }
    harden(path);
    let next_gen = note_write(path);
    index.fingerprint = fingerprint(&file.metadata()?, next_gen)?;
    index.record(entry);
    index.ends_with_newline = true;
    index.is_empty = false;
    lock_writer_index().insert(path.to_path_buf(), index);
    Ok(())
}

/// The one rule for who may take a draft: the cancel entry of the abandoned ask, once.
fn takes_draft(entry: &HistoryEntry) -> bool {
    entry.action == ChannelAction::Cancel && entry.draft.is_none()
}

fn accepts_draft_at(path: &Path, id: &str) -> bool {
    snapshot_for_window(path).entry(id).is_some_and(takes_draft)
}

fn attach_draft_at(path: &Path, id: &str, draft: HistoryDraft) -> bool {
    if !draft.has_content() {
        return false;
    }
    // A read that fails must not turn into a rewrite of whatever could be read.
    let Ok(mut lines) = read_for_update(path) else {
        return false;
    };
    let Some(entry) = lines.iter_mut().flatten().find(|entry| entry.id == id) else {
        return false;
    };
    if !takes_draft(entry) {
        return false;
    }
    entry.draft = Some(draft);
    write_lines_at(path, &lines, usize::MAX).is_ok()
}

fn claim_draft_at(
    path: &Path,
    session_key: &str,
    question_fingerprint: &str,
    request_id: &str,
) -> Option<HistoryDraft> {
    let meta = match path.metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            lock_writer_index().remove(path);
            return None;
        }
        Err(_) => return None,
    };
    let (generation, fp, snapshot) = {
        let cache = lock_cache(&CACHE);
        let generation = cache.generation(path);
        let fp = fingerprint(&meta, generation).ok()?;
        let snapshot = cache
            .snapshots
            .get(path)
            .filter(|snapshot| snapshot.revision == fp)
            .cloned();
        (generation, fp, snapshot)
    };
    let mut writer_matched = false;
    if let Some(snapshot) = snapshot {
        let bucket = snapshot.drafts.get(session_key, question_fingerprint)?;
        if let Some(&(_, sorted_idx)) = bucket.claimed_by.get(request_id) {
            return snapshot.entries[sorted_idx].draft.clone();
        }
        if !bucket.unclaimed.has_other_than(request_id) {
            return None;
        }
    } else if let Some(index) = lock_writer_index()
        .get(path)
        .filter(|index| index.fingerprint == fp)
    {
        let bucket = index.drafts.get(session_key, question_fingerprint)?;
        if !bucket.claimed_by.contains_key(request_id)
            && !bucket.unclaimed.has_other_than(request_id)
        {
            return None;
        }
        writer_matched = true;
    }

    // A possible claim always needs the complete, locked file, including malformed lines.
    let (revision, text) = read_revision(path, generation).ok()?;
    let ends_with_newline = text.ends_with('\n');
    let is_empty = text.is_empty();
    let mut lines = parse_for_update(&text);
    drop(text);
    let belongs = |draft: &HistoryDraft| {
        draft.key.as_ref().is_some_and(|key| {
            key.session_key.as_deref() == Some(session_key)
                && key.fingerprint == question_fingerprint
        })
    };
    // Entries are in append order: the newest one comes last.
    let replay = lines
        .iter()
        .flatten()
        .rev()
        .filter_map(|entry| entry.draft.as_ref())
        .find(|draft| belongs(draft) && draft.claimed_by.as_deref() == Some(request_id))
        .cloned();
    if replay.is_none() {
        if let Some(draft) = lines
            .iter_mut()
            .flatten()
            .rev()
            .filter(|entry| entry.id != request_id)
            .filter_map(|entry| entry.draft.as_mut())
            .find(|draft| belongs(draft) && draft.claimed_by.is_none())
        {
            draft.claimed_by = Some(request_id.to_string());
            let claimed = draft.clone();
            write_lines_at(path, &lines, usize::MAX).ok()?;
            return Some(claimed);
        }
    }

    // Reuse the strict read on a miss or replay without retaining draft contents.
    if !(writer_matched && revision == fp) && lock_cache(&CACHE).generation(path) == generation {
        let index = WriterIndex::from_entries(
            revision,
            ends_with_newline,
            is_empty,
            lines.into_iter().flatten(),
        );
        lock_writer_index().insert(path.to_path_buf(), index);
    }
    replay
}

/// Whether the entry records a reply to one of this Mac's own requests. What another Mac asked and this one only
/// received is listed in the History window like the rest, yet no Agent here got a reply to it: the lookups
/// that stand for what this Mac's Agents received or did leave it out.
pub(crate) fn is_own(entry: &HistoryEntry) -> bool {
    entry.remote.is_none()
}

fn has_agent_origin_at(path: &Path) -> bool {
    snapshot_for_window(path).has_own_agent_origin
}

fn count_at(path: &Path) -> usize {
    snapshot_for_window(path).entries.len()
}

fn attachment_files_at(path: &Path, id: &str) -> Option<Vec<FileAttachment>> {
    snapshot_for_window(path).attachments.get(id).cloned()
}

fn reply_attachment_files_at(
    path: &Path,
    id: &str,
    scope: ReplyAttachmentScope,
    kind: ReplyAttachmentKind,
    question_index: usize,
) -> Option<Vec<FileAttachment>> {
    let snapshot = snapshot_for_window(path);
    let entry = snapshot.entry(id)?;
    if entry.remote.is_some() {
        return Some(Vec::new());
    }
    let answers = match scope {
        ReplyAttachmentScope::Answer => entry.answers.as_slice(),
        ReplyAttachmentScope::Draft => entry
            .draft
            .as_ref()
            .map(|draft| draft.answers.as_slice())
            .unwrap_or(&[]),
    };
    let paths = answers
        .get(question_index)
        .map(|answer| match kind {
            ReplyAttachmentKind::Image => answer.images.as_slice(),
            ReplyAttachmentKind::File => answer.files.as_slice(),
        })
        .unwrap_or(&[]);
    Some(
        paths
            .iter()
            .map(|raw_path| {
                let name = raw_path
                    .rsplit(['/', '\\'])
                    .find(|segment| !segment.is_empty())
                    .unwrap_or(raw_path.as_str())
                    .to_string();
                let is_image = matches!(kind, ReplyAttachmentKind::Image)
                    || crate::cli::file_attachment::is_image_ext(raw_path);
                FileAttachment {
                    path: raw_path.clone(),
                    name,
                    size: 0,
                    is_image,
                }
            })
            .collect(),
    )
}

fn load_at(path: &Path, project: Option<&str>, all: bool) -> Vec<HistoryEntry> {
    let snapshot = snapshot_for_window(path);
    if all {
        return snapshot.entries.clone();
    }
    let key = project.unwrap_or("");
    snapshot
        .entries
        .iter()
        .filter(|entry| entry.project == key)
        .cloned()
        .collect()
}

fn list_projection_at(path: &Path, words: &[String]) -> HistoryListResponse {
    let snap = snapshot_for_window(path);
    HistoryListResponse {
        revision: snap.revision.clone(),
        projects: snap.projects.clone(),
        entries: snap.desktop_projection().to_vec(),
        hits_by_word: snap.search_words(words),
    }
}

fn search_projection_at(path: &Path, revision: &str, words: &[String]) -> HistorySearchResponse {
    let snap = snapshot_for_window(path);
    let stale = snap.revision != revision;
    HistorySearchResponse {
        revision: snap.revision.clone(),
        stale,
        hits_by_word: if stale {
            Vec::new()
        } else {
            snap.search_words(words)
        },
    }
}

fn entry_for_revision_at(path: &Path, revision: &str, id: &str) -> HistoryEntryResponse {
    let snap = snapshot_for_window(path);
    let stale = snap.revision != revision;
    HistoryEntryResponse {
        revision: snap.revision.clone(),
        stale,
        entry: if stale { None } else { snap.entry(id).cloned() },
    }
}

fn desktop_note_reply(entry: &HistoryEntry) -> Option<&NoteReply> {
    entry.note_reply.as_ref().filter(|_| entry.r#async)
}

fn desktop_draft(entry: &HistoryEntry) -> Option<&HistoryDraft> {
    entry
        .draft
        .as_ref()
        .filter(|_| entry.action == ChannelAction::Cancel)
}

fn desktop_summary(entry: &HistoryEntry) -> String {
    use crate::preview_line::{preview_line, MAX_CHARS};

    for text in
        std::iter::once(&entry.message.text).chain(entry.questions.iter().map(|q| &q.message))
    {
        let preview = preview_line(text, MAX_CHARS);
        if !preview.is_empty() {
            return preview;
        }
    }
    if entry.r#async {
        return entry
            .message
            .files
            .first()
            .map(|f| f.name.clone())
            .unwrap_or_default();
    }
    String::new()
}

fn desktop_attachments(entry: &HistoryEntry) -> Option<HistoryListAttachmentSummary> {
    fn name(file: &FileAttachment) -> &str {
        if file.name.is_empty() {
            &file.path
        } else {
            &file.name
        }
    }

    fn summarize<'a>(paths: impl Iterator<Item = &'a str>) -> (usize, Vec<String>) {
        let mut count = 0;
        let mut exts = Vec::new();
        for path in paths {
            count += 1;
            let name = path.rsplit(['/', '\\']).next().unwrap();
            let ext = match name.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => ext.trim().to_lowercase(),
                _ => String::new(),
            };
            if !exts.contains(&ext) {
                exts.push(ext);
            }
        }
        (count, exts)
    }

    let (question, question_exts) = summarize(entry.message.files.iter().map(name));
    let answers = entry
        .answers
        .iter()
        .flat_map(|answer| answer.images.iter().chain(&answer.files));
    // Attachment filters count every recorded note attachment, even on a non-async entry.
    let notes = entry.note_reply.iter().flat_map(|reply| &reply.attachments);
    let (reply, reply_exts) = summarize(answers.map(String::as_str).chain(notes.map(name)));
    (question + reply > 0).then_some(HistoryListAttachmentSummary {
        question,
        reply,
        question_exts,
        reply_exts,
    })
}

impl HistoryListEntry {
    fn from_entry(entry: &HistoryEntry) -> Self {
        Self {
            id: entry.id.clone(),
            timestamp_ms: entry.timestamp_ms,
            project: entry.project.clone(),
            source: entry.source.clone(),
            agent_kind: entry.agent_kind.clone(),
            agent_session_id: entry.agent_session_id.clone(),
            session_title: entry.session_title.clone(),
            mcp_instance_id: entry.mcp_instance_id.clone(),
            channel: entry.channel.clone(),
            device_name: entry.device_name.clone(),
            platform: entry.platform.clone(),
            action: entry.action,
            summary: desktop_summary(entry),
            r#async: entry.r#async,
            away_report: entry.away_report,
            note_delivery: desktop_note_reply(entry).map(|reply| reply.delivery),
            draft_claimed: desktop_draft(entry).map(|draft| draft.claimed_by.is_some()),
            remote: entry.remote.as_ref().map(|remote| HistoryListRemote {
                host_id: remote.host_id.clone(),
                host_name: remote.host_name.clone(),
                host_icon: remote.host_icon.clone(),
                outcome: remote.outcome,
                by: remote.by.clone(),
            }),
            attachments: desktop_attachments(entry),
        }
    }
}

/// Only the text omitted from the list. The window searches its own metadata and labels.
fn desktop_search_body(entry: &HistoryEntry) -> String {
    fn take_answers<'a>(parts: &mut Vec<&'a str>, answers: &'a [HistoryAnswer]) {
        for answer in answers {
            parts.extend(answer.selected_options.iter().map(String::as_str));
            if let Some(text) = answer.user_input.as_deref().filter(|text| !text.is_empty()) {
                parts.push(text);
            }
            for path in answer.images.iter().chain(&answer.files) {
                parts.push(
                    path.rsplit(['/', '\\'])
                        .next()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(path),
                );
            }
        }
    }

    let mut parts = vec![entry.message.text.as_str()];
    parts.extend(entry.message.files.iter().map(|file| file.name.as_str()));
    parts.extend(entry.questions.iter().map(|q| q.message.as_str()));
    take_answers(&mut parts, &entry.answers);
    if let Some(reply) = desktop_note_reply(entry) {
        parts.push(&reply.text);
        parts.extend(reply.attachments.iter().map(|file| file.name.as_str()));
        parts.extend(reply.annotations.iter().map(|note| note.note.as_str()));
    }
    if let Some(draft) = desktop_draft(entry) {
        take_answers(&mut parts, &draft.answers);
        parts.extend(draft.annotations.iter().map(|note| note.note.as_str()));
    }
    parts.join("\n").to_lowercase()
}

fn find_note_at(
    path: &Path,
    note_id: &str,
    predicate: impl Fn(&HistoryEntry) -> bool,
) -> Option<HistoryEntry> {
    snapshot_for_window(path)
        .entries
        .iter()
        .find(|entry| {
            is_own(entry)
                && entry.r#async
                && entry.note_id.as_deref() == Some(note_id)
                && predicate(entry)
        })
        .cloned()
}

fn recent_sends_at(
    path: &Path,
    n: usize,
    predicate: impl Fn(&HistoryEntry) -> bool,
) -> RecentSends {
    let snapshot = snapshot_for_window(path);
    let mut matching = snapshot.entries.iter().filter(|entry| {
        is_own(entry) && !entry.r#async && entry.action == ChannelAction::Send && predicate(entry)
    });
    let entries: Vec<_> = matching.by_ref().take(n).cloned().collect();
    let total = entries.len() + matching.count();
    RecentSends { entries, total }
}

pub fn find_note_for_session(
    agent_kind: &str,
    session_id: &str,
    note_id: &str,
) -> Option<HistoryEntry> {
    find_note_for_session_at(&paths::history_file(), agent_kind, session_id, note_id)
}

pub(crate) fn find_note_for_session_at(
    path: &Path,
    agent_kind: &str,
    session_id: &str,
    note_id: &str,
) -> Option<HistoryEntry> {
    find_note_at(path, note_id, |entry| {
        entry.agent_kind.as_deref() == Some(agent_kind)
            && entry.agent_session_id.as_deref() == Some(session_id)
    })
}

fn recent_sends_for_session_at(
    path: &Path,
    agent_kind: &str,
    session_id: &str,
    n: usize,
) -> RecentSends {
    recent_sends_at(path, n, |entry| {
        entry.agent_kind.as_deref() == Some(agent_kind)
            && entry.agent_session_id.as_deref() == Some(session_id)
    })
}

pub fn find_note_for_mcp_instance(
    mcp_instance_id: &str,
    project: &str,
    note_id: &str,
) -> Option<HistoryEntry> {
    find_note_for_mcp_instance_at(&paths::history_file(), mcp_instance_id, project, note_id)
}

pub(crate) fn find_note_for_mcp_instance_at(
    path: &Path,
    mcp_instance_id: &str,
    project: &str,
    note_id: &str,
) -> Option<HistoryEntry> {
    find_note_at(path, note_id, |entry| {
        entry.agent_session_id.is_none()
            && entry.mcp_instance_id.as_deref() == Some(mcp_instance_id)
            && entry.project == project
    })
}

fn recent_sends_for_mcp_instance_at(
    path: &Path,
    mcp_instance_id: &str,
    project: &str,
    n: usize,
) -> RecentSends {
    recent_sends_at(path, n, |entry| {
        entry.mcp_instance_id.as_deref() == Some(mcp_instance_id) && entry.project == project
    })
}

fn sends_for_session_before_at(
    path: &Path,
    agent_kind: &str,
    session_id: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_before_at(path, before_ms, before_id, limit, |entry| {
        entry.agent_kind.as_deref() == Some(agent_kind)
            && entry.agent_session_id.as_deref() == Some(session_id)
    })
}

fn sends_for_mcp_instance_before_at(
    path: &Path,
    mcp_instance_id: &str,
    project: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_before_at(path, before_ms, before_id, limit, |entry| {
        entry.mcp_instance_id.as_deref() == Some(mcp_instance_id) && entry.project == project
    })
}

fn sends_before_at(
    path: &Path,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
    predicate: impl Fn(&HistoryEntry) -> bool,
) -> SendsPage {
    let older = |entry: &HistoryEntry| match before_id {
        Some(id) => (entry.timestamp_ms, entry.id.as_str()) < (before_ms, id),
        None => entry.timestamp_ms < before_ms,
    };
    let snapshot = snapshot_for_window(path);
    let mut matching: Vec<_> = snapshot
        .entries
        .iter()
        .filter(|entry| {
            is_own(entry) && entry.action == ChannelAction::Send && predicate(entry) && older(entry)
        })
        .collect();
    matching.sort_by(|a, b| (b.timestamp_ms, b.id.as_str()).cmp(&(a.timestamp_ms, a.id.as_str())));
    let more = matching.len() > limit;
    SendsPage {
        entries: matching.into_iter().take(limit).cloned().collect(),
        more,
    }
}

pub fn find_note_for_project(project: &str, note_id: &str) -> Option<HistoryEntry> {
    find_note_for_project_at(&paths::history_file(), project, note_id)
}

pub(crate) fn find_note_for_project_at(
    path: &Path,
    project: &str,
    note_id: &str,
) -> Option<HistoryEntry> {
    find_note_at(path, note_id, |entry| entry.project == project)
}

fn recent_sends_for_project_at(path: &Path, project: &str, n: usize) -> RecentSends {
    recent_sends_at(path, n, |entry| entry.project == project)
}

fn count_sends_after_at(
    path: &Path,
    after_ms: i64,
    predicate: impl Fn(&HistoryEntry) -> bool,
) -> usize {
    snapshot_for_window(path)
        .entries
        .iter()
        .filter(|entry| {
            is_own(entry)
                && !entry.r#async
                && entry.action == ChannelAction::Send
                && entry.timestamp_ms > after_ms
                && predicate(entry)
        })
        .count()
}

fn projects_at(path: &Path) -> Vec<ProjectInfo> {
    snapshot_for_window(path).projects.clone()
}

fn summarize_projects(entries: &[HistoryEntry]) -> Vec<ProjectInfo> {
    let mut map: HashMap<String, (usize, i64)> = HashMap::new();
    // The Mac that asked a remote project, from its newest entry: two Macs may both have an `app`.
    let mut hosts: HashMap<String, (i64, String)> = HashMap::new();
    for e in entries {
        let slot = map.entry(e.project.clone()).or_insert((0, 0));
        slot.0 += 1;
        if e.timestamp_ms > slot.1 {
            slot.1 = e.timestamp_ms;
        }
        if let Some(remote) = &e.remote {
            let newest = hosts
                .get(&e.project)
                .is_none_or(|(timestamp, _)| e.timestamp_ms >= *timestamp);
            if newest {
                hosts.insert(
                    e.project.clone(),
                    (e.timestamp_ms, remote.host_name.clone()),
                );
            }
        }
    }
    let mut out: Vec<ProjectInfo> = map
        .into_iter()
        .map(|(key, (count, last_ms))| {
            let name = crate::project::display_name(&key);
            ProjectInfo {
                name: match hosts.get(&key) {
                    Some((_, host)) if !host.is_empty() => format!("{name} · {host}"),
                    _ => name,
                },
                key,
                count,
                last_ms,
            }
        })
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.last_ms));
    out
}

fn trim_at(path: &Path, limit: u32) -> io::Result<usize> {
    write_lines_at(path, &read_for_update(path)?, limit as usize)
}

fn delete_ids_at(path: &Path, ids: &[String]) -> io::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let text = read_text_strict_at(path)?;
    let mut output = String::with_capacity(text.len());
    let mut deleted = 0;
    for line in text.split_inclusive('\n') {
        let json = line.strip_suffix('\n').unwrap_or(line);
        let json = json.strip_suffix('\r').unwrap_or(json);
        let matches = serde_json::from_str::<HistoryEntry>(json)
            .map(|entry| ids.contains(entry.id.as_str()))
            .unwrap_or(false);
        if matches {
            deleted += 1;
        } else {
            output.push_str(line);
        }
    }
    if deleted > 0 {
        write_bytes_at(path, output.as_bytes())?;
    }
    Ok(deleted)
}

fn clear_all_at(path: &Path) -> io::Result<usize> {
    let count = parse_lines(&read_text_strict_at(path)?).flatten().count();
    match std::fs::remove_file(path) {
        Ok(()) => {
            note_write(path);
            Ok(count)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            invalidate_snapshot(path);
            Ok(0)
        }
        Err(error) => Err(error),
    }
}

fn read_text_strict_at(path: &Path) -> io::Result<String> {
    Ok(match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    })
}

fn parse_lines(text: &str) -> impl Iterator<Item = Result<HistoryEntry, &str>> {
    #[cfg(test)]
    PARSES.set(PARSES.get() + 1);
    text.split_inclusive('\n')
        .map(|line| serde_json::from_str(line).map_err(|_| line))
}

#[cfg(test)]
thread_local! {
    pub(crate) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Writers always read the locked file in append order. Keep unrecognized lines verbatim.
type HistoryLine = Result<HistoryEntry, String>;

fn read_for_update(path: &Path) -> io::Result<Vec<HistoryLine>> {
    Ok(parse_for_update(&read_text_strict_at(path)?))
}

fn parse_for_update(text: &str) -> Vec<HistoryLine> {
    parse_lines(text)
        .map(|line| line.map_err(str::to_owned))
        .collect()
}

fn write_lines_at(path: &Path, lines: &[HistoryLine], limit: usize) -> io::Result<usize> {
    let count = lines.iter().flatten().count();
    let mut skip = count.saturating_sub(limit);
    let mut bytes = Vec::new();
    for line in lines {
        match line {
            Err(raw) => bytes.extend_from_slice(raw.as_bytes()),
            Ok(_) if skip > 0 => skip -= 1,
            Ok(entry) => {
                // An incomplete last line must not swallow a newly appended entry.
                if !bytes.is_empty() && !bytes.ends_with(b"\n") {
                    bytes.push(b'\n');
                }
                serde_json::to_writer(&mut bytes, entry)?;
                bytes.push(b'\n');
            }
        }
    }
    write_bytes_at(path, &bytes)?;
    Ok(count.min(limit))
}

/// Take the revision from the open file so a concurrent rename cannot label new data as old.
fn read_revision(path: &Path, generation: u64) -> io::Result<(String, String)> {
    let file = std::fs::File::open(path)?;
    let revision = fingerprint(&file.metadata()?, generation)?;
    Ok((revision, io::read_to_string(file)?))
}

/// The local generation distinguishes writes even when the filesystem repeats its metadata.
fn fingerprint(meta: &std::fs::Metadata, generation: u64) -> io::Result<String> {
    let nanos = match meta.modified()?.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos() as i128,
        Err(error) => -(error.duration().as_nanos() as i128),
    };
    let revision = format!("{}:{nanos}:{generation}", meta.len());
    #[cfg(unix)]
    let revision = {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{revision}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec()
        )
    };
    Ok(revision)
}

/// All read-only views of a single history revision. Readers can keep the Arc across writes.
#[derive(Default)]
pub(crate) struct HistorySnapshot {
    pub(crate) revision: String,
    pub(crate) entries: Vec<HistoryEntry>,
    pub(crate) projects: Vec<ProjectInfo>,
    pub(crate) requests: RequestIndex,
    pub(crate) own_sessions: Vec<OwnSessionSummary>,
    has_own_agent_origin: bool,
    id_index: HashMap<String, usize>,
    drafts: DraftIndex<(usize, usize)>,
    attachments: HashMap<String, Vec<FileAttachment>>,
    desktop_projection: OnceLock<Vec<HistoryListEntry>>,
    desktop_search_bodies: OnceLock<Vec<String>>,
    /// Lazy snapshot-scoped lookup index mapping iOS picture asset ids to own entry indices.
    pub(crate) ios_pictures: OnceLock<HashMap<String, usize>>,
    /// Lazy snapshot-scoped candidate index mapping inline asset ids to own entry indices.
    pub(crate) ios_inline_candidates: OnceLock<HashMap<String, Vec<usize>>>,
}

impl HistorySnapshot {
    fn parse(revision: String, text: &str) -> Self {
        let entries: Vec<_> = parse_lines(text).flatten().collect();
        let projects = summarize_projects(&entries);
        let has_own_agent_origin = entries.iter().any(|entry| {
            is_own(entry)
                && entry
                    .agent_kind
                    .as_deref()
                    .is_some_and(|kind| !kind.trim().is_empty())
        });

        // For duplicate ids the original lookup used the first line, attachment ownership the last.
        let mut attachments = HashMap::with_capacity(entries.len());
        let mut ordered: Vec<_> = entries
            .into_iter()
            .enumerate()
            .map(|(append_idx, entry)| {
                let mut files = entry.message.files.clone();
                if let Some(reply) = &entry.note_reply {
                    files.extend_from_slice(&reply.attachments);
                }
                let first = attachments.insert(entry.id.clone(), files).is_none();
                (append_idx, first, entry)
            })
            .collect();
        ordered.sort_by_key(|(_, _, entry)| std::cmp::Reverse(entry.timestamp_ms));
        let mut id_index = HashMap::with_capacity(ordered.len());
        let mut drafts = DraftIndex::default();
        let entries: Vec<_> = ordered
            .into_iter()
            .enumerate()
            .map(|(i, (append_idx, first, entry))| {
                if first {
                    id_index.insert(entry.id.clone(), i);
                }
                drafts.record(&entry, (append_idx, i));
                entry
            })
            .collect();
        let mut own_session_index: HashMap<(crate::agents::AgentKind, String), usize> =
            HashMap::new();
        let mut own_sessions: Vec<OwnSessionSummary> = Vec::new();
        for entry in &entries {
            let Some(summary) = OwnSessionSummary::from_entry(entry) else {
                continue;
            };
            let key = (summary.agent_kind, summary.session_id.clone());
            if let Some(&idx) = own_session_index.get(&key) {
                // `entries` is sorted newest-first, so only fill title if newer entries lacked one.
                if own_sessions[idx].session_title.is_none() && summary.session_title.is_some() {
                    own_sessions[idx].session_title = summary.session_title;
                }
            } else {
                own_session_index.insert(key, own_sessions.len());
                own_sessions.push(summary);
            }
        }
        Self {
            revision,
            requests: RequestIndex::new(&entries),
            entries,
            projects,
            own_sessions,
            has_own_agent_origin,
            id_index,
            drafts,
            attachments,
            desktop_projection: OnceLock::new(),
            desktop_search_bodies: OnceLock::new(),
            ios_pictures: OnceLock::new(),
            ios_inline_candidates: OnceLock::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn from_entries_for_test(entries: Vec<HistoryEntry>) -> Self {
        Self {
            entries,
            ..Self::default()
        }
    }

    fn entry(&self, id: &str) -> Option<&HistoryEntry> {
        self.id_index.get(id).map(|&i| &self.entries[i])
    }

    fn desktop_projection(&self) -> &[HistoryListEntry] {
        self.desktop_projection.get_or_init(|| {
            self.entries
                .iter()
                .map(HistoryListEntry::from_entry)
                .collect()
        })
    }

    fn search_words(&self, words: &[String]) -> Vec<Vec<usize>> {
        words
            .iter()
            .map(|word| {
                let word = word.trim().to_lowercase();
                if word.is_empty() {
                    return Vec::new();
                }
                self.desktop_search_bodies
                    .get_or_init(|| self.entries.iter().map(desktop_search_body).collect())
                    .iter()
                    .enumerate()
                    .filter_map(|(i, body)| body.contains(&word).then_some(i))
                    .collect()
            })
            .collect()
    }
}

// Each process has one resolved history path. Tests also read isolated stores in parallel.
#[derive(Default)]
struct SnapshotCache {
    snapshots: HashMap<PathBuf, Arc<HistorySnapshot>>,
    generations: HashMap<PathBuf, u64>,
}

impl SnapshotCache {
    fn generation(&self, path: &Path) -> u64 {
        self.generations.get(path).copied().unwrap_or_default()
    }
}

static CACHE: LazyLock<Mutex<SnapshotCache>> = LazyLock::new(Mutex::default);

fn lock_cache(cache: &Mutex<SnapshotCache>) -> MutexGuard<'_, SnapshotCache> {
    cache.lock().unwrap_or_else(|error| {
        let mut guard = error.into_inner();
        guard.snapshots.clear();
        cache.clear_poison();
        guard
    })
}

pub(crate) fn invalidate_snapshot(path: &Path) {
    lock_cache(&CACHE).snapshots.remove(path);
    lock_writer_index().remove(path);
}

fn note_write(path: &Path) -> u64 {
    let next = {
        let mut cache = lock_cache(&CACHE);
        let next = {
            let gen = cache.generations.entry(path.to_path_buf()).or_default();
            *gen += 1;
            *gen
        };
        cache.snapshots.remove(path);
        next
    };
    lock_writer_index().remove(path);
    next
}

/// A single stat on a hit. Serialize cold reads so simultaneous consumers share the parse too.
pub(crate) fn snapshot_for_window(path: &Path) -> Arc<HistorySnapshot> {
    let mut cache = lock_cache(&CACHE);
    read_snapshot(path, &mut cache).unwrap_or_else(|error| {
        cache.snapshots.remove(path);
        if error.kind() != io::ErrorKind::NotFound {
            eprintln!("Could not read history: {error}");
        }
        Arc::new(HistorySnapshot {
            revision: format!("missing:{}", cache.generation(path)),
            ..HistorySnapshot::default()
        })
    })
}

fn read_snapshot(path: &Path, cache: &mut SnapshotCache) -> io::Result<Arc<HistorySnapshot>> {
    let generation = cache.generation(path);
    if let Some(snapshot) = cache.snapshots.get(path) {
        if fingerprint(&path.metadata()?, generation)? == snapshot.revision {
            return Ok(Arc::clone(snapshot));
        }
    }
    let (revision, text) = read_revision(path, generation)?;
    let snapshot = Arc::new(HistorySnapshot::parse(revision, &text));
    cache
        .snapshots
        .insert(path.to_path_buf(), Arc::clone(&snapshot));
    Ok(snapshot)
}

fn write_bytes_at(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("jsonl.tmp-{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, bytes)?;
    harden(&tmp);
    std::fs::rename(&tmp, path)?;
    note_write(path);
    harden(path);
    Ok(())
}

/// Restrict the history file to owner read/write (0600) on Unix; no-op elsewhere.
#[cfg(unix)]
fn harden(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().mode() & 0o777 != 0o600 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
}
#[cfg(not(unix))]
fn harden(_path: &Path) {}

// ===== Cross-process write lock =====

/// Acquire an exclusive (blocking) advisory lock for the duration of a write. Released on drop.
fn lock_strict() -> io::Result<crate::file_lock::FileLock> {
    crate::file_lock::FileLock::exclusive(&paths::history_lock())
}

#[cfg(test)]
#[path = "history_bench.rs"]
pub(crate) mod bench;

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn record_at(path: &Path, entry: HistoryEntry, limit: u32) {
        super::record_at(path, entry, limit).unwrap();
    }

    fn read_all_at(path: &Path) -> Vec<HistoryEntry> {
        read_for_update(path)
            .unwrap()
            .into_iter()
            .flatten()
            .collect()
    }

    pub(super) fn entry(id: &str, project: &str, ts: i64) -> HistoryEntry {
        HistoryEntry {
            winner_device: None,
            device_name: None,
            platform: None,
            id: id.to_string(),
            timestamp_ms: ts,
            asked_at_ms: None,
            project: project.to_string(),
            source: "the Loop".to_string(),
            agent_kind: None,
            agent_session_id: None,
            session_title: None,
            mcp_instance_id: None,
            channel: "popup".to_string(),
            action: ChannelAction::Send,
            is_markdown: true,
            message: MessagePrompt::default(),
            questions: Vec::new(),
            answers: Vec::new(),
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

    #[test]
    fn phone_attribution_round_trips_alongside_legacy_history_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        std::fs::write(&path, concat!(
            r#"{"id":"legacy","timestampMs":1,"channel":"ios","action":"send"}"#, "\n",
            r#"{"id":"peer","timestampMs":2,"action":"send","winnerDevice":{"kind":"mac","name":"Peer"}}"#, "\n"
        )).unwrap();
        let mut phone = entry("phone", "/p", 3);
        phone.channel = "ios".into();
        phone.device_name = Some("Sample phone".into());
        phone.platform = Some("android".into());
        record_at(&path, phone, 10);

        let entries = read_all_at(&path);
        assert_eq!(entries.len(), 3);
        for old in &entries[..2] {
            let json = serde_json::to_value(old).unwrap();
            assert!(json.get("deviceName").is_none());
            assert!(json.get("platform").is_none());
        }
        let peer = entries[1].winner_device.as_ref().unwrap();
        assert_eq!(peer.name, "Peer");
        assert_eq!(peer.platform, None);
        let json = serde_json::to_value(&entries[2]).unwrap();
        assert_eq!(json["deviceName"], "Sample phone");
        assert_eq!(json["platform"], "android");
    }

    #[test]
    fn asked_at_ms_field_is_additive() {
        let legacy = serde_json::json!({"id": "old", "timestampMs": 200, "action": "send"});
        let parsed: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.asked_at_ms, None);
        let serialized = serde_json::to_value(&parsed).unwrap();
        assert!(serialized.get("askedAtMs").is_none());

        let mut dated = parsed;
        dated.asked_at_ms = Some(150);
        let serialized = serde_json::to_value(&dated).unwrap();
        assert_eq!(serialized["askedAtMs"], 150);
        let roundtrip: HistoryEntry = serde_json::from_value(serialized).unwrap();
        assert_eq!(roundtrip.asked_at_ms, Some(150));
    }

    #[test]
    fn session_title_field_is_additive() {
        let legacy = serde_json::json!({"id": "old", "timestampMs": 1, "action": "send"});
        let parsed: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.session_title, None);
        let serialized = serde_json::to_value(&parsed).unwrap();
        assert!(serialized.get("sessionTitle").is_none());

        let mut titled = parsed;
        titled.session_title = Some("Fix push duplicates".into());
        let serialized = serde_json::to_value(&titled).unwrap();
        assert_eq!(serialized["sessionTitle"], "Fix push duplicates");
        let roundtrip: HistoryEntry = serde_json::from_value(serialized).unwrap();
        assert_eq!(
            roundtrip.session_title.as_deref(),
            Some("Fix push duplicates")
        );
    }

    #[test]
    fn away_report_history_field_is_additive() {
        let legacy =
            serde_json::json!({"id": "old", "timestampMs": 1, "action": "send", "async": true});
        let mut note: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert!(note.r#async);
        assert!(!note.away_report);
        let ordinary = serde_json::to_value(&note).unwrap();
        assert!(ordinary.get("awayReport").is_none());

        note.away_report = true;
        let marked = serde_json::to_value(&note).unwrap();
        assert_eq!(marked["awayReport"], true);
        let read: HistoryEntry = serde_json::from_value(marked).unwrap();
        assert!(read.away_report);
    }

    #[test]
    fn note_ids_round_trip_and_only_local_async_notes_match_the_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let id = "note-8632f77c";
        let mut note = entry("local", "/p", 1);
        assert!(serde_json::to_value(&note).unwrap().get("noteId").is_none());
        note.r#async = true;
        note.note_id = Some(id.into());
        note.agent_kind = Some("codex".into());
        note.agent_session_id = Some("s".into());
        note.mcp_instance_id = Some("m".into());
        let json = serde_json::to_value(&note).unwrap();
        assert_eq!(json["noteId"], id);
        let back: HistoryEntry = serde_json::from_value(json).unwrap();
        assert_eq!(back.note_id.as_deref(), Some(id));
        record_at(&path, note.clone(), 10);
        record_at(
            &path,
            HistoryEntry {
                id: "sync".into(),
                timestamp_ms: 2,
                r#async: false,
                ..note.clone()
            },
            10,
        );
        record_at(
            &path,
            HistoryEntry {
                id: "remote".into(),
                timestamp_ms: 3,
                remote: Some(RemoteRecord {
                    host_id: "other".into(),
                    host_name: "Other".into(),
                    host_icon: None,
                    outcome: RemoteOutcome::Answered,
                    by: None,
                    inline_assets: Vec::new(),
                    attachment_thumbs: Default::default(),
                }),
                ..note
            },
            10,
        );
        assert_eq!(
            find_note_for_session_at(&path, "codex", "s", id)
                .unwrap()
                .id,
            "local"
        );
        // Unbound MCP-instance lookups must never cross into a session-bound note.
        assert!(find_note_for_mcp_instance_at(&path, "m", "/p", id).is_none());
        let unbound_id = "note-11223344";
        let mut unbound = entry("unbound", "/p", 4);
        unbound.r#async = true;
        unbound.note_id = Some(unbound_id.into());
        unbound.mcp_instance_id = Some("m".into());
        record_at(&path, unbound, 10);
        assert_eq!(
            find_note_for_mcp_instance_at(&path, "m", "/p", unbound_id)
                .unwrap()
                .id,
            "unbound"
        );
        assert_eq!(
            find_note_for_project_at(&path, "/p", id).unwrap().id,
            "local"
        );
        assert!(find_note_for_session_at(&path, "cursor", "s", id).is_none());
        assert!(find_note_for_session_at(&path, "codex", "other", id).is_none());
        assert!(find_note_for_mcp_instance_at(&path, "other", "/p", unbound_id).is_none());
        assert!(find_note_for_mcp_instance_at(&path, "m", "/other", unbound_id).is_none());
        assert!(find_note_for_project_at(&path, "/other", id).is_none());
        assert!(find_note_for_project_at(&path, "/p", "note-00000000").is_none());
    }

    #[test]
    fn handled_notes_are_visible_in_history_but_skipped_by_show_last() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let ordinary = entry("ask", "/p", 1);
        let legacy = serde_json::to_value(&ordinary).unwrap();
        assert!(legacy.get("async").is_none());
        assert!(legacy.get("noteReply").is_none());
        let back: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert!(!back.r#async);
        assert!(back.note_reply.is_none());
        record_at(&path, ordinary, 10);
        let mut note = entry("note", "/p", 2);
        note.r#async = true;
        note.note_reply = Some(NoteReply {
            delivery: NoteDelivery::Interject,
            text: "reply".into(),
            attachments: vec![attachment("/tmp/reply.txt")],
            annotations: Vec::new(),
        });
        record_at(&path, note, 10);
        assert_eq!(load_at(&path, Some("/p"), false)[0].id, "note");
        assert_eq!(
            recent_sends_for_project_at(&path, "/p", 1).entries[0].id,
            "ask"
        );
        assert_eq!(count_sends_after_at(&path, 0, |_| true), 1);
        assert_eq!(
            attachment_files_at(&path, "note").unwrap()[0].path,
            "/tmp/reply.txt"
        );
    }

    #[test]
    fn a_restored_request_does_not_append_its_history_again() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("same", "/project", 1), 200);
        record_at(&path, entry("same", "/project", 2), 200);
        let saved = read_all_at(&path);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].timestamp_ms, 1);
    }

    #[test]
    fn roundtrip_and_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        record_at(&path, entry("b", "/p", 2), 200);
        let loaded = load_at(&path, Some("/p"), false);
        assert_eq!(loaded.len(), 2);
        // Most recent first.
        assert_eq!(loaded[0].id, "b");
        assert_eq!(loaded[1].id, "a");
    }

    /// Notes on the message are kept whole next to the answer; entries without notes write no
    /// key, and a line recorded before the field existed still reads (spec message-annotations E1).
    #[test]
    fn annotations_are_stored_whole_and_older_lines_still_read() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut with_notes = entry("with", "/p", 1);
        with_notes.annotations = vec![crate::annotations::UserAnnotation {
            quote: "q".repeat(500),
            note: "why?".into(),
        }];
        record_at(&path, with_notes, 200);
        record_at(&path, entry("plain", "/p", 2), 200);

        let loaded = load_at(&path, Some("/p"), false);
        let plain = &loaded[0];
        let with = &loaded[1];
        assert!(plain.annotations.is_empty());
        assert_eq!(with.annotations[0].quote.chars().count(), 500);
        assert_eq!(with.annotations[0].note, "why?");

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("\"annotations\""));
        assert!(!lines[1].contains("annotations"));

        let legacy = r#"{"id":"old","timestampMs":3,"action":"send"}"#;
        let parsed: HistoryEntry = serde_json::from_str(legacy).unwrap();
        assert!(parsed.annotations.is_empty());
    }

    fn cancel_entry(id: &str, ts: i64) -> HistoryEntry {
        let mut cancelled = entry(id, "/p", ts);
        cancelled.action = ChannelAction::Cancel;
        cancelled.channel = "caller".to_string();
        cancelled
    }

    pub(super) fn draft_of(session: Option<&str>, fingerprint: &str, text: &str) -> HistoryDraft {
        HistoryDraft {
            key: Some(DraftKey {
                session_key: session.map(str::to_string),
                fingerprint: fingerprint.to_string(),
            }),
            answers: vec![HistoryAnswer {
                user_input: Some(text.to_string()),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn stored_draft(path: &Path, id: &str) -> Option<HistoryDraft> {
        read_all_at(path)
            .into_iter()
            .find(|saved| saved.id == id)?
            .draft
    }

    /// What the user typed rides on the cancel entry of that request and nowhere else: `answers`
    /// keeps meaning "what was sent" (spec popup-draft-on-cancel D3).
    #[test]
    fn a_draft_rides_on_the_cancel_entry_and_leaves_the_answers_alone() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("gone", 1), 200);

        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "half a thought")
        ));

        let saved = read_all_at(&path).remove(0);
        assert!(
            saved.answers.is_empty(),
            "the cancel entry still has no answers"
        );
        let draft = saved.draft.expect("draft");
        assert_eq!(
            draft.answers[0].user_input.as_deref(),
            Some("half a thought")
        );
        assert_eq!(draft.key.unwrap().session_key.as_deref(), Some("sid:a"));
        assert_eq!(draft.claimed_by, None);
    }

    #[test]
    fn a_draft_only_goes_on_a_cancel_entry_that_has_none_and_only_when_it_holds_something() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("sent", "/p", 1), 200);
        record_at(&path, cancel_entry("gone", 2), 200);

        let typed = || draft_of(Some("sid:a"), "f", "x");
        assert!(
            !attach_draft_at(&path, "sent", typed()),
            "a reply that was sent has nothing abandoned"
        );
        assert!(
            !attach_draft_at(&path, "unknown", typed()),
            "no entry: history off, or trimmed away"
        );
        assert!(
            !attach_draft_at(&path, "gone", draft_of(Some("sid:a"), "f", "  ")),
            "nothing typed"
        );
        assert!(attach_draft_at(&path, "gone", typed()));
        assert!(
            !attach_draft_at(&path, "gone", draft_of(Some("sid:a"), "f", "second")),
            "the first draft stays"
        );

        let kept = stored_draft(&path, "gone").unwrap();
        assert_eq!(kept.answers[0].user_input.as_deref(), Some("x"));
        assert!(stored_draft(&path, "sent").is_none());
    }

    /// The host asks before it writes images, with the same rule `attach_draft` applies.
    #[test]
    fn a_draft_is_welcome_only_where_attaching_would_take_it() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        assert!(!accepts_draft_at(&path, "gone"), "no history file");
        record_at(&path, entry("sent", "/p", 1), 200);
        record_at(&path, cancel_entry("gone", 2), 200);
        assert!(!accepts_draft_at(&path, "sent"));
        assert!(!accepts_draft_at(&path, "unknown"));
        assert!(accepts_draft_at(&path, "gone"));
        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "x")
        ));
        assert!(!accepts_draft_at(&path, "gone"), "it already holds one");
    }

    #[test]
    fn what_counts_as_something_typed() {
        let mut draft = HistoryDraft::default();
        assert!(!draft.has_content());
        draft.answers = vec![HistoryAnswer::default()];
        assert!(!draft.has_content(), "an untouched question");
        for answer in [
            HistoryAnswer {
                selected_options: vec!["Yes".into()],
                ..Default::default()
            },
            HistoryAnswer {
                user_input: Some("text".into()),
                ..Default::default()
            },
            HistoryAnswer {
                images: vec!["/tmp/a.png".into()],
                ..Default::default()
            },
            HistoryAnswer {
                files: vec!["/tmp/a.txt".into()],
                ..Default::default()
            },
        ] {
            draft.answers = vec![answer];
            assert!(draft.has_content());
        }
        draft.answers = vec![HistoryAnswer {
            user_input: Some(" \n".into()),
            ..Default::default()
        }];
        assert!(!draft.has_content(), "blank text is not something typed");
        draft.annotations = vec![crate::annotations::UserAnnotation {
            quote: "q".into(),
            note: "n".into(),
        }];
        assert!(draft.has_content(), "a note alone is something");
    }

    /// Entries without a draft write no key, later rewrites keep a draft, and a line from before
    /// the field existed still reads.
    #[test]
    fn a_draft_is_written_only_where_there_is_one_and_older_lines_still_read() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("gone", 1), 200);
        record_at(&path, entry("plain", "/p", 2), 200);
        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "x")
        ));
        record_at(&path, entry("later", "/p", 3), 200);
        assert_eq!(trim_at(&path, 200).unwrap(), 3);

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("\"draft\""));
        assert!(lines[0].contains("\"sessionKey\":\"sid:a\""));
        assert!(!lines[0].contains("claimedBy"), "unclaimed writes no key");
        assert!(!lines[1].contains("draft") && !lines[2].contains("draft"));

        let legacy = r#"{"id":"old","timestampMs":3,"action":"cancel"}"#;
        let parsed: HistoryEntry = serde_json::from_str(legacy).unwrap();
        assert!(parsed.draft.is_none());
    }

    /// Spec popup-draft-on-cancel D6: the newest draft of the same session and question, once.
    #[test]
    fn a_draft_is_claimed_in_reverse_append_order_and_only_once() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // The clock went backwards between appends.
        for (id, ts, text) in [("older", 2, "first try"), ("newer", 1, "second try")] {
            record_at(&path, cancel_entry(id, ts), 200);
            assert!(attach_draft_at(
                &path,
                id,
                draft_of(Some("sid:a"), "f", text)
            ));
        }

        let first = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        assert_eq!(first.answers[0].user_input.as_deref(), Some("second try"));
        let second = claim_draft_at(&path, "sid:a", "f", "r2").unwrap();
        assert_eq!(second.answers[0].user_input.as_deref(), Some("first try"));
        assert!(
            claim_draft_at(&path, "sid:a", "f", "r3").is_none(),
            "each draft loads once"
        );

        // The request that already took one gets the same draft again, and nothing else is used up.
        let again = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        assert_eq!(again.answers[0].user_input.as_deref(), Some("second try"));
        let newer = stored_draft(&path, "newer").unwrap();
        let older = stored_draft(&path, "older").unwrap();
        assert_eq!(newer.claimed_by.as_deref(), Some("r1"));
        assert_eq!(older.claimed_by.as_deref(), Some("r2"));
    }

    fn with_draft(id: &str, ts: i64) -> HistoryEntry {
        let mut cancelled = cancel_entry(id, ts);
        cancelled.draft = Some(draft_of(Some("sid:a"), "f", id));
        cancelled
    }

    fn claimed_entry(id: &str, ts: i64, request_id: &str) -> HistoryEntry {
        let mut row = with_draft(id, ts);
        row.draft.as_mut().unwrap().claimed_by = Some(request_id.into());
        row
    }

    #[test]
    fn warm_claim_misses_and_snapshot_replays_do_not_parse() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let check = |session: &str, key: &str, id: &str, expected: Option<&str>| {
            let generation = lock_cache(&CACHE).generation(&path);
            let before = PARSES.get();
            let result = claim_draft_at(&path, session, key, id);
            assert_eq!(PARSES.get() - before, 0, "{session} {key} {id}");
            assert_eq!(lock_cache(&CACHE).generation(&path), generation);
            assert_eq!(
                result
                    .as_ref()
                    .map(|draft| draft.answers[0].user_input.as_deref().unwrap()),
                expected
            );
        };

        check("sid:a", "f", "missing", None);
        record_at(&path, with_draft("self", 90), 100);
        assert!(!lock_cache(&CACHE).snapshots.contains_key(&path));
        check("sid:a", "absent", "r", None);
        check("sid:a", "f", "self", None);
        invalidate_snapshot(&path);
        let before = PARSES.get();
        assert!(claim_draft_at(&path, "sid:b", "f", "r").is_none());
        assert_eq!(PARSES.get() - before, 1);
        assert!(lock_writer_index().contains_key(&path));
        assert!(!lock_cache(&CACHE).snapshots.contains_key(&path));
        check("sid:b", "f", "r", None);
        check("sid:a", "f", "self", None);

        snapshot_for_window(&path);
        lock_writer_index().remove(&path);
        check("sid:a", "absent", "r", None);
        check("sid:a", "f", "self", None);
        claim_draft_at(&path, "sid:a", "f", "r").unwrap();
        // A cold replay also primes the writer for subsequent misses.
        claim_draft_at(&path, "sid:a", "f", "r").unwrap();
        assert!(lock_writer_index().contains_key(&path));
        check("sid:a", "f", "other", None);

        // The latest append is neither the first nor the last entry in timestamp order.
        record_at(&path, claimed_entry("middle", 1, "r"), 100);
        record_at(&path, claimed_entry("last", 5, "r"), 100);
        check("sid:a", "f", "other", None);
        check("sid:b", "f", "r", None);
        check("sid:a", "g", "r", None);
        snapshot_for_window(&path);
        lock_writer_index().remove(&path);
        check("sid:a", "f", "other", None);
        check("sid:b", "f", "r", None);
        check("sid:a", "g", "r", None);
        check("sid:a", "f", "r", Some("last"));
    }

    // Keep the original full scan independent of both indexes.
    fn oracle_claim(
        path: &Path,
        session_key: &str,
        fingerprint: &str,
        request_id: &str,
    ) -> Option<HistoryDraft> {
        let mut lines = read_for_update(path).ok()?;
        let belongs = |draft: &HistoryDraft| {
            draft.key.as_ref().is_some_and(|key| {
                key.session_key.as_deref() == Some(session_key) && key.fingerprint == fingerprint
            })
        };
        if let Some(draft) = lines
            .iter()
            .flatten()
            .rev()
            .filter_map(|entry| entry.draft.as_ref())
            .find(|draft| belongs(draft) && draft.claimed_by.as_deref() == Some(request_id))
        {
            return Some(draft.clone());
        }
        let entry = lines.iter_mut().flatten().rev().find(|entry| {
            entry.id != request_id
                && entry
                    .draft
                    .as_ref()
                    .is_some_and(|draft| belongs(draft) && draft.claimed_by.is_none())
        })?;
        let draft = entry.draft.as_mut()?;
        draft.claimed_by = Some(request_id.to_string());
        let claimed = draft.clone();
        write_lines_at(path, &lines, usize::MAX).ok()?;
        Some(claimed)
    }

    #[test]
    fn indexed_claims_match_full_scans_across_history_changes() {
        use std::fs;
        use std::io::Write;

        #[track_caller]
        fn both<T: PartialEq + std::fmt::Debug>(paths: [&Path; 2], op: impl Fn(&Path) -> T) -> T {
            let [actual, expected] = paths.map(op);
            assert_eq!(actual, expected);
            let [actual_bytes, oracle_bytes] =
                paths.map(|path| path.try_exists().unwrap().then(|| fs::read(path).unwrap()));
            assert_eq!(actual_bytes, oracle_bytes);
            actual
        }

        let dir = tempdir().unwrap();
        let actual_path = dir.path().join("actual.jsonl");
        let oracle_path = dir.path().join("oracle.jsonl");
        let paths = [actual_path.as_path(), oracle_path.as_path()];
        let claim = |session: &str, key: &str, id: &str| {
            both(paths, |path| {
                let result = if path == actual_path.as_path() {
                    claim_draft_at(path, session, key, id)
                } else {
                    oracle_claim(path, session, key, id)
                };
                serde_json::to_value(result).unwrap()
            })
        };
        let record =
            |row: HistoryEntry, limit| both(paths, |path| record_at(path, row.clone(), limit));
        let attach = |id: &str, draft: HistoryDraft| {
            both(paths, |path| attach_draft_at(path, id, draft.clone()))
        };
        let warm = || {
            both(paths, |path| {
                serde_json::to_value(&snapshot_for_window(path).entries).unwrap()
            });
        };
        let overwrite = |bytes: &[u8]| both(paths, |path| fs::write(path, bytes).unwrap());
        let line = |row: &HistoryEntry| format!("{}\n", serde_json::to_string(row).unwrap());
        let append = |bytes: &[u8]| {
            both(paths, |path| {
                let mut file = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .unwrap();
                file.write_all(bytes).unwrap();
            });
        };

        assert!(claim("sid:a", "f", "r").is_null());
        record(entry("sent", "/p", 90), 100);
        record(cancel_entry("self", 90), 100);
        let typed = || draft_of(Some("sid:a"), "f", "attached");
        assert!(!attach("sent", typed()));
        assert!(!attach("self", HistoryDraft::default()));
        assert!(attach("self", typed()));
        assert!(!attach("self", typed()));
        assert!(claim("sid:a", "f", "self").is_null());
        assert!(claim("sid:b", "f", "r").is_null());
        warm();
        assert!(claim("sid:a", "f", "self").is_null());
        assert_eq!(claim("sid:a", "f", "r")["claimedBy"], "r");

        record(claimed_entry("middle", 1, "r"), 100);
        record(claimed_entry("last", 5, "r"), 100);
        record(with_draft("pending", 5), 100);
        for snapshot in [false, true] {
            if snapshot {
                warm();
            }
            assert!(claim("sid:b", "f", "r").is_null());
            assert!(claim("sid:a", "g", "r").is_null());
            assert_eq!(claim("sid:a", "f", "r")["answers"][0]["userInput"], "last");
        }

        let saved = fs::read(&actual_path).unwrap();
        append(&[0xff]);
        assert!(claim("sid:a", "f", "r").is_null());
        assert!(claim("sid:a", "f", "new").is_null());
        overwrite(&saved);
        assert_eq!(
            claim("sid:a", "f", "new")["answers"][0]["userInput"],
            "pending"
        );
        both(paths, |path| clear_all_at(path).unwrap());
        let mut keyless = with_draft("keyless", 1);
        keyless.draft.as_mut().unwrap().key = None;
        record(keyless, 3);
        let mut anonymous = cancel_entry("anonymous", 2);
        anonymous.draft = Some(draft_of(None, "f", "anonymous"));
        record(anonymous, 3);
        assert!(claim("", "f", "r").is_null());
        warm();
        assert!(claim("sid:a", "f", "r").is_null());
        append(line(&entry("sent", "/p", 1)).as_bytes());
        assert!(claim("sid:a", "f", "r").is_null());
        append(line(&with_draft("external", 1)).as_bytes());
        assert_eq!(
            claim("sid:a", "f", "r")["answers"][0]["userInput"],
            "external"
        );

        // Repeated ids count as separate lines for compaction but as one id for self exclusion.
        let duplicate = line(&with_draft("dup", 1));
        overwrite(format!("bad head\r\n{}{{\"id\":\"cut", duplicate.repeat(110)).as_bytes());
        assert!(claim("sid:a", "f", "dup").is_null());
        record(with_draft("dup", 2), 100);
        warm();
        assert!(claim("sid:a", "f", "dup").is_null());
        record(with_draft("extra", 0), 100);
        assert_eq!(both(paths, count_at), 100);
        assert_eq!(
            claim("sid:a", "f", "extra")["answers"][0]["userInput"],
            "dup"
        );
        record(with_draft("small", 0), 3);
        assert_eq!(both(paths, count_at), 3);
        assert_eq!(both(paths, |path| trim_at(path, 2).unwrap()), 2);
        assert_eq!(
            both(paths, |path| delete_ids_at(path, &["small".into()])
                .unwrap()),
            1
        );

        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for step in 0..256 {
            let id = format!("id{}", next(6));
            let session = if next(3) == 0 { "sid:b" } else { "sid:a" };
            let key = if next(3) == 0 { "g" } else { "f" };
            let limit = if next(3) == 0 { 3 } else { 100 };
            let mut row = cancel_entry(&id, next(4) as i64);
            let draft = draft_of(Some(session), key, &format!("draft-{step}"));
            match next(5) {
                0 => row.action = ChannelAction::Send,
                1 => {}
                _ => row.draft = Some(draft.clone()),
            }
            match next(20) {
                0..=4 => record(row, limit),
                5 => {
                    attach(&id, draft);
                }
                6..=11 => {
                    claim(session, key, &id);
                }
                12 => warm(),
                13 => both(paths, invalidate_snapshot),
                14 | 15 => append(format!("\n{}", line(&row)).as_bytes()),
                16 => overwrite(format!("bad\n{}{{\"id\":", line(&row)).as_bytes()),
                17 => {
                    both(paths, |path| trim_at(path, limit).unwrap());
                }
                18 => {
                    both(paths, |path| {
                        delete_ids_at(path, std::slice::from_ref(&id)).unwrap()
                    });
                }
                _ => {
                    both(paths, |path| clear_all_at(path).unwrap());
                }
            }
        }
    }

    #[test]
    fn claim_replays_the_original_without_consuming_a_later_draft_or_writing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, with_draft("d1", 1), 200);
        let original = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        record_at(&path, with_draft("d2", 2), 200);
        let before = std::fs::read(&path).unwrap();
        let generation = lock_cache(&CACHE).generation(&path);
        let replay = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        assert_eq!(replay.answers[0].user_input, original.answers[0].user_input);
        assert_eq!(replay.claimed_by.as_deref(), Some("r1"));
        assert_eq!(stored_draft(&path, "d2").unwrap().claimed_by, None);
        assert_eq!(lock_cache(&CACHE).generation(&path), generation);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn claim_skips_inexact_keys_and_preserves_the_entire_draft() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut expected = draft_of(Some("sid:a"), "f", "typed");
        expected.answers[0].selected_options.push("yes".into());
        expected.answers[0].images.push("/p/shot.png".into());
        expected.answers[0].files.push("/p/spec.md".into());
        expected
            .annotations
            .push(crate::annotations::UserAnnotation {
                quote: "scope".into(),
                note: "clarify".into(),
            });
        expected.attachment_annotations.push(
            serde_json::from_value(serde_json::json!({
                "kind": "text", "target": {"kind": "linkedFile", "path": "/p/spec.md"},
                "entries": [{"quote": "deadline", "note": "extend"}]
            }))
            .unwrap(),
        );
        let mut exact = cancel_entry("match", 1);
        exact.draft = Some(expected.clone());
        record_at(&path, exact, 200);
        let mut keyless = draft_of(Some("sid:a"), "f", "missing key");
        keyless.key = None;
        for (id, draft) in [
            ("missing", keyless),
            ("anonymous", draft_of(None, "f", "no session")),
            ("session", draft_of(Some("sid:ab"), "f", "wrong session")),
            ("question", draft_of(Some("sid:a"), "ff", "wrong question")),
        ] {
            let mut other = cancel_entry(id, 2);
            other.draft = Some(draft);
            record_at(&path, other, 200);
        }

        let claimed = claim_draft_at(&path, "sid:a", "f", "r").unwrap();
        expected.claimed_by = Some("r".into());
        for draft in [claimed, stored_draft(&path, "match").unwrap()] {
            assert_eq!(
                serde_json::to_value(draft).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
        }
        assert!(claim_draft_at(&path, "sid:a", "f", "next").is_none());
    }

    #[test]
    fn a_draft_only_goes_back_to_the_same_session_and_the_same_question() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("gone", 1), 200);
        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "x")
        ));
        record_at(&path, cancel_entry("anonymous", 2), 200);
        assert!(attach_draft_at(
            &path,
            "anonymous",
            draft_of(None, "g", "y")
        ));

        assert!(
            claim_draft_at(&path, "sid:b", "f", "r").is_none(),
            "another session"
        );
        assert!(
            claim_draft_at(&path, "sid:a", "g", "r").is_none(),
            "another question"
        );
        assert!(
            claim_draft_at(&path, "mcp:a", "f", "r").is_none(),
            "another kind of session key"
        );
        assert!(
            claim_draft_at(&path, "", "g", "r").is_none(),
            "a draft without a session key is never handed out"
        );
        assert_eq!(stored_draft(&path, "gone").unwrap().claimed_by, None);
        assert_eq!(stored_draft(&path, "anonymous").unwrap().claimed_by, None);

        assert!(claim_draft_at(&path, "sid:a", "f", "r").is_some());
    }

    #[test]
    fn a_request_never_takes_the_draft_of_its_own_entry() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("r", 1), 200);
        assert!(attach_draft_at(
            &path,
            "r",
            draft_of(Some("sid:a"), "f", "x")
        ));

        assert!(claim_draft_at(&path, "sid:a", "f", "r").is_none());
        record_at(&path, with_draft("other", 2), 200);
        let older = claim_draft_at(&path, "sid:a", "f", "other").unwrap();
        assert_eq!(older.answers[0].user_input.as_deref(), Some("x"));
        assert_eq!(stored_draft(&path, "other").unwrap().claimed_by, None);
    }

    #[test]
    fn claim_invalidates_both_caches_and_a_miss_sees_the_next_external_append() {
        use std::io::Write;
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, with_draft("d", 1), 200);
        let before = snapshot_for_window(&path);
        assert!(lock_writer_index().contains_key(&path));
        let generation = lock_cache(&CACHE).generation(&path);
        claim_draft_at(&path, "sid:a", "f", "r").unwrap();
        assert_eq!(lock_cache(&CACHE).generation(&path), generation + 1);
        assert!(!lock_writer_index().contains_key(&path));
        assert!(!lock_cache(&CACHE).snapshots.contains_key(&path));
        let after = snapshot_for_window(&path);
        assert_ne!(before.revision, after.revision);
        assert_eq!(before.entries[0].draft.as_ref().unwrap().claimed_by, None);
        assert_eq!(
            after.entries[0]
                .draft
                .as_ref()
                .unwrap()
                .claimed_by
                .as_deref(),
            Some("r")
        );
        assert_eq!(
            entry_by_id_at(&path, "d")
                .unwrap()
                .draft
                .unwrap()
                .claimed_by
                .as_deref(),
            Some("r")
        );

        record_at(&path, entry("later", "/p", 2), 200);
        assert_eq!(count_at(&path), 2);
        let bytes = std::fs::read(&path).unwrap();
        let generation = lock_cache(&CACHE).generation(&path);
        assert!(claim_draft_at(&path, "sid:a", "f", "next").is_none());
        assert_eq!(lock_cache(&CACHE).generation(&path), generation);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(
            file,
            "{}",
            serde_json::to_string(&with_draft("external", 3)).unwrap()
        )
        .unwrap();
        drop(file);
        let next = claim_draft_at(&path, "sid:a", "f", "next").unwrap();
        assert_eq!(next.answers[0].user_input.as_deref(), Some("external"));
        assert_eq!(count_at(&path), 3);
    }

    /// Drafts follow the history's own capacity and deletion rules (spec D8): no second store.
    #[test]
    fn the_draft_goes_with_its_entry_when_history_is_trimmed_or_deleted() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for (id, ts) in [("a", 1), ("b", 2), ("c", 3)] {
            record_at(&path, cancel_entry(id, ts), 200);
            assert!(attach_draft_at(&path, id, draft_of(Some("sid:a"), "f", id)));
        }

        assert_eq!(trim_at(&path, 2).unwrap(), 2);
        assert!(stored_draft(&path, "a").is_none());
        assert_eq!(delete_ids_at(&path, &["b".to_string()]).unwrap(), 1);
        assert!(stored_draft(&path, "b").is_none());

        let left = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        assert_eq!(left.answers[0].user_input.as_deref(), Some("c"));
        assert!(claim_draft_at(&path, "sid:a", "f", "r2").is_none());
    }

    /// `--show-last`, the session's recent answers and iOS history read `Send` entries only, so a
    /// draft on a cancel entry can never be mistaken for something the user sent.
    #[test]
    fn a_draft_never_shows_up_as_a_sent_exchange() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut gone = in_session(cancel_entry("gone", 1), "codex", "s1");
        gone.draft = Some(draft_of(Some("sid:s1"), "f", "typed"));
        record_at(&path, gone, 200);
        record_at(
            &path,
            in_session(entry("sent", "/p", 2), "codex", "s1"),
            200,
        );

        let recent = recent_sends_for_session_at(&path, "codex", "s1", 10);
        let ids: Vec<&str> = recent.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["sent"]);
        assert!(recent.entries.iter().all(|e| e.draft.is_none()));
    }

    #[test]
    fn read_views_share_one_parse_and_keep_timestamp_ties_in_file_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut first = in_session(entry("a", "/p", 10), "codex", "s1");
        first.message.files = vec![attachment("/tmp/report.md")];
        record_at(&path, first.clone(), 10);
        record_at(&path, entry("b", "/q", 20), 10);
        record_at(&path, entry("c", "/p", 20), 10);
        let before = PARSES.get();
        for _ in 0..2 {
            let projects = projects_at(&path);
            assert_eq!(projects.iter().find(|p| p.key == "/p").unwrap().count, 2);
            let entries = load_at(&path, None, true);
            assert_eq!(
                entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
                ["b", "c", "a"]
            );
            assert_eq!(load_at(&path, Some("/p"), false)[0].id, "c");
            assert_eq!(count_at(&path), 3);
            assert_eq!(entry_by_id_at(&path, "a").unwrap().timestamp_ms, 10);
            assert!(has_agent_origin_at(&path));
            assert_eq!(
                attachment_files_at(&path, "a").unwrap(),
                first.message.files
            );
            assert_eq!(recent_sends_for_project_at(&path, "/p", 1).total, 2);
            assert_eq!(count_sends_after_at(&path, 10, |_| true), 2);
        }
        assert_eq!(PARSES.get() - before, 1);
    }

    #[test]
    fn poisoned_history_cache_rebuilds_once_and_keeps_the_write_generation() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 10), 10);
        let cache = Mutex::new(SnapshotCache::default());
        lock_cache(&cache).generations.insert(path.clone(), 7);
        let read = || read_snapshot(&path, &mut lock_cache(&cache)).unwrap();
        let before = read();
        assert!(std::panic::catch_unwind(|| {
            let _guard = lock_cache(&cache);
            panic!("poison the test cache");
        })
        .is_err());
        assert!(cache.is_poisoned());
        let recovered = read();
        assert!(!cache.is_poisoned());
        assert!(!Arc::ptr_eq(&before, &recovered));
        assert_eq!(before.revision, recovered.revision);
        assert_eq!(recovered.entries[0].id, "a");
        assert!(Arc::ptr_eq(&recovered, &read()));
    }

    #[test]
    fn local_writes_change_the_revision_even_with_identical_metadata() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let bytes = serde_json::to_vec(&entry("a", "/p", 10)).unwrap();
        write_bytes_at(&path, &bytes).unwrap();
        let original = snapshot_for_window(&path);
        let frozen = path.metadata().unwrap();
        let generation = lock_cache(&CACHE).generation(&path);
        assert_eq!(original.revision, fingerprint(&frozen, generation).unwrap());

        write_bytes_at(&path, &bytes).unwrap();
        let next = lock_cache(&CACHE).generation(&path);
        assert_eq!(next, generation + 1);
        assert_ne!(original.revision, fingerprint(&frozen, next).unwrap());
        assert_eq!(
            snapshot_for_window(&path).revision,
            fingerprint(&path.metadata().unwrap(), next).unwrap()
        );
        clear_all_at(&path).unwrap();
        assert_eq!(lock_cache(&CACHE).generation(&path), next + 1);
    }

    #[test]
    fn writes_replace_the_snapshot_and_read_fresh_disk_state() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("original", "/p", 30), 10);
        let original = snapshot_for_window(&path);
        assert!(Arc::ptr_eq(&original, &snapshot_for_window(&path)));

        let external = serde_json::to_string(&entry("external", "/q", 10)).unwrap();
        std::fs::write(&path, format!("bad line\r\n{external}\n")).unwrap();
        let updated = snapshot_for_window(&path);
        assert_ne!(updated.revision, original.revision);
        assert_eq!(updated.entries[0].id, "external");
        assert_eq!(original.entries[0].id, "original");

        // Another writer adds a line after the last cached read.
        let later = serde_json::to_string(&entry("later", "/q", 20)).unwrap();
        std::fs::write(&path, format!("bad line\r\n{external}\n{later}\n")).unwrap();
        record_at(&path, entry("local", "/p", 5), 10);
        assert!(!lock_cache(&CACHE).snapshots.contains_key(&path));
        let local = snapshot_for_window(&path);
        assert_ne!(local.revision, updated.revision);
        assert_eq!(local.entries.len(), 3);
        assert!(local.entry("later").is_some());
        assert_eq!(trim_at(&path, 1).unwrap(), 1);
        assert_eq!(load_at(&path, None, true)[0].id, "local");
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("bad line\r\n"));
        assert_eq!(clear_all_at(&path).unwrap(), 1);
        assert_eq!(count_at(&path), 0);
        assert!(projects_at(&path).is_empty());
    }

    #[test]
    fn failed_reads_never_rewrite_a_store_from_the_cache() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("original", 30), 10);
        record_at(&path, with_draft("available", 31), 10);
        assert_eq!(count_at(&path), 2);
        assert!(lock_writer_index().contains_key(&path));
        let mut invalid = std::fs::read(&path).unwrap();
        invalid.push(0xff);
        std::fs::write(&path, &invalid).unwrap();
        assert!(claim_draft_at(&path, "sid:a", "f", "r").is_none());
        assert!(!attach_draft_at(
            &path,
            "original",
            draft_of(Some("sid:a"), "f", "x")
        ));
        assert!(super::record_at(&path, entry("new", "/p", 40), 10).is_err());
        assert!(trim_at(&path, 0).is_err());
        assert!(delete_ids_at(&path, &["original".to_string()]).is_err());
        assert!(clear_all_at(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), invalid);
    }

    #[test]
    fn agent_origin_needs_a_non_blank_agent_kind() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        assert!(!has_agent_origin_at(&path), "no history file");
        // A question typed by hand in a terminal has no Agent family.
        record_at(&path, entry("manual", "/p", 1), 200);
        assert!(!has_agent_origin_at(&path));
        let mut blank = entry("blank", "/p", 2);
        blank.agent_kind = Some("  ".to_string());
        record_at(&path, blank, 200);
        assert!(
            !has_agent_origin_at(&path),
            "a blank family is not evidence"
        );
        let mut real = entry("real", "/p", 3);
        real.agent_kind = Some("codex".to_string());
        let mut remote = real.clone();
        remote.id = "remote".into();
        remote.remote = Some(RemoteRecord {
            host_id: "other".into(),
            host_name: "Other Mac".into(),
            host_icon: None,
            outcome: RemoteOutcome::Answered,
            by: None,
            inline_assets: Vec::new(),
            attachment_thumbs: Default::default(),
        });
        record_at(&path, remote, 200);
        assert!(!has_agent_origin_at(&path));
        record_at(&path, real, 200);
        assert!(has_agent_origin_at(&path));
    }

    #[test]
    fn agent_binding_fields_roundtrip_and_legacy_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut e = entry("a", "/p", 1);
        e.agent_kind = Some("cursor".to_string());
        e.agent_session_id = Some("conversation-1".to_string());
        e.mcp_instance_id = Some("instance-1".to_string());
        record_at(&path, e, 200);
        // Legacy line without the field parses with agent_kind == None.
        record_at(&path, entry("b", "/p", 2), 200);
        let loaded = load_at(&path, Some("/p"), false);
        assert_eq!(loaded[0].agent_kind, None);
        assert_eq!(loaded[0].agent_session_id, None);
        assert_eq!(loaded[0].mcp_instance_id, None);
        assert_eq!(loaded[1].agent_kind.as_deref(), Some("cursor"));
        assert_eq!(
            loaded[1].agent_session_id.as_deref(),
            Some("conversation-1")
        );
        assert_eq!(loaded[1].mcp_instance_id.as_deref(), Some("instance-1"));
        // None is omitted from the serialized line (keeps legacy shape).
        let raw = std::fs::read_to_string(&path).unwrap();
        assert_eq!(raw.matches("agentKind").count(), 1);
        assert_eq!(raw.matches("agentSessionId").count(), 1);
        assert_eq!(raw.matches("mcpInstanceId").count(), 1);
    }

    #[test]
    fn newest_send_queries_use_exact_partitions_and_ignore_cancel() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // The id of the newest completed Send in a partition, if the partition has one.
        let newest = |sends: RecentSends| sends.entries.first().map(|entry| entry.id.clone());

        let mut first = entry("first", "/p", 1);
        first.agent_kind = Some("codex".into());
        first.agent_session_id = Some("s1".into());
        first.mcp_instance_id = Some("m1".into());
        record_at(&path, first, 200);

        let mut cancelled = entry("cancelled", "/p", 2);
        cancelled.agent_kind = Some("codex".into());
        cancelled.agent_session_id = Some("s1".into());
        cancelled.mcp_instance_id = Some("m1".into());
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);

        let mut other_session = entry("other", "/p", 3);
        other_session.agent_kind = Some("codex".into());
        other_session.agent_session_id = Some("s2".into());
        other_session.mcp_instance_id = Some("m1".into());
        record_at(&path, other_session, 200);

        assert_eq!(
            newest(recent_sends_for_session_at(&path, "codex", "s1", 1)).as_deref(),
            Some("first")
        );
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m1", "/p", 1)).as_deref(),
            Some("other")
        );
        assert_eq!(
            newest(recent_sends_for_project_at(&path, "/p", 1)).as_deref(),
            Some("other")
        );

        // Exact Agent partitions include both kind and native session id.
        assert_eq!(
            newest(recent_sends_for_session_at(&path, "cursor", "s1", 1)),
            None
        );
        assert_eq!(
            newest(recent_sends_for_session_at(&path, "codex", "missing", 1)),
            None
        );
        // MCP fallback partitions include both process instance and project.
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m1", "/other", 1)),
            None
        );
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m2", "/p", 1)),
            None
        );
        assert_eq!(
            newest(recent_sends_for_project_at(&path, "/other", 1)),
            None
        );

        // A restarted MCP process in the same project cannot see the previous instance partition.
        let mut restarted = entry("restarted", "/p", 4);
        restarted.mcp_instance_id = Some("m2".into());
        record_at(&path, restarted, 200);
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m1", "/p", 1)).as_deref(),
            Some("other")
        );
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m2", "/p", 1)).as_deref(),
            Some("restarted")
        );
    }

    #[test]
    fn recent_sends_return_newest_first_slice_and_total() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 1..=5 {
            let mut e = entry(&format!("e{i}"), "/p", i);
            e.agent_kind = Some("codex".into());
            e.agent_session_id = Some("s1".into());
            record_at(&path, e, 200);
        }
        let mut cancelled = entry("cancel", "/p", 6);
        cancelled.agent_kind = Some("codex".into());
        cancelled.agent_session_id = Some("s1".into());
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);

        let recent = recent_sends_for_session_at(&path, "codex", "s1", 2);
        assert_eq!(recent.total, 5);
        assert_eq!(recent.entries.len(), 2);
        assert_eq!(recent.entries[0].id, "e5");
        assert_eq!(recent.entries[1].id, "e4");

        let all = recent_sends_for_session_at(&path, "codex", "s1", 100);
        assert_eq!(all.total, 5);
        assert_eq!(all.entries.len(), 5);
        assert_eq!(all.entries[4].id, "e1");
    }

    fn in_session(mut entry: HistoryEntry, kind: &str, session: &str) -> HistoryEntry {
        entry.agent_kind = Some(kind.into());
        entry.agent_session_id = Some(session.into());
        entry
    }

    #[test]
    fn a_session_page_is_newest_first_exact_and_ends_at_the_cursor() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 1..=5 {
            let e = in_session(entry(&format!("e{i}"), "/p", i * 10), "codex", "s1");
            record_at(&path, e, 200);
        }
        // Not this session: another native id, another family with the same id, a cancel, and one
        // that has no Agent at all.
        record_at(
            &path,
            in_session(entry("other-id", "/p", 25), "codex", "s2"),
            200,
        );
        record_at(
            &path,
            in_session(entry("other-kind", "/p", 25), "claude", "s1"),
            200,
        );
        let mut cancelled = in_session(entry("cancelled", "/p", 35), "codex", "s1");
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);
        record_at(&path, entry("manual", "/p", 45), 200);

        let ids = |page: &SendsPage| -> Vec<String> {
            page.entries.iter().map(|e| e.id.clone()).collect()
        };

        // From "now": the two newest, and there is more.
        let first = sends_for_session_before_at(&path, "codex", "s1", i64::MAX, None, 2);
        assert_eq!(ids(&first), ["e5", "e4"]);
        assert!(first.more);

        // A cursor on a timestamp alone is exclusive: the exchange at 40 is not repeated.
        let next = sends_for_session_before_at(&path, "codex", "s1", 40, None, 2);
        assert_eq!(ids(&next), ["e3", "e2"]);
        assert!(next.more);

        // The last page holds what is left and says there is no more, however large the limit.
        let last = sends_for_session_before_at(&path, "codex", "s1", 20, None, 8);
        assert_eq!(ids(&last), ["e1"]);
        assert!(!last.more);

        // Exactly as many as asked for is not "more".
        let exact = sends_for_session_before_at(&path, "codex", "s1", 40, None, 3);
        assert_eq!(ids(&exact), ["e3", "e2", "e1"]);
        assert!(!exact.more);

        // Nothing older than the oldest, and an unknown session has nothing at all.
        let none = sends_for_session_before_at(&path, "codex", "s1", 10, None, 8);
        assert!(none.entries.is_empty() && !none.more);
        let unknown = sends_for_session_before_at(&path, "codex", "nope", i64::MAX, None, 8);
        assert!(unknown.entries.is_empty() && !unknown.more);
    }

    #[test]
    fn answers_in_the_same_millisecond_are_never_skipped_or_repeated_between_pages() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // Five exchanges share one millisecond, with one older and one newer around them.
        record_at(
            &path,
            in_session(entry("a-old", "/p", 100), "codex", "s1"),
            200,
        );
        for id in ["c", "a", "e", "b", "d"] {
            record_at(&path, in_session(entry(id, "/p", 200), "codex", "s1"), 200);
        }
        record_at(
            &path,
            in_session(entry("z-new", "/p", 300), "codex", "s1"),
            200,
        );

        let mut seen = Vec::new();
        let (mut ms, mut id) = (i64::MAX, None::<String>);
        loop {
            let page = sends_for_session_before_at(&path, "codex", "s1", ms, id.as_deref(), 2);
            for entry in &page.entries {
                seen.push(entry.id.clone());
            }
            if !page.more {
                break;
            }
            let last = page.entries.last().unwrap();
            ms = last.timestamp_ms;
            id = Some(last.id.clone());
        }
        // Newest first; inside one millisecond the larger id comes first.
        assert_eq!(seen, ["z-new", "e", "d", "c", "b", "a", "a-old"]);
    }

    #[test]
    fn trim_keeps_most_recent() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 0..5 {
            record_at(&path, entry(&format!("e{i}"), "/p", i), 3);
        }
        let loaded = load_at(&path, None, true);
        assert_eq!(loaded.len(), 3);
        // Kept e4,e3,e2 (desc).
        assert_eq!(loaded[0].id, "e4");
        assert_eq!(loaded[2].id, "e2");
    }

    #[test]
    fn limit_zero_records_nothing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 0);
        assert_eq!(read_all_at(&path).len(), 0);
    }

    #[test]
    fn limit_zero_clears_existing_but_adds_nothing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        record_at(&path, entry("b", "/p", 2), 200);
        assert_eq!(read_all_at(&path).len(), 2);
        // limit 0: the new entry is not added, and existing entries are trimmed to 0 (cleared).
        record_at(&path, entry("c", "/p", 3), 0);
        assert_eq!(read_all_at(&path).len(), 0);
    }

    #[test]
    fn filter_by_project() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p1", 1), 200);
        record_at(&path, entry("b", "/p2", 2), 200);
        assert_eq!(load_at(&path, Some("/p1"), false).len(), 1);
        assert_eq!(load_at(&path, None, true).len(), 2);
        let projects = projects_at(&path);
        assert_eq!(projects.len(), 2);
        // Most recent project first.
        assert_eq!(projects[0].key, "/p2");
    }

    #[test]
    fn delete_ids_removes_only_the_frozen_snapshot() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        record_at(&path, entry("b", "/p", 2), 200);
        let frozen = vec!["a".to_string(), "missing".to_string(), "a".to_string()];

        // A matching record arriving after the UI snapshot must survive exact-id deletion.
        record_at(&path, entry("new", "/p", 3), 200);
        assert_eq!(delete_ids_at(&path, &frozen).unwrap(), 1);
        let ids: Vec<String> = read_all_at(&path)
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(ids, vec!["b", "new"]);
    }

    #[test]
    fn delete_ids_empty_is_a_noop_and_clear_all_reports_count() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        assert_eq!(delete_ids_at(&path, &[]).unwrap(), 0);
        assert_eq!(read_all_at(&path).len(), 1);
        assert_eq!(clear_all_at(&path).unwrap(), 1);
        assert!(!path.exists());
        assert_eq!(clear_all_at(&path).unwrap(), 0);
    }

    #[test]
    fn destructive_reads_fail_closed() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        std::fs::create_dir(&path).unwrap();
        assert!(delete_ids_at(&path, &["a".to_string()]).is_err());
        assert!(path.is_dir());
        assert!(clear_all_at(&path).is_err());
        assert!(path.is_dir());
    }

    #[test]
    fn exact_delete_preserves_malformed_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let a = serde_json::to_string(&entry("a", "/p", 1)).unwrap();
        let b = serde_json::to_string(&entry("b", "/p", 2)).unwrap();
        std::fs::write(&path, format!("not json\n{a}\n{{}}\n{b}")).unwrap();

        assert_eq!(delete_ids_at(&path, &["a".to_string()]).unwrap(), 1);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("not json\n{{}}\n{b}")
        );
    }

    #[test]
    fn skips_malformed_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        std::fs::write(&path, "not json\n{}\n").unwrap();
        // Both lines fail to parse into a full entry (missing required fields) → skipped.
        assert_eq!(read_all_at(&path).len(), 0);
    }

    #[test]
    fn trim_zero_clears_all() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 0..4 {
            record_at(&path, entry(&format!("e{i}"), "/p", i), 200);
        }
        // Trimming to a positive limit keeps the most recent N.
        assert_eq!(trim_at(&path, 2).unwrap(), 2);
        assert_eq!(read_all_at(&path).len(), 2);
        // Trimming to 0 clears everything.
        assert_eq!(trim_at(&path, 0).unwrap(), 0);
        assert_eq!(read_all_at(&path).len(), 0);
    }

    fn attachment(path: &str) -> FileAttachment {
        FileAttachment {
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap().to_string(),
            size: 3,
            is_image: false,
        }
    }

    #[test]
    fn desktop_summary_uses_the_first_visible_preview_then_the_async_filename() {
        let mut e = entry("a", "/work/SampleApp", 1);
        e.message.files = vec![
            attachment("/work/**literal**.md"),
            attachment("/work/second"),
        ];
        e.questions = ["---", "## Next\n**step**", "Later"]
            .map(|text| Question::new(text.into(), vec![]))
            .into();
        e.message.text = format!("# {}", "界".repeat(101));
        assert_eq!(desktop_summary(&e), format!("{}…", "界".repeat(100)));
        e.message.text = "\n***".into();
        assert_eq!(desktop_summary(&e), "Next step");
        e.questions.clear();
        assert_eq!(desktop_summary(&e), "");
        e.r#async = true;
        assert_eq!(desktop_summary(&e), "**literal**.md");
        e.message.files[0].name.clear();
        assert_eq!(desktop_summary(&e), "");
    }

    #[test]
    fn desktop_attachment_counts_include_note_files_and_exclude_drafts() {
        let mut e = cancel_entry("a", 1);
        let mut draft = draft_of(None, "fp", "partial");
        draft.answers[0].images.push("draft.tiff".into());
        e.draft = Some(draft);
        assert!(desktop_attachments(&e).is_none());
        let mut unnamed = attachment(r"C:\dir.v1\file.TAR.Gz");
        unnamed.name.clear();
        let mut renamed = attachment("/work/original.txt");
        renamed.name = "display. Md ".into();
        e.message.files = vec![
            renamed,
            attachment(".gitignore"),
            unnamed.clone(),
            attachment("Makefile"),
            attachment("report."),
            attachment("readme.MD"),
        ];
        e.answers = vec![
            HistoryAnswer {
                images: vec![r"C:\dir.v1\photo.PNG".into(), "/work/a.png".into()],
                files: vec!["/work/dir.v1/noext".into(), "archive.TAR.XZ".into()],
                ..Default::default()
            },
            HistoryAnswer {
                files: vec!["report.md".into()],
                ..Default::default()
            },
        ];
        e.note_reply = Some(NoteReply {
            delivery: NoteDelivery::Wake,
            text: "ignored".into(),
            attachments: vec![unnamed, attachment("copy.xz")],
            annotations: vec![],
        });
        let row = HistoryListEntry::from_entry(&e);
        assert_eq!(row.note_delivery, None);
        assert_eq!(row.draft_claimed, Some(false));
        assert_eq!(
            serde_json::to_value(row.attachments).unwrap(),
            serde_json::json!({
                "question": 6, "reply": 7, "questionExts": ["md", "", "gz"],
                "replyExts": ["png", "", "xz", "md", "gz"],
            })
        );
    }

    #[test]
    fn desktop_remote_projection_keeps_metadata_and_reserves_assets_for_detail() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let remote: HistoryEntry = serde_json::from_value(serde_json::json!({
            "id": "mac:peer:a", "timestampMs": 3, "askedAtMs": 1, "project": "mac:peer:/work/SampleApp",
            "source": "Codex", "agentKind": "codex", "agentSessionId": "session",
            "sessionTitle": "Review", "mcpInstanceId": "instance", "channel": "phone",
            "deviceName": "Phone", "platform": "ios", "action": "cancel",
            "remote": {
                "hostId": "peer", "hostName": "Studio", "hostIcon": "desktopcomputer",
                "outcome": "answeredElsewhere", "by": "Tablet",
                "inlineAssets": [{"refKeys": ["diagram"], "status": "missing"}],
                "attachmentThumbs": {"image": "thumbnail"}
            }
        })).unwrap();
        record_at(&path, remote.clone(), 10);
        let list = list_projection_at(&path, &["Studio".into(), "diagram".into()]);
        assert!(list.hits_by_word.iter().all(Vec::is_empty));
        assert_eq!(
            serde_json::to_value(&list.entries[0]).unwrap(),
            serde_json::json!({
                "id": "mac:peer:a", "timestampMs": 3, "project": "mac:peer:/work/SampleApp",
                "source": "Codex", "agentKind": "codex", "agentSessionId": "session",
                "sessionTitle": "Review", "mcpInstanceId": "instance", "channel": "phone",
                "deviceName": "Phone", "platform": "ios", "action": "cancel", "summary": "",
                "remote": {
                    "hostId": "peer", "hostName": "Studio", "hostIcon": "desktopcomputer",
                    "outcome": "answeredElsewhere", "by": "Tablet"
                }
            })
        );
        let detail = entry_for_revision_at(&path, &list.revision, &remote.id);
        assert_eq!(
            serde_json::to_value(detail.entry).unwrap(),
            serde_json::to_value(remote).unwrap()
        );
    }

    #[test]
    fn desktop_search_matches_the_omitted_text_by_word_and_row_position() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut sent: HistoryEntry = serde_json::from_value(serde_json::json!({
            "id": "sent", "timestampMs": 3, "action": "send", "project": "/work/SampleApp",
            "message": {"text": "报告 CAFÉ", "files": [attachment("/hidden/Design.MD")]},
            "questions": [{"message": "部署？", "predefinedOptions": ["Unselected", "Proceed"]}],
            "answers": [{
                "selectedOptions": ["Proceed"], "userInput": "Über",
                "images": [r"C:\hidden\Chart.PNG"], "files": ["/hidden/Data.CSV"]
            }, {"selectedOptions": ["Second"], "userInput": ""}],
            "annotations": [{"quote": "quoted", "note": "ordinary"}],
            "attachmentAnnotations": [{
                "kind": "text", "target": {"kind": "linkedFile", "path": "/hidden/design.md"},
                "entries": [{"quote": "quoted", "note": "attachment-only"}]
            }]
        }))
        .unwrap();
        let mut note: HistoryEntry = serde_json::from_value(serde_json::json!({
            "id": "note", "timestampMs": 2, "action": "send", "async": true, "awayReport": true,
            "noteReply": {
                "delivery": "interject", "text": "收到报告",
                "attachments": [attachment("/hidden/Receipt.PDF")],
                "annotations": [{"quote": "quoted", "note": "Comment"}]
            }
        }))
        .unwrap();
        let mut draft: HistoryEntry = serde_json::from_value(serde_json::json!({
            "id": "draft", "timestampMs": 1, "action": "cancel",
            "draft": {
                "answers": [{"selectedOptions": ["Pause"], "userInput": "Café",
                    "images": ["/hidden/Photo.png"], "files": [r"C:\hidden\Plan.txt"]}],
                "annotations": [{"quote": "quoted", "note": "Reminder"}],
                "claimedBy": "new"
            }
        }))
        .unwrap();
        // A reply on an ordinary entry and a draft on a send have no searchable text.
        sent.note_reply.clone_from(&note.note_reply);
        sent.draft.clone_from(&draft.draft);
        note.message.text = "Status".into();
        draft.message.text = "Later".into();
        for e in [note, draft, sent] {
            record_at(&path, e, 10);
        }
        let bodies = [
            "报告 café\ndesign.md\n部署？\nproceed\nüber\nchart.png\ndata.csv\nsecond",
            "status\n收到报告\nreceipt.pdf\ncomment",
            "later\npause\ncafé\nphoto.png\nplan.txt\nreminder",
        ];
        let words = [
            " 报告 ",
            "CAFÉ",
            "   ",
            "部署",
            "design",
            "proceed",
            "ÜBER",
            "chart",
            "DATA",
            "second",
            "收到",
            "receipt",
            "comment",
            "pause",
            "photo",
            "plan",
            "reminder",
            "quoted",
            "ordinary",
            "attachment-only",
            "hidden",
            "unselected",
            "SampleApp",
            "café",
            "报",
            "proceedüber",
        ]
        .map(String::from);
        let expected: Vec<Vec<_>> = words
            .iter()
            .map(|word| {
                let term = word.trim().to_lowercase();
                (0..bodies.len())
                    .filter(|&i| !term.is_empty() && bodies[i].contains(&term))
                    .collect()
            })
            .collect();
        let list = list_projection_at(&path, &words);
        assert_eq!(list.hits_by_word, expected);
        let search = search_projection_at(&path, &list.revision, &words);
        assert!(!search.stale);
        assert_eq!(search.revision, list.revision);
        assert_eq!(search.hits_by_word, expected);
        assert_eq!(
            snapshot_for_window(&path)
                .desktop_search_bodies
                .get()
                .unwrap(),
            &bodies
        );
        assert_eq!(list.entries[0].note_delivery, None);
        assert_eq!(list.entries[0].draft_claimed, None);
        assert_eq!(list.entries[1].note_delivery, Some(NoteDelivery::Interject));
        assert!(list.entries[1].r#async && list.entries[1].away_report);
        assert_eq!(list.entries[2].draft_claimed, Some(true));
    }

    #[test]
    fn desktop_caches_are_lazy_and_stale_reads_never_cross_revisions() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut first = entry("first", "/work/SampleApp", 1);
        first.message.text = "First".into();
        record_at(&path, first, 10);
        let snap = snapshot_for_window(&path);
        assert!(snap.desktop_projection.get().is_none());
        let initial = list_projection_at(&path, &[]);
        assert_eq!(initial.revision, snap.revision);
        assert!(initial.hits_by_word.is_empty());
        let rows = snap.desktop_projection.get().unwrap();
        let empty = list_projection_at(&path, &["".into(), " \n".into()]);
        assert_eq!(empty.hits_by_word, [Vec::<usize>::new(), vec![]]);
        assert!(std::ptr::eq(
            rows,
            snapshot_for_window(&path).desktop_projection.get().unwrap()
        ));
        assert!(snap.desktop_search_bodies.get().is_none());
        let missing = entry_for_revision_at(&path, &initial.revision, "missing");
        assert_eq!(
            serde_json::to_value(missing).unwrap(),
            serde_json::json!({
                "revision": initial.revision, "stale": false, "entry": null,
            })
        );

        let words = ["first".into()];
        let matches = search_projection_at(&path, &initial.revision, &words);
        assert_eq!(matches.hits_by_word, [vec![0]]);
        record_at(&path, entry("second", "/work/SampleApp", 2), 10);
        let current = snapshot_for_window(&path);
        let stale = search_projection_at(&path, &initial.revision, &words);
        assert_eq!(
            serde_json::to_value(stale).unwrap(),
            serde_json::json!({
                "revision": current.revision, "stale": true, "hitsByWord": [],
            })
        );
        let detail = entry_for_revision_at(&path, &initial.revision, "first");
        assert!(detail.stale && detail.entry.is_none());
        assert_eq!(detail.revision, current.revision);
        assert!(current.desktop_search_bodies.get().is_none());
        assert!(current.desktop_projection.get().is_none());
        let fresh = list_projection_at(&path, &words);
        assert_eq!(fresh.revision, current.revision);
        assert_eq!(fresh.projects[0].count, 2);
        assert_eq!(fresh.hits_by_word, [vec![1]]);
        assert_eq!(snap.search_words(&words), [vec![0]]);
    }

    #[test]
    fn desktop_duplicate_ids_keep_list_positions_and_first_line_lookup() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"id":"dup","timestampMs":1,"action":"send","message":{"text":"old"}}"#,
                "\n",
                r#"{"id":"dup","timestampMs":2,"action":"send","message":{"text":"new"}}"#,
                "\n",
                r#"{"id":"tie","timestampMs":2,"action":"send","message":{"text":"new"}}"#,
            ),
        )
        .unwrap();
        let list = list_projection_at(&path, &["old".into(), "new".into()]);
        let full = load_at(&path, None, true);
        assert_eq!(
            list.entries
                .iter()
                .map(|e| (&e.id, e.timestamp_ms))
                .collect::<Vec<_>>(),
            full.iter()
                .map(|e| (&e.id, e.timestamp_ms))
                .collect::<Vec<_>>()
        );
        assert_eq!(list.hits_by_word, [vec![2], vec![0, 1]]);
        let detail = entry_for_revision_at(&path, &list.revision, "dup");
        assert!(!detail.stale);
        assert_eq!(detail.entry.as_ref().unwrap().message.text, "old");
        assert_eq!(
            serde_json::to_value(detail.entry).unwrap(),
            serde_json::to_value(entry_by_id_at(&path, "dup")).unwrap()
        );
    }

    #[test]
    fn attachment_index_follows_the_history_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // A missing file has no entries.
        assert_eq!(attachment_files_at(&path, "a"), None);

        let mut with_files = entry("a", "/p", 1);
        with_files.message.files = vec![attachment("/tmp/one.md"), attachment("/tmp/two.png")];
        record_at(&path, with_files.clone(), 200);
        record_at(&path, entry("plain", "/p", 2), 200);
        assert_eq!(
            attachment_files_at(&path, "a"),
            Some(with_files.message.files)
        );
        // An entry without attachments exists; an unknown id does not.
        assert_eq!(attachment_files_at(&path, "plain"), Some(Vec::new()));
        assert_eq!(attachment_files_at(&path, "missing"), None);

        // The cache is refreshed when the file changes.
        assert_eq!(delete_ids_at(&path, &["a".to_string()]).unwrap(), 1);
        assert_eq!(attachment_files_at(&path, "a"), None);
        assert_eq!(attachment_files_at(&path, "plain"), Some(Vec::new()));
    }

    #[cfg(unix)]
    #[test]
    fn attachment_index_notices_a_same_size_rewrite() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        assert!(attachment_files_at(&path, "a").is_some());
        // Same byte length and (on a coarse clock) the same mtime; only the rename's inode differs.
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let replacement = dir.path().join("replacement.jsonl");
        record_at(&replacement, entry("b", "/p", 1), 200);
        std::fs::rename(replacement, &path).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert_eq!(attachment_files_at(&path, "a"), None);
        assert!(attachment_files_at(&path, "b").is_some());
    }

    #[test]
    fn attachment_index_is_not_reused_for_another_file() {
        let dir = tempdir().unwrap();
        let first = dir.path().join("first.jsonl");
        let second = dir.path().join("second.jsonl");
        record_at(&first, entry("only-first", "/p", 1), 200);
        record_at(&second, entry("only-second", "/p", 1), 200);
        assert!(attachment_files_at(&first, "only-first").is_some());
        assert_eq!(attachment_files_at(&second, "only-first"), None);
        assert!(attachment_files_at(&second, "only-second").is_some());
    }

    #[test]
    fn an_entry_is_found_by_its_id_whatever_its_action() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // No file yet: nothing is found, and nothing breaks.
        assert!(entry_by_id_at(&path, "a").is_none());
        record_at(&path, entry("a", "/p", 1), 200);
        let mut cancelled = entry("b", "/p", 2);
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);
        assert_eq!(entry_by_id_at(&path, "a").unwrap().timestamp_ms, 1);
        assert_eq!(
            entry_by_id_at(&path, "b").unwrap().action,
            ChannelAction::Cancel
        );
        assert!(entry_by_id_at(&path, "missing").is_none());
        assert!(entry_by_id_at(&path, "").is_none());
    }

    #[test]
    fn sends_for_mcp_instance_before_paginates_and_skips_remote_and_cancel() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let make = |id: &str, ts: i64, mcp: Option<&str>, project: &str| {
            let mut e = entry(id, project, ts);
            e.mcp_instance_id = mcp.map(str::to_string);
            e
        };
        record_at(&path, make("e1", 100, Some("mcp-1"), "/work/app"), 200);
        record_at(&path, make("e2", 200, Some("mcp-1"), "/work/app"), 200);
        record_at(&path, make("e3", 200, Some("mcp-1"), "/work/app"), 200);
        let mut note = make("e4", 300, Some("mcp-1"), "/work/app");
        note.r#async = true;
        record_at(&path, note, 200);
        let mut cancel = make("e5", 350, Some("mcp-1"), "/work/app");
        cancel.action = ChannelAction::Cancel;
        record_at(&path, cancel, 200);
        let mut remote = make("e6", 360, Some("mcp-1"), "/work/app");
        remote.remote = Some(RemoteRecord {
            host_id: "mac-b".into(),
            host_name: "Studio".into(),
            host_icon: None,
            outcome: RemoteOutcome::Answered,
            by: None,
            inline_assets: Vec::new(),
            attachment_thumbs: Default::default(),
        });
        record_at(&path, remote, 200);
        record_at(
            &path,
            make("other-proj", 400, Some("mcp-1"), "/work/other"),
            200,
        );
        record_at(
            &path,
            make("other-mcp", 400, Some("mcp-2"), "/work/app"),
            200,
        );

        let page1 = sends_for_mcp_instance_before_at(&path, "mcp-1", "/work/app", 500, None, 2);
        let ids1: Vec<&str> = page1.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids1, vec!["e4", "e3"]);
        assert!(page1.more);

        let page2 =
            sends_for_mcp_instance_before_at(&path, "mcp-1", "/work/app", 200, Some("e3"), 2);
        let ids2: Vec<&str> = page2.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids2, vec!["e2", "e1"]);
        assert!(!page2.more);
    }

    #[test]
    fn reply_attachment_files_resolve_answers_and_drafts_by_coordinates() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut answered = entry("answered", "/work/app", 10);
        answered.answers = vec![HistoryAnswer {
            selected_options: vec![],
            user_input: Some("see files".into()),
            images: vec!["/tmp/shot.png".into()],
            files: vec!["/tmp/notes.md".into(), "/tmp/docs/".into()],
        }];
        record_at(&path, answered, 200);

        let mut cancelled = entry("cancelled", "/work/app", 20);
        cancelled.action = ChannelAction::Cancel;
        cancelled.draft = Some(HistoryDraft {
            key: None,
            answers: vec![HistoryAnswer {
                selected_options: vec![],
                user_input: None,
                images: vec!["/tmp/draft.webp".into()],
                files: vec!["/tmp/plan.txt".into()],
            }],
            annotations: vec![],
            attachment_annotations: vec![],
            claimed_by: None,
        });
        record_at(&path, cancelled, 200);

        let mut remote = entry("mac:studio:r1", "/work/app", 30);
        remote.remote = Some(RemoteRecord {
            host_id: "studio".into(),
            host_name: "Studio".into(),
            host_icon: None,
            outcome: RemoteOutcome::Answered,
            by: None,
            inline_assets: Vec::new(),
            attachment_thumbs: Default::default(),
        });
        remote.answers = vec![HistoryAnswer {
            selected_options: vec![],
            user_input: None,
            images: vec!["/tmp/should-not-expose.png".into()],
            files: vec![],
        }];
        record_at(&path, remote, 200);

        let imgs = reply_attachment_files_at(
            &path,
            "answered",
            ReplyAttachmentScope::Answer,
            ReplyAttachmentKind::Image,
            0,
        )
        .unwrap();
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].path, "/tmp/shot.png");
        assert_eq!(imgs[0].name, "shot.png");
        assert!(imgs[0].is_image);

        let files = reply_attachment_files_at(
            &path,
            "answered",
            ReplyAttachmentScope::Answer,
            ReplyAttachmentKind::File,
            0,
        )
        .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "notes.md");
        assert!(!files[0].is_image);
        assert_eq!(files[1].path, "/tmp/docs/");
        assert_eq!(files[1].name, "docs");

        let draft_imgs = reply_attachment_files_at(
            &path,
            "cancelled",
            ReplyAttachmentScope::Draft,
            ReplyAttachmentKind::Image,
            0,
        )
        .unwrap();
        assert_eq!(draft_imgs.len(), 1);
        assert_eq!(draft_imgs[0].path, "/tmp/draft.webp");

        let draft_files = reply_attachment_files_at(
            &path,
            "cancelled",
            ReplyAttachmentScope::Draft,
            ReplyAttachmentKind::File,
            0,
        )
        .unwrap();
        assert_eq!(draft_files.len(), 1);
        assert_eq!(draft_files[0].path, "/tmp/plan.txt");

        assert_eq!(
            reply_attachment_files_at(
                &path,
                "answered",
                ReplyAttachmentScope::Answer,
                ReplyAttachmentKind::Image,
                9,
            ),
            Some(vec![])
        );
        assert_eq!(
            reply_attachment_files_at(
                &path,
                "missing",
                ReplyAttachmentScope::Answer,
                ReplyAttachmentKind::Image,
                0,
            ),
            None
        );
        assert_eq!(
            reply_attachment_files_at(
                &path,
                "mac:studio:r1",
                ReplyAttachmentScope::Answer,
                ReplyAttachmentKind::Image,
                0,
            ),
            Some(vec![])
        );
    }

    #[test]
    fn warm_consecutive_appends_avoid_full_parses_and_deduplicate_without_disk_writes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let before = PARSES.get();
        for i in 0..20 {
            record_at(&path, entry(&format!("e{i}"), "/p", i), 200);
        }
        assert_eq!(PARSES.get() - before, 0);
        assert_eq!(count_at(&path), 20);

        // Duplicate id within budget does zero parses and does not grow the file.
        let len_before = path.metadata().unwrap().len();
        let parses_before = PARSES.get();
        record_at(&path, entry("e5", "/p", 999), 200);
        assert_eq!(PARSES.get() - parses_before, 0);
        assert_eq!(path.metadata().unwrap().len(), len_before);
    }

    #[test]
    fn append_separates_from_missing_trailing_newline_and_preserves_unrecognized_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let first = serde_json::to_string(&entry("first", "/p", 1)).unwrap();
        std::fs::write(&path, format!("{first}\npartial-malformed")).unwrap();

        record_at(&path, entry("second", "/p", 2), 200);
        let raw = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], "partial-malformed");
        let loaded = load_at(&path, None, true);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "second");
        assert_eq!(loaded[1].id, "first");
    }

    #[test]
    fn a_truncated_tail_survives_claim_and_append_in_either_order_then_slack_compaction() {
        const HEAD: &str = "bad head\r\n";
        const MIDDLE: &str = "not json\n";
        const TAIL: &str = "{\"id\":\"unfinished";
        let row = |i: usize| entry(&i.to_string(), "/p", i as i64);
        for claim_first in [true, false] {
            let dir = tempdir().unwrap();
            let path = dir.path().join("history.jsonl");
            let mut seed = HEAD.to_owned();
            for i in 0..100 {
                if i == 50 {
                    seed.push_str(MIDDLE);
                }
                let item = if i == 11 {
                    with_draft("11", 11)
                } else {
                    row(i)
                };
                seed.push_str(&serde_json::to_string(&item).unwrap());
                seed.push('\n');
            }
            seed.push_str(TAIL);
            std::fs::write(&path, seed).unwrap();

            let check = |first: usize, end: usize, claimed: bool| {
                let raw = read_for_update(&path).unwrap();
                let tail = if end == 100 {
                    TAIL.to_owned()
                } else {
                    format!("{TAIL}\n")
                };
                assert_eq!(
                    raw.iter()
                        .filter_map(|line| line.as_ref().err().map(String::as_str))
                        .collect::<Vec<_>>(),
                    [HEAD, MIDDLE, tail.as_str()]
                );
                let loaded = load_at(&path, None, true);
                assert_eq!(
                    loaded.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
                    (first..end)
                        .rev()
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                );
                if first <= 11 {
                    let draft = loaded[end - 1 - 11].draft.as_ref().unwrap();
                    assert_eq!(draft.claimed_by.as_deref(), claimed.then_some("r"));
                }
            };

            if !claim_first {
                record_at(&path, row(100), 100);
                check(0, 101, false);
            }
            claim_draft_at(&path, "sid:a", "f", "r").unwrap();
            let start = if claim_first { 100 } else { 101 };
            check(0, start, true);
            // A duplicate primes the writer without changing the incomplete tail.
            record_at(&path, row(99), 100);
            let before = PARSES.get();
            for i in start..110 {
                record_at(&path, row(i), 100);
            }
            assert_eq!(PARSES.get() - before, 0);
            check(0, 110, true);
            record_at(&path, row(110), 100);
            check(11, 111, true);
            for i in 111..122 {
                record_at(&path, row(i), 100);
            }
            check(22, 122, true);
        }
    }

    #[test]
    fn compaction_separates_a_new_entry_from_an_unterminated_truncated_tail() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut seed = String::new();
        for i in 0..5 {
            seed.push_str(&serde_json::to_string(&entry(&format!("e{i}"), "/p", i)).unwrap());
            seed.push('\n');
        }
        seed.push_str("{\"id\":\"unfinished");
        std::fs::write(&path, seed).unwrap();

        // limit = 5 (slack = 0): the 6th entry compacts directly through write_lines_at
        // while the truncated tail still has no trailing newline.
        record_at(&path, entry("e5", "/p", 5), 5);

        let raw = read_for_update(&path).unwrap();
        assert_eq!(
            raw.iter()
                .filter_map(|line| line.as_ref().err().map(String::as_str))
                .collect::<Vec<_>>(),
            ["{\"id\":\"unfinished\n"]
        );
        let loaded = load_at(&path, None, true);
        assert_eq!(
            loaded.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["e5", "e4", "e3", "e2", "e1"]
        );
    }

    #[test]
    fn slack_compaction_triggers_at_limit_plus_slack_plus_one_and_small_limits_stay_exact() {
        assert_eq!(compact_slack(0), 0);
        assert_eq!(compact_slack(50), 0);
        assert_eq!(compact_slack(99), 0);
        assert_eq!(compact_slack(100), 10);
        assert_eq!(compact_slack(200), 20);
        assert_eq!(compact_slack(2000), 200);
        assert_eq!(compact_slack(5000), 200);

        let dir = tempdir().unwrap();
        let small = dir.path().join("small.jsonl");
        for i in 0..10 {
            record_at(&small, entry(&format!("s{i}"), "/p", i), 5);
        }
        assert_eq!(count_at(&small), 5);

        let large = dir.path().join("large.jsonl");
        let limit = 100u32;
        let slack = compact_slack(limit as usize);
        let before = PARSES.get();
        // Up to limit + slack stays append-only with zero full parses.
        for i in 0..(limit as usize + slack) {
            record_at(&large, entry(&format!("l{i}"), "/p", i as i64), limit);
        }
        assert_eq!(PARSES.get() - before, 0);
        assert_eq!(count_at(&large), limit as usize + slack);

        // One more distinct entry crosses limit + slack and compacts back to exact limit.
        record_at(&large, entry("trigger", "/p", 9999), limit);
        assert_eq!(count_at(&large), limit as usize);
        let loaded = load_at(&large, None, true);
        assert_eq!(loaded[0].id, "trigger");
        assert_eq!(loaded.last().unwrap().id, "l11");
    }

    #[test]
    fn pre_existing_duplicate_ids_count_valid_lines_independently_for_compaction() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("dups.jsonl");
        let line = serde_json::to_string(&entry("dup", "/p", 1)).unwrap();
        std::fs::write(&path, format!("{line}\n{line}\n{line}\n")).unwrap();

        // Three valid lines with only one unique id exceed limit = 2 (slack = 0) and must compact.
        record_at(&path, entry("dup", "/p", 2), 2);
        assert_eq!(count_at(&path), 2);
    }
}
