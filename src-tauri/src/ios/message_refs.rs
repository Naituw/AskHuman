//! The todos a message links to, as a phone is told about them (docs/specs/todo-collaboration.md 6.3, D8).
//!
//! The text of a message keeps its links (`[label](askhuman://todo/<id>)`). The `refs` sidecar next to it says how
//! each linked todo stands, so the phone can draw the chip and open the todo. A phone that did not say
//! `Hello::message_refs` gets the links written out as plain words and no sidecar, as every phone did before.

use std::borrow::Cow;

use super::todos_view::project_id;
use super::wire::{RefView, RequestView, MAX_MESSAGE_REFS};
use crate::todos::{RefState, TodoFile};

/// The word a state goes by on the wire; the same as its serialized name.
pub(crate) fn state_word(state: RefState) -> &'static str {
    match state {
        RefState::Pending => "pending",
        RefState::Claimed => "claimed",
        RefState::Waiting => "waiting",
        RefState::Done => "done",
        RefState::Gone => "gone",
    }
}

/// How the todos that `texts` link to stand in `file` at `now_ms`: one [`RefView`] for each todo, in the order of
/// their first appearance, at most [`MAX_MESSAGE_REFS`] of them. A todo that is not in `file` (removed, or not
/// synced here yet) is `gone`.
pub fn refs_in(texts: &[&str], file: &TodoFile, now_ms: u64) -> Vec<RefView> {
    crate::todo_refs::ids_in(texts.iter().copied())
        .into_iter()
        .take(MAX_MESSAGE_REFS)
        .map(|id| match file.locate(&id) {
            Some(found) => RefView {
                kind: "todo".to_string(),
                state: state_word(found.state(now_ms)).to_string(),
                project: Some(project_id(found.project())),
                id,
            },
            None => RefView {
                kind: "todo".to_string(),
                state: state_word(RefState::Gone).to_string(),
                project: None,
                id,
            },
        })
        .collect()
}

/// [`refs_in`] against this Mac's todo store, which is only read when a text holds a link.
pub fn resolve(texts: &[&str]) -> Vec<RefView> {
    if !texts.iter().any(|text| crate::todo_refs::may_contain(text)) {
        return Vec::new();
    }
    refs_in(texts, &crate::todos::snapshot(), crate::todos::now_ms())
}

/// Drops from `view.refs` the todos its texts no longer link to: a text that was cut may have lost some.
pub fn prune_request_refs(view: &mut RequestView) {
    if view.refs.is_empty() {
        return;
    }
    let mut texts: Vec<&str> = Vec::new();
    if let Some(ask) = view.ask.as_ref() {
        texts.push(ask.message.text.as_str());
        texts.extend(ask.questions.iter().map(|question| question.text.as_str()));
    }
    let linked = crate::todo_refs::ids_in(texts);
    view.refs.retain(|view| linked.contains(&view.id));
}

fn write_out(text: &mut String) {
    if let Cow::Owned(plain) = crate::todo_refs::flatten(text) {
        *text = plain;
    }
}

/// The request a phone that cannot open todo links gets: the links written out as plain words, no sidecar.
pub fn flatten_request(view: &mut RequestView) {
    view.refs.clear();
    if let Some(ask) = view.ask.as_mut() {
        write_out(&mut ask.message.text);
        for question in &mut ask.questions {
            write_out(&mut question.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::todos::{Actor, Claim, DoneTodoEntry, TodoEntry};

    const PENDING: &str = "11111111-0000-4000-8000-000000000001";
    const CLAIMED: &str = "11111111-0000-4000-8000-000000000002";
    const DONE: &str = "11111111-0000-4000-8000-000000000003";
    const LOST: &str = "11111111-0000-4000-8000-000000000004";

    fn entry(id: &str) -> TodoEntry {
        TodoEntry {
            id: id.to_string(),
            text: format!("todo {id}"),
            created_at_ms: 1,
            agent_kind: None,
            attachments: Vec::new(),
            created_by: None,
            claim: None,
            reminder_only: false,
            thread: Vec::new(),
        }
    }

    fn file() -> TodoFile {
        let mut claimed = entry(CLAIMED);
        claimed.claim = Some(Claim {
            by: Actor::Agent {
                agent_kind: "cursor".into(),
                session_id: Some("s1".into()),
            },
            at_ms: 1_000,
            lease_until_ms: 9_000,
        });
        let done = DoneTodoEntry {
            id: DONE.to_string(),
            text: "finished".into(),
            created_at_ms: 1,
            agent_kind: None,
            done_at_ms: 2,
            attachments: Vec::new(),
            created_by: None,
            reminder_only: false,
            done_by: None,
            done_how: None,
            thread: Vec::new(),
        };
        TodoFile {
            projects: HashMap::from([("/work/app".to_string(), vec![entry(PENDING), claimed])]),
            history: HashMap::from([("/work/app".to_string(), vec![done])]),
        }
    }

    fn link(label: &str, id: &str) -> String {
        crate::todo_refs::link(label, id)
    }

    #[test]
    fn a_state_goes_by_the_word_it_is_serialized_as() {
        for state in [
            RefState::Pending,
            RefState::Claimed,
            RefState::Waiting,
            RefState::Done,
            RefState::Gone,
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), state_word(state));
        }
    }

    #[test]
    fn each_linked_todo_is_told_once_with_its_state_and_project() {
        let text = format!(
            "{} {} {} {} {}",
            link("a", PENDING),
            link("b", CLAIMED),
            link("c", DONE),
            link("d", LOST),
            link("again", PENDING)
        );
        let refs = refs_in(&[&text], &file(), 2_000);
        let seen: Vec<(&str, &str)> = refs
            .iter()
            .map(|view| (view.id.as_str(), view.state.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (PENDING, "pending"),
                (CLAIMED, "claimed"),
                (DONE, "done"),
                (LOST, "gone")
            ]
        );
        assert!(refs.iter().all(|view| view.kind == "todo"));
        assert_eq!(refs[0].project.as_deref(), Some(&*project_id("/work/app")));
        assert_eq!(refs[2].project, refs[0].project);
        assert_eq!(
            refs[3].project, None,
            "a todo that is not here has no project"
        );
    }

    #[test]
    fn a_claim_that_ran_out_is_not_shown_as_claimed() {
        let text = link("b", CLAIMED);
        assert_eq!(refs_in(&[&text], &file(), 2_000)[0].state, "claimed");
        assert_eq!(refs_in(&[&text], &file(), 9_000)[0].state, "pending");
    }

    #[test]
    fn no_more_than_the_cap_are_told() {
        let text: String = (0..MAX_MESSAGE_REFS + 5)
            .map(|n| link("x", &format!("id-{n}")))
            .collect();
        let refs = refs_in(&[&text], &TodoFile::default(), 0);
        assert_eq!(refs.len(), MAX_MESSAGE_REFS);
        assert_eq!(refs[0].id, "id-0");
    }

    #[test]
    fn a_text_without_a_link_reads_no_store() {
        // `resolve` would read the account's store; with nothing to resolve it must not.
        assert!(resolve(&["plain", "also plain"]).is_empty());
        assert!(resolve(&[]).is_empty());
    }

    #[test]
    fn flattening_writes_the_links_out_and_drops_the_sidecar() {
        let (_, mut view) = crate::ios::gateway::testkit::sample_ask("r1");
        let ask = view.ask.as_mut().unwrap();
        ask.message.text = format!("see {}", link("Fix it", PENDING));
        ask.questions[0].text = format!("and {}", link("Other", CLAIMED));
        view.refs = refs_in(&[&ask_text(&view)], &file(), 2_000);
        assert_eq!(view.refs.len(), 2);
        flatten_request(&mut view);
        let ask = view.ask.as_ref().unwrap();
        assert_eq!(ask.message.text, "see 📌 Fix it (#11111111)");
        assert_eq!(ask.questions[0].text, "and 📌 Other (#11111111)");
        assert!(view.refs.is_empty());
    }

    fn ask_text(view: &RequestView) -> String {
        let ask = view.ask.as_ref().unwrap();
        let mut all = ask.message.text.clone();
        for question in &ask.questions {
            all.push(' ');
            all.push_str(&question.text);
        }
        all
    }
}
