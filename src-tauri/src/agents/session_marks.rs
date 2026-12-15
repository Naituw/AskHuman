//! The marks a person puts on their own sessions (`~/.askhuman/state/session-marks.json`,
//! `docs/specs/session-marks.md`): one character or built-in icon, a colour and a short label,
//! shown in the corner of the Agent's avatar so that sessions of the same Agent tell apart.
//!
//! Only the person sets a mark; no Agent command reaches this store. The daemon is the single
//! writer (atomic replace under a lock) and the GUI hosts read the file directly. Marks never
//! expire. The store keeps the [`Vocab::max_entries`] most recently written ones.
//!
//! The same file also holds a copy of the marks other Macs put on their own sessions (`remote`,
//! by host id): the Mac that owns a session owns its mark, and the daemon replaces a host's copy
//! each time that Mac sends its table.
//!
//! What a glyph, a colour and a label may be lives in `src/lib/sessionMarkVocab.json`, which the
//! frontend reads too, and the cases in `src/lib/sessionMarkCases.json` hold both sides to the
//! same answers.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::AgentKind;
use crate::paths;

const VERSION: u32 = 1;
const VOCAB_JSON: &str = include_str!("../../../src/lib/sessionMarkVocab.json");
/// Prefix of a built-in icon glyph (`i:star`).
const ICON_PREFIX: &str = "i:";
/// The longest session id a mark is kept for; a longer one is not a conversation id of any Agent.
const MAX_SESSION_ID_CHARS: usize = 256;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vocab {
    colors: Vec<String>,
    icons: Vec<String>,
    max_label_chars: usize,
    max_entries: usize,
    emoji_ranges: Vec<(u32, u32)>,
    blocked_ranges: Vec<(u32, u32)>,
    separator_ranges: Vec<(u32, u32)>,
}

fn vocab() -> &'static Vocab {
    static CELL: OnceLock<Vocab> = OnceLock::new();
    CELL.get_or_init(|| {
        serde_json::from_str(VOCAB_JSON).expect("src/lib/sessionMarkVocab.json is valid")
    })
}

fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let n = c as u32;
    ranges.iter().any(|&(low, high)| n >= low && n <= high)
}

/// What a person put on a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    /// One character, or a built-in icon as `i:<name>`.
    pub glyph: String,
    /// One of the colour ids of the vocabulary.
    pub color: String,
    /// A short text next to the title; empty for none.
    #[serde(default)]
    pub label: String,
}

/// Why a mark was refused. The text is for the log; the editor checks its input before it asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkError {
    Session,
    Glyph,
    Color,
    Label,
    Write(String),
}

impl std::fmt::Display for MarkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MarkError::Session => f.write_str("the session id is empty or too long"),
            MarkError::Glyph => {
                f.write_str("the glyph must be one text character or a built-in icon")
            }
            MarkError::Color => f.write_str("unknown colour"),
            MarkError::Label => write!(
                f,
                "the label must be plain text of at most {} characters",
                vocab().max_label_chars
            ),
            MarkError::Write(reason) => write!(f, "cannot save the mark: {reason}"),
        }
    }
}

impl std::error::Error for MarkError {}

fn upper_one(c: char) -> String {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single.to_string(),
        // `ß` becomes two letters: keep the character as it was typed.
        _ => c.to_string(),
    }
}

/// The glyph as it is stored, or `None` when it is not one: exactly one text character (letters
/// in upper case) that is not an invisible mark, a lone combining mark or a colour emoji, or the
/// name of a built-in icon.
pub fn normalize_glyph(raw: &str) -> Option<String> {
    let vocab = vocab();
    if let Some(name) = raw.strip_prefix(ICON_PREFIX) {
        return vocab
            .icons
            .iter()
            .any(|icon| icon == name)
            .then(|| raw.to_string());
    }
    let mut chars = raw.chars();
    let only = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if in_ranges(&vocab.blocked_ranges, only) || in_ranges(&vocab.emoji_ranges, only) {
        return None;
    }
    Some(upper_one(only))
}

/// The label as it is stored (white space collapsed, may be empty), or `None` when it is too long
/// or holds an invisible mark or a colour emoji.
pub fn normalize_label(raw: &str) -> Option<String> {
    let vocab = vocab();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for c in raw.chars() {
        if in_ranges(&vocab.separator_ranges, c) {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else if in_ranges(&vocab.blocked_ranges, c) || in_ranges(&vocab.emoji_ranges, c) {
            return None;
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    let label = words.join(" ");
    (label.chars().count() <= vocab.max_label_chars).then_some(label)
}

/// The mark in its stored form, or why it is not one.
pub fn validate(raw: &Mark) -> Result<Mark, MarkError> {
    let glyph = normalize_glyph(&raw.glyph).ok_or(MarkError::Glyph)?;
    if !vocab().colors.contains(&raw.color) {
        return Err(MarkError::Color);
    }
    let label = normalize_label(&raw.label).ok_or(MarkError::Label)?;
    Ok(Mark {
        glyph,
        color: raw.color.clone(),
        label,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    glyph: String,
    color: String,
    #[serde(default)]
    label: String,
    updated_at_ms: u64,
}

impl Entry {
    fn mark(&self) -> Mark {
        Mark {
            glyph: self.glyph.clone(),
            color: self.color.clone(),
            label: self.label.clone(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Persisted {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, Entry>,
    /// What other Macs last sent of the marks on their own sessions, by host id and then
    /// `{agent}:{session id}`. A copy, never an authority: left out of the file while empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    remote: BTreeMap<String, BTreeMap<String, Entry>>,
}

fn write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The store key of a session. `None` for an id that cannot be one.
fn key(kind: AgentKind, session_id: &str) -> Option<String> {
    let id = session_id.trim();
    (!id.is_empty() && id.chars().count() <= MAX_SESSION_ID_CHARS)
        .then(|| format!("{}:{id}", kind.as_str()))
}

fn read_persisted(path: &Path) -> Persisted {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Persisted>(&text).ok())
        .unwrap_or_default()
}

/// How many times this process replaced a marks file: part of what tells a cached listing it is stale, for a file system
/// whose time stamps are too coarse to tell two writes of the same size apart.
static WRITES: AtomicU64 = AtomicU64::new(0);

fn write_persisted(path: &Path, data: &Persisted) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(data)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4()));
    fs::write(&tmp, json.as_bytes())?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    WRITES.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// Drop the entries beyond the capacity, least recently written first.
fn evict(entries: &mut BTreeMap<String, Entry>) {
    while entries.len() > vocab().max_entries {
        let Some(oldest) = entries
            .iter()
            .min_by_key(|(key, entry)| (entry.updated_at_ms, key.as_str()))
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        entries.remove(&oldest);
    }
}

#[cfg(test)]
std::thread_local! {
    static TEST_FILE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Where the marks are kept.
pub fn store_path() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_FILE.with(|slot| slot.borrow().clone()) {
        return path;
    }
    paths::session_marks_file()
}

/// Run a test closure with an isolated marks file on the current thread.
#[cfg(test)]
pub(crate) fn with_test_file<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<PathBuf>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_FILE.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_FILE.with(|slot| slot.replace(Some(path.to_path_buf())));
    let _reset = Reset(prev);
    f()
}

/// The key a session's mark is stored and sent under (`{agent}:{session id}`), for a caller that knows the session and
/// wants to look it up in a table. `None` for an id that cannot be one.
pub fn key_of(kind: AgentKind, session_id: &str) -> Option<String> {
    key(kind, session_id)
}

/// How many marks the store keeps, and so the most a table of this Mac's marks can hold. Read by the test that holds the
/// size of what is synced equal to it.
#[cfg(test)]
pub(crate) fn capacity() -> usize {
    vocab().max_entries
}

/// The mark of one session.
pub fn get(kind: AgentKind, session_id: &str) -> Option<Mark> {
    let key = key(kind, session_id)?;
    all().remove(&key)
}

/// A mark as the store lists it: the mark and when it was written, which orders the common marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMark {
    #[serde(flatten)]
    pub mark: Mark,
    pub updated_at_ms: u64,
}

/// Every mark, by `{agent}:{session id}`. An entry that is no valid mark (a hand-edited file, a
/// colour a later version dropped) is left out.
pub fn all() -> BTreeMap<String, Mark> {
    all_stored()
        .into_iter()
        .map(|(key, stored)| (key, stored.mark))
        .collect()
}

/// [`all`] with the time each mark was written.
pub fn all_stored() -> BTreeMap<String, StoredMark> {
    stored_of(read_persisted(&store_path()).entries)
}

/// The entries that are valid marks.
fn stored_of(entries: BTreeMap<String, Entry>) -> BTreeMap<String, StoredMark> {
    entries
        .into_iter()
        .filter_map(|(key, entry)| {
            validate(&entry.mark()).ok().map(|mark| {
                (
                    key,
                    StoredMark {
                        mark,
                        updated_at_ms: entry.updated_at_ms,
                    },
                )
            })
        })
        .collect()
}

/// What tells that the marks file is the one a listing was made from.
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    writes: u64,
}

struct Listing {
    stamp: Stamp,
    marks: Arc<BTreeMap<String, StoredMark>>,
}

/// [`all_stored`] for a caller that looks every few hundred milliseconds: the file is read again only when it changed
/// (its size, its time of last change, or a write by this process).
pub fn all_stored_cached() -> Arc<BTreeMap<String, StoredMark>> {
    static CACHE: Mutex<Option<Listing>> = Mutex::new(None);
    let path = store_path();
    // The stamp is taken before the file is read: a write in between makes the next look read it again.
    let meta = fs::metadata(&path).ok();
    let stamp = Stamp {
        modified: meta.as_ref().and_then(|meta| meta.modified().ok()),
        len: meta.as_ref().map_or(0, |meta| meta.len()),
        writes: WRITES.load(Ordering::SeqCst),
        path,
    };
    let mut cache = CACHE.lock().unwrap();
    if let Some(listing) = cache.as_ref().filter(|listing| listing.stamp == stamp) {
        return listing.marks.clone();
    }
    let marks = Arc::new(stored_of(read_persisted(&stamp.path).entries));
    *cache = Some(Listing {
        stamp,
        marks: marks.clone(),
    });
    marks
}

/// How many marks of one other Mac are kept: what that Mac sends at most (`wire::MAX_SYNCED_MARKS`, which a test holds
/// equal to this and to the capacity of the store the other Mac sends from).
pub(crate) const MAX_REMOTE_PER_HOST: usize = 1000;
/// The longest host id a copy is kept under.
const MAX_HOST_ID_CHARS: usize = 128;

/// Whether `key` names a session the way every table does: a known Agent, a colon and a session id.
fn valid_key(key: &str) -> bool {
    key.split_once(':').is_some_and(|(agent, session_id)| {
        AgentKind::parse(agent).is_some()
            && !session_id.trim().is_empty()
            && session_id.chars().count() <= MAX_SESSION_ID_CHARS
    })
}

/// The marks of the sessions of other Macs, by host id and then `{agent}:{session id}`: a copy of what each Mac sent last.
pub fn all_remote() -> BTreeMap<String, BTreeMap<String, StoredMark>> {
    read_persisted(&store_path())
        .remote
        .into_iter()
        .map(|(host, entries)| (host, stored_of(entries)))
        .filter(|(_, marks)| !marks.is_empty())
        .collect()
}

/// Replaces the copy of the marks of one other Mac with what it just sent. What is no valid mark, or no valid session
/// key, is left out, and only the newest [`MAX_REMOTE_PER_HOST`] are kept. Returns whether the copy changed: the file
/// is not rewritten for the same table sent again.
pub fn replace_remote(
    host_id: &str,
    marks: impl IntoIterator<Item = (String, StoredMark)>,
) -> Result<bool, MarkError> {
    replace_remote_at(&store_path(), host_id, marks)
}

fn replace_remote_at(
    path: &Path,
    host_id: &str,
    marks: impl IntoIterator<Item = (String, StoredMark)>,
) -> Result<bool, MarkError> {
    if host_id.is_empty() || host_id.chars().count() > MAX_HOST_ID_CHARS {
        return Err(MarkError::Session);
    }
    let mut kept: Vec<(String, Entry)> = marks
        .into_iter()
        .filter(|(key, _)| valid_key(key))
        .filter_map(|(key, stored)| {
            let mark = validate(&stored.mark).ok()?;
            Some((
                key,
                Entry {
                    glyph: mark.glyph,
                    color: mark.color,
                    label: mark.label,
                    updated_at_ms: stored.updated_at_ms,
                },
            ))
        })
        .collect();
    kept.sort_by(|a, b| {
        b.1.updated_at_ms
            .cmp(&a.1.updated_at_ms)
            .then_with(|| a.0.cmp(&b.0))
    });
    kept.truncate(MAX_REMOTE_PER_HOST);
    let copy: BTreeMap<String, Entry> = kept.into_iter().collect();

    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    let unchanged = match persisted.remote.get(host_id) {
        Some(held) => *held == copy,
        None => copy.is_empty(),
    };
    if unchanged {
        return Ok(false);
    }
    if copy.is_empty() {
        persisted.remote.remove(host_id);
    } else {
        persisted.remote.insert(host_id.to_string(), copy);
    }
    persisted.version = VERSION;
    write_persisted(path, &persisted).map_err(|err| MarkError::Write(err.to_string()))?;
    Ok(true)
}

/// Forgets the copy of the marks of one other Mac (it was unpaired). Returns whether there was one.
pub fn purge_remote(host_id: &str) -> Result<bool, MarkError> {
    retain_remote_at(&store_path(), |host| host != host_id)
}

/// Forgets the copies of every Mac that is not in `paired`.
pub fn retain_remote(paired: &[String]) -> Result<bool, MarkError> {
    retain_remote_at(&store_path(), |host| paired.iter().any(|id| id == host))
}

fn retain_remote_at(path: &Path, keep: impl Fn(&str) -> bool) -> Result<bool, MarkError> {
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    let before = persisted.remote.len();
    persisted.remote.retain(|host, _| keep(host));
    if persisted.remote.len() == before {
        return Ok(false);
    }
    persisted.version = VERSION;
    write_persisted(path, &persisted).map_err(|err| MarkError::Write(err.to_string()))?;
    Ok(true)
}

/// Put `raw` on a session. Returns the mark as stored.
pub fn set(kind: AgentKind, session_id: &str, raw: &Mark) -> Result<Mark, MarkError> {
    set_at(&store_path(), kind, session_id, raw, now_ms())
}

fn set_at(
    path: &Path,
    kind: AgentKind,
    session_id: &str,
    raw: &Mark,
    now: u64,
) -> Result<Mark, MarkError> {
    let key = key(kind, session_id).ok_or(MarkError::Session)?;
    let mark = validate(raw)?;
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    persisted.version = VERSION;
    persisted.entries.insert(
        key,
        Entry {
            glyph: mark.glyph.clone(),
            color: mark.color.clone(),
            label: mark.label.clone(),
            updated_at_ms: now,
        },
    );
    evict(&mut persisted.entries);
    write_persisted(path, &persisted).map_err(|err| MarkError::Write(err.to_string()))?;
    Ok(mark)
}

/// Take the mark off a session. Returns whether it had one.
pub fn clear(kind: AgentKind, session_id: &str) -> Result<bool, MarkError> {
    clear_at(&store_path(), kind, session_id)
}

fn clear_at(path: &Path, kind: AgentKind, session_id: &str) -> Result<bool, MarkError> {
    let key = key(kind, session_id).ok_or(MarkError::Session)?;
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    if persisted.entries.remove(&key).is_none() {
        return Ok(false);
    }
    persisted.version = VERSION;
    write_persisted(path, &persisted).map_err(|err| MarkError::Write(err.to_string()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(glyph: &str, color: &str, label: &str) -> Mark {
        Mark {
            glyph: glyph.into(),
            color: color.into(),
            label: label.into(),
        }
    }

    #[derive(Deserialize)]
    struct Case {
        input: String,
        expect: Option<String>,
    }

    #[derive(Deserialize)]
    struct Cases {
        glyph: Vec<Case>,
        label: Vec<Case>,
    }

    /// The cases the frontend is held to as well (`src/lib/sessionMarks.test.ts`).
    #[test]
    fn glyphs_and_labels_answer_like_the_shared_cases() {
        let cases: Cases =
            serde_json::from_str(include_str!("../../../src/lib/sessionMarkCases.json")).unwrap();
        for case in &cases.glyph {
            assert_eq!(
                normalize_glyph(&case.input),
                case.expect,
                "glyph {:?}",
                case.input
            );
        }
        for case in &cases.label {
            assert_eq!(
                normalize_label(&case.input),
                case.expect,
                "label {:?}",
                case.input
            );
        }
    }

    #[test]
    fn validate_checks_colour_and_keeps_an_icon_glyph() {
        assert_eq!(
            validate(&mark("i:rocket", "red", " iOS  发版 ")),
            Ok(mark("i:rocket", "red", "iOS 发版"))
        );
        assert_eq!(validate(&mark("F", "mauve", "")), Err(MarkError::Color));
        assert_eq!(validate(&mark("", "red", "")), Err(MarkError::Glyph));
        assert_eq!(
            validate(&mark("F", "red", "far too long")),
            Err(MarkError::Label)
        );
    }

    #[test]
    fn set_get_clear_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            assert_eq!(get(AgentKind::Claude, "s1"), None);
            let stored = set(AgentKind::Claude, " s1 ", &mark("f", "blue", "前端")).unwrap();
            assert_eq!(stored, mark("F", "blue", "前端"));
            assert_eq!(get(AgentKind::Claude, "s1"), Some(stored.clone()));
            // Another Agent with the same id is another session.
            assert_eq!(get(AgentKind::Codex, "s1"), None);
            assert_eq!(all().get("claude:s1"), Some(&stored));
            assert_eq!(clear(AgentKind::Claude, "s1"), Ok(true));
            assert_eq!(clear(AgentKind::Claude, "s1"), Ok(false));
            assert_eq!(get(AgentKind::Claude, "s1"), None);
        });
    }

    #[test]
    fn a_bad_session_id_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            assert_eq!(
                set(AgentKind::Claude, "  ", &mark("F", "blue", "")),
                Err(MarkError::Session)
            );
            let long = "x".repeat(MAX_SESSION_ID_CHARS + 1);
            assert_eq!(
                set(AgentKind::Claude, &long, &mark("F", "blue", "")),
                Err(MarkError::Session)
            );
            assert!(!file.exists());
        });
    }

    #[test]
    fn the_least_recently_written_mark_is_evicted_at_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        let capacity = vocab().max_entries;
        let mut persisted = Persisted::default();
        for n in 0..capacity {
            persisted.entries.insert(
                format!("claude:s{n:04}"),
                Entry {
                    glyph: "A".into(),
                    color: "red".into(),
                    label: String::new(),
                    updated_at_ms: 1_000 + n as u64,
                },
            );
        }
        write_persisted(&file, &persisted).unwrap();
        with_test_file(&file, || {
            // Rewriting the oldest makes it the newest; the next oldest goes when one more comes.
            set_at(
                &file,
                AgentKind::Claude,
                "s0000",
                &mark("B", "red", ""),
                9_000,
            )
            .unwrap();
            set_at(
                &file,
                AgentKind::Claude,
                "fresh",
                &mark("C", "red", ""),
                9_001,
            )
            .unwrap();
            let marks = all();
            assert_eq!(marks.len(), capacity);
            assert!(marks.contains_key("claude:s0000"));
            assert!(marks.contains_key("claude:fresh"));
            assert!(!marks.contains_key("claude:s0001"));
        });
    }

    #[test]
    fn entries_that_are_no_valid_mark_are_left_out_of_the_listing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        fs::write(
            &file,
            r#"{"version":1,"entries":{
                "claude:ok":{"glyph":"A","color":"red","label":"","updatedAtMs":1},
                "claude:bad-colour":{"glyph":"A","color":"mauve","label":"","updatedAtMs":2},
                "claude:bad-glyph":{"glyph":"😀","color":"red","label":"","updatedAtMs":3}
            }}"#,
        )
        .unwrap();
        with_test_file(&file, || {
            let marks = all();
            assert_eq!(marks.keys().collect::<Vec<_>>(), vec!["claude:ok"]);
        });
    }

    #[test]
    fn a_damaged_file_reads_as_no_marks_and_is_replaced_by_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        fs::write(&file, "{not json").unwrap();
        with_test_file(&file, || {
            assert!(all().is_empty());
            set(AgentKind::Pi, "p1", &mark("P", "teal", "")).unwrap();
            assert_eq!(get(AgentKind::Pi, "p1"), Some(mark("P", "teal", "")));
        });
    }

    #[test]
    fn the_listing_carries_the_write_time_of_each_mark() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("marks.json");
        let mark = Mark {
            glyph: "F".into(),
            color: "blue".into(),
            label: "前端".into(),
        };
        set_at(&file, AgentKind::Claude, "s1", &mark, 1_700_000_000_123).unwrap();
        with_test_file(&file, || {
            let listed = all_stored();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed["claude:s1"].updated_at_ms, 1_700_000_000_123);
            assert_eq!(
                serde_json::to_value(&listed["claude:s1"]).unwrap(),
                serde_json::json!({
                    "glyph": "F",
                    "color": "blue",
                    "label": "前端",
                    "updatedAtMs": 1_700_000_000_123u64
                })
            );
            assert_eq!(all()["claude:s1"], mark);
        });
    }

    fn stored(glyph: &str, color: &str, updated_at_ms: u64) -> StoredMark {
        StoredMark {
            mark: mark(glyph, color, ""),
            updated_at_ms,
        }
    }

    fn remote_of(host: &str) -> Vec<String> {
        all_remote()
            .remove(host)
            .map(|marks| marks.into_keys().collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_remote_copy_is_kept_per_host_apart_from_the_local_marks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            set(AgentKind::Claude, "s1", &mark("L", "red", "")).unwrap();
            let table = vec![
                ("claude:s1".to_string(), stored("f", "blue", 5)),
                ("codex:s2".to_string(), stored("i:rocket", "teal", 6)),
            ];
            assert_eq!(replace_remote("host-a", table.clone()), Ok(true));
            assert_eq!(replace_remote("host-b", table[..1].to_vec()), Ok(true));

            assert_eq!(remote_of("host-a"), ["claude:s1", "codex:s2"]);
            assert_eq!(remote_of("host-b"), ["claude:s1"]);
            assert_eq!(
                all_remote()["host-a"]["claude:s1"].mark,
                mark("F", "blue", ""),
                "the copy is what validation makes of it"
            );
            // The local mark of the same session key is a different mark: the two never mix.
            assert_eq!(all()["claude:s1"], mark("L", "red", ""));
            assert_eq!(all().len(), 1);

            // The same table again changes nothing and does not rewrite the file.
            let before = fs::read(&file).unwrap();
            assert_eq!(replace_remote("host-a", table), Ok(false));
            assert_eq!(fs::read(&file).unwrap(), before);

            // A table that dropped a mark replaces the copy; an empty one removes it.
            assert_eq!(
                replace_remote(
                    "host-a",
                    vec![("codex:s2".to_string(), stored("i:rocket", "teal", 6))]
                ),
                Ok(true)
            );
            assert_eq!(remote_of("host-a"), ["codex:s2"]);
            assert_eq!(replace_remote("host-a", Vec::new()), Ok(true));
            assert!(remote_of("host-a").is_empty());
            assert_eq!(replace_remote("host-a", Vec::new()), Ok(false));
            assert_eq!(remote_of("host-b"), ["claude:s1"]);
            // The local marks were never touched.
            assert_eq!(all()["claude:s1"], mark("L", "red", ""));
        });
    }

    #[test]
    fn a_file_without_remote_copies_has_no_remote_section() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            set(AgentKind::Claude, "s1", &mark("L", "red", "")).unwrap();
            replace_remote(
                "host-a",
                vec![("claude:s2".to_string(), stored("A", "red", 1))],
            )
            .unwrap();
            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert!(json["remote"]["host-a"]["claude:s2"].is_object());
            purge_remote("host-a").unwrap();
            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert!(json.get("remote").is_none(), "{json}");
            assert!(json["entries"]["claude:s1"].is_object());
        });
    }

    #[test]
    fn a_remote_copy_leaves_out_what_is_no_valid_mark_or_session_key() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            let long = format!("claude:{}", "x".repeat(MAX_SESSION_ID_CHARS + 1));
            let table = vec![
                ("claude:ok".to_string(), stored("A", "red", 1)),
                ("claude:bad-colour".to_string(), stored("A", "mauve", 2)),
                ("claude:bad-glyph".to_string(), stored("😀", "red", 3)),
                ("nobody:s1".to_string(), stored("A", "red", 4)),
                ("no-colon".to_string(), stored("A", "red", 5)),
                ("claude: ".to_string(), stored("A", "red", 6)),
                (long, stored("A", "red", 7)),
            ];
            assert_eq!(replace_remote("host-a", table), Ok(true));
            assert_eq!(remote_of("host-a"), ["claude:ok"]);
        });
    }

    #[test]
    fn a_remote_copy_keeps_the_newest_marks_of_a_host() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            let table: Vec<_> = (0..MAX_REMOTE_PER_HOST + 5)
                .map(|n| {
                    (
                        format!("claude:s{n:04}"),
                        stored("A", "red", 1_000 + n as u64),
                    )
                })
                .collect();
            replace_remote("host-a", table).unwrap();
            let kept = remote_of("host-a");
            assert_eq!(kept.len(), MAX_REMOTE_PER_HOST);
            assert!(kept.contains(&format!("claude:s{:04}", MAX_REMOTE_PER_HOST + 4)));
            assert!(
                !kept.contains(&"claude:s0000".to_string()),
                "the oldest went"
            );
            // The cap is for the copy of one host: it does not eat into the local capacity.
            assert!(all().is_empty());
        });
    }

    #[test]
    fn a_host_id_that_cannot_be_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            let table = vec![("claude:s1".to_string(), stored("A", "red", 1))];
            assert_eq!(replace_remote("", table.clone()), Err(MarkError::Session));
            let long = "h".repeat(MAX_HOST_ID_CHARS + 1);
            assert_eq!(replace_remote(&long, table), Err(MarkError::Session));
            assert!(!file.exists());
        });
    }

    #[test]
    fn unpairing_forgets_one_hosts_copy_and_the_sweep_forgets_the_unpaired() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            for host in ["host-a", "host-b", "host-c"] {
                replace_remote(host, vec![("claude:s1".to_string(), stored("A", "red", 1))])
                    .unwrap();
            }
            assert_eq!(purge_remote("host-b"), Ok(true));
            assert_eq!(purge_remote("host-b"), Ok(false));
            assert_eq!(
                all_remote().into_keys().collect::<Vec<_>>(),
                ["host-a", "host-c"]
            );
            assert_eq!(retain_remote(&["host-a".to_string()]), Ok(true));
            assert_eq!(all_remote().into_keys().collect::<Vec<_>>(), ["host-a"]);
            assert_eq!(retain_remote(&["host-a".to_string()]), Ok(false));
        });
    }

    #[test]
    fn the_cached_listing_follows_every_write() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-marks.json");
        with_test_file(&file, || {
            assert!(all_stored_cached().is_empty());
            set(AgentKind::Claude, "s1", &mark("A", "red", "")).unwrap();
            assert_eq!(all_stored_cached().len(), 1);
            // Rewritten with a mark of the same size within the file system's time step: still seen.
            set(AgentKind::Claude, "s1", &mark("B", "red", "")).unwrap();
            assert_eq!(all_stored_cached()["claude:s1"].mark.glyph, "B");
            clear(AgentKind::Claude, "s1").unwrap();
            assert!(all_stored_cached().is_empty());
        });
    }
}
