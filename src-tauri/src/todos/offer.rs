//! What a project's queue offers an Agent that has just finished a piece of work
//! (docs/specs/todo-collaboration.md D19): how many todos it may claim, and how many of those the
//! person has written back on. Counts only: the words of a todo never go into a reply.

use super::TodoEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    /// Todos an Agent may claim now: nobody holds them, they are not waiting for the person's
    /// answer, and the person did not keep them as a reminder for themself.
    pub claimable: usize,
    /// Of those, the ones the person has written back on since an Agent last did.
    pub with_reply: usize,
}

/// The offer of `entries` (one project's queue) at `now_ms`.
pub fn offer_of(entries: &[TodoEntry], now_ms: u64) -> Offer {
    let mut offer = Offer {
        claimable: 0,
        with_reply: 0,
    };
    for entry in entries {
        if entry.reminder_only || entry.live_claim(now_ms).is_some() || entry.waiting().is_some() {
            continue;
        }
        offer.claimable += 1;
        if entry.has_new_reply() {
            offer.with_reply += 1;
        }
    }
    offer
}

/// The offer of a project's queue as the store holds it now.
pub fn offer(project: &str, now_ms: u64) -> Offer {
    offer_of(&super::list(project), now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todos::{Actor, Answer, Asked, Claim, Note, ThreadBody, ThreadItem};

    fn agent() -> Actor {
        Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: Some("s1".into()),
        }
    }

    fn todo(id: &str) -> TodoEntry {
        TodoEntry {
            id: id.into(),
            text: format!("todo {id}"),
            ..Default::default()
        }
    }

    fn note(by: Actor, at_ms: u64) -> ThreadItem {
        ThreadItem {
            id: format!("n{at_ms}"),
            at_ms,
            by,
            body: ThreadBody::Note(Note {
                text: "text".into(),
                files: Vec::new(),
            }),
            remote: false,
        }
    }

    fn question(asked_at: u64, answered_at: Option<u64>) -> ThreadItem {
        ThreadItem {
            id: format!("q{asked_at}"),
            at_ms: asked_at,
            by: agent(),
            body: ThreadBody::Question(Asked {
                question: "Which one?".into(),
                options: Vec::new(),
                answer: answered_at.map(|at_ms| Answer {
                    at_ms,
                    by: Actor::Human,
                    selected: Vec::new(),
                    text: Some("this one".into()),
                }),
            }),
            remote: false,
        }
    }

    #[test]
    fn counts_what_an_agent_may_take() {
        let mut held = todo("held");
        held.claim = Some(Claim {
            by: agent(),
            at_ms: 1_000,
            lease_until_ms: 10_000,
        });
        let mut lapsed = todo("lapsed");
        lapsed.claim = Some(Claim {
            by: agent(),
            at_ms: 1_000,
            lease_until_ms: 2_000,
        });
        let mut reminder = todo("reminder");
        reminder.reminder_only = true;
        let mut waiting = todo("waiting");
        waiting.thread = vec![question(1_000, None)];
        let entries = vec![todo("free"), held, lapsed, reminder, waiting];
        assert_eq!(
            offer_of(&entries, 5_000),
            Offer {
                claimable: 2,
                with_reply: 0
            },
            "a free todo and one whose lease ran out"
        );
    }

    #[test]
    fn a_reply_is_new_until_an_agent_writes_again() {
        let mut answered = todo("answered");
        answered.thread = vec![question(1_000, Some(2_000))];
        assert!(answered.has_new_reply());
        assert_eq!(
            offer_of(std::slice::from_ref(&answered), 5_000),
            Offer {
                claimable: 1,
                with_reply: 1
            }
        );

        answered.thread.push(note(agent(), 3_000));
        assert!(!answered.has_new_reply(), "an Agent wrote after the answer");

        answered.thread.push(note(Actor::Human, 4_000));
        assert!(answered.has_new_reply(), "the person wrote after that");
    }

    #[test]
    fn a_thread_no_agent_wrote_on_has_nobody_to_reply_to() {
        let mut ideas = todo("ideas");
        ideas.thread = vec![note(Actor::Human, 1_000)];
        assert!(!ideas.has_new_reply());
        assert!(!todo("empty").has_new_reply());
    }

    #[test]
    fn a_question_still_open_is_not_a_reply_and_the_todo_is_not_offered() {
        let mut open = todo("open");
        open.thread = vec![question(1_000, None), note(Actor::Human, 2_000)];
        assert!(open.has_new_reply(), "the note is newer than the question");
        assert_eq!(
            offer_of(std::slice::from_ref(&open), 5_000),
            Offer {
                claimable: 0,
                with_reply: 0
            },
            "but it waits for an answer, so it is not offered"
        );
    }
}
