//! Field-level merge of entities (spec todo-sync §5.4, plan §4.2).
//!
//! `join` is the lattice join of two replicas of one entity: every register keeps the value with the
//! larger HLC (ties broken by value so the result never depends on argument order). It is commutative,
//! associative and idempotent, which is what lets replicas converge from any delivery order, with
//! duplicates and after crashes. Deleted entities are tombstones: they keep competing on `st` like any
//! other state and are never purged.

use super::model::*;
use serde_json::Value;

/// Keep the register with the larger `(h, v)`; returns whether `a` changed.
fn join_reg<T: Ord + Clone>(a: &mut Reg<T>, b: &Reg<T>) -> bool {
    if (&b.h, &b.v) > (&a.h, &a.v) {
        *a = b.clone();
        true
    } else {
        false
    }
}

/// [`join_reg`] for a register that may not exist yet: one that exists beats one that does not.
fn join_opt_reg<T: Ord + Clone>(a: &mut Option<Reg<T>>, b: &Option<Reg<T>>) {
    match (a.as_mut(), b) {
        (Some(mine), Some(theirs)) => {
            join_reg(mine, theirs);
        }
        (None, Some(theirs)) => *a = Some(theirs.clone()),
        _ => {}
    }
}

/// Unknown fields of a newer build: keep both sides', the larger serialization wins a clash.
fn join_extra(
    local: &mut std::collections::BTreeMap<String, Value>,
    remote: &std::collections::BTreeMap<String, Value>,
) {
    for (key, value) in remote {
        let keep = match local.get(key) {
            Some(mine) => larger_serialization(mine, value).clone(),
            None => value.clone(),
        };
        local.insert(key.clone(), keep);
    }
}

/// Merge `remote` into `local`; returns whether `local` changed.
pub fn join(local: &mut Entity, remote: &Entity) -> bool {
    let before = local.clone();

    local.v = local.v.max(remote.v);
    // An entity never changes project; if two replicas disagree (an id collision), every replica
    // deterministically settles on the smaller identity.
    if remote.p < local.p {
        local.p = remote.p.clone();
    }
    join_reg(&mut local.text, &remote.text);
    join_reg(&mut local.ord, &remote.ord);

    // `dn` belongs to the winning `st`.
    let st_before = local.st.clone();
    join_reg(&mut local.st, &remote.st);
    if local.st != st_before {
        local.dn = remote.dn.clone();
    } else if local.st == remote.st {
        local.dn = std::cmp::max(local.dn.take(), remote.dn.clone());
    }

    // Attachment hints compete like registers; `None` loses to any hint.
    local.att = match (local.att.take(), remote.att.clone()) {
        (Some(a), Some(b)) => Some(
            if (&b.h, b.n, &b.names, &b.dev) > (&a.h, a.n, &a.names, &a.dev) {
                b
            } else {
                a
            },
        ),
        (a, b) => a.or(b),
    };

    // Creation info is immutable: if two copies differ, the earlier creation wins.
    let remote_c = (remote.c.ms, &remote.c.dev, &remote.c.ak);
    if remote_c < (local.c.ms, &local.c.dev, &local.c.ak) {
        local.c = remote.c.clone();
    }

    // The claim and the "only remind me" mark are registers like the others.
    join_opt_reg(&mut local.cl, &remote.cl);
    join_opt_reg(&mut local.ro, &remote.ro);

    join_extra(&mut local.extra, &remote.extra);

    *local != before
}

/// Merge `remote` into `local`, two copies of one thread item; returns whether `local` changed. Like
/// [`join`] it is commutative, associative and idempotent.
pub fn join_item(local: &mut ItemEntity, remote: &ItemEntity) -> bool {
    let before = local.clone();

    local.v = local.v.max(remote.v);
    // What an item says never changes. If two copies disagree (an id collision), every Mac settles on
    // the earlier write, and on the larger text when even that is the same.
    let key = |item: &ItemEntity| {
        (
            item.at,
            item.dev.clone(),
            serde_json::to_string(&(&item.todo, &item.by, &item.body)).unwrap_or_default(),
        )
    };
    if key(remote) < key(local) {
        local.todo = remote.todo.clone();
        local.at = remote.at;
        local.dev = remote.dev.clone();
        local.by = remote.by.clone();
        local.body = remote.body.clone();
    }
    join_opt_reg(&mut local.ans, &remote.ans);
    join_opt_reg(&mut local.del, &remote.del);
    join_extra(&mut local.extra, &remote.extra);

    *local != before
}

/// The deterministic winner of two clashing unknown fields: the one whose JSON text sorts higher.
fn larger_serialization<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    let text = |v: &Value| serde_json::to_string(v).unwrap_or_default();
    if text(a) >= text(b) {
        a
    } else {
        b
    }
}

/// Fold one record received from the cloud into the state. Returns whether the local entity changed
/// (new entity or any register advanced).
pub fn merge_remote(state: &mut State, name: &str, remote: Entity, tag: &str, now_ms: u64) -> bool {
    if remote.p.is_empty() {
        return false;
    }
    for h in [
        Some(&remote.text.h),
        Some(&remote.ord.h),
        Some(&remote.st.h),
        remote.att.as_ref().map(|a| &a.h),
        remote.cl.as_ref().map(|r| &r.h),
        remote.ro.as_ref().map(|r| &r.h),
    ]
    .into_iter()
    .flatten()
    {
        state.clock.observe(now_ms, h);
    }
    match state.entities.get_mut(name) {
        Some(rec) => {
            let changed = join(&mut rec.e, &remote);
            rec.tag = Some(tag.to_string());
            // The server already holds exactly the merged value → nothing left to upload.
            rec.dirty = rec.e != remote;
            changed
        }
        None => {
            state.entities.insert(
                name.to_string(),
                Rec {
                    e: remote,
                    dirty: false,
                    tag: Some(tag.to_string()),
                },
            );
            true
        }
    }
}

/// [`merge_remote`] for a thread item. A record without a todo to belong to is skipped.
pub fn merge_remote_item(
    state: &mut State,
    name: &str,
    remote: ItemEntity,
    tag: &str,
    now_ms: u64,
) -> bool {
    if remote.todo.is_empty() {
        return false;
    }
    for h in [
        remote.ans.as_ref().map(|r| &r.h),
        remote.del.as_ref().map(|r| &r.h),
    ]
    .into_iter()
    .flatten()
    {
        state.clock.observe(now_ms, h);
    }
    match state.items.get_mut(name) {
        Some(rec) => {
            let changed = join_item(&mut rec.e, &remote);
            rec.tag = Some(tag.to_string());
            rec.dirty = rec.e != remote;
            changed
        }
        None => {
            state.items.insert(
                name.to_string(),
                ItemRec {
                    e: remote,
                    dirty: false,
                    tag: Some(tag.to_string()),
                },
            );
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn h(wall: u64, dev: &str) -> String {
        super::super::hlc::format(wall, 0, dev)
    }

    fn base(dev: &str, wall: u64) -> Entity {
        Entity {
            v: 1,
            p: "github.com/a/b".into(),
            text: Reg {
                v: "t".into(),
                h: h(wall, dev),
            },
            ord: Reg {
                v: "V".into(),
                h: h(wall, dev),
            },
            st: Reg {
                v: St::Pending,
                h: h(wall, dev),
            },
            c: Created {
                ms: wall,
                dev: dev.into(),
                ak: None,
            },
            dn: None,
            att: None,
            cl: None,
            ro: None,
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn registers_merge_independently_per_field() {
        let mut a = base("aaaaaaaa", 1);
        let mut b = a.clone();
        a.text = Reg {
            v: "edited on A".into(),
            h: h(5, "aaaaaaaa"),
        };
        b.ord = Reg {
            v: "k".into(),
            h: h(6, "bbbbbbbb"),
        };
        let mut left = a.clone();
        assert!(join(&mut left, &b));
        let mut right = b.clone();
        assert!(join(&mut right, &a));
        assert_eq!(left, right, "commutative");
        assert_eq!(left.text.v, "edited on A");
        assert_eq!(left.ord.v, "k", "a concurrent edit and a drag both survive");
    }

    #[test]
    fn state_carries_its_done_info_and_deletion_wins_when_later() {
        let mut a = base("aaaaaaaa", 1);
        let mut b = a.clone();
        a.st = Reg {
            v: St::Done,
            h: h(5, "aaaaaaaa"),
        };
        a.dn = Some(DoneInfo::at(5, "dev-a"));
        b.st = Reg {
            v: St::Deleted,
            h: h(7, "bbbbbbbb"),
        };
        let mut left = a.clone();
        join(&mut left, &b);
        let mut right = b.clone();
        join(&mut right, &a);
        assert_eq!(left, right);
        assert_eq!(left.st.v, St::Deleted);
        assert_eq!(left.dn, None, "dn follows the winning state");

        // A restore after a completion clears the done info.
        let mut done = a.clone();
        let mut restored = a.clone();
        restored.st = Reg {
            v: St::Pending,
            h: h(9, "bbbbbbbb"),
        };
        restored.dn = None;
        join(&mut done, &restored);
        assert_eq!(done.st.v, St::Pending);
        assert_eq!(done.dn, None);
    }

    #[test]
    fn join_is_idempotent_and_reports_changes() {
        let a = base("aaaaaaaa", 1);
        let mut x = a.clone();
        assert!(!join(&mut x, &a));
        let mut newer = a.clone();
        newer.text = Reg {
            v: "new".into(),
            h: h(9, "bbbbbbbb"),
        };
        assert!(join(&mut x, &newer));
        assert!(!join(&mut x, &newer));
        assert!(!join(&mut x, &a), "an older copy changes nothing");
    }

    #[test]
    fn attachment_hint_and_creation_info_merge_deterministically() {
        let mut a = base("aaaaaaaa", 1);
        let mut b = a.clone();
        a.att = Some(Att {
            n: 1,
            names: vec!["a.png".into()],
            dev: "dev-a".into(),
            h: h(3, "aaaaaaaa"),
        });
        b.att = Some(Att {
            n: 2,
            names: vec!["a.png".into(), "b.png".into()],
            dev: "dev-b".into(),
            h: h(4, "bbbbbbbb"),
        });
        b.c = Created {
            ms: 0,
            dev: "dev-z".into(),
            ak: Some("cursor".into()),
        };
        let mut l = a.clone();
        join(&mut l, &b);
        let mut r = b.clone();
        join(&mut r, &a);
        assert_eq!(l, r);
        assert_eq!(l.att.as_ref().unwrap().n, 2);
        assert_eq!(l.c.ms, 0, "the earlier creation wins");
    }

    #[test]
    fn unknown_fields_union_with_a_deterministic_tie_break() {
        let mut a = base("aaaaaaaa", 1);
        let mut b = a.clone();
        a.extra.insert("x".into(), serde_json::json!(1));
        b.extra.insert("x".into(), serde_json::json!(2));
        b.extra.insert("y".into(), serde_json::json!("only-b"));
        let mut l = a.clone();
        join(&mut l, &b);
        let mut r = b.clone();
        join(&mut r, &a);
        assert_eq!(l, r);
        assert_eq!(l.extra["y"], "only-b");
    }

    #[test]
    fn join_laws_hold_for_random_entities() {
        // Small deterministic generator: three replicas of one entity with random register values.
        let mut s = 0x1234_5678_9abc_def1u64;
        let mut next = move |n: u64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s % n
        };
        let devs = ["aaaaaaaa", "bbbbbbbb", "cccccccc"];
        for case in 0..300 {
            let mut reps: Vec<Entity> = Vec::new();
            for d in devs {
                let mut e = base(d, 1);
                if next(2) == 0 {
                    e.text = Reg {
                        v: format!("t{}", next(4)),
                        h: h(next(6), d),
                    };
                }
                if next(2) == 0 {
                    e.ord = Reg {
                        v: ["V", "a", "k"][next(3) as usize].into(),
                        h: h(next(6), d),
                    };
                }
                if next(2) == 0 {
                    let st = [St::Pending, St::Done, St::Deleted][next(3) as usize];
                    e.st = Reg {
                        v: st,
                        h: h(next(6), d),
                    };
                    e.dn = (st == St::Done).then(|| {
                        let mut dn = DoneInfo::at(next(9), d);
                        if next(2) == 0 {
                            dn.by = Some(if next(2) == 0 {
                                Who::Human
                            } else {
                                Who::Agent {
                                    ak: ["cursor", "claude"][next(2) as usize].into(),
                                }
                            });
                            dn.how = Some(["agent", "checked"][next(2) as usize].into());
                        }
                        dn
                    });
                }
                if next(3) == 0 {
                    e.att = Some(Att {
                        n: next(3) as u32,
                        names: vec![],
                        dev: d.into(),
                        h: h(next(6), d),
                    });
                }
                if next(2) == 0 {
                    e.cl = Some(Reg {
                        v: (next(3) != 0).then(|| ClaimInfo {
                            ak: ["cursor", "claude"][next(2) as usize].into(),
                            ms: next(4),
                            until: next(5),
                        }),
                        h: h(next(6), d),
                    });
                }
                if next(2) == 0 {
                    e.ro = Some(Reg {
                        v: next(2) == 0,
                        h: h(next(6), d),
                    });
                }
                reps.push(e);
            }
            let fold = |order: [usize; 3]| {
                let mut acc = reps[order[0]].clone();
                for &i in &order[1..] {
                    join(&mut acc, &reps[i]);
                }
                acc
            };
            let reference = fold([0, 1, 2]);
            for order in [[0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
                assert_eq!(fold(order), reference, "case {case}: order {order:?}");
            }
            // Idempotent: re-applying everything changes nothing.
            let mut again = reference.clone();
            for r in &reps {
                assert!(!join(&mut again, r), "case {case}");
            }
            // Associative: (a ⊔ b) ⊔ c == a ⊔ (b ⊔ c).
            let mut bc = reps[1].clone();
            join(&mut bc, &reps[2]);
            let mut a_bc = reps[0].clone();
            join(&mut a_bc, &bc);
            assert_eq!(a_bc, reference, "case {case}");
        }
    }

    #[test]
    fn a_claim_and_a_release_compete_like_any_register() {
        let claim = ClaimInfo {
            ak: "cursor".into(),
            ms: 10,
            until: 100,
        };
        let mut a = base("aaaaaaaa", 1);
        let mut b = a.clone();
        a.cl = Some(Reg {
            v: Some(claim.clone()),
            h: h(5, "aaaaaaaa"),
        });
        b.cl = Some(Reg {
            v: None,
            h: h(7, "bbbbbbbb"),
        });
        let mut left = a.clone();
        join(&mut left, &b);
        let mut right = b.clone();
        join(&mut right, &a);
        assert_eq!(left, right);
        assert_eq!(left.cl.as_ref().unwrap().v, None, "the later release wins");

        // A copy written before claims existed neither beats nor erases one.
        let mut old = a.clone();
        old.cl = None;
        let mut with_claim = a.clone();
        assert!(!join(&mut with_claim, &old));
        assert_eq!(with_claim.cl.as_ref().unwrap().v, Some(claim));
        let mut without = old.clone();
        assert!(join(&mut without, &a));
        assert_eq!(without.cl, a.cl);
    }

    #[test]
    fn who_completed_a_todo_follows_the_completion_register() {
        let mut a = base("aaaaaaaa", 1);
        let mut b = a.clone();
        a.st = Reg {
            v: St::Done,
            h: h(5, "aaaaaaaa"),
        };
        a.dn = Some(DoneInfo {
            ms: 5,
            dev: "dev-a".into(),
            by: Some(Who::Agent {
                ak: "cursor".into(),
            }),
            how: Some("agent".into()),
        });
        b.st = Reg {
            v: St::Done,
            h: h(9, "bbbbbbbb"),
        };
        b.dn = Some(DoneInfo {
            ms: 9,
            dev: "dev-b".into(),
            by: Some(Who::Human),
            how: Some("checked".into()),
        });
        let mut left = a.clone();
        join(&mut left, &b);
        let mut right = b.clone();
        join(&mut right, &a);
        assert_eq!(left, right);
        assert_eq!(
            left.dn.as_ref().unwrap().by,
            Some(Who::Human),
            "the later completion wins"
        );
    }

    fn item(dev: &str, wall: u64) -> ItemEntity {
        ItemEntity {
            v: 1,
            todo: "t1".into(),
            at: wall,
            dev: dev.into(),
            by: Who::Agent {
                ak: "cursor".into(),
            },
            body: serde_json::json!({"kind": "question", "question": "Ship it?", "options": []}),
            ans: None,
            del: None,
            extra: BTreeMap::new(),
        }
    }

    fn answer(sel: &str, wall: u64, dev: &str) -> Reg<Ans> {
        Reg {
            v: Ans {
                ms: wall,
                by: Who::Human,
                sel: vec![sel.into()],
                txt: None,
            },
            h: h(wall, dev),
        }
    }

    #[test]
    fn an_item_answered_on_two_macs_keeps_the_later_answer_and_a_removal_wins_once_made() {
        let mut a = item("aaaaaaaa", 1);
        let mut b = a.clone();
        a.ans = Some(answer("Yes", 5, "aaaaaaaa"));
        b.ans = Some(answer("No", 8, "bbbbbbbb"));
        b.del = Some(Reg {
            v: true,
            h: h(9, "bbbbbbbb"),
        });
        let mut left = a.clone();
        assert!(join_item(&mut left, &b));
        let mut right = b.clone();
        join_item(&mut right, &a);
        assert_eq!(left, right, "commutative");
        assert_eq!(left.ans.as_ref().unwrap().v.sel, ["No"]);
        assert!(left.del.as_ref().unwrap().v);
        assert!(!join_item(&mut left, &a), "an older copy changes nothing");
        assert!(!join_item(&mut left, &b.clone()), "idempotent");
    }

    #[test]
    fn two_copies_of_one_item_id_settle_on_the_earlier_write() {
        let early = item("aaaaaaaa", 1);
        let mut late = item("bbbbbbbb", 7);
        late.body = serde_json::json!({"kind": "note", "text": "other"});
        let mut left = late.clone();
        join_item(&mut left, &early);
        let mut right = early.clone();
        join_item(&mut right, &late);
        assert_eq!(left, right);
        assert_eq!(left.at, 1);
        assert_eq!(left.body["kind"], "question");
    }

    #[test]
    fn item_join_laws_hold_for_random_items() {
        let mut s = 0x0bad_cafe_1234_5678u64;
        let mut next = move |n: u64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s % n
        };
        let devs = ["aaaaaaaa", "bbbbbbbb", "cccccccc"];
        for case in 0..300 {
            let mut reps: Vec<ItemEntity> = Vec::new();
            for d in devs {
                let mut e = item("aaaaaaaa", 1);
                if next(2) == 0 {
                    e.ans = Some(answer(["Yes", "No", "Maybe"][next(3) as usize], next(6), d));
                }
                if next(3) == 0 {
                    e.del = Some(Reg {
                        v: next(2) == 0,
                        h: h(next(6), d),
                    });
                }
                if next(4) == 0 {
                    e.extra.insert("x".into(), serde_json::json!(next(3)));
                }
                reps.push(e);
            }
            let fold = |order: [usize; 3]| {
                let mut acc = reps[order[0]].clone();
                for &i in &order[1..] {
                    join_item(&mut acc, &reps[i]);
                }
                acc
            };
            let reference = fold([0, 1, 2]);
            for order in [[0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
                assert_eq!(fold(order), reference, "case {case}: order {order:?}");
            }
            let mut again = reference.clone();
            for r in &reps {
                assert!(!join_item(&mut again, r), "case {case}");
            }
        }
    }

    #[test]
    fn merge_remote_item_marks_dirty_only_when_local_has_something_the_server_lacks() {
        let mut state = State::new("device-1".into(), "n".into(), 0);
        let remote = item("bbbbbbbb", 5);
        assert!(merge_remote_item(
            &mut state,
            "i1",
            remote.clone(),
            "tag1",
            100
        ));
        assert!(!state.items["i1"].dirty);

        state.items.get_mut("i1").unwrap().e.ans = Some(answer("Yes", 9, "aaaaaaaa"));
        assert!(!merge_remote_item(&mut state, "i1", remote, "tag2", 100));
        assert!(
            state.items["i1"].dirty,
            "the server does not have the answer yet"
        );
        assert_eq!(state.items["i1"].tag.as_deref(), Some("tag2"));

        let ours = state.items["i1"].e.clone();
        merge_remote_item(&mut state, "i1", ours, "tag3", 100);
        assert!(!state.items["i1"].dirty);

        // A record that belongs to no todo is not an item.
        let mut orphan = item("bbbbbbbb", 5);
        orphan.todo = String::new();
        assert!(!merge_remote_item(&mut state, "i2", orphan, "t", 100));
        assert!(!state.items.contains_key("i2"));

        // The local clock follows what other Macs stamped.
        let mut far = item("bbbbbbbb", 5);
        far.ans = Some(answer("No", 7_000_000, "bbbbbbbb"));
        merge_remote_item(&mut state, "i3", far.clone(), "tag", 1_000);
        let next = state.stamp(1_000);
        assert!(
            next > far.ans.unwrap().h,
            "{next} must follow the remote stamp"
        );
    }

    #[test]
    fn merge_remote_marks_dirty_only_when_local_has_something_the_server_lacks() {
        let mut state = State::new("device-1".into(), "n".into(), 0);
        let remote = base("bbbbbbbb", 5);
        assert!(merge_remote(&mut state, "t1", remote.clone(), "tag1", 100));
        assert!(!state.entities["t1"].dirty);

        // Local edit (newer than the server's copy), then the server's copy arrives again.
        state.entities.get_mut("t1").unwrap().e.text = Reg {
            v: "mine".into(),
            h: h(9, "aaaaaaaa"),
        };
        assert!(!merge_remote(&mut state, "t1", remote, "tag2", 100));
        assert!(
            state.entities["t1"].dirty,
            "the server does not have the local edit yet"
        );
        assert_eq!(state.entities["t1"].tag.as_deref(), Some("tag2"));

        // The server catches up: its copy equals ours.
        let ours = state.entities["t1"].e.clone();
        merge_remote(&mut state, "t1", ours, "tag3", 100);
        assert!(!state.entities["t1"].dirty);
    }

    #[test]
    fn merge_remote_observes_remote_timestamps_for_the_local_clock() {
        let mut state = State::new("device-1".into(), "n".into(), 0);
        let mut remote = base("bbbbbbbb", 5);
        remote.text.h = h(5_000_000, "bbbbbbbb");
        merge_remote(&mut state, "t1", remote.clone(), "tag", 1_000);
        let next = state.stamp(1_000);
        assert!(next > remote.text.h, "{next} must follow the remote stamp");
    }
}
