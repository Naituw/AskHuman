//! The thread of a todo, and the marks on it, as the sync layer sees them (docs/specs/
//! todo-collaboration.md D13).
//!
//! `todos.json` holds a thread inside its todo; the cloud holds every item as a record of its own
//! ([`ItemEntity`]) and the marks (the claim, "only remind me", who completed it) as registers of the
//! todo's entity. This module is the translation between the two, plus the fingerprints that tell a
//! change made on this Mac from a remote change the file has not caught up with yet, which is what
//! the diff and the materialization need and nothing else.
//!
//! What never leaves the Mac: a conversation id. The cloud knows an Agent by its family only, so an
//! item or a claim that comes back from the cloud has no session behind it.

use super::model::*;
use crate::todos::{
    Actor, Answer, Claim, DoneHow, DoneTodoEntry, ThreadBody, ThreadItem, TodoEntry,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

/// A claim is written to the cloud when it begins or ends. Its lease is renewed all the time while
/// the Agent works, but the cloud hears about a longer lease only when it is this much longer than the
/// one it has (a long task would otherwise look abandoned after the first lease ran out).
pub const LEASE_SYNC_STEP_MS: u64 = 30 * 60 * 1000;

// ---- who ---------------------------------------------------------------------------------------

pub fn who_of(actor: &Actor) -> Who {
    match actor {
        Actor::Human => Who::Human,
        Actor::Agent { agent_kind, .. } => Who::Agent {
            ak: agent_kind.clone(),
        },
    }
}

/// An actor that came from the cloud: no conversation is known.
pub fn actor_of(who: &Who) -> Actor {
    match who {
        Who::Human => Actor::Human,
        Who::Agent { ak } => Actor::Agent {
            agent_kind: ak.clone(),
            session_id: None,
        },
    }
}

/// Whether `actor` is who `who` says, as far as the cloud can tell (the family; the conversation is
/// none of its business).
pub fn is_who(actor: &Actor, who: &Who) -> bool {
    who_of(actor) == *who
}

pub fn how_name(how: DoneHow) -> &'static str {
    match how {
        DoneHow::Agent => "agent",
        DoneHow::Dispatched => "dispatched",
        DoneHow::Checked => "checked",
    }
}

pub fn how_of(name: &str) -> Option<DoneHow> {
    match name {
        "agent" => Some(DoneHow::Agent),
        "dispatched" => Some(DoneHow::Dispatched),
        "checked" => Some(DoneHow::Checked),
        _ => None,
    }
}

// ---- claims ------------------------------------------------------------------------------------

fn claimant_family(claim: &Claim) -> String {
    match who_of(&claim.by) {
        Who::Human => String::new(),
        Who::Agent { ak } => ak,
    }
}

/// What identifies a claim for the diff: who holds it and when it began, never its lease (which moves
/// all the time without the claim changing).
pub fn claim_fingerprint(claim: &Claim) -> String {
    claim_key(&claimant_family(claim), claim.at_ms)
}

fn claim_key(family: &str, at_ms: u64) -> String {
    format!("{family}|{at_ms}")
}

pub fn claim_info(claim: &Claim) -> ClaimInfo {
    ClaimInfo {
        ak: claimant_family(claim),
        ms: claim.at_ms,
        until: claim.lease_until_ms,
    }
}

/// A claim that came from the cloud: held by an Agent family, no conversation known.
pub fn claim_of(info: &ClaimInfo) -> Claim {
    Claim {
        by: Actor::Agent {
            agent_kind: info.ak.clone(),
            session_id: None,
        },
        at_ms: info.ms,
        lease_until_ms: info.until,
    }
}

/// Whether the claim this Mac holds is the one `info` describes.
pub fn is_claim(local: &Claim, info: &ClaimInfo) -> bool {
    claimant_family(local) == info.ak && local.at_ms == info.ms
}

// ---- answers and items ---------------------------------------------------------------------------

pub fn ans_of(answer: &Answer) -> Ans {
    Ans {
        ms: answer.at_ms,
        by: who_of(&answer.by),
        sel: answer.selected.clone(),
        txt: answer.text.clone(),
    }
}

pub fn answer_of(ans: &Ans) -> Answer {
    Answer {
        at_ms: ans.ms,
        by: actor_of(&ans.by),
        selected: ans.sel.clone(),
        text: ans.txt.clone(),
    }
}

/// A short string for an answer, only ever compared for equality.
fn ans_fingerprint(ans: &Ans) -> String {
    text_hash(&serde_json::to_string(ans).unwrap_or_default())
}

/// What the file shows of an item's answer, as a short string: "" while it is open. Compared with the
/// one the entity had when the file was last synced ([`items_of`]).
pub fn answer_fingerprint(item: &ThreadItem) -> String {
    answer_of_item(item)
        .map(|ans| ans_fingerprint(&ans))
        .unwrap_or_default()
}

/// The answer of a question item, if it has been answered.
pub fn answer_of_item(item: &ThreadItem) -> Option<Ans> {
    match &item.body {
        ThreadBody::Question(asked) => asked.answer.as_ref().map(ans_of),
        _ => None,
    }
}

/// A new item for the cloud. `h` stamps the answer when the item already has one.
pub fn item_entity(todo: &str, item: &ThreadItem, dev: &str, h: &str) -> ItemEntity {
    let mut body = serde_json::to_value(&item.body).unwrap_or(Value::Null);
    if matches!(item.body, ThreadBody::Question(_)) {
        if let Some(map) = body.as_object_mut() {
            map.remove("answer");
        }
    }
    ItemEntity {
        v: PAYLOAD_VERSION,
        todo: todo.to_string(),
        at: item.at_ms,
        dev: dev.to_string(),
        by: who_of(&item.by),
        body,
        ans: answer_of_item(item).map(|v| Reg {
            v,
            h: h.to_string(),
        }),
        del: None,
        extra: BTreeMap::new(),
    }
}

fn is_question(body: &Value) -> bool {
    body.get("kind").and_then(Value::as_str) == Some("question")
}

/// An item that came from the cloud, as `todos.json` holds it.
pub fn thread_item(id: &str, e: &ItemEntity, me: &str) -> ThreadItem {
    let mut body = e.body.clone();
    if let (Some(ans), true) = (&e.ans, is_question(&body)) {
        if let Some(map) = body.as_object_mut() {
            map.insert(
                "answer".to_string(),
                serde_json::to_value(answer_of(&ans.v)).unwrap_or(Value::Null),
            );
        }
    }
    // A body of a kind this build does not know reads back as `Unknown`, untouched.
    let body =
        serde_json::from_value::<ThreadBody>(body.clone()).unwrap_or(ThreadBody::Unknown(body));
    ThreadItem {
        id: id.to_string(),
        at_ms: e.at,
        by: actor_of(&e.by),
        body,
        remote: e.dev != me,
    }
}

fn taken_off(e: &ItemEntity) -> bool {
    e.del.as_ref().is_some_and(|d| d.v)
}

/// One todo's item entities, by item id.
pub type TodoItems<'a> = Vec<(&'a str, &'a ItemRec)>;

/// Every item entity of the state, grouped by the todo it belongs to.
pub fn items_by_todo(state: &State) -> HashMap<&str, TodoItems<'_>> {
    let mut by_todo: HashMap<&str, TodoItems<'_>> = HashMap::new();
    for (id, rec) in &state.items {
        by_todo
            .entry(rec.e.todo.as_str())
            .or_default()
            .push((id.as_str(), rec));
    }
    by_todo
}

/// A thread brought up to date with its item entities: an item the cloud says was taken off is
/// dropped, an answer the cloud holds replaces the one the file has, an item only the cloud knows is
/// added, and an item no entity has yet (written here since the last diff) stays. Items keep this
/// Mac's own copy when there is one (it knows its conversation). Sorted by `(time, id)`, so every Mac
/// shows the same thread.
pub fn merged_thread(
    local: Vec<ThreadItem>,
    items: &[(&str, &ItemRec)],
    me: &str,
) -> Vec<ThreadItem> {
    let known: HashMap<&str, &ItemRec> = items.iter().copied().collect();
    let mut out: Vec<ThreadItem> = Vec::with_capacity(local.len().max(items.len()));
    let mut have: HashSet<String> = HashSet::new();
    for mut item in local {
        have.insert(item.id.clone());
        match known.get(item.id.as_str()) {
            Some(rec) if taken_off(&rec.e) => continue,
            Some(rec) => {
                if let (Some(ans), ThreadBody::Question(asked)) = (&rec.e.ans, &mut item.body) {
                    if asked.answer.as_ref().map(ans_of).as_ref() != Some(&ans.v) {
                        asked.answer = Some(answer_of(&ans.v));
                    }
                }
            }
            None => {}
        }
        out.push(item);
    }
    for (id, rec) in items {
        if !have.contains(*id) && !taken_off(&rec.e) {
            out.push(thread_item(id, &rec.e, me));
        }
    }
    out.sort_by(|a, b| (a.at_ms, &a.id).cmp(&(b.at_ms, &b.id)));
    out
}

// ---- what the entities back --------------------------------------------------------------------

/// The marks of a slice's todos **as the entities back them**: what the cloud side holds is what the
/// diff has to tell a local edit from, and not what the file happens to show. A value this Mac holds
/// that no entity carries yet (a flag the queue handed to the history, a claim made while the todo
/// could not be exported) is therefore not "seen", and the next diff exports it. A claim on a todo
/// marked "only remind me" is not shown, so it is not part of what was seen either.
pub fn marks_of(
    queue: &[TodoEntry],
    history: &[DoneTodoEntry],
    state: &State,
) -> BTreeMap<String, Mark> {
    let mut marks = BTreeMap::new();
    let ids = queue
        .iter()
        .map(|t| &t.id)
        .chain(history.iter().map(|d| &d.id));
    for id in ids {
        let Some(rec) = state.entities.get(id) else {
            continue;
        };
        let ro = rec.e.ro.as_ref().is_some_and(|r| r.v);
        let claim = rec
            .e
            .cl
            .as_ref()
            .and_then(|r| r.v.as_ref())
            .filter(|_| !ro)
            .map(|c| claim_key(&c.ak, c.ms))
            .unwrap_or_default();
        if !claim.is_empty() || ro {
            marks.insert(id.clone(), Mark { claim, ro });
        }
    }
    marks
}

/// The fingerprint of the answer the entity holds, for every thread item of a slice, by item id ("" for
/// an open question and for an item no entity has). The same idea as [`marks_of`].
pub fn items_of(
    queue: &[TodoEntry],
    history: &[DoneTodoEntry],
    state: &State,
) -> BTreeMap<String, String> {
    queue
        .iter()
        .flat_map(|t| &t.thread)
        .chain(history.iter().flat_map(|d| &d.thread))
        .map(|item| {
            let held = state
                .items
                .get(&item.id)
                .and_then(|rec| rec.e.ans.as_ref())
                .map(|ans| ans_fingerprint(&ans.v))
                .unwrap_or_default();
            (item.id.clone(), held)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todos::{Asked, AskedOption};

    fn agent(kind: &str, session: &str) -> Actor {
        Actor::Agent {
            agent_kind: kind.into(),
            session_id: Some(session.into()),
        }
    }

    fn question(id: &str, at: u64, answer: Option<Answer>) -> ThreadItem {
        ThreadItem {
            id: id.into(),
            at_ms: at,
            by: agent("cursor", "secret-session"),
            body: ThreadBody::Question(Asked {
                question: "Ship it?".into(),
                options: vec![AskedOption::new("Yes", true), AskedOption::new("No", false)],
                answer,
            }),
            remote: false,
        }
    }

    fn picked(option: &str, at: u64) -> Answer {
        Answer {
            at_ms: at,
            by: Actor::Human,
            selected: vec![option.into()],
            text: None,
        }
    }

    fn hlc(wall: u64) -> String {
        super::super::hlc::format(wall, 0, "aaaaaaaa")
    }

    #[test]
    fn a_conversation_id_never_reaches_the_cloud() {
        let item = question("q1", 5, Some(picked("Yes", 6)));
        let e = item_entity("t1", &item, "dev-a", &hlc(7));
        let wire = String::from_utf8(encode_item(&e)).unwrap();
        assert!(!wire.contains("secret-session"), "{wire}");
        assert_eq!(
            e.by,
            Who::Agent {
                ak: "cursor".into()
            }
        );
        assert_eq!(e.todo, "t1");
        assert_eq!(e.at, 5);
        // The answer is a register of its own, not part of what the item says.
        assert!(e.body.get("answer").is_none());
        assert_eq!(e.body["kind"], "question");
        let ans = e.ans.as_ref().unwrap();
        assert_eq!(ans.v.sel, ["Yes"]);
        assert_eq!(ans.v.by, Who::Human);

        let open = item_entity("t1", &question("q2", 5, None), "dev-a", &hlc(7));
        assert!(open.ans.is_none());
    }

    #[test]
    fn an_item_survives_the_trip_through_the_cloud_without_its_conversation() {
        let item = question("q1", 5, Some(picked("No", 6)));
        let e = item_entity("t1", &item, "dev-a", &hlc(7));
        let back = thread_item("q1", &e, "dev-b");
        assert!(back.remote, "it was written on another Mac");
        assert_eq!(
            back.by,
            Actor::Agent {
                agent_kind: "cursor".into(),
                session_id: None
            }
        );
        let mut expected = item.clone();
        expected.by = back.by.clone();
        expected.remote = true;
        assert_eq!(back, expected);
        assert!(!thread_item("q1", &e, "dev-a").remote, "this Mac wrote it");
    }

    #[test]
    fn an_item_of_a_kind_nobody_here_knows_passes_through_untouched() {
        let written = serde_json::json!({
            "id": "x", "atMs": 9, "by": {"kind": "human"},
            "body": {"kind": "poll", "votes": [1, 2, 3]},
        });
        let item: ThreadItem = serde_json::from_value(written.clone()).unwrap();
        let e = item_entity("t1", &item, "dev-a", &hlc(1));
        assert_eq!(e.body, written["body"]);
        let back = thread_item("x", &e, "dev-a");
        assert_eq!(back.body, item.body);
        assert!(e.ans.is_none());
    }

    #[test]
    fn a_thread_takes_the_cloud_into_account_and_keeps_what_only_this_mac_has() {
        let mut state = State::new("dev-b-0000".into(), "B".into(), 1);
        let mine = question("mine", 10, None);
        let answered_elsewhere = question("both", 20, None);
        let gone = question("gone", 30, None);
        let cloud_only = question("cloud", 40, Some(picked("Yes", 41)));
        for (item, answered) in [
            (&answered_elsewhere, Some(picked("No", 25))),
            (&gone, None),
            (&cloud_only, Some(picked("Yes", 41))),
        ] {
            let mut e = item_entity("t1", item, "dev-a", &hlc(1));
            e.ans = answered.map(|a| Reg {
                v: ans_of(&a),
                h: hlc(2),
            });
            state.items.insert(
                item.id.clone(),
                ItemRec {
                    e,
                    dirty: false,
                    tag: None,
                },
            );
        }
        state.items.get_mut("gone").unwrap().e.del = Some(Reg { v: true, h: hlc(3) });

        let by_todo = items_by_todo(&state);
        let merged = merged_thread(
            vec![mine.clone(), answered_elsewhere.clone(), gone.clone()],
            &by_todo["t1"],
            "dev-b-0000",
        );
        let ids: Vec<&str> = merged.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            ["mine", "both", "cloud"],
            "sorted by time, the removed one is gone"
        );
        assert_eq!(merged[0], mine, "an item no entity has yet stays as it is");
        assert_eq!(
            merged[0].by,
            agent("cursor", "secret-session"),
            "this Mac's own copy keeps its conversation"
        );
        let both = merged[1].asked().unwrap().answer.as_ref().unwrap();
        assert_eq!(both.selected, ["No"], "the answer the cloud holds wins");
        assert!(merged[2].remote);
        // Merging again changes nothing.
        let again = merged_thread(merged.clone(), &by_todo["t1"], "dev-b-0000");
        assert_eq!(again, merged);
    }

    #[test]
    fn fingerprints_tell_a_changed_answer_and_a_changed_claim_from_an_unchanged_one() {
        let open = question("q", 1, None);
        let yes = question("q", 1, Some(picked("Yes", 2)));
        let no = question("q", 1, Some(picked("No", 2)));
        assert_eq!(answer_fingerprint(&open), "");
        assert_ne!(answer_fingerprint(&yes), "");
        assert_ne!(answer_fingerprint(&yes), answer_fingerprint(&no));
        assert_eq!(answer_fingerprint(&yes), answer_fingerprint(&yes.clone()));

        let claim = Claim {
            by: agent("cursor", "s1"),
            at_ms: 100,
            lease_until_ms: 200,
        };
        let renewed = Claim {
            lease_until_ms: 900,
            ..claim.clone()
        };
        let other = Claim {
            by: agent("claude", "s2"),
            ..claim.clone()
        };
        assert_eq!(claim_fingerprint(&claim), claim_fingerprint(&renewed));
        assert_ne!(claim_fingerprint(&claim), claim_fingerprint(&other));
        assert!(is_claim(&claim, &claim_info(&renewed)));
        assert!(!is_claim(&claim, &claim_info(&other)));
        let from_cloud = claim_of(&claim_info(&claim));
        assert_eq!(
            from_cloud.by,
            Actor::Agent {
                agent_kind: "cursor".into(),
                session_id: None
            }
        );
        assert!(is_claim(&from_cloud, &claim_info(&claim)));
    }

    #[test]
    fn how_a_todo_was_completed_round_trips_and_an_unknown_way_is_nothing() {
        for how in [DoneHow::Agent, DoneHow::Dispatched, DoneHow::Checked] {
            assert_eq!(how_of(how_name(how)), Some(how));
        }
        assert_eq!(how_of("teleported"), None);
        assert!(is_who(
            &agent("cursor", "s"),
            &Who::Agent {
                ak: "cursor".into()
            }
        ));
        assert!(!is_who(
            &Actor::Human,
            &Who::Agent {
                ak: "cursor".into()
            }
        ));
    }

    fn entity(claim: Option<ClaimInfo>, reminder: Option<bool>) -> Rec {
        let h = |wall: u64| hlc(wall);
        Rec {
            e: Entity {
                v: PAYLOAD_VERSION,
                p: "github.com/x/y".into(),
                text: Reg {
                    v: "t".into(),
                    h: h(1),
                },
                ord: Reg {
                    v: "V".into(),
                    h: h(1),
                },
                st: Reg {
                    v: St::Pending,
                    h: h(1),
                },
                c: Created {
                    ms: 1,
                    dev: "dev-a".into(),
                    ak: None,
                },
                dn: None,
                att: None,
                cl: claim.map(|c| Reg {
                    v: Some(c),
                    h: h(2),
                }),
                ro: reminder.map(|v| Reg { v, h: h(2) }),
                extra: BTreeMap::new(),
            },
            dirty: false,
            tag: None,
        }
    }

    #[test]
    fn a_slice_remembers_what_the_entities_back_not_what_the_file_shows() {
        let mut state = State::new("dev-a-0000".into(), "A".into(), 1);
        let held = ClaimInfo {
            ak: "cursor".into(),
            ms: 5,
            until: 50,
        };
        state
            .entities
            .insert("c".into(), entity(Some(held.clone()), None));
        state.entities.insert("p".into(), entity(None, None));
        state.entities.insert("r".into(), entity(None, Some(true)));
        state.entities.insert("d".into(), entity(None, Some(true)));
        // A claim and "only remind me" on one todo: the claim is not shown, so it was not seen.
        state
            .entities
            .insert("both".into(), entity(Some(held), Some(true)));
        // The file holds a flag and a claim no entity carries yet: they are not "seen".
        state.entities.insert("local".into(), entity(None, None));

        let todo = |id: &str| TodoEntry {
            id: id.into(),
            ..Default::default()
        };
        let mut local = todo("local");
        local.reminder_only = true;
        local.claim = Some(Claim {
            by: agent("cursor", "s1"),
            at_ms: 9,
            lease_until_ms: 90,
        });
        let queue = [todo("c"), todo("p"), todo("r"), todo("both"), local];
        let done = DoneTodoEntry {
            id: "d".into(),
            reminder_only: true,
            ..Default::default()
        };
        let marks = marks_of(&queue, &[done], &state);
        assert_eq!(
            marks.keys().map(String::as_str).collect::<Vec<_>>(),
            ["both", "c", "d", "r"]
        );
        assert_eq!(marks["c"].claim, "cursor|5");
        assert!(!marks["c"].ro);
        assert!(marks["r"].ro && marks["r"].claim.is_empty());
        assert!(marks["both"].ro && marks["both"].claim.is_empty());
        assert!(!marks.contains_key("local"));
    }

    #[test]
    fn a_slice_remembers_the_answers_the_entities_hold() {
        let mut state = State::new("dev-a-0000".into(), "A".into(), 1);
        // q1 is open, q2 is answered in the entity, q3's entity has no answer yet, q4 has no entity.
        for (id, answer) in [("q1", None), ("q2", Some(picked("Yes", 3))), ("q3", None)] {
            let mut e = item_entity("r", &question(id, 1, None), "dev-a", &hlc(1));
            e.ans = answer.map(|a| Reg {
                v: ans_of(&a),
                h: hlc(2),
            });
            state.items.insert(
                id.into(),
                ItemRec {
                    e,
                    dirty: false,
                    tag: None,
                },
            );
        }
        // The file shows an answer for q3 that the entity does not have.
        let items = items_of(
            &[TodoEntry {
                id: "r".into(),
                thread: vec![
                    question("q1", 1, None),
                    question("q2", 2, Some(picked("Yes", 3))),
                    question("q3", 3, Some(picked("No", 4))),
                ],
                ..Default::default()
            }],
            &[DoneTodoEntry {
                id: "d".into(),
                thread: vec![question("q4", 4, None)],
                ..Default::default()
            }],
            &state,
        );
        assert_eq!(
            items.keys().map(String::as_str).collect::<Vec<_>>(),
            ["q1", "q2", "q3", "q4"]
        );
        assert_eq!(items["q1"], "");
        assert_eq!(
            items["q2"],
            answer_fingerprint(&question("q2", 2, Some(picked("Yes", 3))))
        );
        assert_eq!(
            items["q3"], "",
            "the entity has no answer, so the file's is news"
        );
        assert_eq!(items["q4"], "");
    }
}
