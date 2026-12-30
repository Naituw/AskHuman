//! Inline references to an Agent session inside message text (`docs/specs/agent-refs.md`).
//!
//! A reference is an ordinary Markdown link whose target is `askhuman://agent/<kind>:<id_or_prefix>`.
//! Including `<kind>` guarantees every surface can render the right Agent logo immediately, even
//! offline or after a session has left the live registry. Surfaces that support `agent-ref` draw an
//! inline chip showing logo + status dot + live latest session title; IM channels, non-Markdown text,
//! and older peers receive plain text (`[<AgentLabel>] <title>`) with no raw URL or ID suffix.
//!
//! Shared test cases live in `ios/Fixtures/wire-v1/agent_refs.json`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::agents::registry::{AgentRecord, AgentRegistry, AgentState};
use crate::agents::session_titles::StoredTitle;
use crate::agents::AgentKind;
use crate::history::HistoryEntry;
use crate::ios::wire::{AgentView, RefView, SESSION_TITLE_MAX_CHARS};

/// The start of every inline agent session reference target.
pub const PREFIX: &str = "askhuman://agent/";
/// Shortest accepted `<id_or_prefix>` length.
pub const MIN_ID_CHARS: usize = 4;
/// Longest accepted `<id_or_prefix>` length.
pub const MAX_ID_CHARS: usize = 128;
/// Longest `<kind>` token (`"antigravity"`).
const MAX_KIND_CHARS: usize = 16;
/// Longest label [`link`] makes from a session's title.
pub const LABEL_CHARS: usize = 30;
/// Starting unique prefix length for standard / UUIDv4 session IDs.
pub const SHORT_ID_DEFAULT_CHARS: usize = 8;
/// Starting unique prefix length for UUIDv7 session IDs (`xxxxxxxx-xxxx-7xxx`).
pub const SHORT_ID_UUIDV7_CHARS: usize = 18;
/// Longest label, in bytes, the Markdown scanner reads before giving up on a bracket.
const MAX_LABEL_BYTES: usize = 500;

/// Parsed target of an inline agent session reference (`askhuman://agent/<kind>:<id_or_prefix>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgentRefTarget {
    pub kind: AgentKind,
    /// Full session ID or prefix, preserving original case.
    pub id: String,
}

impl AgentRefTarget {
    /// Canonical normalized key `"<kind>:<id>"` with lowercase `<kind>`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind.as_str(), self.id)
    }
}

/// Live or historical state of a referenced Agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentRefState {
    Working,
    Waiting,
    Idle,
    Ended,
    Gone,
}

impl AgentRefState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Idle => "idle",
            Self::Ended => "ended",
            Self::Gone => "gone",
        }
    }
}

/// Desktop IPC view of a resolved inline agent session reference (`agent_ref_states`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRefStateView {
    /// Normalized query key `"<kind>:<id_or_prefix>"` (or original input if malformed).
    pub id: String,
    /// Canonical `"<kind>:<full_session_id>"` when uniquely resolved; `None` if gone or ambiguous.
    pub resolved_id: Option<String>,
    /// Normalized lowercase agent kind, or `None` if input was malformed.
    pub agent_kind: Option<String>,
    /// Live latest session title; `None` when untitled, gone, or ambiguous.
    pub title: Option<String>,
    /// `"working" | "waiting" | "idle" | "ended" | "gone"`.
    pub state: AgentRefState,
    /// `true` when prefix matched 2+ distinct sessions of that kind (fail-closed).
    pub ambiguous: bool,
}

/// One candidate session offered by Desktop `@` mention (`agent_mention_list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMentionItem {
    pub kind: AgentKind,
    pub session_id: String,
    pub short_id: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub title: Option<String>,
    pub state: AgentRefState,
    pub parent_session_id: Option<String>,
    pub supervisor_session_id: Option<String>,
    pub spawn_label: Option<String>,
    pub cwd: Option<String>,
    pub last_activity: u64,
}

/// Strict ASCII case-insensitive match for the 7 supported agent kinds without trimming internal whitespace.
fn parse_kind_strict(raw: &str) -> Option<AgentKind> {
    if raw.eq_ignore_ascii_case("claude") {
        Some(AgentKind::Claude)
    } else if raw.eq_ignore_ascii_case("codex") {
        Some(AgentKind::Codex)
    } else if raw.eq_ignore_ascii_case("cursor") {
        Some(AgentKind::Cursor)
    } else if raw.eq_ignore_ascii_case("grok") {
        Some(AgentKind::Grok)
    } else if raw.eq_ignore_ascii_case("pi") {
        Some(AgentKind::Pi)
    } else if raw.eq_ignore_ascii_case("antigravity") {
        Some(AgentKind::Antigravity)
    } else if raw.eq_ignore_ascii_case("dsh") {
        Some(AgentKind::Dsh)
    } else {
        None
    }
}

/// Whether `id` is a valid session ID or prefix for an inline agent reference:
/// 4..=128 ASCII chars in `[A-Za-z0-9_.-]`, rejecting `..` anywhere in the string.
pub fn is_valid_id(id: &str) -> bool {
    (MIN_ID_CHARS..=MAX_ID_CHARS).contains(&id.len())
        && !id.contains("..")
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// Parse a bare `"<kind>:<id_or_prefix>"` string with strict validation.
pub fn parse_key(raw: &str) -> Option<AgentRefTarget> {
    let raw = raw.trim();
    let (kind_raw, id) = raw.split_once(':')?;
    let kind = parse_kind_strict(kind_raw)?;
    is_valid_id(id).then(|| AgentRefTarget {
        kind,
        id: id.to_string(),
    })
}

/// Build the href target for `(kind, id)`.
pub fn href(kind: AgentKind, id: &str) -> String {
    format!("{PREFIX}{}:{id}", kind.as_str())
}

/// Parse an `askhuman://agent/<kind>:<id_or_prefix>` href target.
///
/// Scheme, host, and `<kind>` match ASCII case-insensitively and `<kind>` is normalized to lowercase;
/// `<id_or_prefix>` preserves its written case.
pub fn parse_href(target: &str) -> Option<AgentRefTarget> {
    let target = target.trim();
    let head = target.get(..PREFIX.len())?;
    if !head.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let rest = &target[PREFIX.len()..];
    let (kind_raw, id) = rest.split_once(':')?;
    let kind = parse_kind_strict(kind_raw)?;
    is_valid_id(id).then(|| AgentRefTarget {
        kind,
        id: id.to_string(),
    })
}

/// Extract normalized `"<kind>:<id>"` from a bare typed target (`kind:id`), a bare
/// `askhuman://agent/<kind>:<id>` URL, or a whole Markdown link `[label](askhuman://agent/<kind>:<id>)`.
///
/// Returns `None` for bare prefixes without a kind, short CLI shorthands (< 4 chars), surrounding
/// prose, multiple links, or non-agent URLs so callers fall back to their existing parsing.
pub fn target_of_reference(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(parsed) = parse_href(raw) {
        return Some(parsed.key());
    }
    if let Some(parsed) = parse_key(raw) {
        return Some(parsed.key());
    }
    let [only] = find_spans(raw).try_into().ok()?;
    (only.range == (0..raw.len())).then(|| only.target.key())
}

/// Whether `id` is a hyphenated RFC 9562 UUIDv7 (`xxxxxxxx-xxxx-7xxx-yxxx-xxxxxxxxxxxx`).
pub fn is_uuid_v7(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && b[14] == b'7'
        && matches!(b[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
        && b.iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) || c.is_ascii_hexdigit())
}

/// Compute a UUIDv7-aware shortest unique prefix for `session_id` among `peers_of_same_kind`.
///
/// - Standard / UUIDv4 IDs start at 8 chars.
/// - UUIDv7 IDs start at 18 chars (`xxxxxxxx-xxxx-7xxx`) so concurrent spawns in the same ~65s
///   bucket do not collide.
/// - Extends 1 character at a time while colliding with any other distinct peer ID of the same kind.
pub fn short_id<'a>(
    session_id: &'a str,
    peers_of_same_kind: impl IntoIterator<Item = &'a str>,
) -> String {
    let min_len = if is_uuid_v7(session_id) {
        SHORT_ID_UUIDV7_CHARS
    } else {
        SHORT_ID_DEFAULT_CHARS
    };
    let chars: Vec<usize> = session_id
        .char_indices()
        .map(|(idx, _)| idx)
        .chain(std::iter::once(session_id.len()))
        .collect();
    let total_chars = chars.len() - 1;
    if total_chars <= min_len {
        return session_id.to_string();
    }
    let others: Vec<&str> = peers_of_same_kind
        .into_iter()
        .filter(|&other| other != session_id && !other.is_empty())
        .collect();
    let mut len = min_len;
    while len < total_chars {
        let candidate = &session_id[..chars[len]];
        if others.iter().any(|other| other.starts_with(candidate)) {
            len += 1;
        } else {
            break;
        }
    }
    session_id[..chars[len]].to_string()
}

/// Sanitize a session's title as a Markdown link label: single line, syntax-breaking characters
/// neutralized, capped at [`LABEL_CHARS`] (30) Unicode scalar values, defaulting to `"session"`.
pub fn label_for(text: &str) -> String {
    let mut label = String::new();
    let mut chars = 0;
    let mut pending_space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            pending_space = !label.is_empty();
            continue;
        }
        if chars + usize::from(pending_space) + 1 > LABEL_CHARS {
            label.push('…');
            return label;
        }
        if pending_space {
            label.push(' ');
            chars += 1;
            pending_space = false;
        }
        label.push(match c {
            '[' => '(',
            ']' => ')',
            '\\' => '/',
            '`' => '\'',
            other => other,
        });
        chars += 1;
    }
    if label.is_empty() {
        "session".to_string()
    } else {
        label
    }
}

/// Build the ready-to-paste Markdown reference `[label](askhuman://agent/<kind>:<short_id>)`.
pub fn link(kind: AgentKind, id_or_short: &str, title: Option<&str>) -> String {
    format!(
        "[{}]({})",
        label_for(title.unwrap_or("")),
        href(kind, id_or_short)
    )
}

/// A reference found in message text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// What the author wrote between `[` and `]`, with ASCII punctuation escapes removed.
    pub label: String,
    pub target: AgentRefTarget,
    /// Byte span of the whole `[label](askhuman://agent/...)` link.
    pub range: Range<usize>,
}

struct Span {
    range: Range<usize>,
    label: Range<usize>,
    target: AgentRefTarget,
}

/// Find every inline agent session reference in `text`, in order.
/// Code spans, fenced code blocks, and images are ignored.
pub fn find(text: &str) -> Vec<Found> {
    find_spans(text)
        .into_iter()
        .map(|span| Found {
            label: unescape(&text[span.label]),
            target: span.target,
            range: span.range,
        })
        .collect()
}

/// Cheap pre-scan check so texts without `askhuman://agent/` skip full Markdown scanning.
pub fn may_contain(text: &str) -> bool {
    text.len() >= PREFIX.len()
        && text
            .as_bytes()
            .windows(PREFIX.len())
            .any(|window| window.eq_ignore_ascii_case(PREFIX.as_bytes()))
}

/// Distinct agent reference targets across `texts`, in order of first appearance.
pub fn targets_in<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<AgentRefTarget> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for text in texts {
        if !may_contain(text) {
            continue;
        }
        for reference in find(text) {
            if seen.insert(reference.target.key()) {
                out.push(reference.target);
            }
        }
    }
    out
}

/// Distinct normalized `"<kind>:<id>"` keys across `texts`, in order of first appearance.
pub fn keys_in<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    targets_in(texts).into_iter().map(|t| t.key()).collect()
}

/// Plain-text flattened representation for IM channels and legacy peers:
/// `[<AgentLabel>] <live_title>`, falling back to `[<AgentLabel>] <author_label>`, or `[<AgentLabel>]`.
pub fn plain(kind: AgentKind, author_label: &str, live_title: Option<&str>) -> String {
    let agent_label = kind.label();
    let title = live_title.and_then(clean_title_single_line).or_else(|| {
        let trimmed = author_label.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });
    match title {
        Some(title) => format!("[{agent_label}] {title}"),
        None => format!("[{agent_label}]"),
    }
}

/// Flatten all inline agent session references using `resolve_title` for live title lookup.
pub fn flatten_with<'a>(
    text: &'a str,
    mut resolve_title: impl FnMut(&AgentRefTarget) -> Option<String>,
) -> Cow<'a, str> {
    if !may_contain(text) {
        return Cow::Borrowed(text);
    }
    let found = find(text);
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for reference in found {
        out.push_str(&text[at..reference.range.start]);
        let live = resolve_title(&reference.target);
        out.push_str(&plain(
            reference.target.kind,
            &reference.label,
            live.as_deref(),
        ));
        at = reference.range.end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// Flatten all inline agent session references using author labels only (no live title lookup).
pub fn flatten(text: &str) -> Cow<'_, str> {
    flatten_with(text, |_| None)
}

/// Prefix of `text` of at most `max_chars` characters that never splits an `agent-ref` link.
pub fn prefix(text: &str, max_chars: usize) -> &str {
    let mut end = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(at, _)| at);
    if end < text.len() && may_contain(text) {
        if let Some(split) = find(text)
            .into_iter()
            .find(|reference| reference.range.start < end && end < reference.range.end)
        {
            end = split.range.start;
        }
    }
    &text[..end]
}

fn clean_title_single_line(raw: &str) -> Option<String> {
    let collapsed = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

fn clip_wire_title(raw: &str) -> Option<String> {
    let clean = clean_title_single_line(raw)?;
    if clean.chars().count() <= SESSION_TITLE_MAX_CHARS {
        return Some(clean);
    }
    let truncated: String = clean
        .chars()
        .take(SESSION_TITLE_MAX_CHARS.saturating_sub(1))
        .collect();
    Some(format!("{}…", truncated.trim_end()))
}

fn unescape(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(char::is_ascii_punctuation) {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

fn find_spans(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start {
            if let Some(end) = fenced_block_end(text, i) {
                i = end;
                continue;
            }
        }
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => i = code_span_end(bytes, i),
            b'[' if i > 0 && bytes[i - 1] == b'!' => i += 1,
            b'[' => match reference_at(text, i) {
                Some(span) => {
                    i = span.range.end;
                    spans.push(span);
                }
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    spans
}

fn fenced_block_end(text: &str, start: usize) -> Option<usize> {
    let line = &text[start..];
    let indent = line.bytes().take_while(|&byte| byte == b' ').count();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let marker = rest
        .bytes()
        .next()
        .filter(|&byte| byte == b'`' || byte == b'~')?;
    let length = rest.bytes().take_while(|&byte| byte == marker).count();
    if length < 3 {
        return None;
    }
    let mut position = start + line.find('\n').map_or(line.len(), |newline| newline + 1);
    while position < text.len() {
        let next = text[position..]
            .find('\n')
            .map_or(text.len(), |newline| position + newline + 1);
        let candidate = text[position..next].trim_start_matches(' ');
        let run = candidate.bytes().take_while(|&byte| byte == marker).count();
        if run >= length && candidate[run..].trim().is_empty() {
            return Some(next);
        }
        position = next;
    }
    Some(text.len())
}

fn code_span_end(bytes: &[u8], start: usize) -> usize {
    let length = bytes[start..]
        .iter()
        .take_while(|&&byte| byte == b'`')
        .count();
    let mut i = start + length;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let run = bytes[i..].iter().take_while(|&&byte| byte == b'`').count();
        if run == length {
            return i + run;
        }
        i += run;
    }
    start + length
}

fn reference_at(text: &str, open: usize) -> Option<Span> {
    let bytes = text.as_bytes();
    let mut i = open + 1;
    let label_start = i;
    loop {
        if i - label_start > MAX_LABEL_BYTES {
            return None;
        }
        match *bytes.get(i)? {
            b'\\' => i += 2,
            b']' => break,
            b'[' | b'\n' => return None,
            _ => i += 1,
        }
    }
    let label = label_start..i;
    i += 1;
    if *bytes.get(i)? != b'(' {
        return None;
    }
    i += 1;
    let target_start = i;
    let reach = bytes
        .len()
        .min(target_start + PREFIX.len() + MAX_KIND_CHARS + 1 + MAX_ID_CHARS + 16);
    let close = bytes[target_start..reach]
        .iter()
        .position(|&byte| byte == b')')?
        + target_start;
    let target = parse_href(&text[target_start..close])?;
    Some(Span {
        range: open..close + 1,
        label,
        target,
    })
}

// ---------------------------------------------------------------- resolution & pinning

#[derive(Debug, Clone)]
struct SessionEntry {
    kind: AgentKind,
    session_id: String,
    state: AgentRefState,
    explicit_title: Option<String>,
    observed_title: Option<String>,
    spawn_label: Option<String>,
    historical_title: Option<(i64, String)>,
    parent_session_id: Option<String>,
    supervisor_session_id: Option<String>,
    cwd: Option<String>,
    last_activity: u64,
    in_registry: bool,
}

impl SessionEntry {
    fn effective_title(&self) -> Option<String> {
        self.explicit_title
            .as_deref()
            .or(self.observed_title.as_deref())
            .or(self.spawn_label.as_deref())
            .or_else(|| self.historical_title.as_ref().map(|(_, t)| t.as_str()))
            .and_then(clean_title_single_line)
    }
}

/// Snapshot of known sessions across `AgentRegistry`, `session_titles.json`, and `history.jsonl`
/// (or a paired remote Mac's `AgentView` list) used to resolve prefixes fail-closed.
#[derive(Debug, Default)]
pub struct ResolutionIndex {
    entries: HashMap<(AgentKind, String), SessionEntry>,
}

impl ResolutionIndex {
    /// Build an index from local `AgentRegistry` records, live waiting session IDs, explicit titles,
    /// and recent own history entries.
    pub fn from_local(
        records: &[AgentRecord],
        waiting_session_ids: &HashSet<String>,
        explicit_titles: &[StoredTitle],
        history_entries: &[HistoryEntry],
    ) -> Self {
        let mut index = Self::default();
        for rec in records {
            if rec.session_id.trim().is_empty() {
                continue;
            }
            let state = match rec.state {
                AgentState::Ended => AgentRefState::Ended,
                _ if waiting_session_ids.contains(&rec.session_id) => AgentRefState::Waiting,
                AgentState::Idle => AgentRefState::Idle,
                AgentState::Working => AgentRefState::Working,
            };
            index.entries.insert(
                (rec.kind, rec.session_id.clone()),
                SessionEntry {
                    kind: rec.kind,
                    session_id: rec.session_id.clone(),
                    state,
                    explicit_title: rec
                        .explicit_title
                        .as_deref()
                        .and_then(clean_title_single_line),
                    observed_title: rec.title.as_deref().and_then(clean_title_single_line),
                    spawn_label: rec.spawn_label.as_deref().and_then(clean_title_single_line),
                    historical_title: None,
                    parent_session_id: rec.parent_session_id.clone(),
                    supervisor_session_id: rec.supervisor_session_id.clone(),
                    cwd: rec.cwd.clone(),
                    last_activity: rec.last_activity,
                    in_registry: true,
                },
            );
        }
        // `session-titles.json` is the authoritative explicit-title store; it overrides registry
        // fields when present and keeps recently titled sessions resolvable after registry eviction.
        for stored in explicit_titles {
            let sid = stored.session_id.trim();
            if sid.is_empty() {
                continue;
            }
            let title = clean_title_single_line(&stored.title);
            index
                .entries
                .entry((stored.kind, sid.to_string()))
                .and_modify(|entry| {
                    if title.is_some() {
                        entry.explicit_title = title.clone();
                    }
                })
                .or_insert_with(|| SessionEntry {
                    kind: stored.kind,
                    session_id: sid.to_string(),
                    state: AgentRefState::Gone,
                    explicit_title: title,
                    observed_title: None,
                    spawn_label: None,
                    historical_title: None,
                    parent_session_id: None,
                    supervisor_session_id: None,
                    cwd: None,
                    last_activity: stored.updated_at_ms / 1000,
                    in_registry: false,
                });
        }
        for h in history_entries {
            if !crate::history::is_own(h) {
                continue;
            }
            let Some(kind) = h.agent_kind.as_deref().and_then(AgentKind::parse) else {
                continue;
            };
            let Some(sid) = h
                .agent_session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let hist_title = h.session_title.as_deref().and_then(clean_title_single_line);
            index
                .entries
                .entry((kind, sid.to_string()))
                .and_modify(|entry| {
                    if let Some(title) = hist_title.as_ref() {
                        let newer = entry
                            .historical_title
                            .as_ref()
                            .is_none_or(|(ts, _)| h.timestamp_ms >= *ts);
                        if newer {
                            entry.historical_title = Some((h.timestamp_ms, title.clone()));
                        }
                    }
                })
                .or_insert_with(|| SessionEntry {
                    kind,
                    session_id: sid.to_string(),
                    state: AgentRefState::Gone,
                    explicit_title: None,
                    observed_title: None,
                    spawn_label: None,
                    historical_title: hist_title.map(|t| (h.timestamp_ms, t)),
                    parent_session_id: None,
                    supervisor_session_id: None,
                    cwd: None,
                    last_activity: u64::try_from(h.timestamp_ms.max(0)).unwrap_or(0) / 1000,
                    in_registry: false,
                });
        }
        index
    }

    /// Load a local index directly from disk (`agents.json` + `session-titles.json` + `history.jsonl`).
    /// Used when resolving outside the daemon or as a fallback when the daemon is not running.
    pub fn load_local_from_disk() -> Self {
        let records = AgentRegistry::read_persisted_records();
        let explicit = crate::agents::session_titles::entries_snapshot();
        let history = crate::history::load(None, true);
        Self::from_local(&records, &HashSet::new(), &explicit, &history)
    }

    /// Build an index from a paired remote Mac's live `AgentView` snapshot.
    pub fn from_remote_agents(views: &[AgentView]) -> Self {
        let mut index = Self::default();
        for view in views {
            let Some(kind) = AgentKind::parse(&view.kind) else {
                continue;
            };
            let sid = view.session_id.trim();
            if sid.is_empty() {
                continue;
            }
            let state = match view.state.as_str() {
                "ended" => AgentRefState::Ended,
                "waiting" => AgentRefState::Waiting,
                "idle" => AgentRefState::Idle,
                _ => AgentRefState::Working,
            };
            index.entries.insert(
                (kind, sid.to_string()),
                SessionEntry {
                    kind,
                    session_id: sid.to_string(),
                    state,
                    explicit_title: None,
                    observed_title: clean_title_single_line(&view.title),
                    spawn_label: view
                        .spawn_label
                        .as_deref()
                        .and_then(clean_title_single_line),
                    historical_title: None,
                    parent_session_id: view.parent_session_id.clone(),
                    supervisor_session_id: view.supervisor_session_id.clone(),
                    cwd: view.cwd.clone(),
                    last_activity: u64::try_from(view.last_activity_at.max(0)).unwrap_or(0) / 1000,
                    in_registry: true,
                },
            );
        }
        index
    }

    /// Resolve one parsed target against this index, fail-closed on ambiguous prefixes.
    pub fn resolve_target(&self, target: &AgentRefTarget) -> AgentRefStateView {
        let key = target.key();
        // Exact full-ID match wins unconditionally over prefix matches.
        if let Some(entry) = self.entries.get(&(target.kind, target.id.clone())) {
            return AgentRefStateView {
                id: key,
                resolved_id: Some(format!("{}:{}", entry.kind.as_str(), entry.session_id)),
                agent_kind: Some(entry.kind.as_str().to_string()),
                title: entry.effective_title(),
                state: entry.state,
                ambiguous: false,
            };
        }
        let matches: Vec<&SessionEntry> = self
            .entries
            .values()
            .filter(|entry| {
                entry.kind == target.kind && entry.session_id.starts_with(target.id.as_str())
            })
            .collect();
        match matches.as_slice() {
            [] => AgentRefStateView {
                id: key,
                resolved_id: None,
                agent_kind: Some(target.kind.as_str().to_string()),
                title: None,
                state: AgentRefState::Gone,
                ambiguous: false,
            },
            [only] => AgentRefStateView {
                id: key,
                resolved_id: Some(format!("{}:{}", only.kind.as_str(), only.session_id)),
                agent_kind: Some(only.kind.as_str().to_string()),
                title: only.effective_title(),
                state: only.state,
                ambiguous: false,
            },
            _ => AgentRefStateView {
                id: key,
                resolved_id: None,
                agent_kind: Some(target.kind.as_str().to_string()),
                title: None,
                state: AgentRefState::Gone,
                ambiguous: true,
            },
        }
    }

    /// Resolve one raw `"<kind>:<id>"` string for Desktop `agent_ref_states`.
    pub fn resolve_raw(&self, raw: &str) -> AgentRefStateView {
        match parse_key(raw) {
            Some(target) => self.resolve_target(&target),
            None => AgentRefStateView {
                id: raw.to_string(),
                resolved_id: None,
                agent_kind: None,
                title: None,
                state: AgentRefState::Gone,
                ambiguous: false,
            },
        }
    }

    /// Resolve a target into a wire [`RefView`] with canonical `resolved_id` pinned and title clipped.
    pub fn resolve_wire_ref(&self, target: &AgentRefTarget) -> RefView {
        let resolved = self.resolve_target(target);
        RefView {
            kind: "agent".to_string(),
            id: resolved.id,
            state: resolved.state.as_str().to_string(),
            project: None,
            resolved_id: resolved.resolved_id,
            agent_kind: resolved.agent_kind,
            title: resolved.title.as_deref().and_then(clip_wire_title),
            ambiguous: resolved.ambiguous,
        }
    }

    /// Look up the live latest title for plain-text flattening. Returns `None` if gone, untitled,
    /// or ambiguous so flattening falls back to the author's `[label]`.
    pub fn live_title(&self, target: &AgentRefTarget) -> Option<String> {
        let resolved = self.resolve_target(target);
        (!resolved.ambiguous).then_some(resolved.title).flatten()
    }

    /// Build the candidate list for Desktop `@` mention (registry sessions only, newest first).
    pub fn mention_items(&self) -> Vec<AgentMentionItem> {
        let mut peers_by_kind: HashMap<AgentKind, Vec<&str>> = HashMap::new();
        for entry in self.entries.values() {
            peers_by_kind
                .entry(entry.kind)
                .or_default()
                .push(entry.session_id.as_str());
        }
        let mut items: Vec<AgentMentionItem> = self
            .entries
            .values()
            .filter(|entry| entry.in_registry && entry.state != AgentRefState::Gone)
            .map(|entry| {
                let peers = peers_by_kind
                    .get(&entry.kind)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let short = short_id(&entry.session_id, peers.iter().copied());
                let title = entry.effective_title();
                let reference = link(entry.kind, &short, title.as_deref());
                AgentMentionItem {
                    kind: entry.kind,
                    session_id: entry.session_id.clone(),
                    short_id: short,
                    reference,
                    title,
                    state: entry.state,
                    parent_session_id: entry.parent_session_id.clone(),
                    supervisor_session_id: entry.supervisor_session_id.clone(),
                    spawn_label: entry.spawn_label.clone(),
                    cwd: entry.cwd.clone(),
                    last_activity: entry.last_activity,
                }
            })
            .collect();
        items.sort_by(|a, b| {
            b.last_activity
                .cmp(&a.last_activity)
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ChannelAction, MessagePrompt};
    use serde_json::Value;

    fn fixture() -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ios/Fixtures/wire-v1/agent_refs.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn shared_fixture_hrefs() {
        for case in fixture()["hrefs"].as_array().unwrap() {
            let href = case["href"].as_str().unwrap();
            let parsed = parse_href(href);
            match case["key"].as_str() {
                Some(expected_key) => {
                    let parsed = parsed
                        .unwrap_or_else(|| panic!("expected valid href {href:?}: {}", case["why"]));
                    assert_eq!(parsed.kind.as_str(), case["kind"].as_str().unwrap());
                    assert_eq!(parsed.id, case["id"].as_str().unwrap());
                    assert_eq!(parsed.key(), expected_key);
                }
                None => assert!(
                    parsed.is_none(),
                    "expected invalid href {href:?} ({}), got {parsed:?}",
                    case["why"]
                ),
            }
        }
    }

    #[test]
    fn shared_fixture_short_ids() {
        for case in fixture()["shortIds"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let peers: Vec<&str> = case["peers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(
                short_id(id, peers),
                case["short"].as_str().unwrap(),
                "{id:?}: {}",
                case["why"]
            );
        }
    }

    #[test]
    fn shared_fixture_labels() {
        for case in fixture()["labels"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            assert_eq!(label_for(text), case["label"].as_str().unwrap(), "{text:?}");
        }
    }

    #[test]
    fn shared_fixture_flatten() {
        for case in fixture()["flatten"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            let titles = case["titles"].as_object().unwrap();
            let actual = flatten_with(text, |target| {
                titles
                    .get(&target.key())
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            assert_eq!(actual, case["plain"].as_str().unwrap(), "{}", case["why"]);
        }
    }

    #[test]
    fn shared_fixture_targets() {
        for case in fixture()["targets"].as_array().unwrap() {
            let raw = case["raw"].as_str().unwrap();
            assert_eq!(
                target_of_reference(raw).as_deref(),
                case["target"].as_str(),
                "{raw:?}: {}",
                case["why"]
            );
        }
    }

    #[test]
    fn uuidv7_detection_checks_version_and_variant() {
        assert!(is_uuid_v7("0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b"));
        assert!(is_uuid_v7("0195A1B2-3C4D-7E8F-BA1B-2C3D4E5F6A7B"));
        assert!(!is_uuid_v7("a1b2c3d4-0000-4000-8000-000000000001"));
        assert!(!is_uuid_v7("0195a1b2-3c4d-7e8f-0a1b-2c3d4e5f6a7b"));
        assert!(!is_uuid_v7("0195a1b23c4d7e8f8a1b2c3d4e5f6a7b"));
    }

    #[test]
    fn a_cut_never_lands_inside_an_agent_reference() {
        let reference = link(AgentKind::Codex, "0195a1b2-3c4d-7e8f", Some("Fix bug"));
        let text = format!("ab {reference} cd");
        let start = 3;
        let end = start + reference.chars().count();
        assert_eq!(prefix(&text, 2), "ab");
        assert_eq!(prefix(&text, 3), "ab ");
        for inside in start + 1..end {
            assert_eq!(prefix(&text, inside), "ab ", "cut at {inside}");
        }
        assert_eq!(prefix(&text, end), format!("ab {reference}"));
        assert_eq!(prefix(&text, 1_000), text);
    }

    #[test]
    fn keys_in_dedupes_preserving_first_appearance_and_normalizes_kind() {
        let texts = [
            "first [A](askhuman://agent/Codex:1111aaaa) then [B](askhuman://agent/claude:2222bbbb)",
            "repeat [A2](askhuman://agent/codex:1111aaaa) and `[C](askhuman://agent/pi:3333cccc)`",
        ];
        assert_eq!(keys_in(texts), ["codex:1111aaaa", "claude:2222bbbb"]);
    }

    fn sample_record(kind: AgentKind, session_id: &str, state: AgentState) -> AgentRecord {
        serde_json::from_value(serde_json::json!({
            "kind": kind.as_str(),
            "sessionId": session_id,
            "state": state,
            "startedAt": 100,
            "lastActivity": 200
        }))
        .unwrap()
    }

    fn sample_history(
        kind: &str,
        session_id: &str,
        title: Option<&str>,
        timestamp_ms: i64,
    ) -> HistoryEntry {
        HistoryEntry {
            winner_device: None,
            device_name: None,
            platform: None,
            id: format!("h-{session_id}-{timestamp_ms}"),
            timestamp_ms,
            asked_at_ms: None,
            project: "/work/app".into(),
            source: "Codex".into(),
            agent_kind: Some(kind.into()),
            agent_session_id: Some(session_id.into()),
            session_title: title.map(str::to_string),
            mcp_instance_id: None,
            channel: "popup".into(),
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
    fn resolution_supports_exact_unique_prefix_ambiguous_fail_closed_and_title_precedence() {
        let mut working = sample_record(
            AgentKind::Codex,
            "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
            AgentState::Working,
        );
        working.title = Some("Observed title".into());
        working.spawn_label = Some("Spawn label".into());

        let mut waiting = sample_record(AgentKind::Claude, "aaaa1111-full", AgentState::Working);
        waiting.spawn_label = Some("Child task".into());

        let mut ended = sample_record(AgentKind::Pi, "bbbb2222-full", AgentState::Ended);
        ended.title = Some("Finished work".into());

        // Two distinct Cursor sessions sharing prefix "cccc".
        let amb1 = sample_record(AgentKind::Cursor, "cccc1111-first", AgentState::Idle);
        let amb2 = sample_record(AgentKind::Cursor, "cccc2222-second", AgentState::Working);

        // Exact ID that is also a prefix of another session.
        let exact_short = sample_record(AgentKind::Grok, "dddd1111", AgentState::Idle);
        let exact_long = sample_record(AgentKind::Grok, "dddd11119999", AgentState::Working);

        let waiting_set = HashSet::from(["aaaa1111-full".to_string()]);
        let explicit = vec![
            StoredTitle {
                kind: AgentKind::Codex,
                session_id: "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b".into(),
                title: "Explicit title".into(),
                updated_at_ms: 500_000,
            },
            StoredTitle {
                kind: AgentKind::Antigravity,
                session_id: "eeee3333-evicted".into(),
                title: "Evicted titled session".into(),
                updated_at_ms: 400_000,
            },
        ];
        let history = vec![
            sample_history("dsh", "ffff4444-hist", Some("Older title"), 1_000),
            sample_history("dsh", "ffff4444-hist", Some("Newer history title"), 2_000),
        ];

        let index = ResolutionIndex::from_local(
            &[working, waiting, ended, amb1, amb2, exact_short, exact_long],
            &waiting_set,
            &explicit,
            &history,
        );

        // 1. Unique UUIDv7 prefix resolves and pins canonical ID; explicit title wins over observed & spawnLabel.
        let r = index.resolve_raw("codex:0195a1b2-3c4d-7e8f");
        assert_eq!(
            r.resolved_id.as_deref(),
            Some("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b")
        );
        assert_eq!(r.title.as_deref(), Some("Explicit title"));
        assert_eq!(r.state, AgentRefState::Working);
        assert!(!r.ambiguous);

        // 2. Waiting state + spawnLabel fallback when explicit and observed titles are absent.
        let r = index.resolve_raw("claude:aaaa1111");
        assert_eq!(r.resolved_id.as_deref(), Some("claude:aaaa1111-full"));
        assert_eq!(r.title.as_deref(), Some("Child task"));
        assert_eq!(r.state, AgentRefState::Waiting);
        assert!(!r.ambiguous);

        // 3. Ended session stays `ended` with observed title.
        let r = index.resolve_raw("pi:bbbb2222");
        assert_eq!(r.resolved_id.as_deref(), Some("pi:bbbb2222-full"));
        assert_eq!(r.title.as_deref(), Some("Finished work"));
        assert_eq!(r.state, AgentRefState::Ended);

        // 4. Ambiguous prefix fails closed.
        let r = index.resolve_raw("cursor:cccc");
        assert_eq!(r.resolved_id, None);
        assert_eq!(r.title, None);
        assert_eq!(r.state, AgentRefState::Gone);
        assert!(r.ambiguous);
        assert_eq!(r.agent_kind.as_deref(), Some("cursor"));

        // 5. Exact ID beats longer prefix-sharing peer.
        let r = index.resolve_raw("grok:dddd1111");
        assert_eq!(r.resolved_id.as_deref(), Some("grok:dddd1111"));
        assert_eq!(r.state, AgentRefState::Idle);
        assert!(!r.ambiguous);

        // 6. Evicted session in session_titles.json resolves canonical ID + title with state `gone`.
        let r = index.resolve_raw("antigravity:eeee3333");
        assert_eq!(
            r.resolved_id.as_deref(),
            Some("antigravity:eeee3333-evicted")
        );
        assert_eq!(r.title.as_deref(), Some("Evicted titled session"));
        assert_eq!(r.state, AgentRefState::Gone);
        assert!(!r.ambiguous);

        // 7. Evicted session in history.jsonl resolves canonical ID + newest history title with state `gone`.
        let r = index.resolve_raw("dsh:ffff4444");
        assert_eq!(r.resolved_id.as_deref(), Some("dsh:ffff4444-hist"));
        assert_eq!(r.title.as_deref(), Some("Newer history title"));
        assert_eq!(r.state, AgentRefState::Gone);
        assert!(!r.ambiguous);

        // 8. Unknown session is gone and non-ambiguous.
        let r = index.resolve_raw("codex:9999dead");
        assert_eq!(r.resolved_id, None);
        assert_eq!(r.title, None);
        assert_eq!(r.state, AgentRefState::Gone);
        assert!(!r.ambiguous);
    }

    #[test]
    fn wire_ref_view_pins_resolved_id_and_omits_false_ambiguous() {
        let mut rec = sample_record(
            AgentKind::Codex,
            "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
            AgentState::Working,
        );
        rec.title = Some("Fix login test".into());
        let index = ResolutionIndex::from_local(&[rec], &HashSet::new(), &[], &[]);
        let target = parse_key("codex:0195a1b2-3c4d-7e8f").unwrap();
        let view = index.resolve_wire_ref(&target);
        assert_eq!(view.kind, "agent");
        assert_eq!(view.id, "codex:0195a1b2-3c4d-7e8f");
        assert_eq!(
            view.resolved_id.as_deref(),
            Some("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b")
        );
        assert_eq!(view.agent_kind.as_deref(), Some("codex"));
        assert_eq!(view.title.as_deref(), Some("Fix login test"));
        assert_eq!(view.state, "working");
        assert!(!view.ambiguous);
    }
}
