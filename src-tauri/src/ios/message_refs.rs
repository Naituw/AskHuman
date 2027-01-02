//! Inline references (`todo-ref` and `agent-ref`) as a remote peer is told about them
//! (`docs/specs/todo-collaboration.md` 6.3/D8, `docs/specs/agent-refs.md`).
//!
//! Markdown text keeps its inline links (`[label](askhuman://todo/<id>)` and
//! `[label](askhuman://agent/<kind>:<id>)`). The `refs` sidecar next to it carries each referenced
//! item's live state (and, for `agent-ref`, its pinned canonical `resolvedId`, `agentKind`, live
//! `title`, and fail-closed `ambiguous` flag).
//!
//! Capability gating is orthogonal:
//! - Peers lacking `Hello::message_refs` get `todo-ref` links written out as plain text and no
//!   `kind == "todo"` sidecars.
//! - Peers lacking `Hello::agent_refs` get `agent-ref` links written out as plain text
//!   (`[AgentLabel] <title>`) and no `kind == "agent"` sidecars.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use super::todos_view::project_id;
use super::wire::{RefView, RequestView, SessionExchange, MAX_MESSAGE_REFS};
use crate::agent_refs::{AgentRefTarget, ResolutionIndex};
use crate::todos::{RefState, TodoFile};

enum FoundRef {
    Todo(String),
    Agent(AgentRefTarget),
}

/// The word a todo state goes by on the wire; the same as its serialized name.
pub(crate) fn state_word(state: RefState) -> &'static str {
    match state {
        RefState::Pending => "pending",
        RefState::Claimed => "claimed",
        RefState::Waiting => "waiting",
        RefState::Done => "done",
        RefState::Gone => "gone",
    }
}

/// Resolve both todo and agent references in `texts` into `RefView` sidecars in order of first
/// appearance across the texts, capped at [`MAX_MESSAGE_REFS`] total entries so many refs of one
/// kind never starve earlier refs of the other kind.
pub fn refs_in_with(
    texts: &[&str],
    file: &TodoFile,
    now_ms: u64,
    agents: &ResolutionIndex,
) -> Vec<RefView> {
    let mut hits: Vec<(usize, usize, FoundRef)> = Vec::new();
    for (text_idx, &text) in texts.iter().enumerate() {
        if crate::todo_refs::may_contain(text) {
            for found in crate::todo_refs::find(text) {
                hits.push((text_idx, found.range.start, FoundRef::Todo(found.id)));
            }
        }
        if crate::agent_refs::may_contain(text) {
            for found in crate::agent_refs::find(text) {
                hits.push((text_idx, found.range.start, FoundRef::Agent(found.target)));
            }
        }
    }
    hits.sort_by_key(|(text_idx, start, _)| (*text_idx, *start));
    let mut seen_todos = HashSet::new();
    let mut seen_agents = HashSet::new();
    let mut out = Vec::new();
    for (_, _, hit) in hits {
        if out.len() >= MAX_MESSAGE_REFS {
            break;
        }
        match hit {
            FoundRef::Todo(id) => {
                if seen_todos.insert(id.clone()) {
                    out.push(match file.locate(&id) {
                        Some(found) => RefView::todo(
                            id,
                            state_word(found.state(now_ms)),
                            Some(project_id(found.project())),
                        ),
                        None => RefView::todo(id, state_word(RefState::Gone), None),
                    });
                }
            }
            FoundRef::Agent(target) => {
                if seen_agents.insert(target.key()) {
                    out.push(agents.resolve_wire_ref(&target));
                }
            }
        }
    }
    out
}

/// How the todos that `texts` link to stand in `file` at `now_ms`: one [`RefView`] for each todo,
/// in order of first appearance, at most [`MAX_MESSAGE_REFS`] of them.
#[cfg(test)]
fn refs_in(texts: &[&str], file: &TodoFile, now_ms: u64) -> Vec<RefView> {
    refs_in_with(texts, file, now_ms, &ResolutionIndex::default())
}

/// Resolve todo and agent references against this Mac's stores, lazily borrowing a caller-cached
/// [`ResolutionIndex`] only when a text actually contains `askhuman://agent/`.
pub fn resolve_with_agent_ref<'a>(
    texts: &[&str],
    load_agents: impl FnOnce() -> &'a ResolutionIndex,
) -> Vec<RefView> {
    let has_todo = texts.iter().any(|text| crate::todo_refs::may_contain(text));
    let has_agent = texts
        .iter()
        .any(|text| crate::agent_refs::may_contain(text));
    if !has_todo && !has_agent {
        return Vec::new();
    }
    let file = if has_todo {
        crate::todos::snapshot()
    } else {
        TodoFile::default()
    };
    let now_ms = if has_todo { crate::todos::now_ms() } else { 0 };
    if has_agent {
        refs_in_with(texts, &file, now_ms, load_agents())
    } else {
        refs_in_with(texts, &file, now_ms, &ResolutionIndex::default())
    }
}

/// Resolve todo and agent references against this Mac's stores, lazily building an owned
/// [`ResolutionIndex`] only when a text actually contains `askhuman://agent/`.
pub fn resolve_with_agent_index(
    texts: &[&str],
    load_agents: impl FnOnce() -> ResolutionIndex,
) -> Vec<RefView> {
    let mut owned = None;
    resolve_with_agent_ref(texts, || owned.insert(load_agents()))
}

/// Resolve todo and agent references from disk stores (used when live daemon state is not passed).
pub fn resolve(texts: &[&str]) -> Vec<RefView> {
    resolve_with_agent_index(texts, ResolutionIndex::load_local_from_disk)
}

fn request_texts(view: &RequestView) -> Vec<&str> {
    let mut texts = Vec::new();
    if let Some(ask) = view.ask.as_ref() {
        texts.push(ask.message.text.as_str());
        texts.extend(ask.questions.iter().map(|q| q.text.as_str()));
    }
    if let Some(confirm) = view.confirm.as_ref() {
        texts.push(confirm.detail.summary.as_str());
        texts.push(confirm.detail.body_md.as_str());
    }
    texts
}

/// Cheap check whether `view` carries any `todo-ref` sidecar or link text.
pub(crate) fn request_has_todo_refs(view: &RequestView) -> bool {
    view.refs.iter().any(|r| r.kind == "todo")
        || request_texts(view)
            .into_iter()
            .any(crate::todo_refs::may_contain)
}

/// Cheap check whether `view` carries any `agent-ref` sidecar or link text.
pub(crate) fn request_has_agent_refs(view: &RequestView) -> bool {
    view.refs.iter().any(|r| r.kind == "agent")
        || request_texts(view)
            .into_iter()
            .any(crate::agent_refs::may_contain)
}

/// Prefix of `text` of at most `max_chars` characters that never splits either a `todo-ref` or an
/// `agent-ref` link.
pub fn prefix_whole(text: &str, max_chars: usize) -> &str {
    let todo_len = crate::todo_refs::prefix(text, max_chars).len();
    let agent_len = crate::agent_refs::prefix(text, max_chars).len();
    &text[..todo_len.min(agent_len)]
}

fn retain_linked_refs(refs: &mut Vec<RefView>, texts: &[&str]) {
    if refs.is_empty() {
        return;
    }
    let linked_todos = crate::todo_refs::ids_in(texts.iter().copied());
    let linked_agents = crate::agent_refs::keys_in(texts.iter().copied());
    refs.retain(|item| match item.kind.as_str() {
        "todo" => linked_todos.contains(&item.id),
        "agent" => linked_agents.contains(&item.id),
        _ => true,
    });
}

/// Drops from `view.refs` any todo or agent refs whose links were clipped out of the texts.
pub fn prune_request_refs(view: &mut RequestView) {
    if view.refs.is_empty() {
        return;
    }
    let mut texts: Vec<&str> = Vec::new();
    if let Some(ask) = view.ask.as_ref() {
        texts.push(ask.message.text.as_str());
        texts.extend(ask.questions.iter().map(|question| question.text.as_str()));
    }
    retain_linked_refs(&mut view.refs, &texts);
}

/// Drops from `exchange.refs` any todo or agent refs whose links were clipped out of the texts.
pub fn prune_exchange_refs(exchange: &mut SessionExchange) {
    if exchange.refs.is_empty() {
        return;
    }
    let mut texts: Vec<&str> = Vec::with_capacity(1 + exchange.qs.len());
    texts.push(exchange.message.as_str());
    texts.extend(exchange.qs.iter().map(|q| q.text.as_str()));
    retain_linked_refs(&mut exchange.refs, &texts);
}

fn write_out_todo(text: &mut String) {
    if let Cow::Owned(plain) = crate::todo_refs::flatten(text) {
        *text = plain;
    }
}

fn write_out_agent(text: &mut String, titles: &HashMap<String, String>) {
    if let Cow::Owned(plain) =
        crate::agent_refs::flatten_with(text, |target| titles.get(&target.key()).cloned())
    {
        *text = plain;
    }
}

pub(crate) fn agent_titles_from_refs(refs: &[RefView]) -> HashMap<String, String> {
    refs.iter()
        .filter(|r| r.kind == "agent" && !r.ambiguous)
        .filter_map(|r| Some((r.id.clone(), r.title.clone()?)))
        .collect()
}

/// Flatten `todo-ref` links and remove `kind == "todo"` sidecars.
pub fn flatten_todo_refs(view: &mut RequestView) {
    view.refs.retain(|r| r.kind != "todo");
    if let Some(ask) = view.ask.as_mut() {
        write_out_todo(&mut ask.message.text);
        for question in &mut ask.questions {
            write_out_todo(&mut question.text);
        }
    }
    if let Some(confirm) = view.confirm.as_mut() {
        write_out_todo(&mut confirm.detail.summary);
        write_out_todo(&mut confirm.detail.body_md);
    }
}

/// Flatten `agent-ref` links (substituting resolved live titles from `view.refs` before dropping
/// `kind == "agent"` sidecars).
pub fn flatten_agent_refs(view: &mut RequestView) {
    let titles = agent_titles_from_refs(&view.refs);
    view.refs.retain(|r| r.kind != "agent");
    if let Some(ask) = view.ask.as_mut() {
        write_out_agent(&mut ask.message.text, &titles);
        for question in &mut ask.questions {
            write_out_agent(&mut question.text, &titles);
        }
    }
    if let Some(confirm) = view.confirm.as_mut() {
        write_out_agent(&mut confirm.detail.summary, &titles);
        write_out_agent(&mut confirm.detail.body_md, &titles);
    }
}

/// Shape `view` for a peer whose negotiated capabilities are `(message_refs, agent_refs)`.
pub fn flatten_request_for(view: &mut RequestView, message_refs: bool, agent_refs: bool) {
    if !message_refs {
        flatten_todo_refs(view);
    }
    if !agent_refs {
        flatten_agent_refs(view);
    }
}

/// Flatten both `todo-ref` and `agent-ref` links and clear the sidecar (for fully legacy peers).
pub fn flatten_request(view: &mut RequestView) {
    flatten_request_for(view, false, false);
    view.refs.clear();
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;
    use crate::agents::registry::{AgentRecord, AgentState};
    use crate::agents::AgentKind;
    use crate::todos::{Actor, Claim, DoneTodoEntry, TodoEntry};

    const PENDING: &str = "11111111-0000-4000-8000-000000000001";
    const CLAIMED: &str = "11111111-0000-4000-8000-000000000002";
    const DONE: &str = "11111111-0000-4000-8000-000000000003";
    const LOST: &str = "11111111-0000-4000-8000-000000000004";
    const AGENT_FULL: &str = "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";
    const AGENT_SHORT: &str = "0195a1b2-3c4d-7e8f";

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

    fn agents_index() -> ResolutionIndex {
        let rec: AgentRecord = serde_json::from_value(serde_json::json!({
            "kind": "codex",
            "sessionId": AGENT_FULL,
            "state": AgentState::Working,
            "title": "Live Codex Title",
            "startedAt": 100,
            "lastActivity": 200
        }))
        .unwrap();
        ResolutionIndex::from_local(&[rec], &HashSet::new(), &[], &[])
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

    #[test]
    fn mixed_todo_and_agent_refs_gate_independently() {
        let todo_link = link("Fix it", PENDING);
        let agent_link = crate::agent_refs::link(AgentKind::Codex, AGENT_SHORT, Some("Old label"));
        let (_, mut base) = crate::ios::gateway::testkit::sample_ask("r2");
        let ask = base.ask.as_mut().unwrap();
        ask.message.text = format!("todo {todo_link} and agent {agent_link}");
        ask.questions[0].text = format!("check {agent_link}");
        base.refs = refs_in_with(&[&ask_text(&base)], &file(), 2_000, &agents_index());
        assert_eq!(base.refs.len(), 2);
        assert_eq!(base.refs[0].kind, "todo");
        assert_eq!(base.refs[1].kind, "agent");
        assert_eq!(
            base.refs[1].resolved_id.as_deref(),
            Some(&*format!("codex:{AGENT_FULL}"))
        );

        // Peer with message_refs=true, agent_refs=false: keep todo-ref, flatten ONLY agent-ref with live title!
        let mut todo_only = base.clone();
        flatten_request_for(&mut todo_only, true, false);
        let ask = todo_only.ask.as_ref().unwrap();
        assert!(ask.message.text.contains("askhuman://todo/"));
        assert!(!ask.message.text.contains("askhuman://agent/"));
        assert!(ask.message.text.contains("[Codex] Live Codex Title"));
        assert_eq!(ask.questions[0].text, "check [Codex] Live Codex Title");
        assert_eq!(todo_only.refs.len(), 1);
        assert_eq!(todo_only.refs[0].kind, "todo");

        // Peer with message_refs=false, agent_refs=false: flatten BOTH.
        let mut plain = base.clone();
        flatten_request_for(&mut plain, false, false);
        let ask = plain.ask.as_ref().unwrap();
        assert_eq!(
            ask.message.text,
            "todo 📌 Fix it (#11111111) and agent [Codex] Live Codex Title"
        );
        assert!(plain.refs.is_empty());

        // Peer with message_refs=true, agent_refs=true: keep BOTH.
        let mut both = base;
        flatten_request_for(&mut both, true, true);
        assert_eq!(both.refs.len(), 2);
        assert!(both
            .ask
            .as_ref()
            .unwrap()
            .message
            .text
            .contains("askhuman://agent/"));
    }

    #[test]
    fn agent_ref_before_cap_is_not_starved_by_many_todo_refs() {
        let agent_link = crate::agent_refs::link(AgentKind::Codex, AGENT_SHORT, Some("Worker"));
        let mut text = format!("Lead {agent_link} ");
        for n in 0..(MAX_MESSAGE_REFS + 5) {
            text.push_str(&link("x", &format!("todo-{n}")));
            text.push(' ');
        }
        let refs = refs_in_with(&[&text], &TodoFile::default(), 0, &agents_index());
        assert_eq!(refs.len(), MAX_MESSAGE_REFS);
        assert_eq!(refs[0].kind, "agent");
        assert_eq!(refs[0].id, format!("codex:{AGENT_SHORT}"));
        assert_eq!(refs[1].kind, "todo");
        assert_eq!(refs[1].id, "todo-0");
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
