//! The marks on sessions over the wire (docs/specs/session-marks.md): the `marks` stream and `session.edit`, against a
//! scripted host.

use std::sync::atomic::Ordering;
use std::time::Duration;

use super::testkit::*;
use crate::ios::wire::{self, t};

const SECOND: Duration = Duration::from_secs(1);

fn entry(key: &str, glyph: &str, color: &str) -> wire::MarkEntry {
    wire::MarkEntry {
        key: key.into(),
        glyph: glyph.into(),
        color: color.into(),
        label: String::new(),
        updated_at_ms: BASE_MS as u64,
    }
}

fn mark(glyph: &str, color: &str, label: &str) -> wire::MarkView {
    wire::MarkView {
        glyph: glyph.into(),
        color: color.into(),
        label: label.into(),
    }
}

fn set_mark(id: &str, key: &str, mark: Option<wire::MarkView>) -> wire::SessionEdit {
    wire::SessionEdit {
        client_msg_id: id.into(),
        agent_key: key.into(),
        op: wire::SessionEditOp::SetMark,
        mark,
        title: None,
    }
}

fn set_title(id: &str, key: &str, title: &str) -> wire::SessionEdit {
    wire::SessionEdit {
        client_msg_id: id.into(),
        agent_key: key.into(),
        op: wire::SessionEditOp::SetTitle,
        mark: None,
        title: Some(title.into()),
    }
}

/// A phone that draws marks and said hello, with the first burst out of the way.
async fn live() -> (Fixture, TestPhone) {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|phone| phone.session_marks = true).await;
    phone.recv(t::SLOT_STATE).await;
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    phone.clear_queue();
    (fx, phone)
}

// ---------------------------------------------------------------- capability and first state

#[tokio::test(start_paused = true)]
async fn the_mac_announces_marks_and_sends_the_table_after_hello() {
    let fx = Fixture::new().await;
    fx.host
        .marks
        .lock()
        .unwrap()
        .push(entry("claude:s1", "F", "blue"));
    let mut phone = fx.pair_phone().await;
    phone.session_marks = true;
    phone.set_presence(true, true).await;
    let hello = phone.hello().await;
    assert!(hello.caps.session_marks);
    let state: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert_eq!(state.marks, [entry("claude:s1", "F", "blue")]);
}

#[tokio::test(start_paused = true)]
async fn an_empty_table_is_still_sent_so_a_device_can_forget_what_it_kept() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.session_marks = true;
    phone.set_presence(true, true).await;
    phone.hello().await;
    let state: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert_eq!(state.rev, 0, "nothing changed since the Mac first looked");
    assert!(state.marks.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_does_not_draw_marks_is_sent_nothing_about_them() {
    let fx = Fixture::new().await;
    fx.host
        .marks
        .lock()
        .unwrap()
        .push(entry("claude:s1", "F", "blue"));
    let mut phone = fx.live_phone().await;
    phone.recv(t::SLOT_STATE).await;
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    assert!(
        !phone.queued_types().contains(&t::MARKS_STATE.to_string()),
        "{:?}",
        phone.queued_types()
    );
    fx.host
        .marks
        .lock()
        .unwrap()
        .push(entry("codex:s2", "i:rocket", "teal"));
    tokio::time::sleep(2 * SECOND).await;
    assert!(!phone.gets(t::MARKS_STATE, SECOND).await);

    // It cannot edit either: it did not say it knows the messages.
    phone
        .send(&set_mark("e1", "claude:s1", Some(mark("B", "red", ""))))
        .await;
    let error = phone.recv(t::ERROR).await;
    assert_eq!(error.b["code"], "unsupported_type");
    assert!(fx.host.session_edits.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_mac_that_predates_marks_does_not_announce_them_and_sends_no_table() {
    let fx = Fixture::new().await;
    fx.host.marks_supported.store(false, Ordering::SeqCst);
    let mut phone = fx.pair_phone().await;
    phone.session_marks = true;
    phone.set_presence(true, true).await;
    let hello = phone.hello().await;
    assert!(!hello.caps.session_marks);
    phone.recv(t::SLOT_STATE).await;
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    assert!(
        !phone.queued_types().contains(&t::MARKS_STATE.to_string()),
        "{:?}",
        phone.queued_types()
    );
    phone
        .send(&set_mark("e1", "claude:s1", Some(mark("B", "red", ""))))
        .await;
    let error = phone.recv(t::ERROR).await;
    assert_eq!(error.b["code"], "unsupported_type");
}

#[tokio::test(start_paused = true)]
async fn resync_repeats_the_table_of_the_marks_stream() {
    let (fx, mut phone) = live().await;
    fx.host
        .marks
        .lock()
        .unwrap()
        .push(entry("claude:s1", "F", "blue"));
    phone
        .send(&wire::Resync {
            stream: "marks".into(),
        })
        .await;
    let state: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert_eq!(state.marks, [entry("claude:s1", "F", "blue")]);
}

// ---------------------------------------------------------------- changes from elsewhere

#[tokio::test(start_paused = true)]
async fn a_change_made_on_the_mac_reaches_the_live_phone_within_a_tick() {
    let (fx, mut phone) = live().await;
    fx.host
        .marks
        .lock()
        .unwrap()
        .push(entry("claude:s1", "F", "blue"));
    tokio::time::sleep(2 * SECOND).await;
    let state: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert_eq!(state.rev, 1, "a change moves the revision on");
    assert_eq!(state.marks, [entry("claude:s1", "F", "blue")]);

    // A mark taken off is the whole table without it.
    fx.host.marks.lock().unwrap().clear();
    tokio::time::sleep(2 * SECOND).await;
    let state: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert_eq!(state.rev, 2);
    assert!(state.marks.is_empty());

    // Nothing changed since: nothing more is sent.
    phone.clear_queue();
    tokio::time::sleep(3 * SECOND).await;
    assert!(!phone.gets(t::MARKS_STATE, SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn a_background_phone_hears_no_marks_but_catches_up_when_it_is_live() {
    // The app says "foreground" only after its first sync: until then it gets no live changes.
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.session_marks = true;
    phone.set_presence(true, false).await;
    phone.hello().await;
    let first: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert!(first.marks.is_empty());

    fx.host
        .marks
        .lock()
        .unwrap()
        .push(entry("claude:s1", "F", "blue"));
    assert!(!phone.gets(t::MARKS_STATE, 3 * SECOND).await);

    phone.set_presence(true, true).await;
    let caught_up: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert_eq!(caught_up.rev, first.rev + 1);
    assert_eq!(caught_up.marks, [entry("claude:s1", "F", "blue")]);

    // Nothing changed since the catch-up: it is not sent again.
    phone.clear_queue();
    assert!(!phone.gets(t::MARKS_STATE, 3 * SECOND).await);
}

// ---------------------------------------------------------------- edits from a device

#[tokio::test(start_paused = true)]
async fn a_phone_puts_a_mark_on_a_session_and_everyone_who_draws_marks_sees_it() {
    let (fx, mut phone) = live().await;
    let mut other = fx.live_phone_with(|phone| phone.session_marks = true).await;
    other.recv(t::SLOT_STATE).await;
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    other.clear_queue();

    phone
        .send(&set_mark(
            "e1",
            "claude:s1",
            Some(mark("F", "blue", "前端")),
        ))
        .await;
    let result: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(result.ok, "{result:?}");
    assert_eq!(result.client_msg_id, "e1");
    assert_eq!(result.mark, Some(mark("F", "blue", "前端")));

    // The table follows at once, not at the next tick, to the sender and to the other phone.
    let state: wire::MarksState = phone.recv_body(t::MARKS_STATE).await;
    assert_eq!(state.marks.len(), 1);
    assert_eq!(state.marks[0].key, "claude:s1");
    assert_eq!(state.marks[0].label, "前端");
    let seen: wire::MarksState = other.recv_body(t::MARKS_STATE).await;
    assert_eq!(seen, state);
    assert_eq!(fx.host.session_edits.lock().unwrap().len(), 1);

    // Taking it off is the same message without a mark.
    phone.send(&set_mark("e2", "claude:s1", None)).await;
    let result: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(result.ok);
    assert!(result.mark.is_none());
    let state: wire::MarksState = other.recv_body(t::MARKS_STATE).await;
    assert!(state.marks.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_phone_gives_a_session_a_title_and_is_told_where_it_went() {
    let (fx, mut phone) = live().await;
    phone
        .send(&set_title("e1", "codex:s2", "  Release plan  "))
        .await;
    let result: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(result.ok, "{result:?}");
    let title = result.title.expect("the stored title comes back");
    assert_eq!(title.title, "Release plan");
    assert_eq!(title.layers[0].id, "askhuman");
    assert!(result.mark.is_none());
    assert_eq!(
        fx.host.session_edits.lock().unwrap()[0].title.as_deref(),
        Some("  Release plan  "),
        "the host cleans the title, not the gateway"
    );
}

#[tokio::test(start_paused = true)]
async fn the_hosts_refusal_reaches_the_phone_as_it_is() {
    let (fx, mut phone) = live().await;
    *fx.host.session_edit_refusal.lock().unwrap() = Some("the title is empty".into());
    phone.send(&set_title("e1", "codex:s2", "x")).await;
    let result: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(!result.ok);
    assert_eq!(result.error.as_deref(), Some("the title is empty"));
    // A refused edit changes nothing, so nothing is broadcast.
    assert!(!phone.gets(t::MARKS_STATE, 2 * SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn an_edit_that_does_not_say_what_it_changes_is_refused_before_the_host_sees_it() {
    let (fx, mut phone) = live().await;
    let cases = [
        ("no-key", set_mark("n1", "", Some(mark("F", "blue", "")))),
        (
            "long-key",
            set_mark("n2", &"k".repeat(MAX_KEY_FOR_TEST + 1), None),
        ),
        ("title-without-text", {
            let mut edit = set_title("n3", "claude:s1", "x");
            edit.title = None;
            edit
        }),
        ("title-with-a-mark", {
            let mut edit = set_title("n4", "claude:s1", "x");
            edit.mark = Some(mark("F", "blue", ""));
            edit
        }),
        ("mark-with-a-title", {
            let mut edit = set_mark("n5", "claude:s1", Some(mark("F", "blue", "")));
            edit.title = Some("x".into());
            edit
        }),
        (
            "huge-title",
            set_title("n6", "claude:s1", &"t".repeat(MAX_TITLE_FOR_TEST + 1)),
        ),
    ];
    for (name, edit) in cases {
        phone.send(&edit).await;
        let result: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
        assert!(!result.ok, "{name}: {result:?}");
        assert!(result.error.is_some(), "{name}");
    }
    assert!(fx.host.session_edits.lock().unwrap().is_empty());
}

/// Mirrors of the limits in `marks.rs`, written out so a change of one fails here and gets a decision.
const MAX_KEY_FOR_TEST: usize = 512;
const MAX_TITLE_FOR_TEST: usize = 4_096;

// ---------------------------------------------------------------- the same message twice

#[tokio::test(start_paused = true)]
async fn a_repeat_of_an_edit_gets_the_recorded_answer_and_is_applied_once() {
    let (fx, mut phone) = live().await;
    let edit = set_mark("e1", "claude:s1", Some(mark("F", "blue", "")));
    phone.send(&edit).await;
    let first: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(first.ok);
    phone.clear_queue();

    phone.send(&edit).await;
    let again: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert_eq!(again, first);
    assert_eq!(
        fx.host.session_edits.lock().unwrap().len(),
        1,
        "the host saw it once"
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeat_while_the_first_is_still_being_applied_gets_one_answer() {
    let (fx, mut phone) = live().await;
    // A title waits for the Agent's terminal before the Mac answers.
    fx.host.session_edit_delay_ms.store(3_000, Ordering::SeqCst);
    let edit = set_title("e1", "claude:s1", "Release plan");
    phone.send(&edit).await;
    phone.send(&edit).await;
    let result: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(result.ok);
    assert!(!phone.gets(t::SESSION_EDIT_RESULT, 5 * SECOND).await);
    assert_eq!(fx.host.session_edits.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_same_id_with_another_body_is_a_conflict() {
    let (fx, mut phone) = live().await;
    phone
        .send(&set_mark("e1", "claude:s1", Some(mark("F", "blue", ""))))
        .await;
    let first: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(first.ok);

    phone
        .send(&set_mark("e1", "claude:s1", Some(mark("B", "red", ""))))
        .await;
    let conflict: wire::SessionEditResult = phone.recv_body(t::SESSION_EDIT_RESULT).await;
    assert!(!conflict.ok);
    assert_eq!(conflict.error.as_deref(), Some("conflict"));
    assert_eq!(fx.host.session_edits.lock().unwrap().len(), 1);
}

// ---------------------------------------------------------------- another Mac

mod between_macs {
    use super::super::test_multiplex::TestMultiplex;
    use super::*;

    /// Pairs `peer` as a receiver of `origin`'s inbox and waits until it is online and has had its first state.
    async fn ready_pair(net: &TestMultiplex, origin: &str, peer: &str) {
        net.pair(origin, peer).await;
        net.settle_until(|| {
            net.nodes[peer]
                .host
                .remote
                .lock()
                .unwrap()
                .iter()
                .any(|(id, t, v)| id == &net.nodes[origin].mac_id && t == "online" && v == true)
        })
        .await;
        tokio::time::sleep(SECOND).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_receiving_mac_gets_the_marks_of_the_origin_and_follows_its_changes() {
        let net = TestMultiplex::new(&["origin", "peer"]).await;
        let origin = &net.nodes["origin"];
        let peer = &net.nodes["peer"];
        origin
            .host
            .marks
            .lock()
            .unwrap()
            .push(entry("claude:s1", "F", "blue"));
        ready_pair(&net, "origin", "peer").await;
        let first = peer.host.remote_values(t::MARKS_STATE);
        let first = first.last().expect("the first state arrives with the sync");
        assert_eq!(first["marks"][0]["key"], "claude:s1");
        assert_eq!(first["marks"][0]["glyph"], "F");

        origin
            .host
            .marks
            .lock()
            .unwrap()
            .push(entry("codex:s2", "i:rocket", "teal"));
        net.settle_until(|| {
            peer.host
                .remote_values(t::MARKS_STATE)
                .last()
                .is_some_and(|state| state["marks"].as_array().is_some_and(|m| m.len() == 2))
        })
        .await;
        let states = peer.host.remote_values(t::MARKS_STATE);
        assert!(
            states.last().unwrap()["rev"].as_u64() > first["rev"].as_u64(),
            "the revision moves on with the change"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_receiving_mac_edits_a_mark_and_a_title_on_the_origin() {
        let net = TestMultiplex::new(&["origin", "peer"]).await;
        ready_pair(&net, "origin", "peer").await;
        let origin = &net.nodes["origin"];
        let peer = &net.nodes["peer"];

        net.mac("peer")
            .remote_send(
                &origin.mac_id,
                &set_mark("m1", "claude:s1", Some(mark("F", "blue", "前端"))),
            )
            .await
            .unwrap();
        net.settle_until(|| !peer.host.remote_values(t::SESSION_EDIT_RESULT).is_empty())
            .await;
        let result = &peer.host.remote_values(t::SESSION_EDIT_RESULT)[0];
        assert_eq!(result["ok"], true);
        assert_eq!(result["mark"]["label"], "前端");
        assert_eq!(origin.host.session_edits.lock().unwrap().len(), 1);
        // The change comes back as the next state, the way it does for every other receiver.
        net.settle_until(|| {
            peer.host
                .remote_values(t::MARKS_STATE)
                .last()
                .is_some_and(|state| state["marks"][0]["key"] == "claude:s1")
        })
        .await;

        net.mac("peer")
            .remote_send(
                &origin.mac_id,
                &set_title("m2", "claude:s1", "Release plan"),
            )
            .await
            .unwrap();
        net.settle_until(|| peer.host.remote_values(t::SESSION_EDIT_RESULT).len() == 2)
            .await;
        let result = &peer.host.remote_values(t::SESSION_EDIT_RESULT)[1];
        assert_eq!(result["title"]["title"], "Release plan");
    }

    #[tokio::test(start_paused = true)]
    async fn an_origin_that_predates_marks_sends_no_state_and_refuses_the_edit() {
        let net = TestMultiplex::new(&["origin", "peer"]).await;
        net.nodes["origin"]
            .host
            .marks_supported
            .store(false, Ordering::SeqCst);
        ready_pair(&net, "origin", "peer").await;
        let origin = &net.nodes["origin"];
        let peer = &net.nodes["peer"];
        assert!(peer.host.remote_values(t::MARKS_STATE).is_empty());

        net.mac("peer")
            .remote_send(
                &origin.mac_id,
                &set_mark("m1", "claude:s1", Some(mark("F", "blue", ""))),
            )
            .await
            .unwrap();
        net.settle_until(|| !peer.host.remote_values("error").is_empty())
            .await;
        assert_eq!(
            peer.host.remote_values("error")[0]["reason"],
            "unsupported_type"
        );
        assert!(origin.host.session_edits.lock().unwrap().is_empty());
    }
}
