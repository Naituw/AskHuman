//! Links to todos in the messages a phone gets (docs/specs/todo-collaboration.md 6.3): kept, with a `refs`
//! sidecar, for a phone that opens them, and written out as plain words for every other.

use super::requests::{DeliverRequest, Sink};
use super::testkit::*;
use crate::ios::wire::{self, t};

const ID: &str = "11111111-0000-4000-8000-000000000001";
const LATE: &str = "11111111-0000-4000-8000-000000000002";

fn linked(label: &str, id: &str) -> String {
    crate::todo_refs::link(label, id)
}

fn ref_view(id: &str, state: &str) -> wire::RefView {
    wire::RefView::todo(id, state, Some("p1".into()))
}

fn agent_ref_view(id: &str, resolved_id: &str, title: &str, state: &str) -> wire::RefView {
    wire::RefView {
        kind: "agent".into(),
        id: id.into(),
        state: state.into(),
        project: None,
        resolved_id: Some(resolved_id.into()),
        agent_kind: Some("codex".into()),
        title: Some(title.into()),
        ambiguous: false,
    }
}

/// Delivers a question whose message and first question link to todo `ID`; `filler` pads the message.
fn deliver_linked(fx: &Fixture, id: &str, filler: &str) {
    let (ask, mut view) = sample_ask(id);
    let display = view.ask.as_mut().unwrap();
    display.message.text = format!("see {} {filler}", linked("Fix the login", ID));
    display.questions[0].text = format!("and {}", linked("Fix the login", ID));
    view.refs = vec![ref_view(ID, "claimed")];
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
}

const PLAIN: &str = "📌 Fix the login (#11111111)";

async fn phone_that(opens_links: bool) -> (Fixture, TestPhone) {
    let fx = Fixture::new().await;
    let phone = fx
        .live_phone_with(|phone| {
            phone.message_refs = opens_links;
            phone.inline_snapshot = true;
        })
        .await;
    (fx, phone)
}

#[tokio::test(start_paused = true)]
async fn the_mac_announces_that_it_keeps_the_links_for_a_phone_that_opens_them() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, true).await;
    assert!(phone.hello().await.caps.message_refs);
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_opens_the_links_gets_them_with_the_state_of_each_todo() {
    let (fx, mut phone) = phone_that(true).await;
    phone.clear_queue();
    deliver_linked(&fx, "r1", "");
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert!(new.full);
    let ask = new.request.ask.as_ref().unwrap();
    assert!(ask.message.text.contains(&format!("askhuman://todo/{ID}")));
    assert!(ask.questions[0]
        .text
        .contains(&format!("askhuman://todo/{ID}")));
    assert_eq!(new.request.refs, [ref_view(ID, "claimed")]);

    phone
        .send(&wire::RequestGet {
            request_id: "r1".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(full.request.refs, [ref_view(ID, "claimed")]);
    assert_eq!(full.request.ask, new.request.ask);
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_does_not_gets_the_links_as_plain_words_and_no_sidecar() {
    let (fx, mut phone) = phone_that(false).await;
    phone.clear_queue();
    deliver_linked(&fx, "r1", "");
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    let ask = new.request.ask.as_ref().unwrap();
    assert_eq!(ask.message.text, format!("see {PLAIN} "));
    assert_eq!(ask.questions[0].text, format!("and {PLAIN}"));
    assert!(new.request.refs.is_empty());
    assert!(
        serde_json::to_value(&new.request)
            .unwrap()
            .get("refs")
            .is_none(),
        "an old phone is sent no new field"
    );

    phone
        .send(&wire::RequestGet {
            request_id: "r1".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(full.request.ask, new.request.ask);
    assert!(full.request.refs.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_inline_inbox_snapshot_is_shaped_for_each_phone_too() {
    for opens_links in [true, false] {
        let (fx, mut phone) = phone_that(opens_links).await;
        deliver_linked(&fx, "r1", "");
        phone.recv(t::REQUEST_NEW).await;
        phone.clear_queue();
        phone.hello().await;
        let snapshot: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
        let view = snapshot
            .inline_views
            .first()
            .expect("the request rides on the snapshot");
        let text = &view.ask.as_ref().unwrap().message.text;
        if opens_links {
            assert!(text.contains("askhuman://todo/"), "{text}");
            assert_eq!(view.refs.len(), 1);
        } else {
            assert!(text.contains(PLAIN), "{text}");
            assert!(view.refs.is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_light_view_is_never_cut_inside_a_link_and_keeps_only_the_refs_it_still_shows() {
    let (fx, mut phone) = phone_that(true).await;
    phone.clear_queue();
    // The second link starts a few characters before the cut at 1,000 characters.
    let (ask, mut view) = sample_ask("big");
    let display = view.ask.as_mut().unwrap();
    let head = linked("Early", ID);
    let pad = 1_000 - head.chars().count() - 1 - 10;
    display.message.text = format!(
        "{head} {} {} {}",
        "a".repeat(pad),
        linked("Late", LATE),
        "z".repeat(140 * 1024)
    );
    display.questions.clear();
    view.refs = vec![ref_view(ID, "pending"), ref_view(LATE, "done")];
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert!(!new.full, "the message is too big to come in one piece");
    let text = &new.request.ask.as_ref().unwrap().message.text;
    assert!(text.ends_with('…'));
    assert!(
        !text.contains(&format!("(askhuman://todo/{LATE}")),
        "no half of the late link"
    );
    assert!(!text.contains("[Late]"), "the late link is left out whole");
    assert_eq!(
        new.request.refs,
        [ref_view(ID, "pending")],
        "only the link that is still there keeps its state"
    );

    phone
        .send(&wire::RequestGet {
            request_id: "big".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(full.request.refs.len(), 2, "the whole view has both");
}

#[tokio::test(start_paused = true)]
async fn agent_refs_capability_gates_independently_of_todo_refs() {
    use crate::agents::AgentKind;

    const AGENT_SHORT: &str = "0195a1b2-3c4d-7e8f";
    const AGENT_FULL: &str = "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";

    let agent_key = format!("codex:{AGENT_SHORT}");
    let agent_resolved = format!("codex:{AGENT_FULL}");
    let agent_link = crate::agent_refs::link(AgentKind::Codex, AGENT_SHORT, Some("Stale label"));
    let todo_link = linked("Fix the login", ID);

    let deliver = |fx: &Fixture, req_id: &str| {
        let (ask, mut view) = sample_ask(req_id);
        let display = view.ask.as_mut().unwrap();
        display.message.text = format!("Check {todo_link} and {agent_link}");
        display.questions[0].text = format!("Open {agent_link}?");
        view.refs = vec![
            ref_view(ID, "pending"),
            agent_ref_view(&agent_key, &agent_resolved, "Fix login test", "working"),
        ];
        fx.gateway.deliver(DeliverRequest {
            view,
            sink: Sink::Ask(FakeAsk::new()),
            ask: Some(ask),
            deadline_ms: None,
            assets: Vec::new(),
        });
    };

    // 1) Mac announces `Caps::agent_refs`.
    let fx = Fixture::new().await;
    let mut probe = fx.pair_phone().await;
    probe.set_presence(true, true).await;
    assert!(probe.hello().await.caps.agent_refs);

    // 2) Phone with `message_refs = true`, `agent_refs = false`: keeps todo-ref, flattens ONLY agent-ref!
    let fx = Fixture::new().await;
    let mut todo_only = fx
        .live_phone_with(|phone| {
            phone.message_refs = true;
            phone.agent_refs = false;
        })
        .await;
    todo_only.clear_queue();
    deliver(&fx, "r-todo-only");
    let new: wire::RequestNew = todo_only.recv_body(t::REQUEST_NEW).await;
    let ask = new.request.ask.as_ref().unwrap();
    assert!(ask.message.text.contains(&format!("askhuman://todo/{ID}")));
    assert!(!ask.message.text.contains("askhuman://agent/"));
    assert!(ask.message.text.contains("[Codex] Fix login test"));
    assert_eq!(ask.questions[0].text, "Open [Codex] Fix login test?");
    assert_eq!(new.request.refs, [ref_view(ID, "pending")]);

    // 3) Phone with `message_refs = true`, `agent_refs = true`: keeps BOTH links and sidecars!
    let fx = Fixture::new().await;
    let mut full_phone = fx
        .live_phone_with(|phone| {
            phone.message_refs = true;
            phone.agent_refs = true;
        })
        .await;
    full_phone.clear_queue();
    deliver(&fx, "r-both");
    let new: wire::RequestNew = full_phone.recv_body(t::REQUEST_NEW).await;
    let ask = new.request.ask.as_ref().unwrap();
    assert!(ask.message.text.contains(&format!("askhuman://todo/{ID}")));
    assert!(ask
        .message
        .text
        .contains(&format!("askhuman://agent/{agent_key}")));
    assert_eq!(new.request.refs.len(), 2);
    assert_eq!(new.request.refs[1].kind, "agent");
    assert_eq!(
        new.request.refs[1].resolved_id.as_deref(),
        Some(agent_resolved.as_str())
    );
    assert_eq!(new.request.refs[1].title.as_deref(), Some("Fix login test"));
}

#[tokio::test]
async fn summary_and_push_preview_flatten_empty_or_escaped_refs_and_use_live_titles() {
    let agent_key = "codex:0195a1b2-3c4d-7e8f";
    let agent_resolved = "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";

    // Empty label + escaped bracket + stale author label must all flatten cleanly with live title.
    let (_, mut view) = sample_ask("r-preview");
    let ask = view.ask.as_mut().unwrap();
    ask.message.text = format!(
        "See [](askhuman://agent/{agent_key}) and [a \\] b](askhuman://agent/pi:abcd1234) and [](askhuman://todo/{ID})"
    );
    view.refs = vec![agent_ref_view(
        agent_key,
        agent_resolved,
        "Live Codex Title",
        "working",
    )];

    let preview = super::requests::preview_of(&view);
    assert!(!preview.contains("askhuman://"), "{preview}");
    assert!(preview.contains("[Codex] Live Codex Title"), "{preview}");
    assert!(preview.contains("[Pi] a ] b"), "{preview}");
    assert!(preview.contains("📌 todo (#11111111)"), "{preview}");
}
