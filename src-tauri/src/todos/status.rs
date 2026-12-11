//! How a pending todo is described to the person beside its text (docs/specs/todo-collaboration.md
//! D3, D17), in the words of the desktop window's row tags. Used where a todo is a line of text:
//! the IM lists and cards.

use super::{Actor, TodoEntry};
use crate::i18n::{tr, Lang};

/// The tags of a pending todo at `now_ms`: a reminder the person kept for themself, an Agent
/// working on it, a question waiting for the person's answer. Empty when nothing is to be said.
///
/// A reminder is not shown as taken by an Agent even while an old claim has not run out: no Agent
/// may work on it, which is what the person needs to see.
pub fn tags(entry: &TodoEntry, now_ms: u64, lang: Lang) -> Vec<String> {
    let mut tags = Vec::new();
    if entry.reminder_only {
        tags.push(tr(lang, "todoIm.statusReminder").to_string());
    } else if let Some(Actor::Agent { agent_kind, .. }) =
        entry.live_claim(now_ms).map(|claim| &claim.by)
    {
        let agent = crate::agents::AgentKind::parse(agent_kind)
            .map_or(agent_kind.as_str(), |kind| kind.label());
        tags.push(tr(lang, "todoIm.statusClaimed").replace("{agent}", agent));
    }
    if entry.waiting().is_some() {
        tags.push(tr(lang, "todoIm.statusWaiting").to_string());
    }
    tags
}

/// [`tags`] as the tail of a line (` (In progress · Cursor)`), or nothing when there are none.
pub fn suffix(entry: &TodoEntry, now_ms: u64, lang: Lang) -> String {
    let tags = tags(entry, now_ms, lang);
    if tags.is_empty() {
        return String::new();
    }
    tr(lang, "todoIm.statusWrap").replace("{tags}", &tags.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todos::{Asked, Claim, ThreadBody, ThreadItem};

    const NOW: u64 = 1_000_000;

    fn todo() -> TodoEntry {
        TodoEntry {
            id: "t1".into(),
            text: "Ship it".into(),
            ..TodoEntry::default()
        }
    }

    fn agent(kind: &str) -> Actor {
        Actor::Agent {
            agent_kind: kind.into(),
            session_id: Some("s1".into()),
        }
    }

    fn held_by(kind: &str, until: u64) -> Claim {
        Claim {
            by: agent(kind),
            at_ms: NOW - 10,
            lease_until_ms: until,
        }
    }

    fn open_question() -> ThreadItem {
        ThreadItem {
            id: "q1".into(),
            at_ms: NOW - 5,
            by: agent("cursor"),
            body: ThreadBody::Question(Asked {
                question: "Which one?".into(),
                options: Vec::new(),
                answer: None,
            }),
            remote: false,
        }
    }

    #[test]
    fn a_todo_nothing_is_said_about_has_no_tags_and_no_suffix() {
        assert!(tags(&todo(), NOW, Lang::En).is_empty());
        assert_eq!(suffix(&todo(), NOW, Lang::En), "");
    }

    #[test]
    fn a_claim_names_the_agent_family_until_its_lease_runs_out() {
        let mut entry = todo();
        entry.claim = Some(held_by("claude", NOW + 1));
        assert_eq!(
            suffix(&entry, NOW, Lang::En),
            " (In progress · Claude Code)"
        );
        assert_eq!(suffix(&entry, NOW, Lang::Zh), "（进行中 · Claude Code）");
        // The lease is over: the todo is anybody's again.
        assert_eq!(suffix(&entry, NOW + 1, Lang::En), "");
        // A family this build does not know is shown as it was written.
        entry.claim = Some(held_by("future-agent", NOW + 1));
        assert_eq!(
            suffix(&entry, NOW, Lang::En),
            " (In progress · future-agent)"
        );
    }

    #[test]
    fn a_reminder_is_a_reminder_even_if_an_old_claim_has_not_run_out() {
        let mut entry = todo();
        entry.reminder_only = true;
        entry.claim = Some(held_by("cursor", NOW + 1000));
        assert_eq!(suffix(&entry, NOW, Lang::En), " (Reminder only)");
        assert_eq!(suffix(&entry, NOW, Lang::Zh), "（仅提醒我）");
    }

    #[test]
    fn a_question_waiting_for_the_person_joins_the_claim() {
        let mut entry = todo();
        entry.thread.push(open_question());
        assert_eq!(suffix(&entry, NOW, Lang::En), " (Waiting for you)");
        entry.claim = Some(held_by("cursor", NOW + 1000));
        assert_eq!(
            suffix(&entry, NOW, Lang::En),
            " (In progress · Cursor · Waiting for you)"
        );
        assert_eq!(
            suffix(&entry, NOW, Lang::Zh),
            "（进行中 · Cursor · 等你回复）"
        );
    }
}
