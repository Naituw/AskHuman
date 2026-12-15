//! What the gateway sees of session marks and titles (docs/specs/session-marks.md): the table of marks that phones and
//! other Macs draw, the edits they send back, the copy this Mac keeps of the marks of other Macs' sessions, and the
//! edits this Mac sends to another Mac.
//!
//! The Mac that owns a session owns its mark and its title. Everything here either hands a device the table of this
//! Mac, applies an edit a device asked for through the same code as this Mac's own editor, or does the same in the
//! other direction.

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

/// The marks of this Mac that `marks.state` carries: the newest [`wire::MAX_SYNCED_MARKS`] written, in the order of
/// their keys, so the same table is always the same message. Answers from a cache the store keeps while its file does
/// not change, because the gateway asks at every tick.
pub(super) fn table() -> Vec<wire::MarkEntry> {
    let all = session_marks::all_stored_cached();
    let mut newest: Vec<(&String, &StoredMark)> = all.iter().collect();
    newest.sort_by(|a, b| {
        b.1.updated_at_ms
            .cmp(&a.1.updated_at_ms)
            .then_with(|| a.0.cmp(b.0))
    });
    newest.truncate(wire::MAX_SYNCED_MARKS);
    let mut rows: Vec<wire::MarkEntry> = newest
        .into_iter()
        .map(|(key, stored)| wire::MarkEntry {
            key: key.clone(),
            glyph: stored.mark.glyph.clone(),
            color: stored.mark.color.clone(),
            label: stored.mark.label.clone(),
            updated_at_ms: stored.updated_at_ms,
        })
        .collect();
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    rows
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
/// read the copy from the file and are told by the file watcher.
pub(super) fn receive(origin: &str, state: &wire::MarksState) {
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
    if let Err(error) = session_marks::replace_remote(origin, marks) {
        log(&format!(
            "session marks: cannot keep the marks of {origin}: {error}"
        ));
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
        Op::ArmLaunchMark { .. } | Op::OnMac { .. } => {
            return Err("only a mark or a title can be changed on another Mac".into())
        }
    };
    state.remote.session_edit_ready(host_id)?;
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
            .map_err(|_| "The other Mac did not answer in time".to_string())
            // The sender is dropped only when that Mac was unpaired while the edit waited for it.
            .and_then(|answer| answer.map_err(|_| "That Mac is no longer paired".to_string())),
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

    #[test]
    fn the_table_is_the_newest_marks_in_the_order_of_their_keys() {
        let dir = tempfile::tempdir().unwrap();
        session_marks::with_test_file(&dir.path().join("marks.json"), || {
            for n in 0..(wire::MAX_SYNCED_MARKS + 5) {
                session_marks::set(AgentKind::Claude, &format!("s{n:04}"), &stored("A", 0).mark)
                    .unwrap();
            }
            let rows = table();
            assert_eq!(rows.len(), wire::MAX_SYNCED_MARKS);
            let keys: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
            let mut sorted = keys.clone();
            sorted.sort_unstable();
            assert_eq!(keys, sorted, "the same table is always the same message");
            assert!(rows
                .iter()
                .all(|row| row.glyph == "A" && row.color == "blue"));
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
            assert!(table().is_empty());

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
