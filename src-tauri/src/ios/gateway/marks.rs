//! The marks on sessions: the `marks` stream and `session.edit` (docs/specs/session-marks.md).
//!
//! The Mac that owns a session owns its mark and title. Phones and other Macs get the table of marks as a stream,
//! like the slot and the away picture, and send their edits back as commands, like `follow.set` and `task.create`.

use std::sync::Arc;

use super::tasks::body_hash;
use super::Actor;
use crate::ios::store::JournalLookup;
use crate::ios::wire::{self, t, Msg};

/// A title a person types is a line, not a document: the editors stop at a few hundred characters. The Mac cleans what
/// it is sent (`session_titles`), this only keeps a device from sending a message that is a megabyte of one.
const MAX_EDIT_TITLE_BYTES: usize = 4_096;
/// The longest `agentKey` there is: an Agent name, a colon and a session id (the store keeps ids up to 256 characters).
const MAX_EDIT_KEY_BYTES: usize = 512;

impl Actor {
    /// Looks at the table of marks, and tells everyone who draws marks and was last sent an older one.
    pub(super) fn tick_marks(&mut self) {
        self.refresh_marks();
        self.reconcile_marks();
    }

    /// Looks at the table of marks; when it changed, bumps the revision of the stream. The first look only remembers:
    /// nobody was told anything before it, so nothing changed for them.
    fn refresh_marks(&mut self) {
        let Some(table) = self.host.session_marks() else {
            return;
        };
        // The host hands out the same table while nothing changed, so this is a pointer comparison on almost every tick.
        if self
            .last_marks
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, &table) || **last == *table)
        {
            return;
        }
        let first_look = self.last_marks.is_none();
        self.last_marks = Some(table);
        if !first_look {
            self.revs.marks += 1;
        }
    }

    /// Sends the table to every live device that draws marks and last got an older one: after a change, and also to a
    /// device that was not live then, or whose last send did not go out, or a Mac that was out of reach while this one
    /// lost the broker. What a device last got is what it holds (`sent_streams`), whatever kept it from the newer table.
    fn reconcile_marks(&mut self) {
        if self.last_marks.is_none() {
            return;
        }
        for key in self.live_recipients() {
            if self.rt.get(&key).is_some_and(|rt| rt.session_marks)
                && !self.holds_current_marks(&key)
            {
                self.send_marks(&key, false);
            }
        }
    }

    /// Whether the last table sent to the device is the one of the current revision.
    fn holds_current_marks(&self, device: &str) -> bool {
        self.rt
            .get(device)
            .and_then(|rt| rt.sent_streams.get("marks"))
            .and_then(|body| body["rev"].as_u64())
            == Some(self.revs.marks)
    }

    /// The `marks` stream for one device: sent after `hello`, when the device became live again and on `resync`. A device
    /// that did not say it draws marks gets nothing, so one that predates marks hears no unknown message.
    pub(super) fn sync_marks(&mut self, phone_id: &str, only_changed: bool) {
        if !self.rt.get(phone_id).is_some_and(|rt| rt.session_marks) {
            return;
        }
        // What the device is sent is what the store holds now, never an older look.
        self.refresh_marks();
        self.send_marks(phone_id, only_changed);
    }

    fn send_marks(&mut self, phone_id: &str, only_changed: bool) {
        let state = wire::MarksState {
            rev: self.revs.marks,
            marks: self.last_marks.as_deref().cloned().unwrap_or_default(),
        };
        self.send_baselined(phone_id, "marks", &state, only_changed);
    }

    /// A device changes the mark or the title of a session of this Mac.
    pub(super) fn on_session_edit(&mut self, phone_id: &str, edit: wire::SessionEdit) {
        if !self.rt.get(phone_id).is_some_and(|rt| rt.session_marks) {
            // The device did not say it draws marks, or this Mac does not take edits: out of step.
            self.send_error(phone_id, &edit.client_msg_id, "unsupported_type", None);
            return;
        }
        let id = edit.client_msg_id.clone();
        let hash = body_hash(&edit.to_value());
        if let Some(lookup) = self.replay_or_start(phone_id, &id, t::SESSION_EDIT, &hash) {
            match lookup {
                JournalLookup::Replay(Some(result)) => {
                    self.send_value(phone_id, &result.msg_type, result.body);
                }
                JournalLookup::Conflict => {
                    self.send(
                        phone_id,
                        &wire::SessionEditResult::refused(&edit, "conflict"),
                    );
                }
                _ if self.live.session_edit_inflight.contains(&id) => {
                    // The first one is still being applied and will answer.
                }
                _ => {
                    self.send(
                        phone_id,
                        &wire::SessionEditResult::refused(&edit, "interrupted"),
                    );
                }
            }
            return;
        }
        if let Some(reason) = invalid_edit(&edit) {
            self.finish_session_edit(phone_id, wire::SessionEditResult::refused(&edit, reason));
            return;
        }
        self.live.session_edit_inflight.insert(id.clone());
        let host = self.host.clone();
        let phone = phone_id.to_string();
        self.spawn_then(
            async move { host.session_edit(&edit).await },
            move |actor, result| {
                actor.live.session_edit_inflight.remove(&id);
                actor.finish_session_edit(&phone, result);
            },
        );
    }

    /// Records the answer for a repeat of the message, sends it, and shows everyone else the change at once instead of at
    /// the next tick.
    fn finish_session_edit(&mut self, phone_id: &str, result: wire::SessionEditResult) {
        self.finish_journal(&result.client_msg_id, t::SESSION_EDIT_RESULT, &result);
        self.send(phone_id, &result);
        if result.ok {
            self.tick_marks();
        }
    }
}

/// Why a `session.edit` cannot be applied before the host looks at it: it does not say what it changes.
fn invalid_edit(edit: &wire::SessionEdit) -> Option<&'static str> {
    if edit.agent_key.is_empty() || edit.agent_key.len() > MAX_EDIT_KEY_BYTES {
        return Some("invalid session");
    }
    match edit.op {
        wire::SessionEditOp::SetMark => (edit.title.is_some()).then_some("invalid edit"),
        wire::SessionEditOp::SetTitle => match edit.title.as_deref() {
            None => Some("invalid edit"),
            Some(title) if title.len() > MAX_EDIT_TITLE_BYTES || edit.mark.is_some() => {
                Some("invalid edit")
            }
            Some(_) => None,
        },
    }
}
