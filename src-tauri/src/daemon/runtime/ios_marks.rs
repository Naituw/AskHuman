//! What the gateway sees of session marks and titles (docs/specs/session-marks.md): the table of marks that phones and
//! other Macs draw, the edits they send back, the copy this Mac keeps of the marks of other Macs' sessions, and the
//! edits this Mac sends to another Mac.
//!
//! The Mac that owns a session owns its mark and its title. Everything here either hands a device the table of this
//! Mac, applies an edit a device asked for through the same code as this Mac's own editor, or does the same in the
//! other direction.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::session_edit as local;
use super::*;
use crate::agents::session_edit::Op;
use crate::agents::session_marks::{self, Mark, StoredMark};
use crate::ios::wire::{self, SessionEditOp};

/// How long a person waits for another Mac to apply a mark or a title: the broker round trip, and the layers of a title,
/// which the other Mac bounds at eight seconds.
const REMOTE_EDIT_WAIT: Duration = Duration::from_secs(20);

pub(super) fn mark_of(view: &wire::MarkView) -> Mark {
    Mark {
        glyph: view.glyph.clone(),
        color: view.color.clone(),
        label: view.label.clone(),
    }
}

fn view_of(mark: &Mark) -> wire::MarkView {
    wire::MarkView {
        glyph: mark.glyph.clone(),
        color: mark.color.clone(),
        label: mark.label.clone(),
    }
}

/// How many days after it was written a mark still goes to other devices when its session is no longer listed
/// (docs/specs/session-marks.md D17). Long enough for every row the other devices keep of a session that ended: their
/// histories are counted in requests, not days, and run for a week or two.
const SYNC_RECENT_DAYS: u64 = 15;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// The start of the oldest day whose writes still count as recent. Whole days, so a mark ages out of the table once a day
/// (one new table) and not at the minute it was written.
fn recent_since(now_ms: u64) -> u64 {
    (now_ms / DAY_MS).saturating_sub(SYNC_RECENT_DAYS) * DAY_MS
}

/// The marks other devices need, in the order of their keys, so the same table is always the same message: those of the
/// sessions this Mac lists (running, idle and the last that ended: what the Agents list of a device shows, however old
/// the mark), and those written recently (what the rows of the history show). The store keeps every mark, up to its
/// capacity; a mark that is neither leaves the table and stays here, and is back when its session is listed again or the
/// mark is written again. `listed` are the keys of the listed sessions that have a mark, sorted.
fn select(all: &BTreeMap<String, StoredMark>, listed: &[&str], since: u64) -> Vec<wire::MarkEntry> {
    let is_listed = |key: &str| listed.binary_search(&key).is_ok();
    let mut chosen: Vec<(&String, &StoredMark)> = all
        .iter()
        .filter(|(key, stored)| stored.updated_at_ms >= since || is_listed(key))
        .collect();
    if chosen.len() > wire::MAX_SYNCED_MARKS {
        // The store never holds more than the table can; a file somebody edited by hand might. The listed sessions stay,
        // then the newest writes.
        chosen.sort_by(|a, b| {
            is_listed(b.0)
                .cmp(&is_listed(a.0))
                .then_with(|| b.1.updated_at_ms.cmp(&a.1.updated_at_ms))
                .then_with(|| a.0.cmp(b.0))
        });
        chosen.truncate(wire::MAX_SYNCED_MARKS);
        chosen.sort_by(|a, b| a.0.cmp(b.0));
    }
    chosen
        .into_iter()
        .map(|(key, stored)| wire::MarkEntry {
            key: key.clone(),
            glyph: stored.mark.glyph.clone(),
            color: stored.mark.color.clone(),
            label: stored.mark.label.clone(),
            updated_at_ms: stored.updated_at_ms,
        })
        .collect()
}

/// What the table was made from, so the gateway's look at every tick costs a comparison and not a new table.
struct Memo {
    listing: Option<Arc<BTreeMap<String, StoredMark>>>,
    since: u64,
    listed: Vec<String>,
    table: Option<Arc<Vec<wire::MarkEntry>>>,
}

impl Memo {
    const fn new() -> Self {
        Memo {
            listing: None,
            since: 0,
            listed: Vec::new(),
            table: None,
        }
    }

    /// The table of `all` (see [`select`]) for the listed sessions and the day. The same `Arc` comes back until the
    /// store, the listed sessions that have a mark or the day change: nothing is sorted, cloned or compared when
    /// nothing changed, however many marks the store holds.
    fn table(
        &mut self,
        all: &Arc<BTreeMap<String, StoredMark>>,
        listed_sessions: &[String],
        since: u64,
    ) -> Arc<Vec<wire::MarkEntry>> {
        let mut listed: Vec<&str> = listed_sessions
            .iter()
            .map(String::as_str)
            .filter(|key| all.contains_key(*key))
            .collect();
        listed.sort_unstable();
        listed.dedup();
        if let (Some(listing), Some(table)) = (&self.listing, &self.table) {
            if Arc::ptr_eq(listing, all)
                && self.since == since
                && self
                    .listed
                    .iter()
                    .map(String::as_str)
                    .eq(listed.iter().copied())
            {
                return table.clone();
            }
        }
        let table = Arc::new(select(all, &listed, since));
        self.listing = Some(all.clone());
        self.since = since;
        self.listed = listed.into_iter().map(String::from).collect();
        self.table = Some(table.clone());
        table
    }
}

/// The marks of this Mac that `marks.state` carries at `now_ms`, when `listed_sessions` are the keys of the sessions
/// this Mac lists. Reads the store from the cache it keeps while its file does not change.
fn table_at(listed_sessions: &[String], now_ms: u64) -> Arc<Vec<wire::MarkEntry>> {
    static MEMO: std::sync::Mutex<Memo> = std::sync::Mutex::new(Memo::new());
    let all = session_marks::all_stored_cached();
    MEMO.lock()
        .unwrap()
        .table(&all, listed_sessions, recent_since(now_ms))
}

/// The marks of this Mac that `marks.state` carries now.
pub(super) fn table(state: &ServerState) -> Arc<Vec<wire::MarkEntry>> {
    let listed: Vec<String> = state
        .agents
        .listed_sessions()
        .into_iter()
        .filter_map(|(kind, session_id)| session_marks::key_of(kind, &session_id))
        .collect();
    table_at(&listed, now_ms())
}

/// Applies the edit a device sent the way this Mac's own editor does, and says what came of it.
pub(super) async fn edit(
    state: &Arc<ServerState>,
    edit: &wire::SessionEdit,
) -> wire::SessionEditResult {
    let refuse = |reason: &str| wire::SessionEditResult::refused(edit, reason);
    let Some((kind, session_id)) = ios_agents::split_key(&edit.agent_key) else {
        return refuse("unknown session");
    };
    let session_id = session_id.to_string();
    let op = match edit.op {
        SessionEditOp::SetMark => Op::SetMark {
            agent: kind,
            session_id,
            mark: edit.mark.as_ref().map(mark_of),
        },
        SessionEditOp::SetTitle => match &edit.title {
            Some(title) => Op::SetTitle {
                agent: kind,
                session_id,
                title: title.clone(),
            },
            None => return refuse("the title is empty"),
        },
    };
    match local::handle(state, op).await {
        Err(reason) => refuse(&reason),
        Ok(done) => {
            let mut result = wire::SessionEditResult {
                client_msg_id: edit.client_msg_id.clone(),
                agent_key: edit.agent_key.clone(),
                op: edit.op,
                ok: true,
                error: None,
                mark: None,
                title: None,
            };
            match edit.op {
                SessionEditOp::SetMark => {
                    result.mark = done
                        .get("mark")
                        .and_then(|mark| serde_json::from_value::<Mark>(mark.clone()).ok())
                        .map(|mark| view_of(&mark));
                }
                SessionEditOp::SetTitle => {
                    result.title = serde_json::from_value(done).ok();
                }
            }
            result
        }
    }
}

/// Keeps the marks another Mac sent for its own sessions, replacing the copy of the last table it sent. The windows
/// read the copy from the file and are told by the file watcher. `false` when the copy could not be written.
pub(super) fn receive(origin: &str, state: &wire::MarksState) -> bool {
    let marks = state.marks.iter().map(|entry| {
        (
            entry.key.clone(),
            StoredMark {
                mark: Mark {
                    glyph: entry.glyph.clone(),
                    color: entry.color.clone(),
                    label: entry.label.clone(),
                },
                updated_at_ms: entry.updated_at_ms,
            },
        )
    });
    match session_marks::replace_remote(origin, marks) {
        Ok(_) => true,
        Err(error) => {
            log(&format!(
                "session marks: cannot keep the marks of {origin}: {error}"
            ));
            false
        }
    }
}

/// Forgets the marks of a Mac that is no longer paired.
pub(super) fn forget(origin: &str) {
    if let Err(error) = session_marks::purge_remote(origin) {
        log(&format!(
            "session marks: cannot drop the marks of {origin}: {error}"
        ));
    }
}

/// Changes the mark or the title of a session of another Mac: the edit goes to that Mac, which applies it and answers
/// with what the local editor would have answered, so the window cannot tell the two apart.
pub(super) async fn edit_on_mac(
    state: &Arc<ServerState>,
    host_id: &str,
    op: Op,
) -> Result<Value, String> {
    let lang = Lang::resolve(&state.config_snapshot().general.language);
    let (agent_key, edit_op, mark, title) = match op {
        Op::SetMark {
            agent,
            session_id,
            mark,
        } => (
            ios_agents::agent_key(agent, session_id.trim()),
            SessionEditOp::SetMark,
            mark.as_ref().map(view_of),
            None,
        ),
        Op::SetTitle {
            agent,
            session_id,
            title,
        } => (
            ios_agents::agent_key(agent, session_id.trim()),
            SessionEditOp::SetTitle,
            None,
            Some(title),
        ),
        Op::CloseSession { .. } => return Err("remoteCloseUnsupported".into()),
        Op::ArmLaunchMark { .. }
        | Op::OnMac { .. }
        | Op::Collab { .. }
        | Op::DetachSession { .. }
        | Op::AdoptSession { .. }
        | Op::PromoteSupervisedRequest { .. }
        | Op::ReadSupervisorInbox { .. }
        | Op::PrepareRexFocus { .. }
        | Op::ResolveAgentRefs { .. }
        | Op::AgentMentionList { .. } => {
            return Err(crate::i18n::tr(lang, "sessionEdit.unsupported").into())
        }
    };
    state.remote.session_edit_ready(host_id, lang)?;
    let gateway = ios_gateway(state).ok_or("the mobile gateway is not running")?;
    let client_msg_id = crate::ios::crypto::new_msg_id();
    let reply = state.remote.expect_session_edit(host_id, &client_msg_id);
    let sent = gateway
        .remote_send(
            host_id,
            &wire::SessionEdit {
                client_msg_id: client_msg_id.clone(),
                agent_key,
                op: edit_op,
                mark,
                title,
            },
        )
        .await;
    let answered = match sent {
        Ok(()) => tokio::time::timeout(REMOTE_EDIT_WAIT, reply)
            .await
            .map_err(|_| crate::i18n::tr(lang, "sessionEdit.timeout").to_string())
            // The sender is dropped only when that Mac was unpaired while the edit waited for it.
            .and_then(|answer| {
                answer.map_err(|_| crate::i18n::tr(lang, "sessionEdit.unpaired").to_string())
            }),
        Err(error) => Err(error),
    };
    state.remote.forget_session_edit(host_id, &client_msg_id);
    let result = answered?;
    if !result.ok {
        return Err(result.error.unwrap_or_else(|| "refused".into()));
    }
    match edit_op {
        SessionEditOp::SetMark => Ok(json!({ "mark": result.mark.as_ref().map(mark_of) })),
        SessionEditOp::SetTitle => serde_json::to_value(result.title).map_err(|e| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(glyph: &str, at: u64) -> StoredMark {
        StoredMark {
            mark: Mark {
                glyph: glyph.into(),
                color: "blue".into(),
                label: String::new(),
            },
            updated_at_ms: at,
        }
    }

    const NOW: u64 = 40 * DAY_MS + 5 * 3_600_000;

    fn store_of(marks: &[(&str, u64)]) -> Arc<BTreeMap<String, StoredMark>> {
        Arc::new(
            marks
                .iter()
                .map(|(key, at)| (key.to_string(), stored("A", *at)))
                .collect(),
        )
    }

    fn keys(rows: &[wire::MarkEntry]) -> Vec<&str> {
        rows.iter().map(|row| row.key.as_str()).collect()
    }

    #[test]
    fn what_other_devices_get_is_one_table_size_for_the_store_and_the_copy_of_another_mac() {
        assert_eq!(wire::MAX_SYNCED_MARKS, session_marks::capacity());
        assert_eq!(wire::MAX_SYNCED_MARKS, session_marks::MAX_REMOTE_PER_HOST);
    }

    #[test]
    fn a_write_counts_as_recent_from_the_start_of_the_day_fifteen_days_back() {
        // Five hours into day 40: day 25 is the oldest one that counts.
        assert_eq!(recent_since(NOW), 25 * DAY_MS);
        assert_eq!(recent_since(40 * DAY_MS), 25 * DAY_MS);
        assert_eq!(recent_since(41 * DAY_MS - 1), 25 * DAY_MS);
        assert_eq!(recent_since(41 * DAY_MS), 26 * DAY_MS);
        // A clock near the start of time does not wrap.
        assert_eq!(recent_since(3 * DAY_MS), 0);
        assert_eq!(recent_since(0), 0);
    }

    #[test]
    fn a_session_that_is_listed_keeps_its_mark_however_old_and_an_unlisted_one_ages_out() {
        let since = recent_since(NOW);
        let all = store_of(&[
            ("claude:written-today", NOW),
            ("claude:written-at-the-edge", since),
            ("claude:written-before", since - 1),
            ("claude:old-and-listed", 1_000),
            ("codex:old-and-gone", 2_000),
        ]);
        let rows = select(&all, &["claude:old-and-listed"], since);
        assert_eq!(
            keys(&rows),
            [
                "claude:old-and-listed",
                "claude:written-at-the-edge",
                "claude:written-today"
            ],
            "in the order of the keys; what is neither listed nor recent stays on this Mac only"
        );
        // The store itself is not touched: the old mark is still there for this Mac's own windows.
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn a_table_that_cannot_hold_every_candidate_keeps_the_listed_sessions_and_then_the_newest_writes(
    ) {
        // Only a store somebody edited by hand can hold more than a table does.
        let total = wire::MAX_SYNCED_MARKS + 7;
        let marks: Vec<(String, u64)> = (0..total)
            .map(|n| (format!("claude:s{n:04}"), NOW - 1_000 + n as u64))
            .collect();
        let all = Arc::new(
            marks
                .iter()
                .map(|(key, at)| (key.clone(), stored("A", *at)))
                .collect::<BTreeMap<_, _>>(),
        );
        // The oldest write is listed: it stays, and the next-oldest writes are what goes.
        let listed = ["claude:s0000"];
        let rows = select(&all, &listed, recent_since(NOW));
        assert_eq!(rows.len(), wire::MAX_SYNCED_MARKS);
        let held = keys(&rows);
        assert!(held.contains(&"claude:s0000"));
        assert!(!held.contains(&"claude:s0001"));
        assert!(held.contains(&format!("claude:s{:04}", total - 1).as_str()));
        let mut sorted = held.clone();
        sorted.sort_unstable();
        assert_eq!(held, sorted, "the same table is always the same message");
    }

    #[test]
    fn the_same_table_comes_back_until_the_store_the_listed_sessions_or_the_day_change() {
        let since = recent_since(NOW);
        let all = store_of(&[("claude:new", NOW), ("claude:old", 1_000)]);
        let mut memo = Memo::new();
        let first = memo.table(&all, &[], since);
        assert_eq!(keys(&first), ["claude:new"]);
        assert!(
            Arc::ptr_eq(&first, &memo.table(&all, &[], since)),
            "nothing changed: not a new table"
        );
        // Listed sessions without a mark change nothing, whatever order they come in.
        let noise = ["codex:no-mark".to_string(), "claude:no-mark".to_string()];
        assert!(Arc::ptr_eq(&first, &memo.table(&all, &noise, since)));

        // A session with a mark is listed.
        let listed = memo.table(&all, &["claude:old".to_string()], since);
        assert_eq!(keys(&listed), ["claude:new", "claude:old"]);
        assert!(!Arc::ptr_eq(&first, &listed));
        assert!(Arc::ptr_eq(
            &listed,
            &memo.table(
                &all,
                &["claude:old".to_string(), "claude:old".to_string()],
                since
            )
        ));
        // It is not listed any more.
        assert_eq!(keys(&memo.table(&all, &[], since)), ["claude:new"]);

        // The store was written: a new look at the file.
        let written = store_of(&[
            ("claude:new", NOW),
            ("claude:old", 1_000),
            ("claude:newer", NOW),
        ]);
        assert_eq!(
            keys(&memo.table(&written, &[], since)),
            ["claude:new", "claude:newer"]
        );
        // The next day.
        let later = memo.table(&written, &[], since + DAY_MS);
        assert_eq!(keys(&later), ["claude:new", "claude:newer"]);
        assert!(!Arc::ptr_eq(&later, &memo.table(&written, &[], since)));
    }

    #[test]
    fn the_sessions_the_registry_lists_are_the_ones_whose_old_marks_other_devices_get() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let file = dir.path().join("marks.json");
        let entry = |at: u64| serde_json::json!({ "glyph": "A", "color": "blue", "label": "", "updatedAtMs": at });
        std::fs::write(
            &file,
            serde_json::json!({
                "version": 1,
                "entries": {
                    "claude:running": entry(1_000),
                    "claude:ended": entry(2_000),
                    "claude:forgotten": entry(3_000),
                    "codex:running": entry(4_000)
                }
            })
            .to_string(),
        )
        .unwrap();
        session_marks::with_test_file(&file, || {
            assert!(
                table(&state).is_empty(),
                "no session is listed, every mark is old"
            );

            for (kind, id) in [(AgentKind::Claude, "running"), (AgentKind::Claude, "ended")] {
                state
                    .agents
                    .apply_event(kind, LifecycleEvent::SessionStart, id, None, None, 0);
            }
            state.agents.apply_event(
                AgentKind::Claude,
                LifecycleEvent::SessionEnd,
                "ended",
                None,
                None,
                0,
            );
            // A session of another Agent with the same id is another session.
            assert_eq!(
                keys(&table(&state)),
                ["claude:ended", "claude:running"],
                "a session that is running and one that ended last are both listed"
            );
        });
    }

    #[test]
    fn a_mark_ages_out_of_the_table_with_the_day_and_comes_back_when_it_is_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("marks.json");
        std::fs::write(
            &file,
            serde_json::json!({
                "version": 1,
                "entries": {
                    "claude:s1": {
                        "glyph": "A", "color": "blue", "label": "",
                        "updatedAtMs": 30 * DAY_MS + 1
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        session_marks::with_test_file(&file, || {
            // A write of day 30 is recent through day 45, and aged out from the first millisecond of day 46.
            let fresh = table_at(&[], 46 * DAY_MS - 1);
            assert_eq!(keys(&fresh), ["claude:s1"]);
            let aged = table_at(&[], 46 * DAY_MS);
            assert!(aged.is_empty(), "{aged:?}");
            // Its session is listed again (a person resumed it): the mark is back with it.
            let back = table_at(&["claude:s1".to_string()], 46 * DAY_MS);
            assert_eq!(keys(&back), ["claude:s1"]);
            // Written again: it counts from now. Nothing else in the file changed.
            session_marks::set(
                AgentKind::Claude,
                "s1",
                &Mark {
                    glyph: "B".into(),
                    color: "red".into(),
                    label: String::new(),
                },
            )
            .unwrap();
            let rewritten = table_at(&[], now_ms());
            assert_eq!(keys(&rewritten), ["claude:s1"]);
            assert_eq!(rewritten[0].glyph, "B");
        });
    }

    #[test]
    fn the_marks_another_mac_sent_are_kept_as_a_copy_and_replaced_by_its_next_table() {
        let dir = tempfile::tempdir().unwrap();
        session_marks::with_test_file(&dir.path().join("marks.json"), || {
            let entry = |key: &str, glyph: &str, at: u64| wire::MarkEntry {
                key: key.into(),
                glyph: glyph.into(),
                color: "teal".into(),
                label: String::new(),
                updated_at_ms: at,
            };
            receive(
                "host-b",
                &wire::MarksState {
                    rev: 1,
                    marks: vec![
                        entry("claude:s1", "F", 10),
                        entry("codex:s2", "i:rocket", 11),
                        // Neither a mark nor a session is kept.
                        entry("claude:s3", "ab", 12),
                        entry("nobody:s4", "F", 13),
                    ],
                },
            );
            let held = session_marks::all_remote();
            assert_eq!(
                held["host-b"].keys().collect::<Vec<_>>(),
                vec!["claude:s1", "codex:s2"]
            );
            // The copy never reaches this Mac's own table.
            assert!(table_at(&[], now_ms()).is_empty());

            receive(
                "host-b",
                &wire::MarksState {
                    rev: 2,
                    marks: vec![entry("claude:s1", "G", 20)],
                },
            );
            let held = session_marks::all_remote();
            assert_eq!(held["host-b"].len(), 1);
            assert_eq!(held["host-b"]["claude:s1"].mark.glyph, "G");

            forget("host-b");
            assert!(session_marks::all_remote().is_empty());
        });
    }
}
