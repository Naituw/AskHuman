//! A session's earlier exchanges for the phone, Mac side (docs/specs/ios-session-history.md §6.2), and the
//! pictures in them (docs/specs/ios-history-pictures.md §6).
//!
//! Reads the reply history (`history.rs`) of one exact native Agent session, the same
//! definition of "a real session" as `reply-history.md` F1, and projects every entry with the pure
//! `ios::history_view`. The read is blocking file IO, so it runs in `spawn_blocking`. This is also the
//! only place that looks at the picture files themselves ([`DiskPictures`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::agents::title_history::TitlePeriod;
use crate::history::{HistoryEntry, HistorySnapshot, SendsPage};
use crate::ios::history_view::{
    exchange_of, exchange_with_pictures, find_inline_asset, find_picture, inline_asset_id,
    keep_refs_for, picture_id, populate_inline_assets, title_changes, PictureProbe, PictureSlot,
};
use crate::ios::message_refs;
use crate::ios::views::{history_thumbnail, mime_for, split_agent_key, AssetSource};
use crate::ios::wire::{self, SESSION_HISTORY_PAGE_MAX};

/// Whether the history is switched on. Only the general settings are needed, so the keychain is not read.
fn history_enabled() -> bool {
    crate::config::AppConfig::load_without_secrets()
        .general
        .history_limit()
        > 0
}

/// The page for one `history.session.get`. An unreadable key, a session without records and a
/// history that is switched off all give an empty page, never an error. The titles the session has had
/// ride on the page whatever the reply history holds (docs/specs/session-title-sync.md §7.5).
pub(super) async fn session_history(
    state: Option<std::sync::Arc<super::ServerState>>,
    get: &wire::SessionHistoryGet,
) -> wire::SessionHistory {
    let get = get.clone();
    let fallback = wire::SessionHistory::empty(&get.req_id, &get.agent_key);
    tokio::task::spawn_blocking(move || {
        // Lazily build the local agent-ref index at most once across all exchanges on this page.
        let cached_index = std::cell::OnceCell::new();
        let resolver = |texts: &[&str]| {
            message_refs::resolve_with_agent_ref(texts, || {
                cached_index.get_or_init(|| match state.as_deref() {
                    Some(live) => super::ios::live_agent_ref_index(live),
                    None => crate::agent_refs::ResolutionIndex::load_local_from_disk(),
                })
            })
        };
        page_with(
            &get,
            history_enabled(),
            crate::history::sends_for_session_before,
            crate::agents::title_history::periods,
            &DiskPictures,
            &resolver,
        )
    })
    .await
    .unwrap_or(fallback)
}

/// The answer for one `history.exchange.get`: the recorded exchange with its pictures, or none when the
/// Mac has no such record or the history is switched off.
pub(super) async fn history_exchange(
    state: Option<std::sync::Arc<super::ServerState>>,
    get: &wire::HistoryExchangeGet,
) -> wire::HistoryExchange {
    let get = get.clone();
    let fallback = wire::HistoryExchange::empty(&get.req_id, &get.id);
    tokio::task::spawn_blocking(move || {
        let resolver = |texts: &[&str]| {
            message_refs::resolve_with_agent_index(texts, || match state.as_deref() {
                Some(live) => super::ios::live_agent_ref_index(live),
                None => crate::agent_refs::ResolutionIndex::load_local_from_disk(),
            })
        };
        exchange_with(
            &get,
            history_enabled(),
            crate::history::entry_by_id,
            &DiskPictures,
            &resolver,
        )
    })
    .await
    .unwrap_or(fallback)
}

/// The file behind the picture the phone asked for with `asset.get`, found by the id the Mac gave it in an
/// exchange (docs/specs/ios-history-pictures.md HP7). `None` for an id that was never given out, a history
/// that is switched off, and a file that is not there any more.
pub(super) async fn history_picture(asset_id: &str) -> Option<AssetSource> {
    let asset_id = asset_id.to_string();
    tokio::task::spawn_blocking(move || {
        picture_source_from_snapshot(
            &asset_id,
            history_enabled(),
            crate::history::snapshot,
            &DiskPictures,
        )
    })
    .await
    .ok()
    .flatten()
}

/// `read` fetches the exchanges older than a cursor: `(agent kind, session id, before_ms, before_id,
/// limit)`, and `titles` the titles a session has had: `(agent kind, session id)`. The daemon passes the
/// history file's readers; the tests pass scripts. The pictures are only looked at when the phone asked for
/// them, and the todos the texts link to only when it opens such links (`refs` looks them up). A cursor below every
/// exchange (the phone passes 1 ms) gets no exchanges, and still the titles.
fn page_with(
    get: &wire::SessionHistoryGet,
    enabled: bool,
    read: impl FnOnce(&str, &str, i64, Option<&str>, usize) -> SendsPage,
    titles: impl FnOnce(&str, &str) -> Vec<TitlePeriod>,
    probe: &dyn PictureProbe,
    refs: &dyn Fn(&[&str]) -> Vec<wire::RefView>,
) -> wire::SessionHistory {
    let mut page = wire::SessionHistory::empty(&get.req_id, &get.agent_key);
    let Some((kind, session_id)) = split_agent_key(&get.agent_key) else {
        return page;
    };
    // The titles are not part of the reply history: a Mac that keeps no replies still knows what its sessions
    // were called, and the switch of the title history only decides whether new changes are recorded.
    page.title_history = title_changes(&titles(kind.as_str(), session_id));
    if !enabled {
        return page;
    }
    let limit = (get.limit as usize).clamp(1, SESSION_HISTORY_PAGE_MAX);
    let found = read(
        kind.as_str(),
        session_id,
        get.before_ms,
        get.before_id.as_deref(),
        limit,
    );
    page.items = found
        .entries
        .iter()
        .map(|entry| {
            let mut exchange = if get.pictures {
                exchange_with_pictures(entry, probe)
            } else {
                exchange_of(entry)
            };
            if get.inline_assets {
                populate_inline_assets(entry, &mut exchange, probe);
            }
            keep_refs_for(entry, &mut exchange, get.refs, get.agent_refs, refs);
            exchange
        })
        .collect();
    page.more = found.more;
    page
}

/// One own exchange by its id, `find` being the history's reader. Peer-mirrored remote entries are skipped.
fn exchange_with(
    get: &wire::HistoryExchangeGet,
    enabled: bool,
    find: impl FnOnce(&str) -> Option<HistoryEntry>,
    probe: &dyn PictureProbe,
    refs: &dyn Fn(&[&str]) -> Vec<wire::RefView>,
) -> wire::HistoryExchange {
    let mut answer = wire::HistoryExchange::empty(&get.req_id, &get.id);
    if enabled {
        answer.item = find(&get.id).filter(crate::history::is_own).map(|entry| {
            let mut exchange = exchange_with_pictures(&entry, probe);
            if get.inline_assets {
                populate_inline_assets(&entry, &mut exchange, probe);
            }
            keep_refs_for(&entry, &mut exchange, get.refs, get.agent_refs, refs);
            exchange
        });
    }
    answer
}

/// Index each own picture slot to the first entry holding it, keeping `find_picture` as the
/// single source of truth for resolving paths and display names.
fn build_picture_index(entries: &[HistoryEntry]) -> HashMap<String, usize> {
    let mut pictures = HashMap::new();
    for (entry_idx, entry) in entries.iter().enumerate() {
        if !crate::history::is_own(entry) {
            continue;
        }
        for (index, _) in entry
            .message
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.is_image)
            .take(wire::HISTORY_PICTURES_MAX)
        {
            pictures
                .entry(picture_id(&entry.id, PictureSlot::Message(index)))
                .or_insert(entry_idx);
        }
        for (question, answer) in entry.answers.iter().take(entry.questions.len()).enumerate() {
            for index in 0..answer.images.len().min(wire::HISTORY_PICTURES_MAX) {
                pictures
                    .entry(picture_id(
                        &entry.id,
                        PictureSlot::Reply { question, index },
                    ))
                    .or_insert(entry_idx);
            }
        }
    }
    pictures
}

/// Index every local href. Only live resolution can tell which symlinks collapse
/// to one target, which key is primary and which targets fit under the limit.
fn build_inline_candidate_index(entries: &[HistoryEntry]) -> HashMap<String, Vec<usize>> {
    let mut candidates: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, entry) in entries.iter().enumerate() {
        if !crate::history::is_own(entry) || !entry.is_markdown {
            continue;
        }
        let base_dir =
            (!entry.project.trim().is_empty()).then(|| Path::new(entry.project.as_str()));
        let texts = std::iter::once(entry.message.text.as_str())
            .chain(entry.questions.iter().map(|q| q.message.as_str()));
        for text in texts {
            // Local Markdown links and images need '[' or '<', as do raw HTML tags.
            // Bare web and email autolinks have non-file schemes.
            if !text.as_bytes().iter().any(|&b| b == b'[' || b == b'<') {
                continue;
            }
            for link in crate::inline_links::extract_markdown_links(text) {
                if crate::inline_links::resolve_local_path(&link.canonical, base_dir).is_none() {
                    continue;
                }
                let id = inline_asset_id(&entry.id, &link.ref_key);
                let indices = candidates.entry(id).or_default();
                if indices.last() != Some(&idx) {
                    indices.push(idx);
                }
            }
        }
    }
    candidates
}

/// Resolve the requested id against one history revision, probing the file on every hit.
fn picture_source_from_snapshot(
    asset_id: &str,
    enabled: bool,
    snapshot: impl FnOnce() -> Arc<HistorySnapshot>,
    probe: &dyn PictureProbe,
) -> Option<AssetSource> {
    if !enabled {
        return None;
    }
    let snapshot = snapshot();
    let pictures = snapshot
        .ios_pictures
        .get_or_init(|| build_picture_index(&snapshot.entries));
    let found = match pictures.get(asset_id) {
        Some(&entry_idx) => find_picture(std::iter::once(&snapshot.entries[entry_idx]), asset_id)?,
        None => {
            let indices = snapshot
                .ios_inline_candidates
                .get_or_init(|| build_inline_candidate_index(&snapshot.entries))
                .get(asset_id)?;
            find_inline_asset(indices.iter().map(|&idx| &snapshot.entries[idx]), asset_id)?
        }
    };
    let size = probe.size(&found.path)?;
    Some(AssetSource {
        asset_id: asset_id.to_string(),
        mime: mime_for(&found.name).to_string(),
        name: found.name,
        path: found.path,
        size,
        sha256: None,
    })
}

#[cfg(test)]
fn picture_source(
    asset_id: &str,
    enabled: bool,
    entries: impl FnOnce() -> Vec<HistoryEntry>,
    probe: &dyn PictureProbe,
) -> Option<AssetSource> {
    picture_source_from_snapshot(
        asset_id,
        enabled,
        || Arc::new(HistorySnapshot::from_entries_for_test(entries())),
        probe,
    )
}

// ---------------------------------------------------------------- the files

/// What identifies one version of a picture file: its path, its size and when it was modified.
type ThumbKey = (PathBuf, u64, u128);

/// How many thumbnails are kept: about 6 KiB each, so a few megabytes at most.
const THUMB_CACHE_MAX: usize = 256;

/// The thumbnails already made. A page carries the same pictures again each time the phone opens a
/// session or a record, and decoding a screenshot takes a few milliseconds, so they are kept. An entry
/// of `None` is a file that cannot be decoded, which is not worth trying again either.
#[derive(Default)]
struct ThumbCache {
    made: HashMap<ThumbKey, Option<Vec<u8>>>,
}

impl ThumbCache {
    fn get(&self, key: &ThumbKey) -> Option<Option<Vec<u8>>> {
        self.made.get(key).cloned()
    }

    /// Remembers a thumbnail. When the cache is full it starts over: the pictures a phone looks at
    /// together are few, so keeping the most recent ones is not worth bookkeeping.
    fn put(&mut self, key: ThumbKey, thumb: Option<Vec<u8>>) {
        if self.made.len() >= THUMB_CACHE_MAX && !self.made.contains_key(&key) {
            self.made.clear();
        }
        self.made.insert(key, thumb);
    }
}

fn thumb_cache() -> &'static Mutex<ThumbCache> {
    static CACHE: OnceLock<Mutex<ThumbCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ThumbCache::default()))
}

/// The pictures as they are on this Mac's disk.
pub(super) struct DiskPictures;

fn regular_file(path: &Path) -> Option<std::fs::Metadata> {
    std::fs::metadata(path).ok().filter(|meta| meta.is_file())
}

impl PictureProbe for DiskPictures {
    fn size(&self, path: &Path) -> Option<u64> {
        regular_file(path).map(|meta| meta.len())
    }

    fn thumbnail(&self, path: &Path) -> Option<Vec<u8>> {
        let meta = regular_file(path)?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let key = (path.to_path_buf(), meta.len(), modified);
        if let Some(hit) = thumb_cache().lock().ok()?.get(&key) {
            return hit;
        }
        // Decoding happens outside the lock: two pages asking for the same picture at once make it twice
        // rather than one waiting for the other.
        let made = history_thumbnail(path);
        if let Ok(mut cache) = thumb_cache().lock() {
            cache.put(key, made.clone());
        }
        made
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;

    use super::*;
    use crate::history::{bench, HistoryAnswer, HistoryEntry, RemoteOutcome, RemoteRecord};
    use crate::models::{ChannelAction, FileAttachment, MessagePrompt, Question};

    fn get(key: &str, limit: u32) -> wire::SessionHistoryGet {
        wire::SessionHistoryGet {
            req_id: "7".into(),
            agent_key: key.into(),
            before_ms: 1_000,
            before_id: Some("cursor-id".into()),
            limit,
            pictures: false,
            inline_assets: false,
            refs: false,
            agent_refs: false,
        }
    }

    fn entry(id: &str, at: i64) -> HistoryEntry {
        HistoryEntry {
            winner_device: None,
            device_name: None,
            platform: None,
            id: id.into(),
            timestamp_ms: at,
            asked_at_ms: None,
            project: "/work".into(),
            source: "Codex".into(),
            agent_kind: Some("codex".into()),
            agent_session_id: Some("s:1".into()),
            session_title: None,
            mcp_instance_id: None,
            channel: "popup".into(),
            action: ChannelAction::Send,
            is_markdown: false,
            message: MessagePrompt::new("hello".into(), Vec::new()),
            questions: vec![Question::new("ok?".into(), Vec::new())],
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

    /// An entry whose message carries two images and a PDF, and whose answer carries one image.
    fn entry_with_files(id: &str) -> HistoryEntry {
        let mut recorded = entry(id, 500);
        recorded.message.files = ["a.png", "plan.pdf", "b.png"]
            .iter()
            .map(|name| FileAttachment {
                path: format!("/work/{name}"),
                name: (*name).into(),
                size: 1,
                is_image: name.ends_with(".png"),
            })
            .collect();
        recorded.answers = vec![crate::history::HistoryAnswer {
            images: vec!["/tmp/reply.png".into()],
            ..Default::default()
        }];
        recorded
    }

    /// A probe over a made-up disk: the files that exist, with their size. It records every file it was
    /// asked a thumbnail of, and says every thumbnail is the same few bytes.
    #[derive(Default)]
    struct Disk {
        files: HashMap<String, u64>,
        thumbnails: RefCell<Vec<String>>,
    }

    impl Disk {
        fn with(files: &[(&str, u64)]) -> Self {
            Self {
                files: files.iter().map(|(p, s)| (p.to_string(), *s)).collect(),
                ..Default::default()
            }
        }
    }

    impl PictureProbe for Disk {
        fn size(&self, path: &Path) -> Option<u64> {
            self.files.get(path.to_str().unwrap()).copied()
        }
        fn thumbnail(&self, path: &Path) -> Option<Vec<u8>> {
            self.thumbnails
                .borrow_mut()
                .push(path.to_str().unwrap().to_string());
            Some(b"jpeg".to_vec())
        }
    }

    type Call = (String, String, i64, Option<String>, usize);

    /// Runs `page_with` against a script and returns the page with the calls the reader saw.
    fn run(
        get: &wire::SessionHistoryGet,
        enabled: bool,
        found: SendsPage,
    ) -> (wire::SessionHistory, Vec<Call>) {
        run_on(get, enabled, found, &Disk::default())
    }

    fn run_on(
        get: &wire::SessionHistoryGet,
        enabled: bool,
        found: SendsPage,
        probe: &dyn PictureProbe,
    ) -> (wire::SessionHistory, Vec<Call>) {
        let calls = RefCell::new(Vec::new());
        let page = page_with(
            get,
            enabled,
            |kind, session, ms, id, limit| {
                calls.borrow_mut().push((
                    kind.to_string(),
                    session.to_string(),
                    ms,
                    id.map(str::to_string),
                    limit,
                ));
                found
            },
            |_, _| Vec::new(),
            probe,
            &|_| Vec::new(),
        );
        (page, calls.into_inner())
    }

    fn period(title: &str, from_ms: i64) -> TitlePeriod {
        TitlePeriod {
            title: title.into(),
            src: crate::agents::title_history::TitleSource::Agent,
            from_ms,
            to_ms: None,
            requests: None,
        }
    }

    /// Runs `page_with` over a session whose titles are `periods`, returning the page and what the title
    /// reader was asked for.
    fn run_titles(
        get: &wire::SessionHistoryGet,
        enabled: bool,
        periods: Vec<TitlePeriod>,
    ) -> (wire::SessionHistory, Vec<(String, String)>) {
        let asked = RefCell::new(Vec::new());
        let page = page_with(
            get,
            enabled,
            |_, _, _, _, _| found(&["a"], false),
            |kind, session| {
                asked
                    .borrow_mut()
                    .push((kind.to_string(), session.to_string()));
                periods
            },
            &Disk::default(),
            &|_| Vec::new(),
        );
        (page, asked.into_inner())
    }

    fn found(ids: &[&str], more: bool) -> SendsPage {
        SendsPage {
            entries: ids
                .iter()
                .enumerate()
                .map(|(index, id)| entry(id, 500 - index as i64))
                .collect(),
            more,
        }
    }

    #[test]
    fn the_cursor_and_the_exact_session_reach_the_reader_and_the_page_echoes_the_request() {
        // The session id keeps its own colons.
        let (page, calls) = run(&get("codex:s:1", 8), true, found(&["b", "a"], true));
        assert_eq!(
            calls,
            [(
                "codex".to_string(),
                "s:1".to_string(),
                1_000,
                Some("cursor-id".to_string()),
                8
            )]
        );
        assert_eq!(page.req_id, "7");
        assert_eq!(page.agent_key, "codex:s:1");
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert!(page.more);
        assert_eq!(page.items[0].message, "hello");
        assert_eq!(page.items[0].qs[0].text, "ok?");
    }

    const LINKED: &str = "a1b2c3d4-0000-4000-8000-000000000001";

    fn linked_entry(id: &str) -> HistoryEntry {
        let mut recorded = entry(id, 400);
        recorded.is_markdown = true;
        recorded.message.text = format!("About {}", crate::todo_refs::link("Fix login", LINKED));
        recorded
    }

    fn done_ref() -> wire::RefView {
        wire::RefView::todo(LINKED, "done", Some("p1".into()))
    }

    #[test]
    fn links_to_todos_are_kept_and_resolved_only_for_a_phone_that_opens_them() {
        for opens in [false, true] {
            let mut ask = get("codex:s:1", 8);
            ask.refs = opens;
            let looked_up = RefCell::new(0);
            let page = page_with(
                &ask,
                true,
                |_, _, _, _, _| SendsPage {
                    entries: vec![linked_entry("a")],
                    more: false,
                },
                |_, _| Vec::new(),
                &Disk::default(),
                &|_| {
                    *looked_up.borrow_mut() += 1;
                    vec![done_ref()]
                },
            );
            let exchange = &page.items[0];
            if opens {
                assert!(exchange.message.contains("askhuman://todo/"), "{opens}");
                assert_eq!(exchange.refs, [done_ref()]);
                assert_eq!(*looked_up.borrow(), 1);
            } else {
                assert_eq!(exchange.message, "About 📌 Fix login (#a1b2c3d4)");
                assert!(exchange.refs.is_empty());
                assert_eq!(*looked_up.borrow(), 0, "nothing is looked up for it");
            }
        }
    }

    #[test]
    fn one_exchange_asked_for_by_id_keeps_its_links_for_a_phone_that_opens_them() {
        let disk = Disk::default();
        let mut ask = exchange_get("req-7");
        ask.refs = true;
        let answer = exchange_with(&ask, true, |id| Some(linked_entry(id)), &disk, &|_| {
            vec![done_ref()]
        });
        let item = answer.item.expect("the record");
        assert!(item.message.contains("askhuman://todo/"));
        assert_eq!(item.refs, [done_ref()]);

        ask.refs = false;
        let plain = exchange_with(&ask, true, |id| Some(linked_entry(id)), &disk, &|_| {
            panic!("not asked")
        });
        assert_eq!(
            plain.item.unwrap().message,
            "About 📌 Fix login (#a1b2c3d4)"
        );
    }

    #[test]
    fn history_gates_todo_and_agent_refs_independently() {
        let mut recorded = entry("m1", 400);
        recorded.is_markdown = true;
        recorded.message.text = format!(
            "Todo {} and agent {}",
            crate::todo_refs::link("Fix login", LINKED),
            crate::agent_refs::link(
                crate::agents::AgentKind::Codex,
                "0195a1b2-3c4d-7e8f",
                Some("Old label"),
            )
        );
        let agent_ref = wire::RefView {
            kind: "agent".into(),
            id: "codex:0195a1b2-3c4d-7e8f".into(),
            state: "working".into(),
            project: None,
            resolved_id: Some("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b".into()),
            agent_kind: Some("codex".into()),
            title: Some("Latest title".into()),
            ambiguous: false,
        };
        let disk = Disk::default();

        // Peer opens todo refs but NOT agent refs: todo link kept, agent link flattened with live title.
        let mut ask = get("codex:s:1", 8);
        ask.refs = true;
        ask.agent_refs = false;
        let page = page_with(
            &ask,
            true,
            |_, _, _, _, _| SendsPage {
                entries: vec![recorded.clone()],
                more: false,
            },
            |_, _| Vec::new(),
            &disk,
            &|_| vec![done_ref(), agent_ref.clone()],
        );
        let ex = &page.items[0];
        assert!(ex.message.contains("askhuman://todo/"), "{}", ex.message);
        assert!(!ex.message.contains("askhuman://agent/"), "{}", ex.message);
        assert!(
            ex.message.contains("[Codex] Latest title"),
            "{}",
            ex.message
        );
        assert_eq!(ex.refs, vec![done_ref()]);

        // Peer opens both todo refs and agent refs: both links and RefViews are preserved.
        let mut ex_ask = exchange_get("m1");
        ex_ask.refs = true;
        ex_ask.agent_refs = true;
        let answer = exchange_with(&ex_ask, true, |_| Some(recorded), &disk, &|_| {
            vec![done_ref(), agent_ref.clone()]
        });
        let item = answer.item.expect("exchange");
        assert!(item.message.contains("askhuman://todo/"));
        assert!(item
            .message
            .contains("askhuman://agent/codex:0195a1b2-3c4d-7e8f"));
        assert_eq!(item.refs, vec![done_ref(), agent_ref]);
    }

    #[test]
    fn the_limit_is_kept_within_range() {
        let (_, calls) = run(&get("codex:s:1", 0), true, found(&[], false));
        assert_eq!(calls[0].4, 1);
        let (_, calls) = run(&get("codex:s:1", 500), true, found(&[], false));
        assert_eq!(calls[0].4, SESSION_HISTORY_PAGE_MAX);
    }

    #[test]
    fn a_key_that_is_not_a_session_gives_an_empty_page_and_reads_nothing() {
        for key in ["", "codex", "codex:", ":s1", "nope:s1", "mcp:instance"] {
            let (page, calls) = run(&get(key, 8), true, found(&["a"], true));
            assert!(calls.is_empty(), "{key} was read");
            assert!(page.items.is_empty() && !page.more, "{key} is not empty");
            assert_eq!(page.req_id, "7");
            assert_eq!(page.agent_key, key);
        }
    }

    #[test]
    fn a_switched_off_history_gives_an_empty_page_and_reads_nothing() {
        let (page, calls) = run(&get("codex:s1", 8), false, found(&["a"], true));
        assert!(calls.is_empty());
        assert!(page.items.is_empty() && !page.more);
    }

    // ------------------------------------------------------------ title history

    #[test]
    fn a_session_with_several_titles_sends_them_oldest_first_on_its_page() {
        let (page, asked) = run_titles(
            &get("codex:s:1", 8),
            true,
            vec![period("First", 100), period("Second", 200)],
        );
        assert_eq!(asked, [("codex".to_string(), "s:1".to_string())]);
        let titles: Vec<_> = page
            .title_history
            .iter()
            .map(|change| (change.t, change.title.as_str(), change.src.as_str()))
            .collect();
        assert_eq!(titles, [(100, "First", "agent"), (200, "Second", "agent")]);
        assert_eq!(page.items.len(), 1, "the exchanges are served as before");
    }

    #[test]
    fn a_session_with_one_title_or_none_sends_no_title_history() {
        for periods in [Vec::new(), vec![period("Only", 100)]] {
            let (page, _) = run_titles(&get("codex:s1", 8), true, periods);
            assert!(page.title_history.is_empty());
        }
    }

    #[test]
    fn the_titles_come_with_a_page_of_no_exchanges_and_when_the_reply_history_is_off() {
        // The phone asks for the titles alone with a cursor below every exchange.
        let mut ask = get("codex:s1", 1);
        ask.before_ms = 1;
        ask.before_id = None;
        let periods = || vec![period("First", 100), period("Second", 200)];
        let (page, _) = run_titles(&ask, true, periods());
        assert_eq!(page.title_history.len(), 2);

        let (page, _) = run_titles(&get("codex:s1", 8), false, periods());
        assert!(page.items.is_empty() && !page.more);
        assert_eq!(page.title_history.len(), 2);
    }

    #[test]
    fn a_key_that_is_not_a_session_reads_no_titles() {
        for key in ["", "codex", "nope:s1", "mcp:instance"] {
            let (page, asked) =
                run_titles(&get(key, 8), true, vec![period("a", 1), period("b", 2)]);
            assert!(asked.is_empty(), "{key} asked for titles");
            assert!(page.title_history.is_empty(), "{key} has titles");
        }
    }

    // ------------------------------------------------------------ pictures

    fn page_of(entries: Vec<HistoryEntry>) -> SendsPage {
        SendsPage {
            entries,
            more: false,
        }
    }

    #[test]
    fn a_page_carries_pictures_only_when_the_phone_asked_for_them() {
        let disk = Disk::with(&[
            ("/work/a.png", 10),
            ("/work/b.png", 20),
            ("/tmp/reply.png", 5),
        ]);
        let mut request = get("codex:s:1", 8);

        // Not asked for: the page is the plain one and the files are not even looked at.
        let (plain, _) = run_on(&request, true, page_of(vec![entry_with_files("x")]), &disk);
        assert!(plain.items[0].pictures.is_empty());
        assert!(plain.items[0].qs[0].pictures.is_empty());
        assert_eq!(plain.items[0].attachments, 3, "still counted");
        assert!(disk.thumbnails.borrow().is_empty());

        request.pictures = true;
        let (rich, _) = run_on(&request, true, page_of(vec![entry_with_files("x")]), &disk);
        let item = &rich.items[0];
        assert_eq!(
            item.pictures
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["a.png", "b.png"]
        );
        assert_eq!(item.pictures[0].size, 10);
        assert!(item.pictures[0].thumb.is_some());
        assert_eq!(item.qs[0].pictures[0].name, "reply.png");
        assert_eq!(item.attachments, 3);
        assert_eq!(item.qs[0].images, 1);
        assert_eq!(
            item.pictures[0].asset_id,
            picture_id("x", PictureSlot::Message(0))
        );
    }

    #[test]
    fn a_missing_file_makes_a_gone_picture_not_a_missing_one() {
        let disk = Disk::with(&[("/work/a.png", 10)]);
        let mut request = get("codex:s:1", 8);
        request.pictures = true;
        let (page, _) = run_on(&request, true, page_of(vec![entry_with_files("x")]), &disk);
        let item = &page.items[0];
        assert!(!item.pictures[0].gone);
        assert!(item.pictures[1].gone, "b.png is not on the disk");
        assert!(item.qs[0].pictures[0].gone, "neither is the reply image");
        assert_eq!(item.pictures.len(), 2, "the picture is still listed");
    }

    fn exchange_get(id: &str) -> wire::HistoryExchangeGet {
        wire::HistoryExchangeGet {
            req_id: "x9".into(),
            id: id.into(),
            inline_assets: false,
            refs: false,
            agent_refs: false,
        }
    }

    #[test]
    fn an_exchange_is_found_by_its_id_with_its_pictures_and_echoes_the_request() {
        let disk = Disk::with(&[
            ("/work/a.png", 10),
            ("/work/b.png", 20),
            ("/tmp/reply.png", 5),
        ]);
        let asked = RefCell::new(Vec::new());
        let answer = exchange_with(
            &exchange_get("req-7"),
            true,
            |id| {
                asked.borrow_mut().push(id.to_string());
                Some(entry_with_files(id))
            },
            &disk,
            &|_| Vec::new(),
        );
        assert_eq!(asked.into_inner(), ["req-7"]);
        assert_eq!(
            (answer.req_id.as_str(), answer.id.as_str()),
            ("x9", "req-7")
        );
        let item = answer.item.expect("the record");
        assert_eq!(item.id, "req-7");
        assert_eq!(item.pictures.len(), 2);
        assert_eq!(item.qs[0].pictures.len(), 1);
    }

    #[test]
    fn an_exchange_the_mac_does_not_have_or_may_not_show_has_no_item() {
        let disk = Disk::default();
        let none = exchange_with(&exchange_get("gone"), true, |_| None, &disk, &|_| {
            Vec::new()
        });
        assert!(none.item.is_none());
        assert_eq!((none.req_id.as_str(), none.id.as_str()), ("x9", "gone"));

        let asked = RefCell::new(false);
        let off = exchange_with(
            &exchange_get("req-7"),
            false,
            |id| {
                *asked.borrow_mut() = true;
                Some(entry_with_files(id))
            },
            &disk,
            &|_| Vec::new(),
        );
        assert!(off.item.is_none());
        assert!(!asked.into_inner(), "a switched-off history is not read");
    }

    #[test]
    fn a_picture_id_resolves_to_its_file_with_name_type_and_current_size() {
        let disk = Disk::with(&[("/work/b.png", 777), ("/tmp/reply.png", 5)]);
        let recorded = entry_with_files("req-7");
        let id = picture_id("req-7", PictureSlot::Message(2));
        let source = picture_source(&id, true, || vec![recorded.clone()], &disk).expect("found");
        assert_eq!(source.asset_id, id);
        assert_eq!(source.path, PathBuf::from("/work/b.png"));
        assert_eq!(
            (source.name.as_str(), source.mime.as_str(), source.size),
            ("b.png", "image/png", 777)
        );

        let reply = picture_id(
            "req-7",
            PictureSlot::Reply {
                question: 0,
                index: 0,
            },
        );
        let source = picture_source(&reply, true, || vec![recorded.clone()], &disk).unwrap();
        assert_eq!((source.name.as_str(), source.size), ("reply.png", 5));
    }

    #[test]
    fn an_id_that_was_not_given_out_or_whose_file_is_gone_does_not_resolve() {
        let disk = Disk::with(&[("/work/b.png", 777)]);
        let recorded = entry_with_files("req-7");
        let resolve =
            |id: &str, enabled: bool| picture_source(id, enabled, || vec![recorded.clone()], &disk);
        // a.png is in the history but no longer on the disk.
        assert!(resolve(&picture_id("req-7", PictureSlot::Message(0)), true).is_none());
        // The PDF is not a picture; a stranger's id and garbage are nobody's.
        assert!(resolve(&picture_id("req-7", PictureSlot::Message(1)), true).is_none());
        assert!(resolve(&picture_id("req-8", PictureSlot::Message(2)), true).is_none());
        assert!(resolve("nonsense", true).is_none());
        // Switched off: even a good id is not served, and the history is not read.
        let good = picture_id("req-7", PictureSlot::Message(2));
        assert!(resolve(&good, true).is_some());
        assert!(picture_source(&good, false, || panic!("history disabled"), &PanicProbe).is_none());
        assert!(picture_source(&good, true, Vec::new, &PanicProbe).is_none());
    }

    fn remote_record() -> RemoteRecord {
        RemoteRecord {
            host_id: "mac-peer".into(),
            host_name: "Peer Mac".into(),
            host_icon: None,
            outcome: RemoteOutcome::Answered,
            by: None,
            inline_assets: Vec::new(),
            attachment_thumbs: Default::default(),
        }
    }

    fn as_remote(mut recorded: HistoryEntry) -> HistoryEntry {
        recorded.remote = Some(remote_record());
        recorded
    }

    fn inline_id(entry_id: &str, href: &str) -> String {
        let normalized =
            crate::inline_links::normalize_inline_href(href).expect("valid inline href");
        inline_asset_id(entry_id, &normalized.ref_key)
    }

    /// A probe that panics if touched, ensuring skipped entries never hit the filesystem.
    struct PanicProbe;

    impl PictureProbe for PanicProbe {
        fn size(&self, path: &Path) -> Option<u64> {
            panic!("unexpected size probe for {}", path.display());
        }

        fn thumbnail(&self, path: &Path) -> Option<Vec<u8>> {
            panic!("unexpected thumbnail probe for {}", path.display());
        }
    }

    #[test]
    fn exchange_with_skips_peer_mirrored_remote_entries_and_serves_own_entries() {
        let dir = tempfile::tempdir().unwrap();
        let img_path = dir.path().join("diagram.png");
        let doc_path = dir.path().join("plan.md");
        png(&img_path, 40, 40);
        std::fs::write(&doc_path, "# Plan\n").unwrap();

        let mut own_send = entry("req-own", 500);
        own_send.project = dir.path().to_string_lossy().into_owned();
        own_send.is_markdown = true;
        own_send.message.text = format!(
            "![diagram](diagram.png) {}",
            crate::todo_refs::link("Fix login", LINKED)
        );
        own_send.questions[0].message = "Check [plan](plan.md)?".into();
        own_send.message.files = vec![FileAttachment {
            path: img_path.to_string_lossy().into_owned(),
            name: "diagram.png".into(),
            size: 1,
            is_image: true,
        }];
        own_send.answers = vec![crate::history::HistoryAnswer {
            images: vec![img_path.to_string_lossy().into_owned()],
            ..Default::default()
        }];

        let mut remote = as_remote(own_send.clone());
        remote.id = "mac:mac-peer:req-remote".into();

        let mut remote_ask = exchange_get(&remote.id);
        remote_ask.inline_assets = true;
        remote_ask.refs = true;
        let remote_answer = exchange_with(
            &remote_ask,
            true,
            |_| Some(remote.clone()),
            &PanicProbe,
            &|_| panic!("remote entry must not resolve refs"),
        );
        assert_eq!(
            (remote_answer.req_id.as_str(), remote_answer.id.as_str()),
            ("x9", "mac:mac-peer:req-remote")
        );
        assert!(remote_answer.item.is_none());

        let mut own_ask = exchange_get(&own_send.id);
        own_ask.inline_assets = true;
        own_ask.refs = true;
        let own_answer = exchange_with(
            &own_ask,
            true,
            |_| Some(own_send.clone()),
            &DiskPictures,
            &|_| vec![done_ref()],
        );
        let item = own_answer.item.expect("own send entry");
        assert_eq!(item.id, "req-own");
        assert_eq!(item.pictures.len(), 1);
        assert!(!item.pictures[0].gone);
        assert_eq!(item.qs[0].pictures.len(), 1);
        assert!(!item.qs[0].pictures[0].gone);
        assert_eq!(item.inline_assets.len(), 2);
        assert!(item
            .inline_assets
            .iter()
            .all(|inline| inline.asset.as_ref().is_some_and(|asset| !asset.gone)));
        assert_eq!(item.refs, [done_ref()]);

        let mut own_cancel = entry("req-cancel", 400);
        own_cancel.action = ChannelAction::Cancel;
        let cancel_answer = exchange_with(
            &exchange_get(&own_cancel.id),
            true,
            |_| Some(own_cancel.clone()),
            &Disk::default(),
            &|_| Vec::new(),
        );
        assert_eq!(
            cancel_answer.item.expect("own cancel entry").id,
            "req-cancel"
        );
    }

    #[test]
    fn picture_source_skips_peer_mirrored_remote_pictures_and_serves_own_pictures() {
        let disk = Disk::with(&[
            ("/work/a.png", 10),
            ("/work/b.png", 20),
            ("/tmp/reply.png", 5),
        ]);
        let own = entry_with_files("req-own");
        let remote = as_remote(entry_with_files("mac:mac-peer:req-remote"));
        let entries = vec![remote.clone(), own.clone()];

        for slot in [
            PictureSlot::Message(0),
            PictureSlot::Message(2),
            PictureSlot::Reply {
                question: 0,
                index: 0,
            },
        ] {
            let remote_id = picture_id(&remote.id, slot);
            assert!(
                picture_source(&remote_id, true, || entries.clone(), &PanicProbe).is_none(),
                "remote picture {slot:?} must not resolve"
            );
        }

        let own_msg_id = picture_id(&own.id, PictureSlot::Message(2));
        let own_msg = picture_source(&own_msg_id, true, || entries.clone(), &disk)
            .expect("own message picture");
        assert_eq!(own_msg.path, PathBuf::from("/work/b.png"));
        assert_eq!(
            (own_msg.name.as_str(), own_msg.mime.as_str(), own_msg.size),
            ("b.png", "image/png", 20)
        );

        let own_reply_id = picture_id(
            &own.id,
            PictureSlot::Reply {
                question: 0,
                index: 0,
            },
        );
        let own_reply = picture_source(&own_reply_id, true, || entries.clone(), &disk)
            .expect("own reply picture");
        assert_eq!(own_reply.path, PathBuf::from("/tmp/reply.png"));
        assert_eq!(
            (
                own_reply.name.as_str(),
                own_reply.mime.as_str(),
                own_reply.size
            ),
            ("reply.png", "image/png", 5)
        );
    }

    #[test]
    fn picture_source_skips_peer_mirrored_remote_inline_assets_and_serves_own_inline_assets() {
        let dir = tempfile::tempdir().unwrap();
        let img_path = dir.path().join("diagram.png");
        let doc_path = dir.path().join("plan.md");
        png(&img_path, 40, 40);
        std::fs::write(&doc_path, "# Plan\nhello\n").unwrap();
        let img_size = std::fs::metadata(&img_path).unwrap().len();
        let doc_size = std::fs::metadata(&doc_path).unwrap().len();

        let mut own = entry("req-own", 500);
        own.project = dir.path().to_string_lossy().into_owned();
        own.is_markdown = true;
        own.message.text = "![diagram](diagram.png)".into();
        own.questions[0].message = "See [plan](plan.md)?".into();

        let mut remote_rel = as_remote(own.clone());
        remote_rel.id = "mac:mac-peer:rel".into();

        let img_abs = img_path.to_string_lossy().into_owned();
        let doc_abs = doc_path.to_string_lossy().into_owned();
        let mut own_abs = entry("req-own-abs", 500);
        own_abs.project = "/work".into();
        own_abs.is_markdown = true;
        own_abs.message.text = format!("![diagram](<{img_abs}>)");
        own_abs.questions[0].message = format!("See [plan](<{doc_abs}>)?");

        let mut remote_abs = as_remote(own_abs.clone());
        remote_abs.id = "mac:mac-peer:abs".into();
        remote_abs.project = "mac:mac-peer:/work".into();

        let entries = vec![
            remote_rel.clone(),
            remote_abs.clone(),
            own.clone(),
            own_abs.clone(),
        ];

        for (entry_id, href) in [
            (remote_rel.id.as_str(), "diagram.png"),
            (remote_rel.id.as_str(), "plan.md"),
            (remote_abs.id.as_str(), img_abs.as_str()),
            (remote_abs.id.as_str(), doc_abs.as_str()),
        ] {
            let asset_id = inline_id(entry_id, href);
            assert!(
                picture_source(&asset_id, true, || entries.clone(), &PanicProbe).is_none(),
                "remote inline asset {entry_id} ({href}) must not resolve"
            );
        }

        for (entry_id, img_href, doc_href) in [
            (own.id.as_str(), "diagram.png", "plan.md"),
            (own_abs.id.as_str(), img_abs.as_str(), doc_abs.as_str()),
        ] {
            let own_img = picture_source(
                &inline_id(entry_id, img_href),
                true,
                || entries.clone(),
                &DiskPictures,
            )
            .expect("own inline image");
            assert_eq!(own_img.path, img_path);
            assert_eq!(
                (own_img.name.as_str(), own_img.mime.as_str(), own_img.size),
                ("diagram.png", "image/png", img_size)
            );

            let own_doc = picture_source(
                &inline_id(entry_id, doc_href),
                true,
                || entries.clone(),
                &DiskPictures,
            )
            .expect("own inline document");
            assert_eq!(own_doc.path, doc_path);
            assert_eq!(
                (own_doc.name.as_str(), own_doc.mime.as_str(), own_doc.size),
                ("plan.md", "text/markdown", doc_size)
            );
        }
    }

    #[test]
    fn picture_source_skips_remote_matches_even_with_identical_ids() {
        let dir = tempfile::tempdir().unwrap();
        let make = |folder: &str| {
            let root = dir.path().join(folder);
            std::fs::create_dir(&root).unwrap();
            let path = root.join("a.png");
            png(&path, 2, 2);
            let mut e = entry_with_files("same");
            e.project = root.display().to_string();
            e.message.files[0].path = path.display().to_string();
            e.is_markdown = true;
            e.message.text = "![diagram](a.png)".into();
            e
        };
        let peer = as_remote(make("peer"));
        let own = make("own");
        for id in [
            picture_id("same", PictureSlot::Message(0)),
            inline_id("same", "a.png"),
        ] {
            assert!(picture_source(&id, true, || vec![peer.clone()], &PanicProbe).is_none());
            let found =
                picture_source(&id, true, || vec![peer.clone(), own.clone()], &DiskPictures)
                    .unwrap();
            assert_eq!(found.path, dir.path().join("own/a.png"));
        }
    }

    #[test]
    fn picture_source_reads_original_slots_and_markdown_links_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let lookup = |id: &str| picture_source(id, true, || bench::load(&path), &DiskPictures);
        let image = picture_id("item", PictureSlot::Message(2));
        assert!(lookup(&image).is_none());

        let mut e = entry_with_files("item");
        e.project = dir.path().display().to_string();
        e.message.text = "[spec](spec.md) ![shot](a.png)".into();
        e.message.files[1].name = "spec.md".into();
        for file in &mut e.message.files {
            file.path = dir.path().join(&file.name).display().to_string();
        }
        std::fs::write(dir.path().join("spec.md"), "# Spec").unwrap();
        png(&dir.path().join("b.png"), 2, 2);
        std::fs::create_dir(dir.path().join("a.png")).unwrap();
        e.questions.push(Question::new("Next?".into(), vec![]));
        e.answers[0].images = vec![e.message.files[2].path.clone()];
        let reply = dir.path().join("reply.png");
        png(&reply, 3, 3);
        e.answers.push(crate::history::HistoryAnswer {
            images: vec![e.message.files[2].path.clone(), reply.display().to_string()],
            ..Default::default()
        });
        let inline = inline_id("item", "spec.md");
        std::fs::write(&path, serde_json::to_vec(&e).unwrap()).unwrap();
        assert!(lookup(&inline).is_none(), "plain text has no inline assets");
        e.is_markdown = true;
        std::fs::write(&path, serde_json::to_vec(&e).unwrap()).unwrap();
        assert_eq!(lookup(&image).unwrap().path, dir.path().join("b.png"));
        assert!(
            lookup(&picture_id("item", PictureSlot::Message(0))).is_none(),
            "directory"
        );
        assert!(
            lookup(&picture_id("item", PictureSlot::Message(1))).is_none(),
            "non-image"
        );
        assert_eq!(lookup(&inline).unwrap().path, dir.path().join("spec.md"));
        let second = picture_id(
            "item",
            PictureSlot::Reply {
                question: 1,
                index: 1,
            },
        );
        assert_eq!(lookup(&second).unwrap().path, reply);
        std::fs::remove_file(reply).unwrap();
        assert!(lookup(&second).is_none());
    }

    #[test]
    fn picture_source_caps_message_reply_and_unique_inline_slots() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = entry_with_files("limits");
        e.is_markdown = true;
        e.project = dir.path().display().to_string();
        e.message.text = "[duplicate](0.md) ".into();
        for i in 0..=32 {
            std::fs::write(dir.path().join(format!("{i}.md")), "text").unwrap();
            e.message.text.push_str(&format!("[{i}]({i}.md) "));
        }
        let path = dir.path().join("shot.png");
        png(&path, 2, 2);
        let mut file = e.message.files[0].clone();
        file.path = path.display().to_string();
        e.message.files = vec![file.clone(); 13];
        e.answers[0].images = vec![file.path; 13];
        let lookup = |id: &str| picture_source(id, true, || vec![e.clone()], &DiskPictures);
        for (index, allowed) in [(11, true), (12, false)] {
            for slot in [
                PictureSlot::Message(index),
                PictureSlot::Reply { question: 0, index },
            ] {
                assert_eq!(
                    lookup(&picture_id(&e.id, slot)).is_some(),
                    allowed,
                    "{slot:?}"
                );
            }
        }
        assert_eq!(
            lookup(&inline_id(&e.id, "31.md")).unwrap().path,
            dir.path().join("31.md")
        );
        assert!(lookup(&inline_id(&e.id, "32.md")).is_none());
    }

    #[test]
    fn picture_source_and_exchange_distinguish_inline_and_picture_size_limits() {
        use wire::MAX_ASSET_BYTES;
        let dir = tempfile::tempdir().unwrap();
        let mut e = entry_with_files("sizes");
        e.is_markdown = true;
        e.project = dir.path().display().to_string();
        e.message.text = "![exact](a.png) ![over](b.png)".into();
        e.message.files.retain(|file| file.is_image);
        e.answers[0].images.clear();
        let mut disk = Disk::default();
        for (i, file) in e.message.files.iter_mut().enumerate() {
            let path = dir.path().join(&file.name);
            let size = MAX_ASSET_BYTES + i as u64;
            std::fs::File::create(&path).unwrap().set_len(size).unwrap();
            file.path = path.display().to_string();
            disk.files.insert(file.path.clone(), size);
            e.answers[0].images.push(file.path.clone());
        }
        let lookup = |id: &str| picture_source(id, true, || vec![e.clone()], &DiskPictures);
        assert_eq!(
            lookup(&inline_id(&e.id, "a.png")).unwrap().size,
            MAX_ASSET_BYTES
        );
        assert!(lookup(&inline_id(&e.id, "b.png")).is_none());
        for index in 0..=1 {
            for slot in [
                PictureSlot::Message(index),
                PictureSlot::Reply { question: 0, index },
            ] {
                assert_eq!(
                    lookup(&picture_id(&e.id, slot)).unwrap().size,
                    MAX_ASSET_BYTES + index as u64
                );
            }
        }
        let mut get = exchange_get(&e.id);
        get.inline_assets = true;
        let item = exchange_with(&get, true, |_| Some(e.clone()), &disk, &|_| vec![])
            .item
            .unwrap();
        assert_eq!(
            item.inline_assets[1].status,
            wire::InlineAssetStatus::TooLarge
        );
        for pictures in [&item.pictures, &item.qs[0].pictures] {
            assert!(!pictures[0].too_large);
            assert!(pictures[1].too_large);
        }
        assert_eq!(
            disk.thumbnails.into_inner(),
            vec![e.message.files[0].path.clone(); 3]
        );
    }

    // Keep the original full scan independent of the snapshot indexes.
    fn baseline_picture_source(
        asset_id: &str,
        enabled: bool,
        entries: &[HistoryEntry],
        probe: &dyn PictureProbe,
    ) -> Option<AssetSource> {
        if !enabled {
            return None;
        }
        let own = || entries.iter().filter(|entry| crate::history::is_own(entry));
        let found = find_picture(own(), asset_id).or_else(|| find_inline_asset(own(), asset_id))?;
        let size = probe.size(&found.path)?;
        Some(AssetSource {
            asset_id: asset_id.to_string(),
            mime: mime_for(&found.name).to_string(),
            name: found.name,
            path: found.path,
            size,
            sha256: None,
        })
    }

    #[track_caller]
    fn check_source(
        snapshot: &Arc<HistorySnapshot>,
        id: &str,
        probe: &dyn PictureProbe,
    ) -> Option<AssetSource> {
        let actual = picture_source_from_snapshot(id, true, || Arc::clone(snapshot), probe);
        let expected = baseline_picture_source(id, true, &snapshot.entries, probe);
        assert_eq!(actual, expected, "asset {id}");
        actual
    }

    #[test]
    fn indexed_sources_match_the_scan_for_seeded_mixed_history() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["a.png", "b.jpg", "missing.png", "spec.md"];
        for name in ["a.png", "b.jpg", "spec.md"] {
            fs::write(dir.path().join(name), name).unwrap();
        }
        let path = |name: &str| dir.path().join(name).display().to_string();
        let mut seed = 0x5eed_u32;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % n
        };
        let mut entries = Vec::new();
        let mut queries = Vec::new();
        for i in 0..128 {
            let mut e = entry(&format!("e{}", pick(96)), i);
            e.is_markdown = pick(3) != 0;
            e.project = if pick(4) == 0 {
                String::new()
            } else {
                dir.path().display().to_string()
            };
            e.message.text = [
                "plain",
                "![shot](a.png)",
                "[missing](missing.png)",
                "[doc](spec.md)",
            ][pick(4)]
            .into();
            e.message.files = (0..pick(6))
                .map(|_| {
                    let name = names[pick(names.len())];
                    FileAttachment {
                        path: path(name),
                        name: name.into(),
                        size: 1,
                        is_image: name != "spec.md",
                    }
                })
                .collect();
            e.questions = (0..1 + pick(3))
                .map(|_| Question::new(["Next?", "![photo](b.jpg)"][pick(2)].into(), vec![]))
                .collect();
            e.answers = (0..pick(5))
                .map(|_| HistoryAnswer {
                    images: (0..pick(3)).map(|_| path(names[pick(3)])).collect(),
                    ..Default::default()
                })
                .collect();
            queries.push(picture_id(&e.id, PictureSlot::Message(pick(5))));
            queries.push(picture_id(
                &e.id,
                PictureSlot::Reply {
                    question: pick(3),
                    index: pick(2),
                },
            ));
            queries.push(inline_id(&e.id, names[pick(names.len())]));
            entries.push(if pick(4) == 0 { as_remote(e) } else { e });
        }
        let snapshot = Arc::new(HistorySnapshot::from_entries_for_test(entries));
        let hits = queries
            .iter()
            .filter(|id| check_source(&snapshot, id, &DiskPictures).is_some())
            .count();
        assert!(hits > 0 && hits < queries.len());
    }

    #[test]
    fn indexed_slots_preserve_file_ordinals_question_bounds_and_reply_names() {
        let mut e = entry_with_files("slots");
        let limit = wire::HISTORY_PICTURES_MAX;
        e.message
            .files
            .resize(limit + 2, e.message.files[2].clone());
        e.questions.push(Question::new("Next?".into(), vec![]));
        let mut images = vec!["/".into(), "/work/b.png/".into()];
        images.resize(limit + 1, "/work/a.png".into());
        e.answers[0].images = images;
        let disk = Disk::with(&[
            ("/", 1),
            ("/work/b.png/", 2),
            ("/work/a.png", 3),
            ("/work/b.png", 4),
        ]);
        for count in [1, 3] {
            e.answers.resize(count, e.answers[0].clone());
            let snapshot = Arc::new(HistorySnapshot::from_entries_for_test(vec![e.clone()]));
            let lookup = |slot| check_source(&snapshot, &picture_id(&e.id, slot), &disk);
            // The PDF at index 1 does not consume an image slot.
            assert!(lookup(PictureSlot::Message(limit)).is_some());
            assert!(lookup(PictureSlot::Message(limit + 1)).is_none());
            let reply = |question, index| lookup(PictureSlot::Reply { question, index });
            assert_eq!(reply(0, 0).unwrap().name, "image");
            assert_eq!(reply(0, 1).unwrap().name, "b.png");
            assert!(reply(0, limit - 1).is_some());
            assert!(reply(0, limit).is_none());
            assert_eq!(reply(1, 0).is_some(), count > 1);
            assert!(reply(2, 0).is_none());
        }
    }

    fn linked_picture(id: &str, project: &Path) -> HistoryEntry {
        let mut e = entry_with_files(id);
        e.message.files.truncate(1);
        e.message.files[0].path = project.join("a.png").display().to_string();
        e.answers.clear();
        e.project = project.display().to_string();
        e.is_markdown = true;
        e.message.text = "![shot](a.png)".into();
        e
    }

    #[test]
    fn duplicate_ids_keep_the_first_own_picture_but_the_first_available_inline_file() {
        let dir = tempfile::tempdir().unwrap();
        let make = |folder: &str| {
            let root = dir.path().join(folder);
            fs::create_dir(&root).unwrap();
            fs::write(root.join("a.png"), folder).unwrap();
            let mut e = linked_picture("same", &root);
            e.questions[0].message = "[again](a.png)".into();
            e
        };
        let entries = vec![as_remote(make("peer")), make("first"), make("second")];
        let snapshot = Arc::new(HistorySnapshot::from_entries_for_test(entries));
        let picture = picture_id("same", PictureSlot::Message(0));
        let inline = inline_id("same", "a.png");
        assert_eq!(
            picture_source_from_snapshot(
                &picture,
                false,
                || panic!("history disabled"),
                &PanicProbe
            ),
            baseline_picture_source(&picture, false, &snapshot.entries, &PanicProbe)
        );
        let first = dir.path().join("first/a.png");
        fs::remove_file(&first).unwrap();
        let lookup = |id| check_source(&snapshot, id, &DiskPictures);
        assert!(lookup(&picture).is_none());
        assert!(snapshot.ios_inline_candidates.get().is_none());
        fs::write(&first, "restored").unwrap();
        assert_eq!(lookup(&picture).unwrap().path, first);
        assert!(snapshot.ios_inline_candidates.get().is_none());
        assert_eq!(lookup(&inline).unwrap().path, first);
        assert_eq!(
            snapshot.ios_inline_candidates.get().unwrap()[&inline],
            [1, 2]
        );
        fs::remove_file(first).unwrap();
        assert_eq!(
            lookup(&inline).unwrap().path,
            dir.path().join("second/a.png")
        );
        assert!(lookup(&picture).is_none());
    }

    #[test]
    fn inline_candidates_cover_markdown_html_and_skip_non_local_text() {
        let dir = tempfile::tempdir().unwrap();
        let names = [
            "relative.md",
            "ref.md",
            "link.md",
            "shot.png",
            "dark.png",
            "fallback.png",
        ];
        for name in names {
            fs::write(dir.path().join(name), name).unwrap();
        }
        let mut md = entry("markdown", 1);
        md.project = dir.path().display().to_string();
        md.is_markdown = true;
        md.message.text = "[doc](relative.md) [reference][r]\n\n[r]: ref.md".into();
        md.questions[0].message = r#"<img src="shot.png"> <a href="link.md">link</a>"#.into();
        md.questions.push(Question::new(
            r#"<picture><source media="(prefers-color-scheme: dark)" srcset="dark.png"><img src="fallback.png"></picture>"#.into(),
            vec![],
        ));
        let mut empty = entry("empty", 2);
        empty.project.clear();
        empty.is_markdown = true;
        let folder = md.project.replace('\\', "/");
        let absolute = format!("{folder}/ref.md");
        let url = format!("file:///{}/link.md", folder.trim_start_matches('/')).replace(' ', "%20");
        empty.message.text = format!("[absolute](<{absolute}>) [relative](relative.md)");
        empty.questions[0].message = format!("<{url}>");

        let mut bare = entry("bare", 3);
        bare.project.clone_from(&md.project);
        bare.is_markdown = true;
        bare.message.text = "http://example.com https://example.com mailto:user@example.com \
                             www.example.com user@example.com file:///etc/hosts relative.md"
            .into();
        bare.questions[0].message = "[web](https://example.com) <mailto:user@example.com>".into();
        assert!(
            crate::inline_links::extract_markdown_links(&bare.message.text).all(|link| {
                crate::inline_links::resolve_local_path(&link.canonical, Some(dir.path())).is_none()
            })
        );
        let snapshot = Arc::new(HistorySnapshot::from_entries_for_test(vec![
            md, empty, bare,
        ]));
        for name in names {
            let id = inline_id("markdown", name);
            assert_eq!(
                check_source(&snapshot, &id, &DiskPictures).unwrap().name,
                name
            );
        }
        for (href, name) in [(&absolute, "ref.md"), (&url, "link.md")] {
            let id = inline_id("empty", href);
            assert_eq!(
                check_source(&snapshot, &id, &DiskPictures).unwrap().name,
                name
            );
        }
        for id in [
            inline_id("empty", "relative.md"),
            inline_id("bare", "relative.md"),
            inline_id("bare", "file:///etc/hosts"),
            inline_id("bare", "https://example.com"),
        ] {
            assert!(check_source(&snapshot, &id, &PanicProbe).is_none());
        }
        assert_eq!(
            snapshot.ios_inline_candidates.get().unwrap().len(),
            names.len() + 2
        );
    }

    #[cfg(unix)]
    #[test]
    fn inline_limit_and_primary_key_follow_live_symlink_targets() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let mut e = entry("aliases", 1);
        e.is_markdown = true;
        e.project = dir.path().display().to_string();
        let alias = dir.path().join("1.md");
        for i in 0..=wire::MAX_INLINE_ASSETS {
            e.message.text.push_str(&format!("[{i}]({i}.md) "));
            if i != 1 {
                fs::write(dir.path().join(format!("{i}.md")), "doc").unwrap();
            }
        }
        symlink("0.md", &alias).unwrap();
        let snapshot = Arc::new(HistorySnapshot::from_entries_for_test(vec![e]));
        let lookup = |i: usize| {
            check_source(
                &snapshot,
                &inline_id("aliases", &format!("{i}.md")),
                &DiskPictures,
            )
        };
        assert!(lookup(0).is_some());
        assert!(lookup(1).is_none());
        assert!(lookup(wire::MAX_INLINE_ASSETS).is_some());

        fs::write(dir.path().join("other.md"), "other").unwrap();
        fs::remove_file(&alias).unwrap();
        symlink("other.md", &alias).unwrap();
        assert_eq!(lookup(1).unwrap().size, 5);
        assert!(lookup(wire::MAX_INLINE_ASSETS).is_none());
    }

    #[test]
    fn warm_snapshot_reuses_history_and_observes_live_file_changes() {
        use crate::history::{snapshot_for_window, PARSES};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let file = dir.path().join("a.png");
        let e = linked_picture("live", dir.path());
        fs::write(&path, serde_json::to_vec(&e).unwrap()).unwrap();
        let snapshot = snapshot_for_window(&path);
        let before = PARSES.get();
        let picture = picture_id(&e.id, PictureSlot::Message(0));
        let inline = inline_id(&e.id, "a.png");
        let check = |size: Option<u64>| {
            for (id, expected) in [
                (picture.as_str(), size),
                (
                    inline.as_str(),
                    size.filter(|&n| n <= wire::MAX_ASSET_BYTES),
                ),
                ("absent", None),
            ] {
                let actual = picture_source_from_snapshot(
                    id,
                    true,
                    || snapshot_for_window(&path),
                    &DiskPictures,
                );
                assert_eq!(
                    actual,
                    baseline_picture_source(id, true, &snapshot.entries, &DiskPictures)
                );
                assert_eq!(actual.map(|asset| asset.size), expected);
            }
        };
        check(None);
        fs::write(&file, "new").unwrap();
        check(Some(3));
        let large = wire::MAX_ASSET_BYTES + 1;
        fs::File::create(&file).unwrap().set_len(large).unwrap();
        check(Some(large));
        fs::write(&file, "small").unwrap();
        check(Some(5));
        fs::remove_file(&file).unwrap();
        check(None);
        fs::create_dir(&file).unwrap();
        check(None);
        assert!(Arc::ptr_eq(&snapshot, &snapshot_for_window(&path)));
        assert_eq!(PARSES.get() - before, 0);
    }

    #[test]
    #[ignore = "release history baseline"]
    fn history_perf_bench() {
        bench::scales(|fixture| {
            // Target the oldest burst so hits exercise the scan as the store grows.
            let picture = picture_id("e1", PictureSlot::Message(0));
            let inline = inline_id("e0", "spec.md");
            let missing = picture_id("missing", PictureSlot::Message(0));
            for (kind, id, expected) in [
                ("picture", picture, Some("shot.png")),
                ("inline", inline, Some("spec.md")),
                ("asset_miss", missing, None),
            ] {
                for (mode, cold) in [("cold", true), ("warm", false)] {
                    let name = format!("{kind}.{mode}");
                    if fixture.n == 0 && expected.is_some() {
                        fixture.skip(&name);
                        continue;
                    }
                    fixture.measure(
                        &name,
                        || fixture.prepare_read(cold),
                        |()| {
                            picture_source_from_snapshot(
                                &id,
                                true,
                                || crate::history::snapshot_for_window(&fixture.path),
                                &DiskPictures,
                            )
                        },
                        |source| {
                            assert_eq!(source.as_ref().map(|s| s.name.as_str()), expected);
                            0
                        },
                    );
                }
            }
        });
    }

    // ------------------------------------------------------------ the disk

    fn png(path: &Path, width: u32, height: u32) {
        image::RgbImage::from_fn(width, height, |x, y| {
            if (x / 30 + y / 30) % 5 == 0 {
                image::Rgb([20, 90, 220])
            } else {
                image::Rgb([245, 245, 250])
            }
        })
        .save(path)
        .unwrap();
    }

    #[test]
    fn the_disk_knows_regular_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        png(&file, 40, 40);
        let disk = DiskPictures;
        assert_eq!(
            disk.size(&file),
            Some(std::fs::metadata(&file).unwrap().len())
        );
        assert_eq!(disk.size(dir.path()), None, "a directory is not a picture");
        assert_eq!(disk.size(&dir.path().join("missing.png")), None);
        assert!(disk.thumbnail(dir.path()).is_none());
        assert!(disk.thumbnail(&dir.path().join("missing.png")).is_none());
    }

    #[test]
    fn a_thumbnail_is_made_once_and_made_again_when_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shot.png");
        png(&file, 400, 300);
        let disk = DiskPictures;
        let first = disk.thumbnail(&file).expect("a thumbnail");
        assert_eq!(&first[..2], &[0xff, 0xd8], "JPEG");
        assert!(first.len() <= wire::HISTORY_THUMB_MAX_BYTES);
        assert_eq!(disk.thumbnail(&file), Some(first.clone()), "cached");

        // A different picture under the same name is not served the old thumbnail.
        png(&file, 90, 300);
        let second = disk.thumbnail(&file).expect("a thumbnail");
        assert_ne!(second, first);

        // A file that is no picture has none, and asking again changes nothing.
        let fake = dir.path().join("fake.png");
        std::fs::write(&fake, b"not a picture").unwrap();
        assert!(disk.thumbnail(&fake).is_none());
        assert!(disk.thumbnail(&fake).is_none());
    }

    #[test]
    fn the_thumbnail_cache_starts_over_when_it_is_full() {
        let key = |n: usize| -> ThumbKey { (PathBuf::from(format!("/p/{n}.png")), n as u64, 0) };
        let mut cache = ThumbCache::default();
        for n in 0..THUMB_CACHE_MAX {
            cache.put(key(n), Some(vec![n as u8]));
        }
        assert_eq!(cache.get(&key(0)), Some(Some(vec![0])));
        // Replacing a key does not count as growth.
        cache.put(key(1), Some(vec![9]));
        assert_eq!(cache.made.len(), THUMB_CACHE_MAX);
        assert_eq!(cache.get(&key(1)), Some(Some(vec![9])));
        // A new key in a full cache clears it first, and the new one is kept.
        cache.put(key(THUMB_CACHE_MAX), None);
        assert_eq!(cache.made.len(), 1);
        assert_eq!(cache.get(&key(THUMB_CACHE_MAX)), Some(None));
        assert_eq!(cache.get(&key(0)), None);
    }
}
