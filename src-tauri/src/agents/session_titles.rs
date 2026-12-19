//! Explicit per-session title overrides (`~/.askhuman/state/session-titles.json`).
//!
//! Titles set via `AskHuman agents title "<title>"` take highest priority over native session
//! titles and first-user-message fallbacks so multi-task sessions can update their display title
//! in real time. The store is bounded by entry count and TTL, written atomically by the daemon,
//! and stat-cached for cross-process readers (such as the History window in GUI Host).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::AgentKind;
use crate::paths;

const VERSION: u32 = 1;
const MAX_ENTRIES: usize = 200;
const TTL_MS: u64 = 30 * 24 * 3600 * 1000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_BASELINE_CHARS: usize = 512;

/// Resolved explicit-title record along with the native manual-title baseline observed when it
/// was written (for last-writer-wins detection when the user renames the session manually later).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplicitTitle {
    pub title: String,
    pub baseline_native_title: Option<String>,
    /// The title last written into the Agent's own interface, when that write succeeded. A
    /// repeated request for the same title is not written again.
    pub native_synced_title: Option<String>,
    /// The person chose this title in AskHuman. The Agent's own naming no longer replaces it.
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    title: String,
    /// A refusal from Desktop belongs to this thread. It holds no title override.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    codex_protected: bool,
    /// Only the calling process can read Antigravity, so keep the observed custom
    /// name for the daemon and other readers without making it an Agent title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    antigravity_manual: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    baseline_native_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_synced_title: Option<String>,
    /// Set when the title is the person's own (`docs/specs/session-marks.md` §5): it is kept past
    /// the time to live and the Agent's naming is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pinned: bool,
    updated_at_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Persisted {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileStamp {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    ino: u64,
}

impl FileStamp {
    /// What identifies one version of the file at `path`; `None` when it does not exist.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        file_stamp(path)
    }
}

struct CachedStore {
    stamp: Option<FileStamp>,
    entries: Arc<HashMap<String, Entry>>,
}

static CACHE: Mutex<Option<CachedStore>> = Mutex::new(None);

fn lock_cache(cache: &Mutex<Option<CachedStore>>) -> MutexGuard<'_, Option<CachedStore>> {
    cache.lock().unwrap_or_else(|error| {
        let mut guard = error.into_inner();
        *guard = None;
        cache.clear_poison();
        guard
    })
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

fn key(kind: AgentKind, session_id: &str) -> String {
    format!("{}:{}", kind.as_str(), session_id.trim())
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    Some(FileStamp {
        path: path.to_path_buf(),
        modified: meta.modified().ok(),
        len: meta.len(),
        #[cfg(unix)]
        ino,
    })
}

/// Normalize an explicit title: replace control characters with spaces, collapse whitespace,
/// trim, and cap at [`MAX_TITLE_CHARS`]. Returns `None` if nothing remains.
pub fn sanitize(raw: &str) -> Option<String> {
    let stripped: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() > MAX_TITLE_CHARS {
        let truncated: String = collapsed
            .chars()
            .take(MAX_TITLE_CHARS.saturating_sub(1))
            .collect();
        Some(format!("{}…", truncated.trim_end()))
    } else {
        Some(collapsed)
    }
}

/// Whether an entry still names its session: it has a title and has not outlived the time to live.
fn in_force(entry: &Entry, now: u64) -> bool {
    (entry.codex_protected || entry.antigravity_manual.is_some() || !entry.title.trim().is_empty())
        && (entry.pinned || now.saturating_sub(entry.updated_at_ms) <= TTL_MS)
}

fn prune(entries: &mut BTreeMap<String, Entry>, now: u64) {
    entries.retain(|_, entry| in_force(entry, now));
    while entries.len() > MAX_ENTRIES {
        // A title the person chose goes last: the oldest of the others first, so a burst of Agent
        // titles never unpins one.
        let Some(oldest_key) = entries
            .iter()
            .min_by_key(|(k, entry)| (entry.pinned, entry.updated_at_ms, k.as_str()))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        entries.remove(&oldest_key);
    }
}

fn read_persisted(path: &Path) -> Persisted {
    let Ok(text) = fs::read_to_string(path) else {
        return Persisted::default();
    };
    serde_json::from_str::<Persisted>(&text).unwrap_or_default()
}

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
    Ok(())
}

fn read_entries_cached(path: &Path, now: u64) -> Arc<HashMap<String, Entry>> {
    let stamp = file_stamp(path);
    {
        let guard = lock_cache(&CACHE);
        if let Some(cached) = guard.as_ref() {
            if cached.stamp == stamp {
                return Arc::clone(&cached.entries);
            }
        }
    }
    let entries: HashMap<String, Entry> = if stamp.is_some() {
        let mut persisted = read_persisted(path);
        prune(&mut persisted.entries, now);
        persisted.entries.into_iter().collect()
    } else {
        HashMap::new()
    };
    let entries = Arc::new(entries);
    let mut guard = lock_cache(&CACHE);
    *guard = Some(CachedStore {
        stamp,
        entries: Arc::clone(&entries),
    });
    entries
}

fn refresh_cache(path: &Path, entries: BTreeMap<String, Entry>) {
    let stamp = file_stamp(path);
    let mut guard = lock_cache(&CACHE);
    *guard = Some(CachedStore {
        stamp,
        entries: Arc::new(entries.into_iter().collect()),
    });
}

#[cfg(test)]
std::thread_local! {
    static TEST_FILE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn store_path() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_FILE.with(|slot| slot.borrow().clone()) {
        return path;
    }
    paths::session_titles_file()
}

/// Run a test closure with an isolated session-titles store file on the current thread.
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

/// Normalize a native manual title for baseline storage and comparison: replace control
/// characters with spaces, collapse whitespace, trim, and bound length.
pub fn normalize_native(raw: &str) -> Option<String> {
    let stripped: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() > MAX_BASELINE_CHARS {
        let truncated: String = collapsed.chars().take(MAX_BASELINE_CHARS).collect();
        Some(truncated.trim_end().to_string())
    } else {
        Some(collapsed)
    }
}

/// Decide whether a session's current native manual title supersedes a previously written
/// explicit title (last-writer-wins).
///
/// - A native title equal to the explicit title is no rename at all: it is what this side wrote
///   into the Agent (or what the person typed to match it), so nothing supersedes.
/// - For Codex / Claude / Grok / Pi / Antigravity / DeepSeek Harness, a change to a named title wins.
///   A Codex name alone cannot identify the author of the first title.
/// - For Cursor, the native title field mixes automatic and manual titles; require a non-empty
///   `baseline` that changed so a turn-1 async automatic title does not clobber an explicit title.
pub fn manual_title_supersedes(
    kind: AgentKind,
    explicit: &str,
    baseline: Option<&str>,
    current_manual: Option<&str>,
) -> Option<String> {
    let current = current_manual.and_then(normalize_native)?;
    if normalize_native(explicit).as_deref() == Some(current.as_str()) {
        return None;
    }
    let base = baseline.and_then(normalize_native);
    match kind {
        AgentKind::Cursor => {
            let base = base?;
            (current != base).then_some(current)
        }
        _ => (base.as_deref() != Some(current.as_str())).then_some(current),
    }
}

/// Look up an explicit title override together with its native-title baseline.
pub fn get_entry(kind: AgentKind, session_id: &str) -> Option<ExplicitTitle> {
    ExplicitTitles::snapshot().get_entry(kind, session_id)
}

/// Return the current filesystem stamp of the explicit session-titles store so cross-process
/// caches (such as the History window) can detect external updates immediately.
pub(crate) fn current_stamp() -> Option<FileStamp> {
    file_stamp(&store_path())
}

/// Look up an explicit title override for `(kind, session_id)`.
pub fn get(kind: AgentKind, session_id: &str) -> Option<String> {
    get_entry(kind, session_id).map(|entry| entry.title)
}

/// One stored explicit title with the time it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredTitle {
    pub kind: AgentKind,
    pub session_id: String,
    pub title: String,
    pub updated_at_ms: u64,
}

/// Every explicit title still in force, for the title history's first backfill.
pub(crate) fn entries_snapshot() -> Vec<StoredTitle> {
    entries_snapshot_at(&store_path(), now_ms())
}

fn entries_snapshot_at(path: &Path, now: u64) -> Vec<StoredTitle> {
    read_entries_cached(path, now)
        .iter()
        .filter(|(_, entry)| !entry.title.is_empty() && in_force(entry, now))
        .filter_map(|(k, entry)| {
            let (kind, session_id) = k.split_once(':')?;
            Some(StoredTitle {
                kind: AgentKind::parse(kind)?,
                session_id: session_id.to_string(),
                title: entry.title.clone(),
                updated_at_ms: entry.updated_at_ms,
            })
        })
        .collect()
}

/// One file revision and one TTL cutoff for all lookups in a batch.
pub(crate) struct ExplicitTitles {
    entries: Arc<HashMap<String, Entry>>,
    now: u64,
}

impl ExplicitTitles {
    pub(crate) fn snapshot() -> Self {
        Self::at(&store_path(), now_ms())
    }

    fn at(path: &Path, now: u64) -> Self {
        Self {
            entries: read_entries_cached(path, now),
            now,
        }
    }

    pub(crate) fn get_entry(&self, kind: AgentKind, session_id: &str) -> Option<ExplicitTitle> {
        if session_id.trim().is_empty() {
            return None;
        }
        self.entries
            .get(&key(kind, session_id))
            .filter(|entry| !entry.title.is_empty() && in_force(entry, self.now))
            .map(|entry| ExplicitTitle {
                title: entry.title.clone(),
                baseline_native_title: entry
                    .baseline_native_title
                    .as_deref()
                    .and_then(normalize_native),
                native_synced_title: entry.native_synced_title.clone(),
                pinned: entry.pinned,
            })
    }
}

#[cfg(test)]
fn get_entry_at(path: &Path, kind: AgentKind, session_id: &str, now: u64) -> Option<ExplicitTitle> {
    ExplicitTitles::at(path, now).get_entry(kind, session_id)
}

#[cfg(test)]
fn get_at(path: &Path, kind: AgentKind, session_id: &str, now: u64) -> Option<String> {
    get_entry_at(path, kind, session_id, now).map(|entry| entry.title)
}

#[derive(Debug, PartialEq, Eq)]
pub enum SetError {
    Empty,
    Manual(String),
}

/// Store an explicit title override together with the current native manual title baseline.
pub fn set_with_baseline(
    kind: AgentKind,
    session_id: &str,
    raw_title: &str,
    baseline_native_title: Option<&str>,
) -> Result<ExplicitTitle, SetError> {
    set_at(
        &store_path(),
        kind,
        session_id,
        raw_title,
        baseline_native_title,
        now_ms(),
    )
}

fn set_at(
    path: &Path,
    kind: AgentKind,
    session_id: &str,
    raw_title: &str,
    baseline_native_title: Option<&str>,
    now: u64,
) -> Result<ExplicitTitle, SetError> {
    if session_id.trim().is_empty() {
        return Err(SetError::Empty);
    }
    let title = sanitize(raw_title).ok_or(SetError::Empty)?;
    let baseline = baseline_native_title.and_then(normalize_native);
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    persisted.version = VERSION;
    let entry_key = key(kind, session_id);
    let previous = persisted
        .entries
        .get(&entry_key)
        .filter(|entry| in_force(entry, now));
    let native_synced = if matches!(kind, AgentKind::Grok | AgentKind::Pi) {
        // Native commands and our adapters both set the manual name. Only a confirmed write
        // authorizes replacing it, even if the proposal happens to match it.
        if let Some(name) = &baseline {
            if previous.and_then(|e| e.native_synced_title.as_ref()) != Some(name) {
                return Err(SetError::Manual(name.clone()));
            }
        }
        baseline.clone()
    } else if kind == AgentKind::Claude {
        // Claude writes hook titles and /rename into the same field. A matching explicit
        // title confirms the hook ran. Keep that evidence across further queued changes.
        if let Some(name) = &baseline {
            if !previous.is_some_and(|entry| {
                entry.title == *name || entry.native_synced_title.as_ref() == Some(name)
            }) {
                return Err(SetError::Manual(name.clone()));
            }
        }
        baseline.clone()
    } else {
        previous
            .and_then(|entry| entry.native_synced_title.clone())
            .filter(|synced| *synced == title)
    };
    persisted.entries.insert(
        entry_key,
        Entry {
            title: title.clone(),
            codex_protected: false,
            antigravity_manual: None,
            baseline_native_title: baseline.clone(),
            native_synced_title: native_synced.clone(),
            pinned: false,
            updated_at_ms: now,
        },
    );
    prune(&mut persisted.entries, now);
    if write_persisted(path, &persisted).is_ok() {
        refresh_cache(path, persisted.entries);
    }
    Ok(ExplicitTitle {
        title,
        baseline_native_title: baseline,
        native_synced_title: native_synced,
        pinned: false,
    })
}

/// Store the title a person typed in AskHuman and pin it. Unlike an Agent's title it is not
/// measured against the name the Agent shows: the person's word wins over both. `baseline` is the
/// Agent's current manual name, so that a rename made in the Agent afterwards still counts.
pub fn set_user(
    kind: AgentKind,
    session_id: &str,
    raw_title: &str,
    baseline_native_title: Option<&str>,
) -> Result<ExplicitTitle, SetError> {
    set_user_at(
        &store_path(),
        kind,
        session_id,
        raw_title,
        baseline_native_title,
        now_ms(),
    )
}

fn set_user_at(
    path: &Path,
    kind: AgentKind,
    session_id: &str,
    raw_title: &str,
    baseline_native_title: Option<&str>,
    now: u64,
) -> Result<ExplicitTitle, SetError> {
    if session_id.trim().is_empty() {
        return Err(SetError::Empty);
    }
    let title = sanitize(raw_title).ok_or(SetError::Empty)?;
    let baseline = baseline_native_title.and_then(normalize_native);
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    persisted.version = VERSION;
    let entry_key = key(kind, session_id);
    // The Agent still shows the title this side wrote last time, so a repeat needs no new write.
    let native_synced = persisted
        .entries
        .get(&entry_key)
        .filter(|entry| in_force(entry, now))
        .and_then(|entry| entry.native_synced_title.clone())
        .filter(|synced| *synced == title);
    persisted.entries.insert(
        entry_key,
        Entry {
            title: title.clone(),
            codex_protected: false,
            antigravity_manual: None,
            baseline_native_title: baseline.clone(),
            native_synced_title: native_synced.clone(),
            pinned: true,
            updated_at_ms: now,
        },
    );
    prune(&mut persisted.entries, now);
    if write_persisted(path, &persisted).is_ok() {
        refresh_cache(path, persisted.entries);
    }
    Ok(ExplicitTitle {
        title,
        baseline_native_title: baseline,
        native_synced_title: native_synced,
        pinned: true,
    })
}

/// Whether the person chose this session's title in AskHuman.
pub fn is_pinned(kind: AgentKind, session_id: &str) -> bool {
    get_entry(kind, session_id).is_some_and(|entry| entry.pinned)
}

/// What an Agent is told when it tries to name a session whose title the person chose. The words
/// are the ones of a rename made in the Agent itself: either way the Agent stops naming.
pub fn pinned_refusal(kind: AgentKind) -> String {
    format!(
        "skipped: {} is preserving a manually chosen title. Stop automatic naming for this conversation, including future tasks. Do not call set_session_title, agents title or agent-title again.",
        kind.label()
    )
}

/// Record that `title` was written into the Agent's own interface: the title the Agent now shows
/// is the one held here, so it is no longer a baseline to compare a rename against. Returns
/// `false` when the entry was replaced or cleared in the meantime and nothing changed.
pub fn mark_native_synced(kind: AgentKind, session_id: &str, title: &str) -> bool {
    mark_native_synced_at(&store_path(), kind, session_id, title, now_ms())
}

fn mark_native_synced_at(
    path: &Path,
    kind: AgentKind,
    session_id: &str,
    title: &str,
    now: u64,
) -> bool {
    if session_id.trim().is_empty() {
        return false;
    }
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    let Some(entry) = persisted.entries.get_mut(&key(kind, session_id)) else {
        return false;
    };
    if !in_force(entry, now) || entry.title != title {
        return false;
    }
    let baseline = normalize_native(title);
    if entry.native_synced_title.as_deref() == Some(title)
        && entry.baseline_native_title == baseline
    {
        return true;
    }
    entry.native_synced_title = Some(title.to_string());
    entry.baseline_native_title = baseline;
    persisted.version = VERSION;
    if write_persisted(path, &persisted).is_ok() {
        refresh_cache(path, persisted.entries);
    }
    true
}

/// Remember a confirmed manual name without copying it. Future reads follow Desktop,
/// including subsequent manual edits. The marker has the same bounds as other entries.
pub fn protect_codex_title(session_id: &str) {
    protect_native_title(AgentKind::Codex, session_id, None);
}

pub fn protect_antigravity_title(session_id: &str, name: &str) {
    protect_native_title(AgentKind::Antigravity, session_id, Some(name.to_owned()));
}

pub fn antigravity_manual_title(session_id: &str) -> Option<String> {
    let now = now_ms();
    read_entries_cached(&store_path(), now)
        .get(&key(AgentKind::Antigravity, session_id))
        .filter(|entry| in_force(entry, now))
        .and_then(|entry| entry.antigravity_manual.clone())
}

fn protect_native_title(kind: AgentKind, session_id: &str, antigravity_manual: Option<String>) {
    let path = store_path();
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(&path);
    let now = now_ms();
    persisted.version = VERSION;
    persisted.entries.insert(
        key(kind, session_id),
        Entry {
            title: String::new(),
            codex_protected: kind == AgentKind::Codex,
            antigravity_manual,
            baseline_native_title: None,
            native_synced_title: None,
            pinned: false,
            updated_at_ms: now,
        },
    );
    prune(&mut persisted.entries, now);
    if write_persisted(&path, &persisted).is_ok() {
        refresh_cache(&path, persisted.entries);
    }
}

pub fn codex_title_protected(session_id: &str) -> bool {
    let now = now_ms();
    read_entries_cached(&store_path(), now)
        .get(&key(AgentKind::Codex, session_id))
        .is_some_and(|entry| entry.codex_protected && in_force(entry, now))
}

/// Remove an explicit title override for `(kind, session_id)`. Returns `true` if one existed.
pub fn clear(kind: AgentKind, session_id: &str) -> bool {
    clear_at(&store_path(), kind, session_id, now_ms())
}

fn clear_at(path: &Path, kind: AgentKind, session_id: &str, now: u64) -> bool {
    if session_id.trim().is_empty() {
        return false;
    }
    let _guard = write_lock().lock().unwrap();
    let mut persisted = read_persisted(path);
    let removed = persisted.entries.remove(&key(kind, session_id)).is_some();
    if !removed {
        return false;
    }
    persisted.version = VERSION;
    prune(&mut persisted.entries, now);
    if write_persisted(path, &persisted).is_ok() {
        refresh_cache(path, persisted.entries);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_controls_collapses_spaces_and_clips_long_titles() {
        assert_eq!(sanitize("   \n\t  "), None);
        assert_eq!(
            sanitize("  Fix\x1b[31m\n\t session   title  "),
            Some("Fix [31m session title".into())
        );
        let long = "a".repeat(MAX_TITLE_CHARS + 20);
        let clipped = sanitize(&long).unwrap();
        assert_eq!(clipped.chars().count(), MAX_TITLE_CHARS);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn poisoned_title_cache_discards_the_store_once() {
        let cache = Mutex::new(None);
        let store = || CachedStore {
            stamp: None,
            entries: Arc::default(),
        };
        assert!(std::panic::catch_unwind(|| {
            let mut guard = lock_cache(&cache);
            *guard = Some(store());
            panic!("poison the test cache");
        })
        .is_err());
        assert!(cache.is_poisoned());
        assert!(lock_cache(&cache).is_none());
        assert!(!cache.is_poisoned());
        *lock_cache(&cache) = Some(store());
        assert!(lock_cache(&cache).is_some());
    }

    #[test]
    fn a_batch_keeps_one_revision_and_ttl_cutoff_across_lookups() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        with_test_file(&file, || {
            set_with_baseline(AgentKind::Codex, "s1", "First", Some("Original")).unwrap();
            set_user(AgentKind::Claude, "s1", "Pinned", None).unwrap();
            let batch = ExplicitTitles::snapshot();
            assert!(clear(AgentKind::Codex, "s1"));
            assert!(get_entry(AgentKind::Codex, "s1").is_none());
            let saved = batch.get_entry(AgentKind::Codex, " s1 ").unwrap();
            assert_eq!(saved.title, "First");
            assert_eq!(saved.baseline_native_title.as_deref(), Some("Original"));
            assert!(batch.get_entry(AgentKind::Claude, "s1").unwrap().pinned);
            let expired = ExplicitTitles {
                entries: Arc::clone(&batch.entries),
                now: batch.now + TTL_MS + 1,
            };
            assert!(expired.get_entry(AgentKind::Codex, "s1").is_none());
            assert_eq!(
                expired.get_entry(AgentKind::Claude, "s1").unwrap().title,
                "Pinned"
            );
        });
    }

    #[test]
    fn entries_snapshot_lists_every_title_in_force_with_its_write_time() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        let now = 1_700_000_000_000u64;
        set_at(&file, AgentKind::Codex, "s1", "First task", None, now).unwrap();
        set_at(&file, AgentKind::Claude, "s2", "Second task", None, now + 5).unwrap();
        let mut stored = entries_snapshot_at(&file, now + 10);
        stored.sort_by_key(|entry| entry.updated_at_ms);
        assert_eq!(
            stored,
            vec![
                StoredTitle {
                    kind: AgentKind::Codex,
                    session_id: "s1".into(),
                    title: "First task".into(),
                    updated_at_ms: now,
                },
                StoredTitle {
                    kind: AgentKind::Claude,
                    session_id: "s2".into(),
                    title: "Second task".into(),
                    updated_at_ms: now + 5,
                },
            ]
        );
        // A title past its time to live is not in force any more.
        assert!(entries_snapshot_at(&file, now + TTL_MS + 1_000).is_empty());
    }

    #[test]
    fn set_get_and_clear_persist_across_reads() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        let now = 1_700_000_000_000u64;

        assert_eq!(get_at(&file, AgentKind::Codex, "s1", now), None);
        assert_eq!(
            set_at(
                &file,
                AgentKind::Codex,
                "s1",
                "  Refactor   IPC \n",
                Some("  Original   Name "),
                now
            ),
            Ok(ExplicitTitle {
                title: "Refactor IPC".into(),
                baseline_native_title: Some("Original Name".into()),
                native_synced_title: None,
                pinned: false,
            })
        );
        assert_eq!(
            get_entry_at(&file, AgentKind::Codex, "s1", now),
            Some(ExplicitTitle {
                title: "Refactor IPC".into(),
                baseline_native_title: Some("Original Name".into()),
                native_synced_title: None,
                pinned: false,
            })
        );
        // Different family does not collide on the same session id.
        assert_eq!(get_at(&file, AgentKind::Claude, "s1", now), None);

        // Updating overwrites the previous title and baseline immediately.
        assert_eq!(
            set_at(
                &file,
                AgentKind::Codex,
                "s1",
                "Ship release",
                None,
                now + 10
            ),
            Ok(ExplicitTitle {
                title: "Ship release".into(),
                baseline_native_title: None,
                native_synced_title: None,
                pinned: false,
            })
        );
        assert_eq!(
            get_entry_at(&file, AgentKind::Codex, "s1", now + 10),
            Some(ExplicitTitle {
                title: "Ship release".into(),
                baseline_native_title: None,
                native_synced_title: None,
                pinned: false,
            })
        );

        assert!(clear_at(&file, AgentKind::Codex, "s1", now + 20));
        assert!(!clear_at(&file, AgentKind::Codex, "s1", now + 20));
        assert_eq!(get_at(&file, AgentKind::Codex, "s1", now + 20), None);
    }

    #[test]
    fn manual_title_supersedes_follows_per_family_baseline_rules() {
        // Codex / Claude / Grok / Pi: None -> Some(manual) supersedes, identical baseline does not.
        for kind in [
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Grok,
            AgentKind::Pi,
        ] {
            assert_eq!(manual_title_supersedes(kind, "Mine", None, None), None);
            assert_eq!(
                manual_title_supersedes(kind, "Mine", None, Some("  User Rename  ")),
                Some("User Rename".into())
            );
            assert_eq!(
                manual_title_supersedes(kind, "Mine", Some("User Rename"), Some("User   Rename")),
                None
            );
            assert_eq!(
                manual_title_supersedes(kind, "Mine", Some("Old Rename"), Some("New Rename")),
                Some("New Rename".into())
            );
        }

        // Cursor: None -> Some(auto) must NOT supersede; Some(old) -> Some(new) DOES supersede.
        assert_eq!(
            manual_title_supersedes(AgentKind::Cursor, "Mine", None, Some("Async Auto Title")),
            None
        );
        assert_eq!(
            manual_title_supersedes(
                AgentKind::Cursor,
                "Mine",
                Some("Auto Title"),
                Some("Auto Title")
            ),
            None
        );
        assert_eq!(
            manual_title_supersedes(
                AgentKind::Cursor,
                "Mine",
                Some("Auto Title"),
                Some("Manual Rename")
            ),
            Some("Manual Rename".into())
        );
    }

    #[test]
    fn a_native_title_equal_to_the_explicit_one_is_no_rename() {
        // What this side wrote into the Agent reads back as the Agent's title; the baseline taken
        // before that write is stale, yet nothing supersedes. Spacing is not a difference.
        for kind in [
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Grok,
            AgentKind::Pi,
            AgentKind::Cursor,
        ] {
            assert_eq!(
                manual_title_supersedes(
                    kind,
                    "Fix the build",
                    Some("Old name"),
                    Some(" Fix  the build ")
                ),
                None,
                "{kind:?}"
            );
            // A different title after it is still the person's rename.
            assert_eq!(
                manual_title_supersedes(
                    kind,
                    "Fix the build",
                    Some("Fix the build"),
                    Some("Something else")
                ),
                Some("Something else".into()),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn marking_a_title_native_synced_advances_the_baseline_and_survives_the_same_title() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        let now = 1_700_000_000_000u64;
        set_at(
            &file,
            AgentKind::Cursor,
            "s1",
            "Fix the build",
            Some("Old name"),
            now,
        )
        .unwrap();

        assert!(mark_native_synced_at(
            &file,
            AgentKind::Cursor,
            "s1",
            "Fix the build",
            now + 1
        ));
        let entry = get_entry_at(&file, AgentKind::Cursor, "s1", now + 1).unwrap();
        assert_eq!(entry.native_synced_title.as_deref(), Some("Fix the build"));
        assert_eq!(
            entry.baseline_native_title.as_deref(),
            Some("Fix the build"),
            "the Agent now shows this title, so it is the baseline"
        );

        // Naming the session with the same title again keeps the record, so it is not written twice.
        let again = set_at(
            &file,
            AgentKind::Cursor,
            "s1",
            "Fix the build",
            Some("Fix the build"),
            now + 2,
        )
        .unwrap();
        assert_eq!(again.native_synced_title.as_deref(), Some("Fix the build"));

        // A different title starts unsynced.
        let next = set_at(
            &file,
            AgentKind::Cursor,
            "s1",
            "Ship the release",
            Some("Fix the build"),
            now + 3,
        )
        .unwrap();
        assert_eq!(next.native_synced_title, None);
    }

    #[test]
    fn a_late_native_write_for_an_older_title_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        let now = 1_700_000_000_000u64;
        set_at(&file, AgentKind::Codex, "s1", "First", None, now).unwrap();
        set_at(&file, AgentKind::Codex, "s1", "Second", None, now + 1).unwrap();
        assert!(!mark_native_synced_at(
            &file,
            AgentKind::Codex,
            "s1",
            "First",
            now + 2
        ));
        let entry = get_entry_at(&file, AgentKind::Codex, "s1", now + 2).unwrap();
        assert_eq!(entry.title, "Second");
        assert_eq!(entry.native_synced_title, None);
        // Nor does it resurrect an entry that was cleared.
        assert!(clear_at(&file, AgentKind::Codex, "s1", now + 3));
        assert!(!mark_native_synced_at(
            &file,
            AgentKind::Codex,
            "s1",
            "Second",
            now + 4
        ));
        assert_eq!(get_entry_at(&file, AgentKind::Codex, "s1", now + 4), None);
    }

    #[test]
    fn an_entry_written_before_native_sync_existed_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        std::fs::write(
            &file,
            r#"{"version":1,"entries":{"codex:s1":{"title":"Old entry","baselineNativeTitle":"Base","updatedAtMs":1700000000000}}}"#,
        )
        .unwrap();
        let entry = get_entry_at(&file, AgentKind::Codex, "s1", 1_700_000_000_500).unwrap();
        assert_eq!(entry.title, "Old entry");
        assert_eq!(entry.baseline_native_title.as_deref(), Some("Base"));
        assert_eq!(entry.native_synced_title, None);
    }

    #[test]
    fn prune_drops_expired_and_caps_entry_count() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        let base = 1_700_000_000_000u64;

        assert!(set_at(&file, AgentKind::Codex, "old", "Expired", None, base).is_ok());
        let later = base + TTL_MS + 1;
        assert_eq!(get_at(&file, AgentKind::Codex, "old", later), None);

        let mut entries = BTreeMap::new();
        for i in 0..(MAX_ENTRIES + 15) {
            entries.insert(
                format!("codex:s{i:03}"),
                Entry {
                    title: format!("Task {i}"),
                    codex_protected: false,
                    antigravity_manual: None,
                    baseline_native_title: None,
                    native_synced_title: None,
                    pinned: false,
                    updated_at_ms: later + i as u64,
                },
            );
        }
        prune(&mut entries, later + 1000);
        assert_eq!(entries.len(), MAX_ENTRIES);
        assert!(!entries.contains_key("codex:s000"));
        assert!(entries.contains_key(&format!("codex:s{:03}", MAX_ENTRIES + 14)));
    }

    #[test]
    fn a_user_title_is_pinned_and_outlives_the_time_to_live() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        let now = 1_700_000_000_000u64;

        let user = set_user_at(
            &file,
            AgentKind::Claude,
            "s1",
            "  My   plan ",
            Some("Native name"),
            now,
        )
        .unwrap();
        assert_eq!(user.title, "My plan");
        assert!(user.pinned);
        assert_eq!(user.baseline_native_title.as_deref(), Some("Native name"));
        set_at(&file, AgentKind::Codex, "s2", "Agent title", None, now).unwrap();

        let later = now + TTL_MS + 1_000;
        assert_eq!(
            get_entry_at(&file, AgentKind::Claude, "s1", later).map(|e| (e.title, e.pinned)),
            Some(("My plan".into(), true))
        );
        // The Agent's own title expired by then.
        assert_eq!(get_at(&file, AgentKind::Codex, "s2", later), None);
        assert_eq!(
            set_user_at(&file, AgentKind::Claude, "  ", "x", None, now),
            Err(SetError::Empty)
        );
        assert_eq!(
            set_user_at(&file, AgentKind::Claude, "s1", " \n ", None, now),
            Err(SetError::Empty)
        );
    }

    #[test]
    fn a_pinned_title_is_the_last_one_to_be_evicted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-titles.json");
        let now = 1_700_000_000_000u64;
        set_user_at(&file, AgentKind::Claude, "mine", "Mine", None, now).unwrap();
        for n in 0..MAX_ENTRIES + 20 {
            set_at(
                &file,
                AgentKind::Codex,
                &format!("agent-{n}"),
                "Agent title",
                None,
                now + 1 + n as u64,
            )
            .unwrap();
        }
        assert_eq!(
            get_at(&file, AgentKind::Claude, "mine", now + 10_000),
            Some("Mine".into()),
            "the oldest entry is the person's, and the Agent's titles went first"
        );
        assert_eq!(read_entries_cached(&file, now + 10_000).len(), MAX_ENTRIES);
    }

    #[test]
    fn the_refusal_names_the_agent_and_tells_it_to_stop_naming() {
        let text = pinned_refusal(AgentKind::Cursor);
        assert!(text.starts_with("skipped: Cursor is preserving a manually chosen title."));
        assert!(text.contains("Stop automatic naming"));
    }
}
