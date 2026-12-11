//! Local change detection (spec todo-sync §5.5, plan §4.1): turn "what the user did to `todos.json`
//! since the last sync" into entity updates.
//!
//! The file is the source of truth for *local intent*; the entities are the converged project state.
//! Each linked directory (key) is compared with the snapshot recorded when the sync core last wrote or
//! read it, and the differences become events: add, execute, delete, restore, edit, reorder, clear
//! history. Two properties make the whole thing crash-safe without a transaction:
//!
//! * An event is only generated when the entity does not already say the same thing, so re-running the
//!   pass after a half-finished tick (entities saved, file or snapshot not) is a no-op.
//! * Reorders are recognised against the snapshot **and** against the entities' own order: a file that
//!   merely lags behind merged remote changes is never mistaken for a local drag.
//!
//! The marks on a todo (a claim, "only remind me", who completed it) and the items of its thread follow
//! the same two rules: a mark or an answer is written to the entity only when the file differs from the
//! snapshot (it changed here) *and* from the entity (it is not just a remote change the file has not
//! caught up with).

use super::hlc;
use super::model::*;
use super::order_key;
use super::threads;
use crate::todo_attachments::TodoAttachment;
use crate::todos::{DoneTodoEntry, ThreadItem, TodoEntry, TodoFile};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Most attachment names carried in the hint (the hint is only a hint).
const HINT_NAMES: usize = 10;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DiffReport {
    /// Entities created or advanced by this pass (0 ⇒ the state needs no save on their account).
    pub touched: usize,
    /// Entries given a new id because their old one belongs to another project (file edited).
    pub regenerated: usize,
    /// Projects whose order keys were rebuilt because a key grew too long.
    pub renumbered: usize,
}

/// Apply the local events found in `file` to `state.entities`.
///
/// Only linked keys are looked at; `file` is edited in exactly one case, id regeneration.
pub fn diff(file: &mut TodoFile, state: &mut State, now_ms: u64) -> DiffReport {
    let mut report = DiffReport::default();
    let keys: Vec<(String, String)> = state
        .links
        .iter()
        .filter_map(|(k, l)| l.p.clone().map(|p| (k.clone(), p)))
        .collect();

    // Clearing history is global, so it is resolved before anything else: the entities it tombstones
    // are exactly the ones that were done before this pass.
    for (key, p) in &keys {
        clear_history(file, state, &keys, key, p, now_ms, &mut report);
    }
    for (key, p) in &keys {
        process_key(file, state, key, p, now_ms, &mut report);
    }
    report
}

// ---- entity construction ---------------------------------------------------

fn att_names(attachments: &[TodoAttachment]) -> Vec<String> {
    attachments
        .iter()
        .take(HINT_NAMES)
        .map(|a| a.name.clone())
        .collect()
}

/// The attachment hint of todo `id` as seen across every directory of `file`: the replica with the most
/// attachments wins (ties by names, so the answer never depends on the iteration order).
fn richest_attachments(file: &TodoFile, id: &str) -> Option<(u32, Vec<String>)> {
    file.projects
        .values()
        .flatten()
        .filter(|t| t.id == id)
        .map(|t| (t.attachments.len() as u32, att_names(&t.attachments)))
        .max()
}

fn att_hint(attachments: &[TodoAttachment], dev: &str, h: &str) -> Option<Att> {
    (!attachments.is_empty()).then(|| Att {
        n: attachments.len() as u32,
        names: att_names(attachments),
        dev: dev.to_string(),
        h: h.to_string(),
    })
}

/// A fresh entity. `ord` starts empty: the key is minted by the ordering pass once the position is known.
#[allow(clippy::too_many_arguments)]
fn new_entity(
    state: &mut State,
    p: &str,
    text: &str,
    st: St,
    created_ms: u64,
    ak: Option<&str>,
    done: Option<DoneInfo>,
    attachments: &[TodoAttachment],
    now_ms: u64,
) -> Entity {
    let h = state.stamp(now_ms);
    let dev = state.device_id.clone();
    Entity {
        v: PAYLOAD_VERSION,
        p: p.to_string(),
        text: Reg {
            v: text.to_string(),
            h: h.clone(),
        },
        ord: Reg {
            v: String::new(),
            h: h.clone(),
        },
        st: Reg {
            v: st,
            h: h.clone(),
        },
        c: Created {
            ms: if created_ms == 0 { now_ms } else { created_ms },
            dev: dev.clone(),
            ak: ak.map(str::to_string),
        },
        dn: done,
        att: if st == St::Pending {
            att_hint(attachments, &dev, &h)
        } else {
            None
        },
        cl: None,
        ro: None,
        extra: Default::default(),
    }
}

fn set_state(state: &mut State, id: &str, st: St, done: Option<DoneInfo>, now_ms: u64) {
    let h = state.stamp(now_ms);
    if let Some(rec) = state.entities.get_mut(id) {
        rec.e.st = Reg { v: st, h };
        rec.e.dn = done;
        rec.dirty = true;
    }
}

fn wall_of(h: &str) -> u64 {
    hlc::parse(h).map(|(wall, _, _)| wall).unwrap_or(0)
}

// ---- T16: clearing history is global ---------------------------------------

fn clear_history(
    file: &TodoFile,
    state: &mut State,
    keys: &[(String, String)],
    key: &str,
    p: &str,
    now_ms: u64,
    report: &mut DiffReport,
) {
    let Some(snap) = state.snapshot.get(key) else {
        return;
    };
    let hist_now: HashSet<&str> = file
        .history
        .get(key)
        .map(|h| h.iter().map(|d| d.id.as_str()).collect())
        .unwrap_or_default();
    // Trimming by the history limit only ever drops the *oldest* entries while adding a new one, so a
    // history that went from non-empty to empty was cleared by the user.
    if snap.history.is_empty() || !hist_now.is_empty() {
        return;
    }
    // Entries restored to the queue before the clear are not part of it; if that explains every
    // vanished entry, nothing was cleared.
    let queued: HashSet<&str> = keys
        .iter()
        .filter(|(_, other)| other == p)
        .flat_map(|(k, _)| {
            file.projects
                .get(k)
                .into_iter()
                .flat_map(|q| q.iter().map(|t| t.id.as_str()))
        })
        .collect();
    if snap.history.iter().all(|id| queued.contains(id.as_str())) {
        return;
    }
    let victims: Vec<String> = state
        .entities
        .iter()
        .filter(|(id, r)| r.e.p == p && r.e.st.v == St::Done && !queued.contains(id.as_str()))
        .map(|(id, _)| id.clone())
        .collect();
    for id in victims {
        set_state(state, &id, St::Deleted, None, now_ms);
        report.touched += 1;
    }
}

// ---- per-key events --------------------------------------------------------

fn regenerate_foreign_ids(
    file: &mut TodoFile,
    state: &State,
    key: &str,
    p: &str,
    report: &mut DiffReport,
) {
    let foreign = |id: &str| state.entities.get(id).is_some_and(|r| r.e.p != p);
    if let Some(queue) = file.projects.get_mut(key) {
        for t in queue.iter_mut() {
            // Attachments live under a directory named after the id; renaming would orphan them, so
            // such an entry simply stays local.
            if foreign(&t.id) && t.attachments.is_empty() {
                t.id = uuid::Uuid::new_v4().to_string();
                report.regenerated += 1;
            }
        }
    }
    if let Some(hist) = file.history.get_mut(key) {
        for d in hist.iter_mut() {
            if foreign(&d.id) && d.attachments.is_empty() {
                d.id = uuid::Uuid::new_v4().to_string();
                report.regenerated += 1;
            }
        }
    }
}

fn process_key(
    file: &mut TodoFile,
    state: &mut State,
    key: &str,
    p: &str,
    now_ms: u64,
    report: &mut DiffReport,
) {
    regenerate_foreign_ids(file, state, key, p, report);

    let queue: Vec<TodoEntry> = file.projects.get(key).cloned().unwrap_or_default();
    let hist: Vec<DoneTodoEntry> = file.history.get(key).cloned().unwrap_or_default();
    let snap: Option<Snap> = state.snapshot.get(key).cloned();
    let first_seen = snap.is_none();
    let snap_pending: HashSet<&str> = snap
        .iter()
        .flat_map(|s| s.pending.iter().map(String::as_str))
        .collect();
    let snap_hist: HashSet<&str> = snap
        .iter()
        .flat_map(|s| s.history.iter().map(String::as_str))
        .collect();
    let pending_now: HashSet<&str> = queue.iter().map(|t| t.id.as_str()).collect();
    let hist_now: HashSet<&str> = hist.iter().map(|d| d.id.as_str()).collect();
    let me = state.device_id.clone();

    // Entries that need a fresh order key (new, restored, or never queued).
    let mut need_key: HashSet<String> = HashSet::new();

    // A. Newly executed: in the history now, was not at the last sync.
    for d in &hist {
        if pending_now.contains(d.id.as_str())
            || snap_hist.contains(d.id.as_str())
            || d.text.len() > TEXT_MAX
        {
            continue;
        }
        let done = DoneInfo {
            ms: d.done_at_ms,
            dev: me.clone(),
            by: d.done_by.as_ref().map(threads::who_of),
            how: d.done_how.map(|how| threads::how_name(how).to_string()),
        };
        match state.entities.get(&d.id) {
            None => {
                let e = new_entity(
                    state,
                    p,
                    &d.text,
                    St::Done,
                    d.created_at_ms,
                    d.agent_kind.as_deref(),
                    Some(done),
                    &d.attachments,
                    now_ms,
                );
                state.entities.insert(
                    d.id.clone(),
                    Rec {
                        e,
                        dirty: true,
                        tag: None,
                    },
                );
                report.touched += 1;
            }
            Some(rec) if rec.e.p != p => {}
            Some(rec) if rec.e.st.v == St::Pending => {
                // Seen for the first time, the entity may be newer than this device's offline
                // execution; only a later execution overrides it.
                if !first_seen || d.done_at_ms > wall_of(&rec.e.st.h) {
                    set_state(state, &d.id, St::Done, Some(done), now_ms);
                    report.touched += 1;
                }
            }
            Some(_) => {}
        }
    }

    // B. Queue entries: new, restored, edited, attachment hint.
    for t in &queue {
        if t.text.len() > TEXT_MAX {
            continue;
        }
        enum Act {
            None,
            Create,
            Resurrect,
        }
        let act = match state.entities.get(&t.id) {
            None => Act::Create,
            Some(rec) if rec.e.p != p => Act::None,
            Some(rec) if rec.e.st.v == St::Done => {
                if !first_seen && !snap_pending.contains(t.id.as_str()) {
                    Act::Resurrect
                } else {
                    Act::None
                }
            }
            Some(rec) if rec.e.st.v == St::Deleted => Act::None,
            Some(_) => Act::None,
        };
        match act {
            Act::Create => {
                let e = new_entity(
                    state,
                    p,
                    &t.text,
                    St::Pending,
                    t.created_at_ms,
                    t.agent_kind.as_deref(),
                    None,
                    &t.attachments,
                    now_ms,
                );
                state.entities.insert(
                    t.id.clone(),
                    Rec {
                        e,
                        dirty: true,
                        tag: None,
                    },
                );
                need_key.insert(t.id.clone());
                report.touched += 1;
                continue;
            }
            Act::Resurrect => {
                set_state(state, &t.id, St::Pending, None, now_ms);
                need_key.insert(t.id.clone());
                report.touched += 1;
                continue;
            }
            Act::None => {}
        }

        // The entity exists, belongs to this project and is pending.
        let Some(rec) = state.entities.get(&t.id) else {
            continue;
        };
        if rec.e.p != p || rec.e.st.v != St::Pending {
            continue;
        }
        if !order_key::is_valid(&rec.e.ord.v) {
            need_key.insert(t.id.clone());
        }

        // Text edit: the file differs from what we last wrote *and* from the entity (a file that only
        // lags behind a merged remote edit is not an edit).
        let edited = snap
            .as_ref()
            .and_then(|s| s.hash.get(&t.id))
            .is_some_and(|old| *old != text_hash(&t.text));
        if edited && rec.e.text.v != t.text {
            let h = state.stamp(now_ms);
            if let Some(rec) = state.entities.get_mut(&t.id) {
                rec.e.text = Reg {
                    v: t.text.clone(),
                    h,
                };
                rec.dirty = true;
            }
            report.touched += 1;
        }

        // Attachment hint. Take over only an absent / empty hint or our own, otherwise two Macs that
        // both hold attachments for one todo would overwrite each other's hint forever.
        let mut n = t.attachments.len() as u32;
        let mut names = att_names(&t.attachments);
        let wants = |rec: &Rec, n: u32, names: &[String]| match &rec.e.att {
            Some(a) if a.dev == me => a.n != n || a.names != names,
            Some(a) if a.n == 0 => n > 0,
            Some(_) => false,
            None => n > 0,
        };
        let Some(rec) = state.entities.get(&t.id) else {
            continue;
        };
        let mut want = wants(rec, n, &names);
        if want {
            // The same todo can sit in several directories of this Mac (replicas of one repository),
            // but its attachment files exist only where it was created. Judged per directory, the
            // replicas would overwrite the hint with each other's value on every tick (one new
            // record pushed per tick, forever), so the hint follows the replica holding the most.
            if let Some((best_n, best_names)) = richest_attachments(file, &t.id) {
                n = best_n;
                names = best_names;
            }
            want = wants(rec, n, &names);
        }
        if want {
            let h = state.stamp(now_ms);
            if let Some(rec) = state.entities.get_mut(&t.id) {
                rec.e.att = Some(Att {
                    n,
                    names,
                    dev: me.clone(),
                    h,
                });
                rec.dirty = true;
            }
            report.touched += 1;
        }
    }

    // C. Deleted: was queued at the last sync, is now neither queued nor executed.
    if let Some(snap) = &snap {
        for id in &snap.pending {
            if pending_now.contains(id.as_str()) || hist_now.contains(id.as_str()) {
                continue;
            }
            let live = state
                .entities
                .get(id)
                .is_some_and(|r| r.e.p == p && r.e.st.v == St::Pending);
            if live {
                set_state(state, id, St::Deleted, None, now_ms);
                report.touched += 1;
            }
        }
    }

    // E. Marks and thread items.
    diff_marks_and_threads(state, p, &queue, &hist, snap.as_ref(), now_ms, report);

    // D. Order keys.
    let current: Vec<String> = queue
        .iter()
        .filter(|t| {
            state
                .entities
                .get(&t.id)
                .is_some_and(|r| r.e.p == p && r.e.st.v == St::Pending)
        })
        .map(|t| t.id.clone())
        .collect();
    let moved = match &snap {
        Some(s) => detect_moved(state, &current, s, &need_key),
        None => HashSet::new(),
    };
    let mut to_key = need_key;
    to_key.extend(moved);
    if to_key.is_empty() {
        return;
    }
    let seq = if first_seen {
        merged_sequence(state, p, &current, &to_key)
    } else {
        current
    };
    let (minted, too_long) = mint_keys(state, &seq, &to_key, now_ms);
    report.touched += minted;
    if too_long {
        renumber_project(state, p, now_ms);
        report.renumbered += 1;
    }
}

// ---- marks and threads -----------------------------------------------------

/// Write a todo's marks and thread items to the entities wherever this Mac changed them. Queue
/// entries count only while their entity is pending and history entries only while it is done: a
/// stale file entry must not write to an entity that has moved on.
fn diff_marks_and_threads(
    state: &mut State,
    p: &str,
    queue: &[TodoEntry],
    hist: &[DoneTodoEntry],
    snap: Option<&Snap>,
    now_ms: u64,
    report: &mut DiffReport,
) {
    let usable = |state: &State, id: &str, st: St| {
        state
            .entities
            .get(id)
            .is_some_and(|r| r.e.p == p && r.e.st.v == st)
    };
    let seen_mark = |id: &str| {
        snap.and_then(|s| s.marks.get(id))
            .cloned()
            .unwrap_or_default()
    };
    let no_items = BTreeMap::new();
    let seen_items = snap.map_or(&no_items, |s| &s.items);

    let mut present: HashSet<&str> = HashSet::new();
    for t in queue {
        for item in &t.thread {
            present.insert(item.id.as_str());
        }
        if !usable(state, &t.id, St::Pending) {
            continue;
        }
        diff_claim(state, t, &seen_mark(&t.id), now_ms, report);
        diff_reminder(
            state,
            &t.id,
            t.reminder_only,
            &seen_mark(&t.id),
            now_ms,
            report,
        );
        diff_items(state, &t.id, &t.thread, seen_items, now_ms, report);
    }
    for d in hist {
        for item in &d.thread {
            present.insert(item.id.as_str());
        }
        if !usable(state, &d.id, St::Done) {
            continue;
        }
        diff_reminder(
            state,
            &d.id,
            d.reminder_only,
            &seen_mark(&d.id),
            now_ms,
            report,
        );
        diff_items(state, &d.id, &d.thread, seen_items, now_ms, report);
    }

    // An item that was in this directory at the last sync and is not any more was taken off the
    // thread, provided its todo is still here (a todo that left is another event's business).
    let todos_here: HashSet<&str> = queue
        .iter()
        .map(|t| t.id.as_str())
        .chain(hist.iter().map(|d| d.id.as_str()))
        .collect();
    for id in seen_items.keys() {
        if present.contains(id.as_str()) {
            continue;
        }
        let Some(rec) = state.items.get(id) else {
            continue;
        };
        if !todos_here.contains(rec.e.todo.as_str()) || rec.e.del.as_ref().is_some_and(|d| d.v) {
            continue;
        }
        let h = state.stamp(now_ms);
        if let Some(rec) = state.items.get_mut(id) {
            rec.e.del = Some(Reg { v: true, h });
            rec.dirty = true;
        }
        report.touched += 1;
    }
}

/// The claim: written when it begins, ends or changes hands on this Mac, and when its lease has grown
/// by [`threads::LEASE_SYNC_STEP_MS`] (a lease renewed every few minutes would otherwise be a record
/// write every few minutes). A lease that ran out is a claim nobody holds, which is how the other
/// Macs read it too (the lease end travels with the claim), so running out writes nothing.
fn diff_claim(state: &mut State, t: &TodoEntry, seen: &Mark, now_ms: u64, report: &mut DiffReport) {
    let Some(rec) = state.entities.get(&t.id) else {
        return;
    };
    let fingerprint = t
        .claim
        .as_ref()
        .map(threads::claim_fingerprint)
        .unwrap_or_default();
    let want: Option<ClaimInfo> = t.live_claim(now_ms).map(threads::claim_info);
    let have: Option<&ClaimInfo> = rec.e.cl.as_ref().and_then(|r| r.v.as_ref());
    let changed_here = fingerprint != seen.claim && want.as_ref() != have;
    let lease_grew = match (&want, have) {
        (Some(w), Some(h)) => {
            w.ak == h.ak
                && w.ms == h.ms
                && w.until >= h.until.saturating_add(threads::LEASE_SYNC_STEP_MS)
        }
        _ => false,
    };
    if !changed_here && !lease_grew {
        return;
    }
    let h = state.stamp(now_ms);
    if let Some(rec) = state.entities.get_mut(&t.id) {
        rec.e.cl = Some(Reg { v: want, h });
        rec.dirty = true;
    }
    report.touched += 1;
}

fn diff_reminder(
    state: &mut State,
    id: &str,
    reminder_only: bool,
    seen: &Mark,
    now_ms: u64,
    report: &mut DiffReport,
) {
    let Some(rec) = state.entities.get(id) else {
        return;
    };
    let have = rec.e.ro.as_ref().is_some_and(|r| r.v);
    if reminder_only == seen.ro || reminder_only == have {
        return;
    }
    let h = state.stamp(now_ms);
    if let Some(rec) = state.entities.get_mut(id) {
        rec.e.ro = Some(Reg {
            v: reminder_only,
            h,
        });
        rec.dirty = true;
    }
    report.touched += 1;
}

/// New items become item entities; an answer written here becomes the entity's answer. An item whose
/// body is too large for a record stays on this Mac.
fn diff_items(
    state: &mut State,
    todo: &str,
    thread: &[ThreadItem],
    seen: &BTreeMap<String, String>,
    now_ms: u64,
    report: &mut DiffReport,
) {
    for item in thread {
        match state.items.get(&item.id) {
            None => {
                let too_large = serde_json::to_vec(&item.body).map_or(true, |b| b.len() > TEXT_MAX);
                if too_large {
                    continue;
                }
                let h = state.stamp(now_ms);
                let e = threads::item_entity(todo, item, &state.device_id, &h);
                state.items.insert(
                    item.id.clone(),
                    ItemRec {
                        e,
                        dirty: true,
                        tag: None,
                    },
                );
                report.touched += 1;
            }
            Some(rec) => {
                let Some(answer) = threads::answer_of_item(item) else {
                    continue;
                };
                if rec.e.ans.as_ref().is_some_and(|a| a.v == answer) {
                    continue;
                }
                // Answered here only if the file differs from what it showed at the last sync.
                if seen.get(&item.id) == Some(&threads::answer_fingerprint(item)) {
                    continue;
                }
                let h = state.stamp(now_ms);
                if let Some(rec) = state.items.get_mut(&item.id) {
                    rec.e.ans = Some(Reg { v: answer, h });
                    rec.dirty = true;
                }
                report.touched += 1;
            }
        }
    }
}

// ---- ordering --------------------------------------------------------------

type OrderTuple<'a> = (&'a str, &'a str, &'a str);

fn order_tuple<'a>(state: &'a State, id: &'a str) -> OrderTuple<'a> {
    match state.entities.get(id) {
        Some(r) => (r.e.ord.v.as_str(), r.e.ord.h.as_str(), id),
        None => ("", "", id),
    }
}

/// Entries the user dragged since the last sync (they need new keys); empty when the file is merely
/// stale relative to merged remote changes.
fn detect_moved(
    state: &State,
    current: &[String],
    snap: &Snap,
    need_key: &HashSet<String>,
) -> HashSet<String> {
    // The file already follows the entities' order: nothing was dragged (the usual case after a
    // materialization whose snapshot save was lost to a crash).
    let keyed: Vec<&String> = current
        .iter()
        .filter(|id| {
            !need_key.contains(*id)
                && state
                    .entities
                    .get(*id)
                    .is_some_and(|r| order_key::is_valid(&r.e.ord.v))
        })
        .collect();
    if keyed
        .windows(2)
        .all(|w| order_tuple(state, w[0]) <= order_tuple(state, w[1]))
    {
        return HashSet::new();
    }
    // The file's order is exactly the snapshot's: the entities moved on remotely, the user did not.
    let pos: HashMap<&str, usize> = snap
        .pending
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let survivors: Vec<(&String, usize)> = current
        .iter()
        .filter(|id| !need_key.contains(*id))
        .filter_map(|id| pos.get(id.as_str()).map(|&p| (id, p)))
        .collect();
    if survivors.windows(2).all(|w| w[0].1 < w[1].1) {
        return HashSet::new();
    }
    // Keep the longest run that is still in snapshot order; everything else was moved.
    let positions: Vec<usize> = survivors.iter().map(|s| s.1).collect();
    let keep = lis_members(&positions);
    survivors
        .iter()
        .zip(keep)
        .filter(|(_, kept)| !kept)
        .map(|(s, _)| s.0.clone())
        .collect()
}

/// Membership flags of one longest strictly increasing subsequence.
pub(crate) fn lis_members(seq: &[usize]) -> Vec<bool> {
    let n = seq.len();
    let mut tails: Vec<usize> = Vec::new();
    let mut prev = vec![usize::MAX; n];
    for i in 0..n {
        let at = tails.partition_point(|&t| seq[t] < seq[i]);
        if at > 0 {
            prev[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut member = vec![false; n];
    if let Some(&last) = tails.last() {
        let mut cur = last;
        loop {
            member[cur] = true;
            if prev[cur] == usize::MAX {
                break;
            }
            cur = prev[cur];
        }
    }
    member
}

/// First sight of a directory: the project's keyed pending entities (in their own order) merged with
/// this directory's new entries (in theirs) by creation time, so neither sequence is reshuffled.
fn merged_sequence(
    state: &State,
    p: &str,
    current: &[String],
    to_key: &HashSet<String>,
) -> Vec<String> {
    let mut known: Vec<(&str, &Entity)> = state
        .entities
        .iter()
        .filter(|(id, r)| {
            r.e.p == p
                && r.e.st.v == St::Pending
                && !to_key.contains(id.as_str())
                && order_key::is_valid(&r.e.ord.v)
        })
        .map(|(id, r)| (id.as_str(), &r.e))
        .collect();
    known.sort_by(|a, b| (&a.1.ord.v, &a.1.ord.h, a.0).cmp(&(&b.1.ord.v, &b.1.ord.h, b.0)));
    let fresh: Vec<&String> = current.iter().filter(|id| to_key.contains(*id)).collect();
    let created = |id: &str| state.entities.get(id).map_or(0, |r| r.e.c.ms);

    let mut out = Vec::with_capacity(known.len() + fresh.len());
    let (mut i, mut j) = (0, 0);
    while i < known.len() && j < fresh.len() {
        if known[i].1.c.ms <= created(fresh[j]) {
            out.push(known[i].0.to_string());
            i += 1;
        } else {
            out.push(fresh[j].clone());
            j += 1;
        }
    }
    out.extend(known[i..].iter().map(|k| k.0.to_string()));
    out.extend(fresh[j..].iter().map(|f| (*f).clone()));
    out
}

/// Give every id in `to_key` a key between its stable neighbours in `seq`. Returns how many entities
/// were updated and whether a key outgrew [`order_key::MAX_LEN`].
fn mint_keys(
    state: &mut State,
    seq: &[String],
    to_key: &HashSet<String>,
    now_ms: u64,
) -> (usize, bool) {
    let stable: Vec<Option<String>> = seq
        .iter()
        .map(|id| {
            if to_key.contains(id) {
                return None;
            }
            state
                .entities
                .get(id)
                .map(|r| r.e.ord.v.clone())
                .filter(|k| order_key::is_valid(k))
        })
        .collect();
    let n = seq.len();
    let mut minted: Vec<(usize, String)> = Vec::new();
    let mut i = 0;
    while i < n {
        if stable[i].is_some() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && stable[j].is_none() {
            j += 1;
        }
        let right = stable.get(j).and_then(|k| k.as_deref());
        let mut prev: Option<String> = if i > 0 { stable[i - 1].clone() } else { None };
        for x in i..j {
            let key = order_key::between(prev.as_deref(), right);
            prev = Some(key.clone());
            minted.push((x, key));
        }
        i = j;
    }
    let too_long = minted.iter().any(|(_, k)| k.len() > order_key::MAX_LEN);
    let count = minted.len();
    for (x, key) in minted {
        let h = state.stamp(now_ms);
        if let Some(rec) = state.entities.get_mut(&seq[x]) {
            rec.e.ord = Reg { v: key, h };
            rec.dirty = true;
        }
    }
    (count, too_long)
}

/// Rebuild every pending key of a project, keeping the current order (spec §5.6).
fn renumber_project(state: &mut State, p: &str, now_ms: u64) {
    let mut ids: Vec<String> = state
        .entities
        .iter()
        .filter(|(_, r)| r.e.p == p && r.e.st.v == St::Pending)
        .map(|(id, _)| id.clone())
        .collect();
    ids.sort_by(|a, b| order_tuple(state, a).cmp(&order_tuple(state, b)));
    let keys = order_key::renumber(ids.len());
    for (id, key) in ids.iter().zip(keys) {
        let h = state.stamp(now_ms);
        if let Some(rec) = state.entities.get_mut(id) {
            rec.e.ord = Reg { v: key, h };
            rec.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo_sync::apply;
    use crate::todo_sync::links::testing::MapResolver;
    use crate::todo_sync::{links, merge};

    const P: &str = "github.com/x/y";

    fn state() -> State {
        State::new(
            "aaaaaaaa-0000-0000-0000-000000000000".into(),
            "Studio".into(),
            1,
        )
    }

    fn entry(id: &str, text: &str, created: u64) -> TodoEntry {
        TodoEntry {
            id: id.into(),
            text: text.into(),
            created_at_ms: created,
            agent_kind: None,
            attachments: vec![],
            ..Default::default()
        }
    }

    fn done(id: &str, text: &str, done_at: u64) -> DoneTodoEntry {
        DoneTodoEntry {
            id: id.into(),
            text: text.into(),
            created_at_ms: 1,
            agent_kind: None,
            done_at_ms: done_at,
            attachments: vec![],
            ..Default::default()
        }
    }

    /// A state with `keys` linked to P, mirroring how `reconcile` prepares it.
    fn linked(keys: &[&str]) -> State {
        let mut s = state();
        let r = MapResolver::new(&keys.iter().map(|k| (*k, Some(P))).collect::<Vec<_>>());
        links::refresh(&mut s, keys.iter().copied(), &r, 1);
        s
    }

    /// One local phase over the file: diff, materialize, refresh snapshots (no persistence).
    fn sync(file: &mut TodoFile, s: &mut State, now: u64, limit: usize) -> DiffReport {
        let report = diff(file, s, now);
        let m = apply::materialize(file, s, limit);
        *file = m.file;
        for (k, snap) in m.snaps {
            s.snapshot.insert(k, snap);
        }
        report
    }

    fn file_with(key: &str, queue: Vec<TodoEntry>, hist: Vec<DoneTodoEntry>) -> TodoFile {
        let mut f = TodoFile::default();
        f.projects.insert(key.into(), queue);
        f.history.insert(key.into(), hist);
        f.pruned()
    }

    fn ids(f: &TodoFile, key: &str) -> Vec<String> {
        f.projects
            .get(key)
            .map(|q| q.iter().map(|t| t.id.clone()).collect())
            .unwrap_or_default()
    }

    fn st(s: &State, id: &str) -> St {
        s.entities[id].e.st.v
    }

    fn pending_order(s: &State) -> Vec<String> {
        let mut all: Vec<(&String, &Rec)> = s
            .entities
            .iter()
            .filter(|(_, r)| r.e.st.v == St::Pending)
            .collect();
        all.sort_by(|a, b| {
            (&a.1.e.ord.v, &a.1.e.ord.h, a.0).cmp(&(&b.1.e.ord.v, &b.1.e.ord.h, b.0))
        });
        all.into_iter().map(|(id, _)| id.clone()).collect()
    }

    #[test]
    fn first_sight_creates_entities_for_queue_and_history() {
        let mut s = linked(&["/a"]);
        let mut f = file_with(
            "/a",
            vec![entry("t1", "one", 10), entry("t2", "two", 20)],
            vec![done("d1", "old", 5)],
        );
        let r = sync(&mut f, &mut s, 1000, 50);
        assert!(
            r.touched >= 3,
            "three entities were created, got {}",
            r.touched
        );
        assert_eq!(st(&s, "t1"), St::Pending);
        assert_eq!(st(&s, "d1"), St::Done);
        assert_eq!(s.entities["d1"].e.dn.as_ref().unwrap().ms, 5);
        assert_eq!(s.entities["t1"].e.c.ms, 10);
        assert!(s.entities.values().all(|r| r.dirty));
        assert_eq!(pending_order(&s), vec!["t1", "t2"]);
        assert!(s.entities["t1"].e.ord.v < s.entities["t2"].e.ord.v);
        // The pass is idempotent.
        let r = sync(&mut f, &mut s, 2000, 50);
        assert_eq!(r.touched, 0);
    }

    #[test]
    fn add_execute_delete_restore_edit_follow_the_table() {
        let mut s = linked(&["/a"]);
        let mut f = file_with(
            "/a",
            vec![entry("t1", "one", 1), entry("t2", "two", 2)],
            vec![],
        );
        sync(&mut f, &mut s, 100, 50);

        // New id at the tail → new entity after the last key.
        f.projects
            .get_mut("/a")
            .unwrap()
            .push(entry("t3", "three", 3));
        sync(&mut f, &mut s, 200, 50);
        assert_eq!(pending_order(&s), vec!["t1", "t2", "t3"]);

        // Leaves the queue and shows up in history → executed, with the history time.
        let q = f.projects.get_mut("/a").unwrap();
        let t1 = q.remove(0);
        f.history
            .entry("/a".into())
            .or_default()
            .push(done(&t1.id, &t1.text, 777));
        sync(&mut f, &mut s, 300, 50);
        assert_eq!(st(&s, "t1"), St::Done);
        assert_eq!(s.entities["t1"].e.dn.as_ref().unwrap().ms, 777);

        // Leaves the queue and is nowhere else → deleted (tombstone).
        f.projects.get_mut("/a").unwrap().retain(|t| t.id != "t2");
        sync(&mut f, &mut s, 400, 50);
        assert_eq!(st(&s, "t2"), St::Deleted);

        // Back from history to the queue → pending again, at the tail.
        f.history.get_mut("/a").unwrap().retain(|d| d.id != "t1");
        f.projects
            .get_mut("/a")
            .unwrap()
            .push(entry("t1", "one", 1));
        sync(&mut f, &mut s, 500, 50);
        assert_eq!(st(&s, "t1"), St::Pending);
        assert!(s.entities["t1"].e.dn.is_none());
        assert_eq!(pending_order(&s), vec!["t3", "t1"]);

        // Text edit → text register only.
        let before = s.entities["t3"].e.clone();
        f.projects.get_mut("/a").unwrap()[0].text = "three!".into();
        sync(&mut f, &mut s, 600, 50);
        let after = &s.entities["t3"].e;
        assert_eq!(after.text.v, "three!");
        assert!(after.text.h > before.text.h);
        assert_eq!(after.ord, before.ord, "an edit must not touch the order");
        assert_eq!(after.st, before.st);
    }

    #[test]
    fn dragging_rekeys_only_the_moved_entry() {
        let mut s = linked(&["/a"]);
        let mut f = file_with(
            "/a",
            (1..=5).map(|i| entry(&format!("t{i}"), "x", i)).collect(),
            vec![],
        );
        sync(&mut f, &mut s, 100, 50);
        let keys_before: Vec<(String, Reg<String>)> = (1..=5)
            .map(|i| (format!("t{i}"), s.entities[&format!("t{i}")].e.ord.clone()))
            .collect();

        // Drag t5 to the front.
        let q = f.projects.get_mut("/a").unwrap();
        let t5 = q.pop().unwrap();
        q.insert(0, t5);
        sync(&mut f, &mut s, 200, 50);
        assert_eq!(pending_order(&s), vec!["t5", "t1", "t2", "t3", "t4"]);
        for (id, ord) in keys_before.iter().filter(|(id, _)| id != "t5") {
            assert_eq!(&s.entities[id].e.ord, ord, "{id} keeps its key");
        }
        assert!(s.entities["t5"].dirty);

        // Drag t2 to the end.
        let q = f.projects.get_mut("/a").unwrap();
        let pos = q.iter().position(|t| t.id == "t2").unwrap();
        let t2 = q.remove(pos);
        q.push(t2);
        sync(&mut f, &mut s, 300, 50);
        assert_eq!(pending_order(&s), vec!["t5", "t1", "t3", "t4", "t2"]);
        assert_eq!(ids(&f, "/a"), pending_order(&s));
    }

    #[test]
    fn a_file_that_lags_behind_merged_remote_changes_is_not_a_local_drag() {
        let mut s = linked(&["/a"]);
        let mut f = file_with(
            "/a",
            (1..=3).map(|i| entry(&format!("t{i}"), "x", i)).collect(),
            vec![],
        );
        sync(&mut f, &mut s, 100, 50);

        // A remote Mac moves t3 to the front; the merge reaches the entities but not (yet) the file.
        let first_key = s.entities["t1"].e.ord.v.clone();
        let key = order_key::before(&first_key);
        let h = s.stamp(500);
        s.entities.get_mut("t3").unwrap().e.ord = Reg { v: key, h };
        assert_eq!(pending_order(&s), vec!["t3", "t1", "t2"]);

        let r = diff(&mut f, &mut s, 600);
        assert_eq!(r.touched, 0, "no local event may come out of a stale file");
        assert_eq!(pending_order(&s), vec!["t3", "t1", "t2"]);

        // And the other half of the crash window: the file already follows the entities, the snapshot
        // does not yet.
        let m = apply::materialize(&f, &s, 50);
        f = m.file;
        assert_eq!(ids(&f, "/a"), vec!["t3", "t1", "t2"]);
        let r = diff(&mut f, &mut s, 700);
        assert_eq!(
            r.touched, 0,
            "stale snapshot + materialized file is not a drag either"
        );
    }

    #[test]
    fn remote_text_edit_materializes_without_echo() {
        let mut s = linked(&["/a"]);
        let mut f = file_with("/a", vec![entry("t1", "one", 1)], vec![]);
        sync(&mut f, &mut s, 100, 50);
        let h = s.stamp(500);
        s.entities.get_mut("t1").unwrap().e.text = Reg {
            v: "remote edit".into(),
            h,
        };
        // File still says "one" (snapshot hash matches it): that is lag, not a local edit.
        let r = diff(&mut f, &mut s, 600);
        assert_eq!(r.touched, 0);
        sync(&mut f, &mut s, 700, 50);
        assert_eq!(f.projects["/a"][0].text, "remote edit");
        assert_eq!(s.entities["t1"].e.text.v, "remote edit");
    }

    fn attachment(id: &str, name: &str) -> TodoAttachment {
        TodoAttachment {
            id: id.into(),
            name: name.into(),
            size: 1,
            is_image: false,
            source_path: String::new(),
            path: String::new(),
            storage: crate::todo_attachments::TodoAttachmentStorage::Managed,
            thumbnail_path: None,
            source_modified_ms: None,
            added_by: None,
        }
    }

    #[test]
    fn attachment_hint_is_updated_by_its_owner_and_never_ping_pongs() {
        let mut s = linked(&["/a"]);
        let mut f = file_with("/a", vec![entry("t1", "one", 1)], vec![]);
        sync(&mut f, &mut s, 100, 50);
        assert!(s.entities["t1"].e.att.is_none());

        f.projects.get_mut("/a").unwrap()[0].attachments = vec![attachment("a1", "shot.png")];
        sync(&mut f, &mut s, 200, 50);
        let hint = s.entities["t1"].e.att.clone().unwrap();
        assert_eq!(
            (hint.n, hint.names.clone(), hint.dev.clone()),
            (1, vec!["shot.png".to_string()], s.device_id.clone())
        );

        // Removing them clears our own hint (n = 0, still a Some so it can win the merge).
        f.projects.get_mut("/a").unwrap()[0].attachments.clear();
        sync(&mut f, &mut s, 300, 50);
        assert_eq!(s.entities["t1"].e.att.as_ref().unwrap().n, 0);

        // Another device's hint is respected: we hold attachments too but do not take it over.
        let other = Att {
            n: 2,
            names: vec!["x".into()],
            dev: "bbbbbbbb".into(),
            h: s.stamp(400),
        };
        s.entities.get_mut("t1").unwrap().e.att = Some(other.clone());
        f.projects.get_mut("/a").unwrap()[0].attachments = vec![attachment("a2", "mine.txt")];
        let r = sync(&mut f, &mut s, 500, 50);
        assert_eq!(r.touched, 0);
        assert_eq!(s.entities["t1"].e.att, Some(other));
    }

    #[test]
    fn replicas_with_different_attachments_share_one_stable_hint() {
        // The same todo in two directories of this Mac; only /a has the attachment files.
        let mut s = linked(&["/a", "/b"]);
        let mut f = file_with("/a", vec![entry("t1", "one", 1)], vec![]);
        f.projects.insert("/b".into(), vec![entry("t1", "one", 1)]);
        sync(&mut f, &mut s, 100, 50);
        assert!(s.entities["t1"].e.att.is_none());

        f.projects.get_mut("/a").unwrap()[0].attachments =
            vec![attachment("a1", "shot.png"), attachment("a2", "log.txt")];
        sync(&mut f, &mut s, 200, 50);
        let hint = s.entities["t1"].e.att.clone().unwrap();
        assert_eq!(
            (hint.n, hint.names.clone()),
            (2, vec!["shot.png".to_string(), "log.txt".to_string()]),
            "the hint follows the replica that has the attachments, not the last one visited"
        );

        // Nothing changed since: no new stamp and nothing to push, however often the tick runs.
        s.entities.get_mut("t1").unwrap().dirty = false;
        for now in [300, 400, 500] {
            let r = sync(&mut f, &mut s, now, 50);
            assert_eq!(r.touched, 0, "tick at {now} must be a no-op");
            assert!(!s.entities["t1"].dirty);
            assert_eq!(s.entities["t1"].e.att.as_ref(), Some(&hint));
        }

        // Removing the files where they are clears the hint, and it stays quiet afterwards.
        f.projects.get_mut("/a").unwrap()[0].attachments.clear();
        sync(&mut f, &mut s, 600, 50);
        assert_eq!(s.entities["t1"].e.att.as_ref().unwrap().n, 0);
        s.entities.get_mut("t1").unwrap().dirty = false;
        let r = sync(&mut f, &mut s, 700, 50);
        assert_eq!(r.touched, 0);
        assert!(!s.entities["t1"].dirty);
    }

    #[test]
    fn clear_history_is_global_and_trimming_is_not() {
        let mut s = linked(&["/a"]);
        let mut f = file_with(
            "/a",
            vec![entry("q1", "queued", 1)],
            vec![done("d1", "a", 1), done("d2", "b", 2), done("d3", "c", 3)],
        );
        sync(&mut f, &mut s, 100, 50);
        // Entities for history that this Mac's view has long trimmed (or that never reached it).
        for (id, ms) in [("old1", 10u64), ("old2", 11)] {
            let h = s.stamp(150);
            s.entities.insert(
                id.into(),
                Rec {
                    e: Entity {
                        v: 1,
                        p: P.into(),
                        text: Reg {
                            v: id.into(),
                            h: h.clone(),
                        },
                        ord: Reg {
                            v: String::new(),
                            h: h.clone(),
                        },
                        st: Reg { v: St::Done, h },
                        c: Created {
                            ms,
                            dev: "bbbbbbbb".into(),
                            ak: None,
                        },
                        dn: Some(DoneInfo::at(ms, "bbbbbbbb")),
                        att: None,
                        cl: None,
                        ro: None,
                        extra: Default::default(),
                    },
                    dirty: false,
                    tag: None,
                },
            );
        }

        // Cap trimming: the oldest entry disappears, history stays non-empty → no event.
        f.history.get_mut("/a").unwrap().remove(0);
        let r = diff(&mut f, &mut s, 200);
        assert_eq!(r.touched, 0, "trimming is local only");
        assert_eq!(st(&s, "d1"), St::Done);

        // Then the user clears what is left (the snapshot still lists d1..d3).
        f.history.remove("/a");
        let r = diff(&mut f, &mut s, 300);
        assert!(
            r.touched >= 5,
            "every done entity of the project is tombstoned, got {}",
            r.touched
        );
        for id in ["d1", "d2", "d3", "old1", "old2"] {
            assert_eq!(st(&s, id), St::Deleted, "{id}");
        }
        assert_eq!(
            st(&s, "q1"),
            St::Pending,
            "the queue is not part of the history"
        );
    }

    #[test]
    fn restore_then_clear_history_keeps_the_restored_entry() {
        let mut s = linked(&["/a"]);
        let mut f = file_with(
            "/a",
            vec![],
            vec![done("d1", "a", 1), done("d2", "b", 2), done("d3", "c", 3)],
        );
        sync(&mut f, &mut s, 100, 50);
        // Within one sync window: restore d1, then clear the rest.
        f.history.remove("/a");
        f.projects.insert("/a".into(), vec![entry("d1", "a", 1)]);
        diff(&mut f, &mut s, 200);
        assert_eq!(st(&s, "d1"), St::Pending);
        assert_eq!(st(&s, "d2"), St::Deleted);
        assert_eq!(st(&s, "d3"), St::Deleted);
        assert_eq!(pending_order(&s), vec!["d1"]);

        // Restoring the only history entries is not a clear.
        let mut s = linked(&["/a"]);
        let mut f = file_with("/a", vec![], vec![done("e1", "a", 1)]);
        sync(&mut f, &mut s, 100, 50);
        f.history.remove("/a");
        f.projects.insert("/a".into(), vec![entry("e1", "a", 1)]);
        diff(&mut f, &mut s, 200);
        assert_eq!(st(&s, "e1"), St::Pending);
    }

    #[test]
    fn limit_zero_dequeue_is_a_delete_and_existing_history_survives() {
        let mut s = linked(&["/a"]);
        let mut f = file_with(
            "/a",
            vec![entry("t1", "one", 1)],
            vec![done("d1", "old", 1)],
        );
        sync(&mut f, &mut s, 100, 0);
        // take_at with limit 0: gone from the queue, not recorded anywhere.
        f.projects.remove("/a");
        sync(&mut f, &mut s, 200, 0);
        assert_eq!(st(&s, "t1"), St::Deleted);
        assert_eq!(st(&s, "d1"), St::Done);
        assert_eq!(
            f.history["/a"].len(),
            1,
            "existing history is kept at limit 0"
        );
    }

    #[test]
    fn a_remote_pending_entity_is_materialized_into_a_second_directory() {
        let mut s = linked(&["/a", "/b"]);
        let mut f = file_with(
            "/a",
            vec![entry("t1", "one", 1), entry("t2", "two", 2)],
            vec![],
        );
        sync(&mut f, &mut s, 100, 50);
        assert_eq!(
            ids(&f, "/b"),
            vec!["t1", "t2"],
            "the sibling directory gets its replica"
        );

        // An edit in /b reaches /a through the entities.
        f.projects.get_mut("/b").unwrap()[1].text = "two (b)".into();
        sync(&mut f, &mut s, 200, 50);
        assert_eq!(f.projects["/a"][1].text, "two (b)");
        // Executing in /a empties /b's queue entry too.
        let q = f.projects.get_mut("/a").unwrap();
        let t1 = q.remove(0);
        f.history
            .entry("/a".into())
            .or_default()
            .push(done(&t1.id, &t1.text, 9));
        sync(&mut f, &mut s, 300, 50);
        assert_eq!(ids(&f, "/b"), vec!["t2"]);
        assert_eq!(f.history["/b"][0].id, "t1");
        assert_eq!(f.history["/b"][0].done_at_ms, 9);
    }

    #[test]
    fn first_sight_merges_two_nonempty_sequences_by_creation_time() {
        // Entities from another Mac, already keyed: r1 (t=10), r2 (t=30).
        let mut s = linked(&["/a"]);
        for (i, (id, ms)) in [("r1", 10u64), ("r2", 30)].into_iter().enumerate() {
            let h = s.stamp(50);
            s.entities.insert(
                id.into(),
                Rec {
                    e: Entity {
                        v: 1,
                        p: P.into(),
                        text: Reg {
                            v: id.into(),
                            h: h.clone(),
                        },
                        ord: Reg {
                            v: order_key::renumber(2)[i].clone(),
                            h: h.clone(),
                        },
                        st: Reg { v: St::Pending, h },
                        c: Created {
                            ms,
                            dev: "bbbbbbbb".into(),
                            ak: None,
                        },
                        dn: None,
                        att: None,
                        cl: None,
                        ro: None,
                        extra: Default::default(),
                    },
                    dirty: false,
                    tag: Some("t".into()),
                },
            );
        }
        // Local, never synced: l1 (t=20), l2 (t=40), in this order.
        let mut f = file_with(
            "/a",
            vec![entry("l1", "l1", 20), entry("l2", "l2", 40)],
            vec![],
        );
        sync(&mut f, &mut s, 100, 50);
        assert_eq!(pending_order(&s), vec!["r1", "l1", "r2", "l2"]);
        assert_eq!(ids(&f, "/a"), vec!["r1", "l1", "r2", "l2"]);
        // The remote ones were not touched.
        assert!(!s.entities["r1"].dirty && !s.entities["r2"].dirty);
        assert!(s.entities["l1"].dirty && s.entities["l2"].dirty);
    }

    #[test]
    fn first_sight_adopts_known_ids_instead_of_duplicating() {
        let mut s = linked(&["/a"]);
        let mut f0 = file_with(
            "/a",
            vec![entry("t1", "one", 1), entry("t2", "two", 2)],
            vec![],
        );
        let mut other = linked(&["/a"]);
        sync(&mut f0, &mut other, 100, 50);

        // This device learns the same entities from the cloud before it ever diffs /a.
        for (id, rec) in other.entities.clone() {
            merge::merge_remote(&mut s, &id, rec.e, "tag", 150);
        }
        let mut f = file_with(
            "/a",
            vec![entry("t2", "two", 2), entry("t1", "one", 1)],
            vec![],
        );
        let r = sync(&mut f, &mut s, 200, 50);
        assert_eq!(r.touched, 0, "adopting known ids is not an event");
        assert_eq!(
            ids(&f, "/a"),
            vec!["t1", "t2"],
            "the entity order wins on first sight"
        );
    }

    #[test]
    fn a_resurrected_tombstone_stays_dead() {
        let mut s = linked(&["/a"]);
        let mut f = file_with("/a", vec![entry("t1", "one", 1)], vec![]);
        sync(&mut f, &mut s, 100, 50);
        f.projects.remove("/a");
        sync(&mut f, &mut s, 200, 50);
        assert_eq!(st(&s, "t1"), St::Deleted);
        // The same id turns up in the queue again (stale copy): the entity wins, materialize drops it.
        f.projects.insert("/a".into(), vec![entry("t1", "one", 1)]);
        let r = sync(&mut f, &mut s, 300, 50);
        assert_eq!(r.touched, 0);
        assert!(!f.projects.contains_key("/a"));
    }

    #[test]
    fn foreign_ids_get_regenerated_unless_they_carry_attachments() {
        let mut s = linked(&["/a"]);
        let mut f = file_with("/a", vec![entry("t1", "one", 1)], vec![]);
        sync(&mut f, &mut s, 100, 50);

        // /a moves to another project (its remote was repointed).
        let r = MapResolver::new(&[("/a", Some("github.com/fork/y"))]);
        let out = links::refresh(&mut s, ["/a"], &r, 200);
        assert_eq!(out.identity_changed, vec!["/a".to_string()]);
        let report = sync(&mut f, &mut s, 300, 50);
        assert_eq!(report.regenerated, 1);
        assert_eq!(
            st(&s, "t1"),
            St::Pending,
            "the old project's entity is untouched"
        );
        let new_id = &f.projects["/a"][0].id;
        assert_ne!(new_id, "t1");
        assert_eq!(s.entities[new_id.as_str()].e.p, "github.com/fork/y");
        assert_eq!(s.entities[new_id.as_str()].e.text.v, "one");

        // With attachments the id stays (they live under it) and the entry is left unsynced.
        let mut s = linked(&["/a"]);
        let mut f = file_with("/a", vec![entry("t1", "one", 1)], vec![]);
        sync(&mut f, &mut s, 100, 50);
        f.projects.get_mut("/a").unwrap()[0].attachments = vec![attachment("a1", "f.txt")];
        let r = MapResolver::new(&[("/a", Some("github.com/fork/y"))]);
        links::refresh(&mut s, ["/a"], &r, 200);
        let report = sync(&mut f, &mut s, 300, 50);
        assert_eq!(report.regenerated, 0);
        assert_eq!(f.projects["/a"][0].id, "t1");
        assert_eq!(s.entities["t1"].e.p, P);
    }

    #[test]
    fn local_only_directories_are_never_touched() {
        let mut s = state();
        let r = MapResolver::new(&[("/solo", None)]);
        links::refresh(&mut s, ["/solo"], &r, 1);
        let mut f = file_with(
            "/solo",
            vec![entry("t1", "one", 1)],
            vec![done("d1", "x", 1)],
        );
        let before = f.clone();
        let report = sync(&mut f, &mut s, 100, 50);
        assert_eq!(report, DiffReport::default());
        assert_eq!(f, before);
        assert!(s.entities.is_empty() && s.snapshot.is_empty());
    }

    #[test]
    fn oversize_text_stays_local() {
        let mut s = linked(&["/a"]);
        let big = "x".repeat(TEXT_MAX + 1);
        let mut f = file_with(
            "/a",
            vec![entry("big", &big, 1), entry("t1", "ok", 2)],
            vec![],
        );
        sync(&mut f, &mut s, 100, 50);
        assert!(!s.entities.contains_key("big"));
        assert!(s.entities.contains_key("t1"));
        assert_eq!(
            ids(&f, "/a"),
            vec!["t1", "big"],
            "the unsynced entry is kept (at the tail)"
        );
    }

    #[test]
    fn lis_marks_the_longest_increasing_run() {
        assert_eq!(lis_members(&[]), Vec::<bool>::new());
        assert_eq!(lis_members(&[0, 1, 2]), vec![true; 3]);
        // [4,0,1,2,3] → keep 0..3, move the 4.
        assert_eq!(
            lis_members(&[4, 0, 1, 2, 3]),
            vec![false, true, true, true, true]
        );
        let m = lis_members(&[2, 1, 0]);
        assert_eq!(m.iter().filter(|x| **x).count(), 1);
    }

    #[test]
    fn long_keys_trigger_a_project_renumber() {
        let mut s = linked(&["/a"]);
        let mut f = file_with("/a", vec![entry("t1", "a", 1), entry("t2", "b", 2)], vec![]);
        sync(&mut f, &mut s, 100, 50);
        // Force t1/t2 into a pathological pair of keys, then insert between them.
        let long_a = format!("{}1", "z".repeat(order_key::MAX_LEN - 1));
        let long_b = format!("{}2", "z".repeat(order_key::MAX_LEN - 1));
        s.entities.get_mut("t1").unwrap().e.ord.v = long_a;
        s.entities.get_mut("t2").unwrap().e.ord.v = long_b;
        sync(&mut f, &mut s, 150, 50);
        let q = f.projects.get_mut("/a").unwrap();
        q.insert(1, entry("t3", "c", 3));
        let r = sync(&mut f, &mut s, 200, 50);
        assert_eq!(r.renumbered, 1);
        assert_eq!(pending_order(&s), vec!["t1", "t3", "t2"]);
        assert!(s.entities.values().all(|r| r.e.ord.v.len() <= 2));
    }

    // ---- marks and threads ----

    use crate::todos::{Actor, Answer, Asked, AskedOption, Claim, DoneHow, Note, ThreadBody};

    const HOUR: u64 = 3_600_000;

    fn agent(kind: &str, session: &str) -> Actor {
        Actor::Agent {
            agent_kind: kind.into(),
            session_id: Some(session.into()),
        }
    }

    fn claim_by(kind: &str, at: u64, until: u64) -> Claim {
        Claim {
            by: agent(kind, "s1"),
            at_ms: at,
            lease_until_ms: until,
        }
    }

    fn note_item(id: &str, at: u64) -> ThreadItem {
        ThreadItem {
            id: id.into(),
            at_ms: at,
            by: agent("cursor", "s1"),
            body: ThreadBody::Note(Note {
                text: format!("note {id}"),
                files: vec![],
            }),
            remote: false,
        }
    }

    fn question_item(id: &str, at: u64) -> ThreadItem {
        ThreadItem {
            id: id.into(),
            at_ms: at,
            by: agent("cursor", "s1"),
            body: ThreadBody::Question(Asked {
                question: "Ship it?".into(),
                options: vec![AskedOption::new("Yes", true), AskedOption::new("No", false)],
                answer: None,
            }),
            remote: false,
        }
    }

    fn answered(mut item: ThreadItem, option: &str, at: u64) -> ThreadItem {
        if let ThreadBody::Question(asked) = &mut item.body {
            asked.answer = Some(Answer {
                at_ms: at,
                by: Actor::Human,
                selected: vec![option.into()],
                text: None,
            });
        }
        item
    }

    fn queue_mut<'a>(f: &'a mut TodoFile, key: &str) -> &'a mut Vec<TodoEntry> {
        f.projects.get_mut(key).expect("queue")
    }

    fn mark_clean(s: &mut State) {
        s.entities.values_mut().for_each(|r| r.dirty = false);
        s.items.values_mut().for_each(|r| r.dirty = false);
    }

    /// A file with one pending todo `t1`, already synced once and marked clean.
    fn synced_one(thread: Vec<ThreadItem>) -> (TodoFile, State) {
        let mut s = linked(&["/a"]);
        let mut t = entry("t1", "one", 1);
        t.thread = thread;
        let mut f = file_with("/a", vec![t], vec![]);
        sync(&mut f, &mut s, 100, 50);
        mark_clean(&mut s);
        (f, s)
    }

    #[test]
    fn a_claim_made_here_is_written_once_and_renewals_inside_a_step_are_not() {
        let (mut f, mut s) = synced_one(vec![]);
        queue_mut(&mut f, "/a")[0].claim = Some(claim_by("cursor", 1_000, 1_000 + 2 * HOUR));
        let r = sync(&mut f, &mut s, 2_000, 50);
        assert_eq!(r.touched, 1);
        let info = ClaimInfo {
            ak: "cursor".into(),
            ms: 1_000,
            until: 1_000 + 2 * HOUR,
        };
        assert_eq!(s.entities["t1"].e.cl.as_ref().unwrap().v, Some(info));
        assert!(s.entities["t1"].dirty);
        let wire = String::from_utf8(encode_entity(&s.entities["t1"].e)).unwrap();
        assert!(!wire.contains("\"s1\""), "no conversation id in {wire}");

        mark_clean(&mut s);
        assert_eq!(sync(&mut f, &mut s, 3_000, 50).touched, 0, "same claim");
        queue_mut(&mut f, "/a")[0]
            .claim
            .as_mut()
            .unwrap()
            .lease_until_ms += 10 * 60_000;
        assert_eq!(
            sync(&mut f, &mut s, 4_000, 50).touched,
            0,
            "a short renewal"
        );

        // The lease is now 41 minutes longer than the cloud knows: worth a write.
        queue_mut(&mut f, "/a")[0]
            .claim
            .as_mut()
            .unwrap()
            .lease_until_ms += 31 * 60_000;
        assert_eq!(sync(&mut f, &mut s, 5_000, 50).touched, 1);
        let until = s.entities["t1"]
            .e
            .cl
            .as_ref()
            .unwrap()
            .v
            .as_ref()
            .unwrap()
            .until;
        assert_eq!(until, 1_000 + 2 * HOUR + 41 * 60_000);

        mark_clean(&mut s);
        queue_mut(&mut f, "/a")[0].claim = None;
        assert_eq!(sync(&mut f, &mut s, 6_000, 50).touched, 1);
        assert_eq!(s.entities["t1"].e.cl.as_ref().unwrap().v, None, "released");
        assert!(s.entities["t1"].dirty);
    }

    #[test]
    fn a_lease_that_ran_out_writes_nothing_and_a_new_claim_replaces_the_old() {
        let (mut f, mut s) = synced_one(vec![]);
        queue_mut(&mut f, "/a")[0].claim = Some(claim_by("cursor", 1_000, 5_000));
        assert_eq!(sync(&mut f, &mut s, 2_000, 50).touched, 1);
        mark_clean(&mut s);

        // Past the lease: the other Macs read the lease end, so there is nothing to tell them.
        assert_eq!(sync(&mut f, &mut s, 10_000, 50).touched, 0);
        assert!(!s.entities["t1"].dirty);

        queue_mut(&mut f, "/a")[0].claim = Some(claim_by("claude", 11_000, 11_000 + 2 * HOUR));
        assert_eq!(sync(&mut f, &mut s, 12_000, 50).touched, 1);
        assert_eq!(
            s.entities["t1"]
                .e
                .cl
                .as_ref()
                .unwrap()
                .v
                .as_ref()
                .unwrap()
                .ak,
            "claude"
        );
    }

    #[test]
    fn a_claim_from_the_cloud_has_no_conversation_and_is_never_echoed_back() {
        let (mut f, mut s) = synced_one(vec![]);
        let info = ClaimInfo {
            ak: "claude".into(),
            ms: 500,
            until: 500 + 2 * HOUR,
        };
        let h = s.stamp(1_500);
        s.entities.get_mut("t1").unwrap().e.cl = Some(Reg { v: Some(info), h });
        assert_eq!(sync(&mut f, &mut s, 2_000, 50).touched, 0);
        let shown = f.projects["/a"][0]
            .claim
            .clone()
            .expect("the claim is shown here");
        assert_eq!(
            shown.by,
            Actor::Agent {
                agent_kind: "claude".into(),
                session_id: None
            }
        );
        assert_eq!((shown.at_ms, shown.lease_until_ms), (500, 500 + 2 * HOUR));
        assert_eq!(
            sync(&mut f, &mut s, 3_000, 50).touched,
            0,
            "not echoed back"
        );
        assert!(!s.entities["t1"].dirty);

        // This Mac may know a longer lease for the same claim than the cloud does.
        queue_mut(&mut f, "/a")[0]
            .claim
            .as_mut()
            .unwrap()
            .lease_until_ms += 5 * 60_000;
        sync(&mut f, &mut s, 4_000, 50);
        assert_eq!(
            f.projects["/a"][0].claim.as_ref().unwrap().lease_until_ms,
            500 + 2 * HOUR + 5 * 60_000
        );

        // Released on the other Mac.
        let h = s.stamp(5_000);
        s.entities.get_mut("t1").unwrap().e.cl = Some(Reg { v: None, h });
        assert_eq!(sync(&mut f, &mut s, 6_000, 50).touched, 0);
        assert!(f.projects["/a"][0].claim.is_none());
    }

    #[test]
    fn a_file_that_lags_behind_a_merged_claim_is_not_a_local_claim() {
        // The merged entity says "claude holds it"; a crash lost the file write, so the file still
        // shows the claim the snapshot knows nothing about, while the entity already moved on.
        let (mut f, mut s) = synced_one(vec![]);
        queue_mut(&mut f, "/a")[0].claim = Some(claim_by("cursor", 1_000, 1_000 + 2 * HOUR));
        sync(&mut f, &mut s, 2_000, 50);
        mark_clean(&mut s);
        let stale_file = f.clone();
        let h = s.stamp(3_000);
        s.entities.get_mut("t1").unwrap().e.cl = Some(Reg {
            v: Some(ClaimInfo {
                ak: "claude".into(),
                ms: 2_500,
                until: 2_500 + 2 * HOUR,
            }),
            h,
        });
        let mut f2 = stale_file;
        // The snapshot is the one of the stale file, so nothing differs from it...
        let r = diff(&mut f2, &mut s, 4_000);
        assert_eq!(r.touched, 0);
        assert_eq!(
            s.entities["t1"]
                .e
                .cl
                .as_ref()
                .unwrap()
                .v
                .as_ref()
                .unwrap()
                .ak,
            "claude"
        );
    }

    #[test]
    fn a_claim_that_raced_the_reminder_mark_loses_to_it() {
        let (mut f, mut s) = synced_one(vec![]);
        let h = s.stamp(1_000);
        let entity = &mut s.entities.get_mut("t1").unwrap().e;
        entity.cl = Some(Reg {
            v: Some(ClaimInfo {
                ak: "cursor".into(),
                ms: 900,
                until: 900 + 2 * HOUR,
            }),
            h: h.clone(),
        });
        entity.ro = Some(Reg { v: true, h });
        assert_eq!(sync(&mut f, &mut s, 2_000, 50).touched, 0);
        let shown = &f.projects["/a"][0];
        assert!(shown.reminder_only && shown.claim.is_none());
        assert_eq!(
            sync(&mut f, &mut s, 3_000, 50).touched,
            0,
            "and it stays that way"
        );
    }

    #[test]
    fn only_remind_me_travels_both_ways_for_queued_and_finished_todos() {
        let (mut f, mut s) = synced_one(vec![]);
        queue_mut(&mut f, "/a")[0].reminder_only = true;
        assert_eq!(sync(&mut f, &mut s, 200, 50).touched, 1);
        assert!(s.entities["t1"].e.ro.as_ref().unwrap().v);
        mark_clean(&mut s);
        assert_eq!(sync(&mut f, &mut s, 300, 50).touched, 0);

        // Switched off on another Mac.
        let h = s.stamp(400);
        s.entities.get_mut("t1").unwrap().e.ro = Some(Reg { v: false, h });
        assert_eq!(sync(&mut f, &mut s, 500, 50).touched, 0);
        assert!(!f.projects["/a"][0].reminder_only);
        assert_eq!(sync(&mut f, &mut s, 600, 50).touched, 0, "not echoed back");

        // A finished todo keeps the mark, too.
        let mut d = done("d1", "old", 5);
        d.reminder_only = true;
        f.history.entry("/a".into()).or_default().push(d);
        sync(&mut f, &mut s, 700, 50);
        assert!(s.entities["d1"].e.ro.as_ref().unwrap().v);
    }

    #[test]
    fn thread_items_become_entities_and_an_answer_written_here_updates_the_entity() {
        let mut s = linked(&["/a"]);
        let mut t = entry("t1", "one", 1);
        t.thread = vec![note_item("n1", 10), question_item("q1", 20)];
        let mut f = file_with("/a", vec![t], vec![]);
        let r = sync(&mut f, &mut s, 100, 50);
        assert!(
            r.touched >= 3,
            "the todo, its order key and its items: {r:?}"
        );
        assert_eq!((s.entities.len(), s.items.len()), (1, 2));
        let q = &s.items["q1"];
        assert_eq!((q.e.todo.as_str(), q.e.at), ("t1", 20));
        assert!(q.e.ans.is_none() && q.dirty);
        assert_eq!(s.items["n1"].e.body["kind"], "note");
        assert_eq!(sync(&mut f, &mut s, 200, 50).touched, 0, "idempotent");

        mark_clean(&mut s);
        queue_mut(&mut f, "/a")[0].thread[1] = answered(question_item("q1", 20), "Yes", 300);
        assert_eq!(sync(&mut f, &mut s, 400, 50).touched, 1);
        assert_eq!(s.items["q1"].e.ans.as_ref().unwrap().v.sel, ["Yes"]);
        assert!(s.items["q1"].dirty && !s.items["n1"].dirty);
        assert_eq!(sync(&mut f, &mut s, 500, 50).touched, 0);
    }

    #[test]
    fn an_answer_from_the_cloud_reaches_the_file_and_is_not_sent_back() {
        let (mut f, mut s) = synced_one(vec![question_item("q1", 20)]);
        let h = s.stamp(1_000);
        let remote = Ans {
            ms: 900,
            by: Who::Human,
            sel: vec!["No".into()],
            txt: Some("later".into()),
        };
        s.items.get_mut("q1").unwrap().e.ans = Some(Reg {
            v: remote.clone(),
            h,
        });
        assert_eq!(sync(&mut f, &mut s, 2_000, 50).touched, 0);
        let asked = f.projects["/a"][0].thread[0].asked().unwrap().clone();
        let shown = asked.answer.expect("answered");
        assert_eq!(shown.selected, ["No"]);
        assert_eq!(shown.text.as_deref(), Some("later"));
        assert!(!s.items["q1"].dirty);
        assert_eq!(sync(&mut f, &mut s, 3_000, 50).touched, 0);

        // A file that shows the cloud's answer before its snapshot caught up is not an edit either.
        let (mut f, mut s) = synced_one(vec![question_item("q1", 20)]);
        let h = s.stamp(1_000);
        s.items.get_mut("q1").unwrap().e.ans = Some(Reg { v: remote, h });
        queue_mut(&mut f, "/a")[0].thread[0] = answered(question_item("q1", 20), "No", 900);
        queue_mut(&mut f, "/a")[0].thread[0] = {
            let mut item = queue_mut(&mut f, "/a")[0].thread[0].clone();
            if let ThreadBody::Question(asked) = &mut item.body {
                asked.answer.as_mut().unwrap().text = Some("later".into());
            }
            item
        };
        assert_eq!(diff(&mut f, &mut s, 2_000).touched, 0);
    }

    #[test]
    fn an_item_taken_off_here_is_marked_removed_and_one_removed_elsewhere_leaves_the_file() {
        let (mut f, mut s) = synced_one(vec![
            note_item("n1", 10),
            note_item("n2", 20),
            note_item("n3", 30),
        ]);
        queue_mut(&mut f, "/a")[0].thread.retain(|i| i.id != "n2");
        assert_eq!(sync(&mut f, &mut s, 200, 50).touched, 1);
        assert!(s.items["n2"].e.del.as_ref().unwrap().v);
        assert!(s.items["n2"].dirty && !s.items["n1"].dirty && !s.items["n3"].dirty);
        assert_eq!(sync(&mut f, &mut s, 300, 50).touched, 0);

        let h = s.stamp(400);
        s.items.get_mut("n3").unwrap().e.del = Some(Reg { v: true, h });
        assert_eq!(sync(&mut f, &mut s, 500, 50).touched, 0);
        let ids: Vec<&str> = f.projects["/a"][0]
            .thread
            .iter()
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(ids, ["n1"]);
        assert_eq!(
            sync(&mut f, &mut s, 600, 50).touched,
            0,
            "and it stays gone"
        );
    }

    #[test]
    fn items_of_a_todo_that_left_are_not_removed_on_their_own_account() {
        let (mut f, mut s) = synced_one(vec![note_item("n1", 10)]);
        queue_mut(&mut f, "/a").clear();
        sync(&mut f, &mut s, 200, 50);
        assert_eq!(st(&s, "t1"), St::Deleted);
        assert!(
            s.items["n1"].e.del.is_none(),
            "the todo's deletion says it all"
        );
    }

    #[test]
    fn who_completed_a_todo_is_recorded_and_a_completion_from_elsewhere_names_who_did_it() {
        // Completed here by an Agent.
        let mut s = linked(&["/a"]);
        let mut d = done("d1", "old", 50);
        d.done_by = Some(agent("cursor", "s1"));
        d.done_how = Some(DoneHow::Agent);
        d.thread = vec![note_item("n1", 5)];
        let mut f = file_with("/a", vec![], vec![d]);
        sync(&mut f, &mut s, 100, 50);
        let dn = s.entities["d1"].e.dn.clone().unwrap();
        assert_eq!(dn.ms, 50);
        assert_eq!(
            dn.by,
            Some(Who::Agent {
                ak: "cursor".into()
            })
        );
        assert_eq!(dn.how.as_deref(), Some("agent"));
        assert!(
            s.items.contains_key("n1"),
            "a finished todo's thread is synced too"
        );
        // The history entry keeps this Mac's own copy, conversation included.
        assert_eq!(f.history["/a"][0].done_by, Some(agent("cursor", "s1")));

        // Completed on another Mac by a person ticking it off.
        let (mut f, mut s) = synced_one(vec![question_item("q2", 20)]);
        let h = s.stamp(1_000);
        let e = &mut s.entities.get_mut("t1").unwrap().e;
        e.st = Reg { v: St::Done, h };
        e.dn = Some(DoneInfo {
            ms: 900,
            dev: "other-mac".into(),
            by: Some(Who::Human),
            how: Some("checked".into()),
        });
        sync(&mut f, &mut s, 2_000, 50);
        assert!(f.projects.get("/a").is_none_or(|q| q.is_empty()));
        let entry = &f.history["/a"][0];
        assert_eq!(entry.done_by, Some(Actor::Human));
        assert_eq!(entry.done_how, Some(DoneHow::Checked));
        assert_eq!(entry.done_at_ms, 900);
        assert_eq!(
            entry.thread.len(),
            1,
            "its thread went to the history with it"
        );
    }

    #[test]
    fn a_thread_goes_through_the_history_and_a_restore_on_another_mac() {
        let mut s = linked(&["/a"]);
        let mut d = done("d1", "old", 50);
        d.thread = vec![note_item("n1", 5)];
        let mut f = file_with("/a", vec![], vec![d]);
        sync(&mut f, &mut s, 100, 50);
        mark_clean(&mut s);

        // Restored on another Mac.
        let h = s.stamp(1_000);
        let e = &mut s.entities.get_mut("d1").unwrap().e;
        e.st = Reg {
            v: St::Pending,
            h: h.clone(),
        };
        e.dn = None;
        e.ord = Reg { v: "V".into(), h };
        sync(&mut f, &mut s, 2_000, 50);
        let back = &f.projects["/a"][0];
        assert_eq!(back.id, "d1");
        assert_eq!(back.thread.len(), 1, "the thread comes back with the todo");
        assert!(f.history.get("/a").is_none_or(|h| h.is_empty()));
    }
}
