use std::collections::{HashMap, HashSet, VecDeque};

use super::{
    AgentKind, AgentRecord, AgentRegistry, FailureRetention, MAX_ENDED, MAX_ENDED_PER_ACTIVE_PARENT,
};

pub(super) fn retention_for(
    record: &AgentRecord,
    pending: &[(AgentKind, String, String, u64)],
    now_ms: u64,
) -> Option<FailureRetention> {
    pending
        .iter()
        .find(|(kind, sid, result, expires)| {
            *kind == record.kind
                && sid == &record.session_id
                && *expires > now_ms
                && record
                    .last_turn_result
                    .as_ref()
                    .is_some_and(|r| &r.id == result)
        })
        .map(|(_, _, result, expires)| FailureRetention {
            result_id: result.clone(),
            expires_ms: *expires,
        })
}

pub(super) fn failure_retained(rec: &AgentRecord, now_ms: u64) -> bool {
    rec.failure_retention.as_ref().is_some_and(|lease| {
        lease.expires_ms > now_ms
            && rec
                .last_turn_result
                .as_ref()
                .is_some_and(|r| r.id == lease.result_id)
    })
}

pub(super) fn trim_ended(active: &[AgentRecord], ended: &mut VecDeque<AgentRecord>, now_ms: u64) {
    ended.make_contiguous().sort_by_key(|r| r.ended_at);
    if ended.len() <= MAX_ENDED {
        return;
    }

    let roots: HashSet<_> = active
        .iter()
        .map(|r| (r.kind, r.session_id.as_str()))
        .collect();
    let mut by_id = HashMap::new();
    let mut keep = vec![false; ended.len()];
    let mut failures = 0;
    for (index, rec) in ended.iter().enumerate().rev() {
        if failure_retained(rec, now_ms) {
            failures += 1;
            if failures > 256 {
                continue;
            }
            keep[index] = true;
        }
        by_id.insert((rec.kind, rec.session_id.as_str()), index);
    }

    // Admit a descendant and its entire missing path together. Otherwise the next
    // trim would classify it as ordinary history after losing a connecting parent.
    let mut per_root = HashMap::new();
    let mut ordinary = 0;
    let mut path = Vec::with_capacity(AgentRegistry::MAX_GRAPH_DEPTH);
    for (index, rec) in ended.iter().enumerate().rev() {
        if keep[index] || failure_retained(rec, now_ms) {
            continue;
        }
        path.clear();
        let mut current = index;
        let mut root = None;
        for _ in 0..AgentRegistry::MAX_GRAPH_DEPTH {
            if !keep[current] {
                path.push(current);
            }
            let node = &ended[current];
            // An adopted conversation may have no birth parent in this tree.
            if let Some(supervisor) = node
                .supervisor_kind
                .zip(node.supervisor_session_id.as_deref())
                .filter(|sup| roots.contains(sup))
            {
                root = Some(supervisor);
                break;
            }
            let Some(parent) = node.parent_kind.zip(node.parent_session_id.as_deref()) else {
                break;
            };
            if roots.contains(&parent) {
                root = Some(parent);
                break;
            }
            let Some(&next) = by_id.get(&parent) else {
                break;
            };
            current = next;
        }
        if let Some(root) = root {
            let count = per_root.entry(root).or_insert(0);
            if *count + path.len() <= MAX_ENDED_PER_ACTIVE_PARENT {
                *count += path.len();
                for &ancestor in &path {
                    keep[ancestor] = true;
                }
            }
        } else if ordinary < MAX_ENDED {
            ordinary += 1;
            keep[index] = true;
        }
    }
    let mut keep = keep.into_iter();
    ended.retain(|_| keep.next().unwrap());
}

/// Removes elements matching `pred` from `v` (preserving order) and returns them.
pub(super) fn drain_where<T>(v: &mut Vec<T>, pred: impl Fn(&T) -> bool) -> Vec<T> {
    let mut taken = Vec::new();
    let mut i = 0;
    while i < v.len() {
        if pred(&v[i]) {
            taken.push(v.remove(i));
        } else {
            i += 1;
        }
    }
    taken
}
