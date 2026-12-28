use std::time::Duration;

use super::requests::{DeliverRequest, Resolution, Sink};
use super::testkit::*;
use super::*;
use crate::ios::envelope::{self, Scope};
use crate::ios::wire::{self, t, AnswerItem, PushPlain};

const SECOND: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)]
async fn explicit_dev_relay_pushes_at_once_without_accelerating_daily_requests() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "daily");
    let (mut ask, view) = sample_ask("dev");
    let root = std::path::PathBuf::from("/fixture/worktree");
    Arc::make_mut(&mut ask).message.development = Some(Box::new(
        crate::development::verification::VerificationInfo {
            id: uuid::Uuid::new_v4().to_string(),
            worktree: root.clone(),
            delivery: crate::development::verification::Delivery::Remote,
            relay: true,
            local_popup: false,
            test_profile: None,
            diagnostics: None,
            build: crate::development::build::BuildInfo {
                version: 1,
                worktree: root.clone(),
                binary: root.join("AskHuman"),
                source_fingerprint: "source".into(),
                binary_fingerprint: "binary".into(),
                git_commit: None,
                created_at_ms: 0,
            },
        },
    ));
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    tokio::time::sleep(SECOND).await;
    assert_eq!(
        fx.pusher.count(),
        1,
        "only the Dev relay bypasses the idle delay"
    );
    tokio::time::sleep(SECOND).await;
    assert_eq!(fx.pusher.count(), 1, "the daily question keeps waiting");
}

#[tokio::test(start_paused = true)]
async fn parallel_dev_relay_waits_for_mac_idle_before_pushing() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    let (mut ask, view) = sample_ask("dev-parallel");
    let root = std::path::PathBuf::from("/fixture/worktree");
    Arc::make_mut(&mut ask).message.development = Some(Box::new(
        crate::development::verification::VerificationInfo {
            id: uuid::Uuid::new_v4().to_string(),
            worktree: root.clone(),
            delivery: crate::development::verification::Delivery::Local,
            relay: true,
            local_popup: true,
            test_profile: None,
            diagnostics: None,
            build: crate::development::build::BuildInfo {
                version: 1,
                worktree: root.clone(),
                binary: root.join("AskHuman"),
                source_fingerprint: "source".into(),
                binary_fingerprint: "binary".into(),
                git_commit: None,
                created_at_ms: 0,
            },
        },
    ));
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    tokio::time::sleep(14 * MINUTE).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "a parallel Dev popup + relay must wait for the normal Mac idle policy"
    );

    // The request is already in the phone's inbox if the user opens the app early.
    phone.clear_queue();
    phone.set_presence(true, true).await;
    phone.hello().await;
    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    assert_eq!(inbox.items.len(), 1);
    assert_eq!(inbox.items[0].id, "dev-parallel");

    // Once the phone goes back to background and Mac idle reaches alertAfterSecs, the push fires.
    phone.set_presence(true, false).await;
    tokio::time::sleep(2 * MINUTE).await;
    assert_eq!(
        fx.pusher.count(),
        1,
        "after Mac idle exceeds alertAfterSecs, the parallel Dev relay pushes"
    );
    assert_eq!(fx.pusher.last().unwrap().collapse_id, "rq-dev-parallel");
}

// The iOS card's test question (docs/specs/ios-setup-experience.md §9) exists to prove the push, so
// it cannot wait for the Mac to be idle.
#[tokio::test(start_paused = true)]
async fn a_setup_check_pushes_at_once_without_accelerating_daily_requests() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "daily");
    let (mut ask, view) = sample_ask("probe");
    Arc::make_mut(&mut ask).setup_probe = true;
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    tokio::time::sleep(SECOND).await;
    assert_eq!(
        fx.pusher.count(),
        1,
        "only the setup check bypasses the idle delay"
    );
    assert_eq!(fx.pusher.last().unwrap().collapse_id, "rq-probe");
    tokio::time::sleep(SECOND).await;
    assert_eq!(fx.pusher.count(), 1, "the daily question keeps waiting");
}

fn answer(client_msg_id: &str, request_id: &str, answers: Vec<AnswerItem>) -> wire::AnswerSubmit {
    wire::AnswerSubmit {
        client_msg_id: client_msg_id.into(),
        request_id: request_id.into(),
        action: "send".into(),
        answers,
        todo_ids: Vec::new(),
        directive: None,
        annotations: Vec::new(),
        attachment_annotations: Vec::new(),
        wake: false,
    }
}

fn item(q: usize, sel: &[usize], text: Option<&str>) -> AnswerItem {
    AnswerItem {
        q,
        sel: sel.to_vec(),
        text: text.map(str::to_string),
        images: Vec::new(),
        files: Vec::new(),
    }
}

fn deliver_ask(fx: &Fixture, id: &str) -> Arc<FakeAsk> {
    let (ask, view) = sample_ask(id);
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    sink
}

fn deliver_note(fx: &Fixture, id: &str, size: usize) -> Arc<FakeAsk> {
    let (mut ask, mut view) = sample_ask(id);
    let original = Arc::make_mut(&mut ask);
    original.r#async = true;
    // The daemon never marks a note annotatable (a phone from before notes would write on the fallback form).
    original.annotatable = false;
    original.select_only = true;
    original.single = true;
    original.questions = vec![crate::models::Question::new(
        String::new(),
        vec![crate::models::OptionItem::new("Received", false)],
    )];
    let display = view.ask.as_mut().unwrap();
    display.r#async = true;
    display.annotatable = false;
    display.select_only = true;
    display.single = true;
    display.message.text = "n".repeat(size);
    display.questions = vec![wire::QuestionView {
        text: String::new(),
        options: vec![wire::OptionView {
            text: "Received".into(),
            recommended: false,
            todo: false,
        }],
    }];
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    sink
}

fn note_batch(ids: &[&str]) -> wire::NoteAckBatch {
    wire::NoteAckBatch {
        client_msg_id: "nb1".into(),
        request_ids: ids.iter().map(|id| (*id).into()).collect(),
    }
}

fn batch_item(id: &str, status: &str, reason: Option<&str>) -> wire::NoteAckBatchItem {
    wire::NoteAckBatchItem {
        request_id: id.into(),
        status: status.into(),
        reason: reason.map(str::to_owned),
    }
}

async fn delivered_rev(phone: &mut TestPhone, ids: &[&str]) -> u64 {
    let mut rev = 0;
    for id in ids {
        let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
        assert_eq!(new.request.id, *id);
        rev = new.rev;
    }
    rev
}

async fn fresh_inbox(phone: &mut TestPhone) -> wire::InboxSnapshot {
    phone.clear_queue();
    phone.hello().await;
    phone.recv_body(t::INBOX_SNAPSHOT).await
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_settles_multiple_notes_in_one_reply_skips_submitter_resolved_notifies_other_phone_and_clears_push(
) {
    let fx = Fixture::new().await;
    let mut phone1 = fx.pair_phone().await;
    phone1.set_presence(true, false).await;
    let mut phone2 = fx.live_phone().await;
    let first = deliver_note(&fx, "n1", 12);
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);
    assert_eq!(open_push(&phone1, &fx.pusher.last().unwrap())["rid"], "n1");

    phone1.set_presence(true, true).await;
    assert!(phone1.hello().await.caps.batch_note_ack);
    phone1.recv(t::INBOX_SNAPSHOT).await;
    let sinks = [
        first,
        deliver_note(&fx, "n2", 12),
        deliver_note(&fx, "n3", 12),
    ];
    let initial_rev = delivered_rev(&mut phone1, &["n2", "n3"]).await;
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 3);
    let name = fx
        .gateway
        .state()
        .await
        .unwrap()
        .phones
        .into_iter()
        .find(|p| p.phone_id == phone1.phone_id)
        .unwrap()
        .name;
    let ids = ["n1", "n2", "n3"];
    phone1.send(&note_batch(&ids)).await;
    let ack: wire::NoteAckBatchAck = phone1.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(ack.client_msg_id, "nb1");
    assert_eq!(ack.results, ids.map(|id| batch_item(id, "accepted", None)));
    assert_eq!(ack.rev, Some(initial_rev + 3));
    for (index, id) in ids.into_iter().enumerate() {
        let resolved: wire::RequestResolved = phone2.recv_body(t::REQUEST_RESOLVED).await;
        assert_eq!(resolved.request_id, id);
        assert_eq!(resolved.how, "answeredElsewhere");
        assert_eq!(resolved.by.as_deref(), Some(name.as_str()));
        assert_eq!(resolved.rev, initial_rev + index as u64 + 1);
    }
    fx.settle().await;
    assert!(!phone1.gets(t::REQUEST_RESOLVED, Duration::ZERO).await);
    assert!(!phone1.gets(t::NOTE_ACK_BATCH_ACK, Duration::ZERO).await);
    assert!(!phone2.gets(t::REQUEST_RESOLVED, Duration::ZERO).await);
    assert_eq!(fx.pusher.count(), 2);
    let push = fx.pusher.last().unwrap();
    assert_eq!(push.kind, "replace");
    assert_eq!(push.loc_key, "PUSH_RESOLVED");
    assert_eq!(push.collapse_id, "rq-n1");
    assert_eq!(open_push(&phone1, &push)["k"], "resolved");
    assert!(fx.host.note_routes.lock().unwrap().is_empty());
    for sink in sinks {
        let results = sink.results.lock().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].answers.len(), 1);
        assert_eq!(results[0].answers[0].selected_options, ["Received"]);
        assert!(results[0].answers[0].user_input.is_none());
        assert!(results[0].annotations.is_empty());
        assert!(results[0].attachment_annotations.is_empty());
        assert_eq!(*sink.note_replies.lock().unwrap(), [None]);
    }
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_handles_mixed_outcomes_and_rejects_non_notes() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let pending = deliver_note(&fx, "n1", 12);
    let resolved = deliver_note(&fx, "n2", 12);
    fx.gateway
        .resolve_and_wait("n2", Resolution::AnsweredElsewhere("Popup".into()))
        .await;
    let question = deliver_ask(&fx, "q4");
    let initial_rev = delivered_rev(&mut phone, &["n1", "n2", "q4"]).await;
    phone.send(&note_batch(&["n1", "n2", "n3", "q4"])).await;
    let ack: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(ack.client_msg_id, "nb1");
    assert_eq!(
        ack.results,
        [
            batch_item("n1", "accepted", None),
            batch_item("n2", "lost", Some("Popup")),
            batch_item("n3", "expired", None),
            batch_item("q4", "invalid", Some("not a note")),
        ]
    );
    assert_eq!(ack.rev, Some(initial_rev + 1));
    assert_eq!(pending.results.lock().unwrap().len(), 1);
    assert!(resolved.results.lock().unwrap().is_empty());
    assert!(question.results.lock().unwrap().is_empty());
    let remaining = fresh_inbox(&mut phone).await;
    assert_eq!(remaining.items.len(), 1);
    assert_eq!(remaining.items[0].id, "q4");
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_journal_replay_and_conflict() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sinks = ["n1", "n2"].map(|id| deliver_note(&fx, id, 12));
    let third = deliver_note(&fx, "n3", 12);
    let initial_rev = delivered_rev(&mut phone, &["n1", "n2", "n3"]).await;
    let batch = note_batch(&["n1", "n2"]);
    phone.send(&batch).await;
    let ack: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(
        ack.results,
        ["n1", "n2"].map(|id| batch_item(id, "accepted", None))
    );
    assert_eq!(ack.rev, Some(initial_rev + 2));
    phone.send(&batch).await;
    let replay: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(replay.client_msg_id, ack.client_msg_id);
    assert_eq!(replay.results, ack.results);
    assert_eq!(replay.rev, None);
    phone.send(&note_batch(&["n1", "n3"])).await;
    let conflict: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(conflict.client_msg_id, batch.client_msg_id);
    assert_eq!(
        conflict.results,
        ["n1", "n3"].map(|id| batch_item(id, "invalid", Some("conflict")))
    );
    assert_eq!(conflict.rev, None);
    assert_eq!(fresh_inbox(&mut phone).await.rev, initial_rev + 2);
    for sink in sinks {
        assert_eq!(sink.results.lock().unwrap().len(), 1);
    }
    assert!(third.results.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_recovers_after_mid_batch_restart_via_submission_receipt() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    // The first note was committed before the batch journal was finished.
    // A different submission already used the third note's receipt ID.
    for (id, text) in [("n1", None), ("n3", Some("different reply"))] {
        let submit = answer(&format!("nb1:{id}"), id, vec![item(0, &[0], text)]);
        let receipt = wire::AnswerAck {
            client_msg_id: submit.client_msg_id.clone(),
            request_id: id.into(),
            status: "accepted".into(),
            reason: None,
        };
        fx.host.submission_receipts.lock().unwrap().insert(
            (phone.phone_id.clone(), receipt.client_msg_id.clone()),
            (
                super::requests::answer_hash(&submit),
                crate::ios::store::JournalResult {
                    msg_type: t::ANSWER_ACK.into(),
                    body: receipt.to_value(),
                },
            ),
        );
    }
    let second = deliver_note(&fx, "n2", 12);
    let third = deliver_note(&fx, "n3", 12);
    let initial_rev = delivered_rev(&mut phone, &["n2", "n3"]).await;
    phone.send(&note_batch(&["n1", "n2", "n3"])).await;
    let ack: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(
        ack.results,
        [
            batch_item("n1", "accepted", None),
            batch_item("n2", "accepted", None),
            batch_item("n3", "invalid", Some("conflict")),
        ]
    );
    assert_eq!(ack.rev, None);
    assert_eq!(second.results.lock().unwrap().len(), 1);
    assert!(third.results.lock().unwrap().is_empty());
    assert_eq!(fresh_inbox(&mut phone).await.rev, initial_rev + 1);
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_journal_replay_across_epochs_omits_the_old_revision() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let old: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    let batch = note_batch(&["n1", "n2"]);
    for id in &batch.request_ids {
        deliver_note(&fx, id, 12);
    }
    delivered_rev(&mut phone, &["n1", "n2"]).await;
    phone.send(&batch).await;
    let ack: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(ack.rev, Some(4));
    assert_eq!(
        ack.results,
        ["n1", "n2"].map(|id| batch_item(id, "accepted", None))
    );

    let fx = fx.restart().await;
    phone.set_presence(true, true).await;
    assert_ne!(phone.hello().await.epoch, old.epoch);
    deliver_ask(&fx, "q1");
    deliver_ask(&fx, "q2");
    assert_eq!(delivered_rev(&mut phone, &["q1", "q2"]).await, 2);
    phone.send(&batch).await;
    let replay: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(replay.results, ack.results);
    assert_eq!(replay.rev, None);
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 2);
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_ack_precedes_other_phones_resolved_frames() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let mut others = [fx.live_phone().await, fx.live_phone().await];
    let ids = [
        "n1", "n2", "n3", "n4", "n5", "n6", "n7", "n8", "n9", "n10", "n11", "n12",
    ];
    for id in ids {
        deliver_note(&fx, id, 12);
    }
    let initial_rev = delivered_rev(&mut phone, &ids).await;
    for other in &mut others {
        assert_eq!(delivered_rev(other, &ids).await, initial_rev);
    }

    fx.broker.record_trace();
    phone.send(&note_batch(&ids)).await;
    let ack: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(ack.rev, Some(initial_rev + ids.len() as u64));
    let first_downlink = fx
        .broker
        .trace()
        .into_iter()
        .map(|(topic, _)| topic)
        .find(|topic| topic.starts_with(&wire::topic_down(USER, "")));
    assert_eq!(
        first_downlink,
        Some(wire::topic_down(USER, &phone.phone_id))
    );
    for (index, id) in ids.into_iter().enumerate() {
        for other in &mut others {
            let resolved: wire::RequestResolved = other.recv_body(t::REQUEST_RESOLVED).await;
            assert_eq!(resolved.request_id, id);
            assert_eq!(resolved.rev, initial_rev + index as u64 + 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_next_chunk_and_answer_ack_pass_other_phones_backlog() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let mut others = [fx.live_phone().await, fx.live_phone().await];
    let first = ["n1", "n2", "n3", "n4", "n5", "n6", "n7", "n8"];
    for id in first.into_iter().chain(["n9"]) {
        deliver_note(&fx, id, 12);
    }
    deliver_ask(&fx, "q1");
    let ids = [first.as_slice(), &["n9", "q1"]].concat();
    let initial_rev = delivered_rev(&mut phone, &ids).await;
    for other in &mut others {
        assert_eq!(delivered_rev(other, &ids).await, initial_rev);
    }

    fx.broker.record_trace();
    phone.send(&note_batch(&first)).await;
    let ack: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(ack.rev, Some(initial_rev + 8));
    phone
        .send(&wire::NoteAckBatch {
            client_msg_id: "nb2".into(),
            request_ids: vec!["n9".into()],
        })
        .await;
    phone
        .send(&answer("a1", "q1", vec![item(0, &[0], None)]))
        .await;
    let second: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(second.client_msg_id, "nb2");
    assert_eq!(second.rev, Some(initial_rev + 9));
    let answer_ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(answer_ack.status, "accepted");

    // Both acknowledgements arrived before either peer finished the first chunk.
    let trace = fx.broker.trace();
    for other in &others {
        let topic = wire::topic_down(USER, &other.phone_id);
        assert!(trace.iter().filter(|(target, _)| target == &topic).count() < first.len());
    }
    for (index, id) in ids.into_iter().enumerate() {
        for other in &mut others {
            let resolved: wire::RequestResolved = other.recv_body(t::REQUEST_RESOLVED).await;
            assert_eq!(resolved.request_id, id);
            assert_eq!(resolved.rev, initial_rev + index as u64 + 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_retries_an_unavailable_note_without_deciding_a_confirmation() {
    use std::sync::atomic::Ordering;

    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let note = deliver_note(&fx, "n1", 12);
    let confirm = deliver_confirm(&fx, "c1", 60_000);
    let initial_rev = delivered_rev(&mut phone, &["n1", "c1"]).await;
    let batch = note_batch(&["n1", "c1"]);
    note.unavailable.store(true, Ordering::SeqCst);
    phone.send(&batch).await;
    let ack: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    let invalid = batch_item("c1", "invalid", Some("not a note"));
    assert_eq!(
        ack.results,
        [batch_item("n1", "retry", None), invalid.clone()]
    );
    assert_eq!(ack.rev, None);

    note.unavailable.store(false, Ordering::SeqCst);
    phone.send(&batch).await;
    let retry: wire::NoteAckBatchAck = phone.recv_body(t::NOTE_ACK_BATCH_ACK).await;
    assert_eq!(retry.results, [batch_item("n1", "accepted", None), invalid]);
    assert_eq!(retry.rev, Some(initial_rev + 1));
    assert_eq!(note.results.lock().unwrap().len(), 1);
    assert!(confirm.decisions.lock().unwrap().is_empty());
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);
}

#[tokio::test(start_paused = true)]
async fn note_ack_batch_rejects_empty_duplicate_and_oversized_batches() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let note = deliver_note(&fx, "n1", 12);
    assert_eq!(wire::MAX_NOTE_ACK_BATCH, 64);
    for (id, request_ids) in [
        ("", vec!["n1".into()]),
        ("empty", vec![]),
        ("duplicate", vec!["n1".into(), "n1".into()]),
        (
            "oversized",
            (1..=wire::MAX_NOTE_ACK_BATCH + 1)
                .map(|i| format!("n{i}"))
                .collect(),
        ),
    ] {
        phone
            .send(&wire::NoteAckBatch {
                client_msg_id: id.into(),
                request_ids,
            })
            .await;
        let error: wire::ErrorBody = phone.recv_body(t::ERROR).await;
        assert_eq!(error.code, "bad_request", "{id}");
    }
    assert!(note.results.lock().unwrap().is_empty());
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);
}

#[tokio::test(start_paused = true)]
async fn notes_get_fresh_live_modes_without_changing_content_or_ordinary_views() {
    use crate::models::ReplyMode::{Interject, Wake};
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    assert!(phone.hello().await.caps.notes);
    phone.clear_queue();
    deliver_ask(&fx, "ordinary");
    let ordinary = phone.recv(t::REQUEST_NEW).await.b["request"].clone();
    assert!(ordinary["ask"].get("async").is_none());
    assert!(ordinary["ask"].get("replyMode").is_none());
    for _ in 0..2 {
        phone
            .send(&wire::RequestGet {
                request_id: "ordinary".into(),
            })
            .await;
        assert_eq!(phone.recv(t::REQUEST_FULL).await.b["request"], ordinary);
    }

    fx.host
        .note_modes
        .lock()
        .unwrap()
        .insert("note".into(), Wake);
    deliver_note(&fx, "note", wire::INLINE_REQUEST_BYTES + 10);
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert!(!new.full);
    assert!(new.request.ask.as_ref().unwrap().r#async);
    assert_eq!(new.request.ask.unwrap().reply_mode, Some(Wake));
    let hash = new.request.content_hash;
    for mode in [Interject, Wake] {
        fx.host
            .note_modes
            .lock()
            .unwrap()
            .insert("note".into(), mode);
        assert!(!phone.gets(t::REQUEST_NEW, Duration::from_millis(50)).await);
        phone
            .send(&wire::RequestGet {
                request_id: "note".into(),
            })
            .await;
        let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
        assert_eq!(full.request.content_hash, hash);
        let ask = full.request.ask.unwrap();
        assert!(ask.r#async && ask.select_only && ask.single && !ask.annotatable);
        assert_eq!(ask.reply_mode, Some(mode));
        assert_eq!(ask.questions[0].options[0].text, "Received");
    }
    phone.clear_queue();
    phone.hello().await;
    let snapshot = phone.recv(t::INBOX_SNAPSHOT).await.b;
    let note = snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "note")
        .unwrap();
    assert_eq!(note["contentHash"], hash);
    assert!(note.get("ask").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_legacy_received_answer_acknowledges_the_note_without_a_reply() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_note(&fx, "note", 12);
    let new = phone.recv(t::REQUEST_NEW).await.b;
    assert_eq!(new["request"]["ask"]["async"], true);
    assert_eq!(new["request"]["ask"]["replyMode"], "off");
    let received = answer("ack", "note", vec![item(0, &[0], None)]);
    assert!(received.to_value().get("wake").is_none());
    phone.send(&received).await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
    assert_eq!(
        sink.results.lock().unwrap()[0].answers[0].selected_options,
        ["Received"]
    );
    assert_eq!(*sink.note_replies.lock().unwrap(), [None]);
    assert_eq!(sink.receipts.lock().unwrap()[0].result.body, ack.to_value());
    let routes = fx.host.note_routes.lock().unwrap();
    assert_eq!(routes.len(), 1);
    assert!(!routes[0].2);
    assert!(routes[0].1.answers[0].user_input.is_none());
}

#[tokio::test(start_paused = true)]
async fn note_rejections_finish_the_journal_without_closing_the_card() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_note(&fx, "note", 12);
    phone.recv(t::REQUEST_NEW).await;
    for (index, (wake, reason)) in [
        (false, "needsWake"),
        (false, "unavailable"),
        (true, "The native channel refused the message."),
        (true, "Delivery could not be confirmed."),
    ]
    .into_iter()
    .enumerate()
    {
        *fx.host.note_route.lock().unwrap() = Err(reason.into());
        let mut reply = answer(
            &format!("reply-{index}"),
            "note",
            vec![item(0, &[], Some("reply"))],
        );
        reply.wake = wake;
        for _ in 0..2 {
            phone.send(&reply).await;
            let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
            assert_eq!(ack.status, "invalid");
            assert_eq!(ack.reason.as_deref(), Some(reason));
        }
        assert_eq!(fx.host.note_routes.lock().unwrap().len(), index + 1);
        assert_eq!(fx.host.note_routes.lock().unwrap()[index].2, wake);
        assert!(sink.results.lock().unwrap().is_empty());
        phone
            .send(&wire::RequestGet {
                request_id: "note".into(),
            })
            .await;
        assert_eq!(
            phone
                .recv_body::<wire::RequestFull>(t::REQUEST_FULL)
                .await
                .request
                .id,
            "note"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_routed_reply_commits_its_route_once_and_leaves_the_actor_responsive() {
    use crate::daemon::recovery::{RequestContext, Store};
    use crate::history::{NoteDelivery, NoteReply};
    for delivery in [NoteDelivery::Interject, NoteDelivery::Wake] {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone().await;
        let sink = deliver_note(&fx, "note", 12);
        let store = Store::open(&fx.dir.path().join("recovery.sqlite3")).unwrap();
        let context = RequestContext::new(Arc::new(store), "note".into(), false);
        *sink.recovery.lock().unwrap() = Some(context.clone());
        phone.recv(t::REQUEST_NEW).await;
        let routed = NoteReply {
            delivery,
            text: "Follow-up".into(),
            attachments: Vec::new(),
            annotations: vec![note("the passage", "why?")],
        };
        *fx.host.note_route.lock().unwrap() = Ok(Some(routed.clone()));
        fx.host.note_route_delay_ms.store(2_000, Ordering::SeqCst);
        // Wake consent may still result in an interjection if the Agent resumed before sending.
        let mut reply = answer("reply", "note", vec![item(0, &[], Some("Follow-up"))]);
        reply.annotations = routed.annotations.clone();
        reply.wake = true;
        phone.send(&reply).await;
        assert_eq!(fx.host.note_routes.lock().unwrap().len(), 1);
        phone.send(&reply).await;
        phone
            .send(&wire::RequestGet {
                request_id: "note".into(),
            })
            .await;
        phone.recv(t::REQUEST_FULL).await;
        assert!(!context.is_quiescent());
        assert!(sink.results.lock().unwrap().is_empty());
        assert_eq!(fx.host.note_routes.lock().unwrap().len(), 1);
        let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
        assert_eq!(ack.status, "accepted");
        assert!(context.is_quiescent());
        assert_eq!(*sink.note_replies.lock().unwrap(), [Some(routed)]);
        assert_eq!(sink.receipts.lock().unwrap()[0].result.body, ack.to_value());
        let replay = async {
            phone.send(&reply).await;
            phone.recv_body::<wire::AnswerAck>(t::ANSWER_ACK).await
        }
        .await;
        assert_eq!(replay, ack);
        let routes = fx.host.note_routes.lock().unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].0, "note");
        assert_eq!(routes[0].1.annotations, reply.annotations);
        assert!(routes[0].2);
    }
}

#[tokio::test(start_paused = true)]
async fn an_ordinary_select_only_request_still_rejects_text() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let (mut ask, mut view) = sample_ask("ordinary");
    Arc::make_mut(&mut ask).select_only = true;
    view.ask.as_mut().unwrap().select_only = true;
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&answer("c", "ordinary", vec![item(0, &[], Some("reply"))]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "invalid");
    assert_eq!(
        ack.reason.as_deref(),
        Some("this question accepts only the listed options")
    );
    assert!(sink.results.lock().unwrap().is_empty());
    assert!(fx.host.note_routes.lock().unwrap().is_empty());
}

fn deliver_confirm(fx: &Fixture, id: &str, ttl_ms: i64) -> Arc<FakeConfirm> {
    let sink = FakeConfirm::new();
    fx.gateway.deliver(DeliverRequest {
        view: sample_confirm(id, BASE_MS + ttl_ms),
        sink: Sink::Confirm(sink.clone()),
        ask: None,
        deadline_ms: Some(BASE_MS + ttl_ms),
        assets: Vec::new(),
    });
    sink
}

// ---------------------------------------------------------------- delivery

#[tokio::test(start_paused = true)]
async fn phone_answer_receipts_capture_the_display_name_and_platform() {
    for platform in [None, Some("android")] {
        let fx = Fixture::new().await;
        let mut phone = fx
            .live_phone_with(|p| p.platform = platform.map(str::to_owned))
            .await;
        fx.gateway.rename(&phone.phone_id, "Sample phone");
        let sink = deliver_ask(&fx, "attribution");
        phone.recv(t::REQUEST_NEW).await;
        phone
            .send(&answer(
                "answer",
                "attribution",
                vec![item(0, &[1], None), item(1, &[0], None)],
            ))
            .await;
        let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
        assert_eq!(ack.status, "accepted");
        let receipts = sink.receipts.lock().unwrap();
        let device = receipts[0].winner_device.as_ref().unwrap();
        assert_eq!(device.kind, "phone");
        assert_eq!(device.name, "Sample phone");
        assert_eq!(device.platform.as_deref(), Some(platform.unwrap_or("ios")));
    }
}

#[tokio::test(start_paused = true)]
async fn a_question_reaches_a_live_phone_and_the_answer_comes_back() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    let sink = deliver_ask(&fx, "req1");
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert!(new.full);
    assert_eq!(new.request.id, "req1");
    assert_eq!(new.request.content_hash.len(), 16);
    assert_eq!(new.rev, 1);
    phone
        .send(&wire::RequestAck {
            request_id: "req1".into(),
        })
        .await;

    phone
        .send(&answer(
            "c1",
            "req1",
            vec![item(0, &[1], Some("  because  ")), item(1, &[1, 0], None)],
        ))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(
        (ack.status.as_str(), ack.client_msg_id.as_str()),
        ("accepted", "c1")
    );

    {
        let results = sink.results.lock().unwrap();
        assert_eq!(results.len(), 1);
        let result = &results[0];
        assert_eq!(result.source_channel_id, "ios");
        assert!(matches!(result.action, crate::models::ChannelAction::Send));
        assert_eq!(result.answers[0].selected_options, ["production"]);
        assert_eq!(result.answers[0].user_input.as_deref(), Some("because"));
        assert_eq!(result.answers[1].selected_options, ["no", "yes"]);
        assert_eq!(result.answers[1].user_input, None);
    }

    let resolved: wire::RequestResolved = phone.recv_body(t::REQUEST_RESOLVED).await;
    assert_eq!(
        (resolved.request_id.as_str(), resolved.how.as_str()),
        ("req1", "answered")
    );
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 0);
    assert_eq!(
        fx.pusher.count(),
        0,
        "an acknowledged request needs no push"
    );
}

#[tokio::test(start_paused = true)]
async fn cancel_is_forwarded_as_a_cancel() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&wire::AnswerSubmit {
            client_msg_id: "c1".into(),
            request_id: "req1".into(),
            action: "cancel".into(),
            answers: Vec::new(),
            todo_ids: Vec::new(),
            directive: None,
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        })
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
    let results = sink.results.lock().unwrap();
    assert!(matches!(
        results[0].action,
        crate::models::ChannelAction::Cancel
    ));
    assert!(results[0].answers.is_empty());
}

#[tokio::test(start_paused = true)]
async fn losing_the_race_reports_who_won() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    sink.win.store(false, std::sync::atomic::Ordering::SeqCst);
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&answer("c1", "req1", vec![item(0, &[0], None)]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "lost");
    assert_eq!(ack.reason.as_deref(), Some("popup"));
    // The request stays pending until the daemon resolves it.
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);
}

#[tokio::test(start_paused = true)]
async fn the_phone_that_lost_to_another_phone_is_told_who_answered() {
    let fx = Fixture::new().await;
    let mut first = fx.live_phone().await;
    let mut second = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    first.recv(t::REQUEST_NEW).await;
    second.recv(t::REQUEST_NEW).await;

    first
        .send(&answer("c1", "req1", vec![item(0, &[0], None)]))
        .await;
    let ack: wire::AnswerAck = first.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");

    let winner: wire::RequestResolved = first.recv_body(t::REQUEST_RESOLVED).await;
    assert_eq!(winner.how, "answered");
    assert_eq!(winner.by, None);

    let loser: wire::RequestResolved = second.recv_body(t::REQUEST_RESOLVED).await;
    assert_eq!(loser.how, "answeredElsewhere");
    let winner_name = fx
        .gateway
        .state()
        .await
        .unwrap()
        .phones
        .iter()
        .find(|p| p.phone_id == first.phone_id)
        .map(|p| p.name.clone())
        .unwrap();
    assert_eq!(loser.by.as_deref(), Some(winner_name.as_str()));

    // Asking again later gives each phone the same account of what happened.
    second
        .send(&wire::RequestGet {
            request_id: "req1".into(),
        })
        .await;
    let again: wire::RequestResolved = second.recv_body(t::REQUEST_RESOLVED).await;
    assert_eq!(again.how, "answeredElsewhere");
    first
        .send(&wire::RequestGet {
            request_id: "req1".into(),
        })
        .await;
    let own: wire::RequestResolved = first.recv_body(t::REQUEST_RESOLVED).await;
    assert_eq!(own.how, "answered");
}

#[tokio::test(start_paused = true)]
async fn invalid_answers_are_rejected_without_touching_the_request() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;

    let bad = [
        vec![item(5, &[], None)],                               // no such question
        vec![item(0, &[9], None)],                              // no such option
        vec![item(0, &[0, 0], None)],                           // duplicate option
        vec![item(0, &[], Some("a")), item(0, &[], Some("b"))], // question twice
    ];
    for (n, answers) in bad.into_iter().enumerate() {
        phone
            .send(&answer(&format!("bad{n}"), "req1", answers))
            .await;
        let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
        assert_eq!(ack.status, "invalid", "case {n}");
        assert!(ack.reason.is_some());
    }
    assert!(sink.results.lock().unwrap().is_empty());
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);
}

#[tokio::test(start_paused = true)]
async fn answers_referencing_unknown_uploads_are_invalid() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    let mut with_image = item(0, &[], None);
    with_image.images = vec!["u1".into()];
    phone.send(&answer("c1", "req1", vec![with_image])).await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "invalid");
}

#[tokio::test(start_paused = true)]
async fn a_repeated_client_message_id_replays_the_first_ack() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;

    let submit = answer("c1", "req1", vec![item(0, &[0], None)]);
    phone.send(&submit).await;
    let first: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(first.status, "accepted");

    // The phone never saw the ack and retries (new message id, same client message id).
    phone.send(&submit).await;
    let second: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(second, first);
    assert_eq!(sink.results.lock().unwrap().len(), 1, "submitted once");

    // Same id with different content is a conflict.
    let other = answer("c1", "req1", vec![item(0, &[1], None)]);
    phone.send(&other).await;
    let conflict: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(conflict.status, "invalid");
    assert_eq!(conflict.reason.as_deref(), Some("conflict"));
}

fn note(quote: &str, text: &str) -> crate::annotations::UserAnnotation {
    crate::annotations::UserAnnotation {
        quote: quote.into(),
        note: text.into(),
    }
}

/// Notes written on the message ride along with the answer into the result (the coordinator
/// cleans them where the answer wins); a cancellation takes none with it.
#[tokio::test(start_paused = true)]
async fn notes_on_the_message_travel_with_the_answer_but_not_with_a_cancel() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;

    let mut with_notes = answer("c1", "req1", vec![item(0, &[1], None)]);
    with_notes.annotations = vec![note("the passage", "why?"), note("another", "and this?")];
    phone.send(&with_notes).await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
    {
        let results = sink.results.lock().unwrap();
        assert_eq!(
            results[0].annotations,
            vec![note("the passage", "why?"), note("another", "and this?")]
        );
    }

    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&wire::AnswerSubmit {
            client_msg_id: "c1".into(),
            request_id: "req1".into(),
            action: "cancel".into(),
            answers: Vec::new(),
            todo_ids: Vec::new(),
            directive: None,
            annotations: vec![note("the passage", "why?")],
            attachment_annotations: Vec::new(),
            wake: false,
        })
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
    assert!(sink.results.lock().unwrap()[0].annotations.is_empty());
}

/// A retry with the same notes replays; the same message id with other notes is a conflict.
#[tokio::test(start_paused = true)]
async fn the_notes_are_part_of_what_a_repeated_message_id_must_match() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;

    let mut submit = answer("c1", "req1", vec![item(0, &[0], None)]);
    submit.annotations = vec![note("the passage", "why?")];
    phone.send(&submit).await;
    let first: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(first.status, "accepted");
    phone.send(&submit).await;
    let second: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(second, first);
    assert_eq!(sink.results.lock().unwrap().len(), 1, "submitted once");

    let mut other = submit.clone();
    other.annotations = vec![note("the passage", "something else")];
    phone.send(&other).await;
    let conflict: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(conflict.status, "invalid");
    assert_eq!(conflict.reason.as_deref(), Some("conflict"));

    // Dropping the notes is a different body as well.
    let mut none = submit.clone();
    none.annotations = Vec::new();
    phone.send(&none).await;
    let conflict: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(conflict.reason.as_deref(), Some("conflict"));
}

#[tokio::test(start_paused = true)]
async fn the_mac_announces_that_it_takes_notes_on_the_message() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, true).await;
    let hello = phone.hello().await;
    assert!(hello.caps.annotations);
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_a_gateway_restart_still_gets_the_original_ack() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    let submit = answer("c1", "req1", vec![item(0, &[0], None)]);
    phone.send(&submit).await;
    let first: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(first.status, "accepted");

    let fx = fx.restart().await;
    phone.set_presence(true, true).await;
    phone.hello().await;
    phone.clear_queue();
    phone.send(&submit).await;
    let replay: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(replay, first);
    assert_eq!(sink.results.lock().unwrap().len(), 1);
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 0);
}

#[tokio::test(start_paused = true)]
async fn answers_to_finished_requests_say_why_they_came_too_late() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "gone");
    deliver_ask(&fx, "late");
    phone.recv(t::REQUEST_NEW).await;
    phone.recv(t::REQUEST_NEW).await;
    fx.gateway
        .resolve_and_wait("gone", Resolution::AnsweredElsewhere("Feishu".into()))
        .await;
    let resolved: wire::RequestResolved = phone.recv_body(t::REQUEST_RESOLVED).await;
    assert_eq!(resolved.how, "answeredElsewhere");
    assert_eq!(resolved.by.as_deref(), Some("Feishu"));

    phone
        .send(&answer("c1", "gone", vec![item(0, &[0], None)]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "lost");
    assert_eq!(ack.reason.as_deref(), Some("Feishu"));

    fx.gateway
        .resolve_and_wait("late", Resolution::Expired)
        .await;
    phone
        .send(&answer("c2", "late", vec![item(0, &[0], None)]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "expired");

    phone
        .send(&answer("c3", "never-heard-of", vec![item(0, &[0], None)]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "expired");
}

#[tokio::test(start_paused = true)]
async fn hello_lists_pending_requests_and_request_get_returns_the_full_content() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    deliver_ask(&fx, "req1");
    phone.set_presence(true, true).await;
    phone.hello().await;

    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    assert_eq!(inbox.items.len(), 1);
    let summary = &inbox.items[0];
    assert_eq!(summary.id, "req1");
    assert_eq!(summary.kind, "ask");
    assert_eq!(summary.preview, "Pick a deployment strategy");
    assert_eq!(summary.agent.label, "Codex");

    phone
        .send(&wire::RequestGet {
            request_id: "req1".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(full.request.content_hash, summary.content_hash);
    assert_eq!(full.request.ask.unwrap().questions.len(), 2);

    phone
        .send(&wire::RequestGet {
            request_id: "unknown".into(),
        })
        .await;
    let error: wire::ErrorBody = phone.recv_body(t::ERROR).await;
    assert_eq!(error.code, "not_found");
}

/// A report that opens with a title of two words is previewed by what it says, not by that title.
#[test]
fn the_preview_of_a_request_reads_past_a_short_first_line() {
    let (_, mut view) = sample_ask("p1");
    view.ask.as_mut().unwrap().message.text =
        "## 结论\n1. 标注过（已在 dev）：\n   在 SampleApp 的 dev 分支新增了入口".into();
    assert_eq!(
        requests::preview_of(&view),
        "结论 1. 标注过（已在 dev）： 在 SampleApp 的 dev 分支新增了入口"
    );
}

#[test]
fn the_preview_of_a_long_report_is_cut_after_the_limit() {
    let (_, mut view) = sample_ask("p2");
    view.ask.as_mut().unwrap().message.text = "0123456789\n".repeat(30);
    let preview = requests::preview_of(&view);
    assert_eq!(preview.chars().count(), wire::PUSH_PREVIEW_MAX_CHARS + 1);
    assert!(preview.starts_with("0123456789 0123456789 "), "{preview}");
    assert!(preview.ends_with('…'), "{preview}");
}

#[test]
fn a_message_without_words_is_previewed_by_the_first_question_that_has_some() {
    let (_, mut view) = sample_ask("p3");
    let ask = view.ask.as_mut().unwrap();
    ask.message.text = "---\n```\n```\n<br/>".into();
    ask.questions[0].text = "  ".into();
    ask.questions[1].text = "**Which** one?".into();
    assert_eq!(requests::preview_of(&view), "Which one?");

    view.ask.as_mut().unwrap().questions.clear();
    assert_eq!(requests::preview_of(&view), "");
}

#[test]
fn a_confirmation_is_previewed_by_its_summary_and_else_by_its_title() {
    let mut view = sample_confirm("p4", 0);
    view.confirm.as_mut().unwrap().detail.summary = "## Run\n`git status` in `/tmp/proj`".into();
    assert_eq!(requests::preview_of(&view), "Run git status in /tmp/proj");

    view.confirm.as_mut().unwrap().detail.summary = "  ".into();
    assert_eq!(requests::preview_of(&view), "Permission request");
}

#[tokio::test(start_paused = true)]
async fn large_requests_arrive_as_a_summary_first_and_huge_ones_are_truncated() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    let (ask, mut view) = sample_ask("big");
    view.ask.as_mut().unwrap().message.text = "x".repeat(200 * 1024);
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert!(!new.full, "too large to send inline");
    assert!(
        new.request
            .ask
            .as_ref()
            .unwrap()
            .message
            .text
            .chars()
            .count()
            <= 1_001
    );
    phone
        .send(&wire::RequestGet {
            request_id: "big".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(full.request.ask.unwrap().message.text.len(), 200 * 1024);
    assert!(!full.request.truncated);

    let (ask, mut view) = sample_ask("huge");
    view.ask.as_mut().unwrap().message.text = "y".repeat(2 * 1024 * 1024);
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&wire::RequestGet {
            request_id: "huge".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert!(full.request.truncated);
    assert!(full.request.ask.unwrap().message.text.len() < 500 * 1024);
}

// ---------------------------------------------------------------- session title

fn deliver_titled_ask(fx: &Fixture, id: &str, title: &str) -> Arc<FakeAsk> {
    let (ask, mut view) = sample_ask(id);
    view.session_title = Some(title.to_string());
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    sink
}

/// What the phone reads out of a push with its pairing key.
fn open_push(phone: &TestPhone, push: &wire::RelayPush) -> serde_json::Value {
    let keys = phone.keys.clone().unwrap();
    let plain = envelope::open(&keys.m2p, Scope::Push, &push.ah).unwrap();
    serde_json::from_slice(&plain).unwrap()
}

#[tokio::test(start_paused = true)]
async fn the_session_title_goes_with_the_request_to_a_live_phone() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    deliver_titled_ask(&fx, "req1", "Refactor the gateway");
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert_eq!(
        new.request.session_title.as_deref(),
        Some("Refactor the gateway")
    );
}

#[tokio::test(start_paused = true)]
async fn the_inbox_lists_a_request_with_its_session_title_and_the_full_view_agrees() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    deliver_titled_ask(&fx, "req1", "Refactor the gateway");
    deliver_ask(&fx, "req2");
    phone.set_presence(true, true).await;
    phone.hello().await;

    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    let titled = inbox.items.iter().find(|item| item.id == "req1").unwrap();
    let plain = inbox.items.iter().find(|item| item.id == "req2").unwrap();
    assert_eq!(
        titled.session_title.as_deref(),
        Some("Refactor the gateway")
    );
    assert_eq!(plain.session_title, None);

    phone
        .send(&wire::RequestGet {
            request_id: "req1".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(
        full.request.session_title.as_deref(),
        Some("Refactor the gateway")
    );
    assert_eq!(
        full.request.content_hash, titled.content_hash,
        "the summary describes this very view"
    );
}

#[tokio::test(start_paused = true)]
async fn the_phone_gets_the_same_literal_code_in_its_inbox_and_encrypted_push() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    phone.clear_queue();
    let (mut ask, mut view) = sample_ask("breaks");
    let message = "首页<br>Home `甲<br>乙` List<T>";
    Arc::make_mut(&mut ask).message.text = message.into();
    view.ask.as_mut().unwrap().message.text = message.into();
    let summary = requests::summarize(&view, 0);
    assert_eq!(summary.preview, "首页 Home 甲<br>乙 List<T>");
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    fx.settle().await;
    let push = fx.pusher.last().unwrap();
    assert_eq!(open_push(&phone, &push)["text"], summary.preview);
}

#[tokio::test(start_paused = true)]
async fn a_pushed_question_carries_the_session_title_cut_short() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    phone.clear_queue();

    deliver_titled_ask(&fx, "req1", "Refactor the gateway");
    fx.settle().await;
    let push = fx.pusher.last().unwrap();
    let plain = open_push(&phone, &push);
    assert_eq!(plain["session"], "Refactor the gateway");
    assert_eq!(plain["text"], "Pick a deployment strategy");
    let on_the_wire = serde_json::to_string(&push).unwrap();
    assert!(
        !on_the_wire.contains("Refactor"),
        "the relay sees ciphertext only"
    );

    // A title longer than a notification has room for is cut.
    let long = "word ".repeat(40);
    let long = long.trim();
    deliver_titled_ask(&fx, "req2", long);
    fx.settle().await;
    let plain = open_push(&phone, &fx.pusher.last().unwrap());
    let session = plain["session"].as_str().unwrap();
    assert_eq!(session.chars().count(), wire::PUSH_SESSION_MAX_CHARS + 1);
    assert!(session.ends_with('…'));
    assert!(long.starts_with(session.trim_end_matches('…')));
}

#[tokio::test(start_paused = true)]
async fn the_notification_that_replaces_a_pushed_question_keeps_its_title() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    phone.clear_queue();

    deliver_titled_ask(&fx, "req1", "Refactor the gateway");
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);
    // Another channel answers: the notification on the phone is replaced in place.
    fx.gateway
        .resolve_and_wait("req1", Resolution::AnsweredElsewhere("Popup".into()))
        .await;
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 2);
    let push = fx.pusher.last().unwrap();
    assert_eq!(push.kind, "replace");
    let plain = open_push(&phone, &push);
    assert_eq!(plain["k"], "resolved");
    assert_eq!(plain["session"], "Refactor the gateway");
}

#[tokio::test(start_paused = true)]
async fn a_question_without_a_session_title_says_nothing_of_one() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    phone.clear_queue();

    deliver_ask(&fx, "req1");
    fx.settle().await;
    let plain = open_push(&phone, &fx.pusher.last().unwrap());
    assert!(plain.get("session").is_none(), "{plain}");
}

// ---------------------------------------------------------------- session key

fn deliver_keyed_ask(fx: &Fixture, id: &str, key: &str) {
    let (ask, mut view) = sample_ask(id);
    view.agent_key = Some(key.to_string());
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
}

#[tokio::test(start_paused = true)]
async fn the_session_key_goes_with_a_request_to_a_live_phone_and_only_when_there_is_one() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.clear_queue();

    deliver_keyed_ask(&fx, "req1", "claude:s-1");
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert_eq!(new.request.agent_key.as_deref(), Some("claude:s-1"));

    deliver_ask(&fx, "req2");
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert_eq!(new.request.agent_key, None);

    // A request too large to go in one piece names its session in the light view too.
    let (ask, mut view) = sample_ask("big");
    view.agent_key = Some("claude:s-2".into());
    view.ask.as_mut().unwrap().message.text = "x".repeat(200 * 1024);
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert!(!new.full);
    assert_eq!(new.request.agent_key.as_deref(), Some("claude:s-2"));
}

#[tokio::test(start_paused = true)]
async fn the_full_view_keeps_the_session_key_and_the_summary_describes_that_very_view() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    deliver_keyed_ask(&fx, "req1", "codex:thread:7");
    deliver_ask(&fx, "req2");
    phone.set_presence(true, true).await;
    phone.hello().await;

    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    let keyed = inbox.items.iter().find(|item| item.id == "req1").unwrap();
    let plain = inbox.items.iter().find(|item| item.id == "req2").unwrap();

    phone
        .send(&wire::RequestGet {
            request_id: "req1".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(full.request.agent_key.as_deref(), Some("codex:thread:7"));
    assert_eq!(full.request.content_hash, keyed.content_hash);

    phone
        .send(&wire::RequestGet {
            request_id: "req2".into(),
        })
        .await;
    let full: wire::RequestFull = phone.recv_body(t::REQUEST_FULL).await;
    assert_eq!(full.request.agent_key, None);
    assert_eq!(full.request.content_hash, plain.content_hash);
    assert_ne!(
        keyed.content_hash, plain.content_hash,
        "the key is part of what the hash describes, so a phone that cached the old view fetches it again"
    );
}

// ---------------------------------------------------------------- push

#[tokio::test(start_paused = true)]
async fn note_alert_controls_the_push_envelope_without_changing_the_request_target() {
    let fx = Fixture::new().await;
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    for (id, alert, kind, plain_kind) in [
        ("quiet", false, "replace", "note"),
        ("loud", true, "alert", "ask"),
    ] {
        let (mut ask, mut view) = sample_ask(id);
        Arc::make_mut(&mut ask).r#async = true;
        Arc::make_mut(&mut ask).note_alert = alert;
        view.ask.as_mut().unwrap().r#async = true;
        view.note_alert = alert;
        assert_eq!(super::requests::summarize(&view, 0).note_alert, alert);
        fx.gateway.deliver(DeliverRequest {
            view,
            sink: Sink::Ask(FakeAsk::new()),
            ask: Some(ask),
            deadline_ms: None,
            assets: Vec::new(),
        });
        fx.settle().await;
        let push = fx.pusher.last().unwrap();
        assert_eq!(push.kind, kind);
        assert_eq!(push.loc_key, "PUSH_ASK");
        assert_eq!(push.collapse_id, format!("rq-{id}"));
        let bytes =
            envelope::open(&phone.keys.as_ref().unwrap().m2p, Scope::Push, &push.ah).unwrap();
        let plain: PushPlain = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(plain.k, plain_kind);
        assert!(!plain.requires_reply);
        assert_eq!(plain.rid.as_deref(), Some(id));
    }
}

#[tokio::test(start_paused = true)]
async fn a_phone_in_the_background_is_reached_by_push_only() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    phone.clear_queue();

    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);
    assert!(
        !phone.gets(t::REQUEST_NEW, SECOND).await,
        "no MQTT message for a background app"
    );

    let push = fx.pusher.last().unwrap();
    assert_eq!(push.handle, "handle-1");
    assert_eq!(push.kind, "alert");
    assert_eq!(push.loc_key, "PUSH_ASK");
    assert_eq!(push.collapse_id, "rq-req1");
    assert_eq!(push.thread_id, fx.mac_id);
    // The phone can read it with the pairing key; the relay can only see ciphertext.
    let keys = phone.keys.clone().unwrap();
    let plain = envelope::open(&keys.m2p, Scope::Push, &push.ah).unwrap();
    let plain: PushPlain = serde_json::from_slice(&plain).unwrap();
    assert_eq!(plain.k, "ask");
    assert!(plain.requires_reply);
    assert_eq!(plain.rid.as_deref(), Some("req1"));
    assert_eq!(plain.mac, "Test Mac");
    assert_eq!(plain.agent, "Codex");
    assert_eq!(plain.project, "proj");
    assert_eq!(plain.text, "Pick a deployment strategy");
    let wire_json = serde_json::to_string(&push).unwrap();
    assert!(!wire_json.contains("deployment"));
    assert!(!wire_json.contains("requiresReply"));
}

#[tokio::test(start_paused = true)]
async fn an_offline_phone_is_pushed_and_finds_the_request_when_it_returns() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);

    phone.set_presence(true, true).await;
    phone.hello().await;
    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    assert_eq!(inbox.items[0].id, "req1");
}

#[tokio::test(start_paused = true)]
async fn a_request_that_came_between_hello_and_the_foreground_presence_is_caught_up() {
    // The app says "foreground" only after its first sync. A request created before that was not
    // sent live (the phone is not live yet) and the hello snapshots predate it.
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, false).await;
    phone.hello().await;
    phone.clear_queue();

    deliver_ask(&fx, "req1");
    assert!(
        !phone.gets(t::REQUEST_NEW, SECOND).await,
        "the phone is not live yet"
    );

    phone.set_presence(true, true).await;
    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    assert_eq!(inbox.items.len(), 1);
    assert_eq!(inbox.items[0].id, "req1");

    // From then on the request stream is live: no second catch-up, deltas as usual.
    phone.clear_queue();
    deliver_ask(&fx, "req2");
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert_eq!(new.request.id, "req2");
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_says_foreground_again_without_a_change_is_not_sent_snapshots() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    // Let the one-off resync the Mac does a second after it connected come and go.
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    phone.clear_queue();
    // The retained presence arrives again (a Mac reconnecting to the broker sees it): the phone
    // was live all along, so nothing is repeated.
    phone.set_presence(true, true).await;
    assert!(!phone.gets(t::INBOX_SNAPSHOT, SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn the_push_fallback_fires_when_the_foreground_phone_does_not_acknowledge() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;

    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(fx.pusher.count(), 0);
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(
        fx.pusher.count(),
        1,
        "pushed once after three silent seconds"
    );
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(fx.pusher.count(), 1, "and only once");
}

#[tokio::test(start_paused = true)]
async fn an_acknowledgement_cancels_the_push_fallback() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&wire::RequestAck {
            request_id: "req1".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(fx.pusher.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn resolving_a_pushed_request_replaces_its_notification() {
    let fx = Fixture::new().await;
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);

    fx.gateway
        .resolve_and_wait("req1", Resolution::AnsweredElsewhere("Popup".into()))
        .await;
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 2);
    let push = fx.pusher.last().unwrap();
    assert_eq!(push.kind, "replace");
    assert_eq!(push.loc_key, "PUSH_RESOLVED");
    assert_eq!(
        push.collapse_id, "rq-req1",
        "same collapse id replaces the alert"
    );
    let keys = phone.keys.clone().unwrap();
    let plain: PushPlain =
        serde_json::from_slice(&envelope::open(&keys.m2p, Scope::Push, &push.ah).unwrap()).unwrap();
    assert_eq!(plain.k, "resolved");
}

#[tokio::test(start_paused = true)]
async fn a_dead_push_registration_is_marked_and_the_phone_is_told() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    *fx.pusher.outcome.lock().unwrap() = Some(crate::ios::push::PushOutcome::Gone);
    deliver_ask(&fx, "req1");
    fx.settle().await;

    let state = fx.gateway.state().await.unwrap();
    assert_eq!(state.phones[0].push.as_deref(), Some("gone"));
    let notice: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(notice.status, "gone");

    // No further pushes go to a dead registration.
    deliver_ask(&fx, "req2");
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);
}

// ---------------------------------------------------------------- push timing
//
// A question the phone is not looking at waits in its inbox; the push follows once the Mac has
// been idle for `alert_after_secs` (docs/specs/ios-alert-timing.md).

const MINUTE: Duration = Duration::from_secs(60);

#[tokio::test(start_paused = true)]
async fn a_background_phone_is_not_pushed_while_the_mac_is_in_use() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "req1");
    tokio::time::sleep(10 * MINUTE).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "the Mac has been idle for ten minutes only"
    );

    // Nothing is lost: the question is in the inbox the moment the phone looks.
    phone.clear_queue();
    phone.set_presence(true, true).await;
    phone.hello().await;
    let inbox: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    assert_eq!(inbox.items.len(), 1);
    assert_eq!(inbox.items[0].id, "req1");
    assert_eq!(fx.pusher.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_push_goes_out_once_the_mac_has_been_idle_long_enough_and_never_repeats() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "req1");

    tokio::time::sleep(14 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 0);
    tokio::time::sleep(2 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 1, "idle for sixteen minutes by now");
    let push = fx.pusher.last().unwrap();
    assert_eq!(
        (
            push.kind.as_str(),
            push.loc_key.as_str(),
            push.collapse_id.as_str()
        ),
        ("alert", "PUSH_ASK", "rq-req1")
    );

    tokio::time::sleep(60 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 1, "no reminders");
}

#[tokio::test(start_paused = true)]
async fn a_question_that_arrives_after_a_long_idle_is_pushed_at_once() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.idle_for(20 * 60);
    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn input_on_the_mac_restarts_the_wait() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(600);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "req1");

    tokio::time::sleep(9 * MINUTE).await;
    fx.host.touch_input(); // back at the keyboard for a moment
    tokio::time::sleep(9 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 0, "nine minutes of idle, not eighteen");
    tokio::time::sleep(2 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_zero_wait_pushes_at_once() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(0);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(
        fx.pusher.count(),
        1,
        "the Mac is in use, but nobody asked to wait"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unknown_idle_time_pushes_at_once() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900); // the test host knows no idle time until told
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(
        fx.pusher.count(),
        1,
        "a Mac that cannot tell still notifies"
    );
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_looks_before_the_wait_is_over_is_never_pushed() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "req1");
    tokio::time::sleep(5 * MINUTE).await;

    phone.set_presence(true, true).await;
    phone.hello().await;
    phone.recv(t::INBOX_SNAPSHOT).await;
    tokio::time::sleep(30 * MINUTE).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "a phone that is looking needs no push, however long the Mac idles"
    );
}

#[tokio::test(start_paused = true)]
async fn a_live_phone_is_never_pushed_however_long_the_mac_idles() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    fx.host.idle_for(2 * 3600);
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&wire::RequestAck {
            request_id: "req1".into(),
        })
        .await;
    tokio::time::sleep(30 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_request_the_phone_opened_is_not_pushed_later() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    fx.host.touch_input();
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&wire::RequestSeen {
            request_id: "req1".into(),
        })
        .await;
    phone.set_presence(true, false).await;

    tokio::time::sleep(20 * MINUTE).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "the phone opened it; the Mac idling changes nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_leaves_without_opening_the_question_is_pushed_once_the_mac_is_idle() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    fx.host.touch_input();
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&wire::RequestAck {
            request_id: "req1".into(),
        })
        .await;
    phone.set_presence(true, false).await;

    tokio::time::sleep(14 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 0);
    tokio::time::sleep(2 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 1);
    tokio::time::sleep(30 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 1, "once");
}

#[tokio::test(start_paused = true)]
async fn a_question_answered_before_the_push_sends_nothing_at_all() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_ask(&fx, "req1");
    tokio::time::sleep(5 * MINUTE).await;

    fx.gateway
        .resolve_and_wait("req1", Resolution::AnsweredElsewhere("Popup".into()))
        .await;
    fx.settle().await;
    tokio::time::sleep(30 * MINUTE).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "never pushed, so there is no notification to replace either"
    );
}

#[tokio::test(start_paused = true)]
async fn a_question_answered_after_the_push_replaces_the_notification() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.idle_for(20 * 60);
    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);

    fx.gateway
        .resolve_and_wait("req1", Resolution::AnsweredElsewhere("Popup".into()))
        .await;
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 2);
    assert_eq!(fx.pusher.last().unwrap().kind, "replace");
}

#[tokio::test(start_paused = true)]
async fn each_phone_is_judged_on_its_own() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    fx.host.idle_for(20 * 60);
    let mut looking = fx.live_phone().await;
    let away = fx.pair_phone().await;
    away.set_presence(true, false).await;

    deliver_ask(&fx, "req1");
    looking.recv(t::REQUEST_NEW).await;
    looking
        .send(&wire::RequestAck {
            request_id: "req1".into(),
        })
        .await;
    fx.settle().await;

    assert_eq!(fx.pusher.count(), 1, "only the phone that is away");
    let push = fx.pusher.last().unwrap();
    let keys = away.keys.clone().unwrap();
    assert!(
        envelope::open(&keys.m2p, Scope::Push, &push.ah).is_ok(),
        "the push is sealed for the phone that is away"
    );
}

#[tokio::test(start_paused = true)]
async fn confirmations_follow_the_same_rule() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    let phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    fx.host.touch_input();
    deliver_confirm(&fx, "c1", 24 * 3_600_000);

    tokio::time::sleep(10 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 0);
    tokio::time::sleep(6 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 1);
    assert_eq!(fx.pusher.last().unwrap().loc_key, "PUSH_CONFIRM");
}

#[tokio::test(start_paused = true)]
async fn a_phone_without_a_push_registration_is_never_pushed() {
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    fx.host.idle_for(2 * 3600);
    let phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, false).await;
    deliver_ask(&fx, "req1");
    tokio::time::sleep(30 * MINUTE).await;
    assert_eq!(fx.pusher.count(), 0, "there is nowhere to push to");
    assert_eq!(
        fx.gateway.state().await.unwrap().pending_requests,
        1,
        "the question still waits in the inbox"
    );
}

#[tokio::test(start_paused = true)]
async fn the_push_fallback_ignores_the_wait_when_the_foreground_phone_does_not_acknowledge() {
    // The phone was in the foreground but never confirmed receiving the question: it must be
    // told another way now, whatever the Mac is doing.
    let fx = Fixture::new().await;
    fx.host.set_alert_after(900);
    fx.host.touch_input();
    let mut phone = fx.live_phone().await;
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;

    tokio::time::sleep(Duration::from_millis(4_000)).await;
    assert_eq!(fx.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_state_shows_how_long_the_mac_has_been_idle() {
    let fx = Fixture::new().await;
    assert_eq!(fx.gateway.state().await.unwrap().mac_idle_secs, None);
    fx.host.idle_for(125);
    let idle = fx.gateway.state().await.unwrap().mac_idle_secs;
    assert!(matches!(idle, Some(125..=126)), "{idle:?}");
}

// ---------------------------------------------------------------- unreachable phones

#[tokio::test(start_paused = true)]
async fn without_any_paired_phone_the_surface_is_lost_immediately() {
    let fx = Fixture::new().await;
    let sink = deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(sink.lost.lock().unwrap().len(), 1);
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 0);
}

#[tokio::test(start_paused = true)]
async fn a_request_waits_for_an_offline_phone_while_the_broker_is_up() {
    let fx = Fixture::new().await;
    fx.pair_phone_without_push().await;
    let sink = deliver_ask(&fx, "req1");
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(
        sink.lost.lock().unwrap().is_empty(),
        "queued for the phone's next visit"
    );
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);
}

#[tokio::test(start_paused = true)]
async fn a_broker_outage_without_a_push_path_loses_the_surface_after_a_grace_period() {
    let fx = Fixture::new().await;
    fx.pair_phone_without_push().await;
    fx.broker.drop_connection(&format!("mac-{}", fx.mac_id));
    fx.settle().await;

    let sink = deliver_ask(&fx, "req1");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(sink.lost.lock().unwrap().is_empty(), "grace period");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(sink.lost.lock().unwrap().len(), 1);
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 0);
}

#[tokio::test(start_paused = true)]
async fn a_quick_reconnect_keeps_the_request() {
    let fx = Fixture::new().await;
    fx.pair_phone_without_push().await;
    fx.broker.drop_connection(&format!("mac-{}", fx.mac_id));
    fx.settle().await;
    let sink = deliver_ask(&fx, "req1");
    tokio::time::sleep(Duration::from_secs(2)).await;
    fx.transport.reconnect();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(sink.lost.lock().unwrap().is_empty());
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);
}

// ---------------------------------------------------------------- confirmations

#[tokio::test(start_paused = true)]
async fn a_confirmation_decision_reaches_the_daemon() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_confirm(&fx, "conf1", 60_000);
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert_eq!(new.request.kind, "confirm");

    phone
        .send(&wire::ConfirmDecide {
            client_msg_id: "d1".into(),
            request_id: "conf1".into(),
            wire_index: Some(2),
            dismiss: false,
            input: Some("  not now  ".into()),
        })
        .await;
    let ack: wire::ConfirmAck = phone.recv_body(t::CONFIRM_ACK).await;
    assert_eq!(ack.status, "accepted");
    assert_eq!(
        sink.decisions.lock().unwrap().as_slice(),
        [(2usize, Some("not now".to_string()))]
    );
    phone.recv(t::REQUEST_RESOLVED).await;
}

#[tokio::test(start_paused = true)]
async fn dismissing_maps_to_the_dismiss_action() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_confirm(&fx, "conf1", 60_000);
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&wire::ConfirmDecide {
            client_msg_id: "d1".into(),
            request_id: "conf1".into(),
            wire_index: None,
            dismiss: true,
            input: None,
        })
        .await;
    let ack: wire::ConfirmAck = phone.recv_body(t::CONFIRM_ACK).await;
    assert_eq!(ack.status, "accepted");
    assert_eq!(sink.decisions.lock().unwrap().as_slice(), [(2usize, None)]);
}

#[tokio::test(start_paused = true)]
async fn hidden_or_unknown_choices_and_daemon_errors_are_invalid() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_confirm(&fx, "conf1", 60_000);
    phone.recv(t::REQUEST_NEW).await;

    // Wire index 1 exists in the request but is not offered on this surface.
    phone
        .send(&wire::ConfirmDecide {
            client_msg_id: "d1".into(),
            request_id: "conf1".into(),
            wire_index: Some(1),
            dismiss: false,
            input: None,
        })
        .await;
    let ack: wire::ConfirmAck = phone.recv_body(t::CONFIRM_ACK).await;
    assert_eq!(ack.status, "invalid");
    assert!(sink.decisions.lock().unwrap().is_empty());

    *sink.result.lock().unwrap() = Err("confirm input is required".into());
    phone
        .send(&wire::ConfirmDecide {
            client_msg_id: "d2".into(),
            request_id: "conf1".into(),
            wire_index: Some(0),
            dismiss: false,
            input: None,
        })
        .await;
    let ack: wire::ConfirmAck = phone.recv_body(t::CONFIRM_ACK).await;
    assert_eq!(ack.status, "invalid");
    assert_eq!(ack.reason.as_deref(), Some("confirm input is required"));
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);
}

#[tokio::test(start_paused = true)]
async fn deciding_after_someone_else_reports_lost() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_confirm(&fx, "conf1", 60_000);
    phone.recv(t::REQUEST_NEW).await;
    *sink.result.lock().unwrap() = Ok(false);
    phone
        .send(&wire::ConfirmDecide {
            client_msg_id: "d1".into(),
            request_id: "conf1".into(),
            wire_index: Some(0),
            dismiss: false,
            input: None,
        })
        .await;
    let ack: wire::ConfirmAck = phone.recv_body(t::CONFIRM_ACK).await;
    assert_eq!(ack.status, "lost");
    assert_eq!(ack.reason.as_deref(), Some("feishu"));
}

#[tokio::test(start_paused = true)]
async fn an_expired_confirmation_is_withdrawn_from_the_phone() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_confirm(&fx, "conf1", 10_000);
    phone.recv(t::REQUEST_NEW).await;

    tokio::time::sleep(Duration::from_secs(20)).await;
    let resolved: wire::RequestResolved = phone.recv_body(t::REQUEST_RESOLVED).await;
    assert_eq!(
        (resolved.request_id.as_str(), resolved.how.as_str()),
        ("conf1", "expired")
    );
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 0);
}

#[tokio::test(start_paused = true)]
async fn a_wrong_kind_of_answer_is_invalid() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_confirm(&fx, "conf1", 60_000);
    deliver_ask(&fx, "ask1");
    phone.recv(t::REQUEST_NEW).await;
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&answer("c1", "conf1", vec![item(0, &[0], None)]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "invalid");

    phone
        .send(&wire::ConfirmDecide {
            client_msg_id: "d1".into(),
            request_id: "ask1".into(),
            wire_index: Some(0),
            dismiss: false,
            input: None,
        })
        .await;
    let ack: wire::ConfirmAck = phone.recv_body(t::CONFIRM_ACK).await;
    assert_eq!(ack.status, "invalid");
}

#[tokio::test(start_paused = true)]
async fn revoking_a_phone_stops_deliveries_to_it() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    assert!(fx.gateway.revoke(&phone.phone_id).await);
    phone.recv(t::UNPAIRED).await;
    phone.clear_queue();

    let sink = deliver_ask(&fx, "req1");
    fx.settle().await;
    assert!(!phone.gets(t::REQUEST_NEW, SECOND).await);
    assert_eq!(sink.lost.lock().unwrap().len(), 1, "nobody left to ask");
}

// ---------------------------------------------------------------- todos picked while answering
// (docs/specs/special-replies.md D28/D29)

fn pick(id: &str, text: &str) -> TodoPick {
    TodoPick {
        id: id.into(),
        assignment: crate::todo_refs::assignment(crate::i18n::Lang::En, text, id),
    }
}

fn answer_with_todos(
    client_msg_id: &str,
    request_id: &str,
    answers: Vec<AnswerItem>,
    todo_ids: &[&str],
) -> wire::AnswerSubmit {
    let mut submit = answer(client_msg_id, request_id, answers);
    submit.todo_ids = todo_ids.iter().map(|id| id.to_string()).collect();
    submit
}

/// A question request of the project `/tmp/proj` that the host knows these todos of.
fn deliver_ask_with_todos(fx: &Fixture, id: &str, picks: Vec<TodoPick>) -> Arc<FakeAsk> {
    fx.host
        .todo_pick_store
        .lock()
        .unwrap()
        .insert("/tmp/proj".into(), picks);
    deliver_ask(fx, id)
}

/// The same request as a What's next one: one single-choice question with a suggestion and the
/// built-in end option, no todo options (the phone shows the queue itself).
fn deliver_whats_next(fx: &Fixture, id: &str, picks: Vec<TodoPick>) -> Arc<FakeAsk> {
    deliver_whats_next_with_single(fx, id, picks, true)
}

fn deliver_whats_next_with_single(
    fx: &Fixture,
    id: &str,
    picks: Vec<TodoPick>,
    single: bool,
) -> Arc<FakeAsk> {
    fx.host
        .todo_pick_store
        .lock()
        .unwrap()
        .insert("/tmp/proj".into(), picks);
    let (mut ask, mut view) = sample_ask(id);
    {
        let ask = Arc::make_mut(&mut ask);
        ask.whats_next = true;
        ask.single = single;
        ask.questions.truncate(1);
        ask.questions[0].predefined_options = vec![
            crate::models::OptionItem::new("Tidy the docs", false),
            crate::models::OptionItem::new("End this turn", false),
        ];
    }
    {
        let view = view.ask.as_mut().unwrap();
        view.whats_next = true;
        view.single = single;
        view.questions.truncate(1);
        view.questions[0].options.truncate(2);
    }
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    sink
}

#[tokio::test(start_paused = true)]
async fn todos_picked_on_the_phone_join_the_last_answer_like_in_the_popup() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask_with_todos(
        &fx,
        "req1",
        vec![
            pick("t1", "Fix the flaky test"),
            pick("t2", "Document escalate"),
            pick("t3", "Never picked"),
        ],
    );
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&answer_with_todos(
            "c1",
            "req1",
            vec![item(0, &[1], None), item(1, &[0], Some("  because  "))],
            &["t1", "t2"],
        ))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted", "{ack:?}");

    let results = sink.results.lock().unwrap();
    let first = &results[0].answers[0];
    assert!(
        first.todo_ids.is_empty(),
        "the todos belong to the last question"
    );
    assert_eq!(first.user_input, None);
    let last = &results[0].answers[1];
    assert_eq!(last.selected_options, ["no"]);
    assert_eq!(
        last.user_input.as_deref(),
        Some(
            "because\n\nPlease work on [Fix the flaky test](askhuman://todo/t1).\n\nPlease work on [Document escalate](askhuman://todo/t2)."
        )
    );
    assert_eq!(last.todo_ids, ["t1", "t2"]);
    assert!(last.files.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_todo_alone_is_a_complete_answer() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask_with_todos(&fx, "req1", vec![pick("t1", "Fix the flaky test")]);
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&answer_with_todos("c1", "req1", Vec::new(), &["t1"]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted", "{ack:?}");

    let results = sink.results.lock().unwrap();
    assert_eq!(results[0].answers[0].user_input, None);
    assert_eq!(
        results[0].answers[1].user_input.as_deref(),
        Some("Please work on [Fix the flaky test](askhuman://todo/t1).")
    );
    assert_eq!(results[0].answers[1].todo_ids, ["t1"]);
}

#[tokio::test(start_paused = true)]
async fn a_todo_the_mac_no_longer_has_refuses_the_whole_answer() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask_with_todos(&fx, "req1", vec![pick("t1", "Fix the flaky test")]);
    phone.recv(t::REQUEST_NEW).await;

    for (n, ids) in [&["gone"][..], &["t1", "gone"][..]].into_iter().enumerate() {
        phone
            .send(&answer_with_todos(
                &format!("c{n}"),
                "req1",
                vec![item(0, &[0], None)],
                ids,
            ))
            .await;
        let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
        assert_eq!(ack.status, "invalid", "case {n}");
        assert_eq!(ack.reason.as_deref(), Some("todo gone"), "case {n}");
    }
    assert!(sink.results.lock().unwrap().is_empty());
    assert_eq!(fx.gateway.state().await.unwrap().pending_requests, 1);

    // The phone looks at the list again and sends what is left.
    phone
        .send(&answer_with_todos(
            "c9",
            "req1",
            vec![item(0, &[0], None)],
            &["t1"],
        ))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
}

#[tokio::test(start_paused = true)]
async fn a_todo_listed_twice_is_invalid() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_ask_with_todos(&fx, "req1", vec![pick("t1", "Fix the flaky test")]);
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&answer_with_todos("c1", "req1", Vec::new(), &["t1", "t1"]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "invalid");
    assert_eq!(ack.reason.as_deref(), Some("duplicate todo"));
}

#[tokio::test(start_paused = true)]
async fn a_select_only_request_takes_no_todos() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    fx.host
        .todo_pick_store
        .lock()
        .unwrap()
        .insert("/tmp/proj".into(), vec![pick("t1", "Fix the flaky test")]);
    let (mut ask, mut view) = sample_ask("req1");
    Arc::make_mut(&mut ask).select_only = true;
    view.ask.as_mut().unwrap().select_only = true;
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&answer_with_todos(
            "c1",
            "req1",
            vec![item(0, &[0], None), item(1, &[0], None)],
            &["t1"],
        ))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "invalid");
    assert!(sink.results.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_todo_picked_for_whats_next_is_the_next_task() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_whats_next(
        &fx,
        "next1",
        vec![
            pick("t1", "Fix the flaky test"),
            pick("t2", "Document escalate"),
        ],
    );
    phone.recv(t::REQUEST_NEW).await;

    phone
        .send(&answer_with_todos(
            "c1",
            "next1",
            vec![item(0, &[], Some("  mind the CI  "))],
            &["t2"],
        ))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted", "{ack:?}");

    let results = sink.results.lock().unwrap();
    let answer = &results[0].answers[0];
    assert!(answer.selected_options.is_empty());
    // The task link comes before the person's supplement.
    assert_eq!(
        answer.user_input.as_deref(),
        Some("Please work on [Document escalate](askhuman://todo/t2).\n\nmind the CI")
    );
    assert_eq!(answer.todo_ids, ["t2"]);
}

/// A Stop confirmation of the project `/tmp/proj`: one single-choice question whose options are the
/// two built-in ones (the phone lists the todo queue itself), marked as a live queue.
fn deliver_stop_card(fx: &Fixture, id: &str, picks: Vec<TodoPick>) -> Arc<FakeAsk> {
    fx.host
        .todo_pick_store
        .lock()
        .unwrap()
        .insert("/tmp/proj".into(), picks);
    let (mut ask, mut view) = sample_ask(id);
    {
        let ask = Arc::make_mut(&mut ask);
        ask.todo_queue = true;
        ask.single = true;
        ask.questions.truncate(1);
        ask.questions[0].predefined_options = vec![
            crate::models::OptionItem::new("Continue the conversation", true),
            crate::models::OptionItem::new("End the conversation", false),
        ];
    }
    {
        let view = view.ask.as_mut().unwrap();
        view.todo_queue = true;
        view.single = true;
        view.questions.truncate(1);
        view.questions[0].options.truncate(2);
    }
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets: Vec::new(),
    });
    sink
}

#[tokio::test(start_paused = true)]
async fn a_todo_picked_on_a_stop_card_is_the_next_task_like_in_whats_next() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_stop_card(
        &fx,
        "stop1",
        vec![
            pick("t1", "Fix the flaky test"),
            pick("t2", "Document escalate"),
        ],
    );
    phone.recv(t::REQUEST_NEW).await;

    // The todo link goes before the typed supplement.
    phone
        .send(&answer_with_todos(
            "c1",
            "stop1",
            vec![item(0, &[], Some("  mind the CI  "))],
            &["t2"],
        ))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted", "{ack:?}");
    {
        let results = sink.results.lock().unwrap();
        let answer = &results[0].answers[0];
        assert!(answer.selected_options.is_empty());
        assert_eq!(
            answer.user_input.as_deref(),
            Some("Please work on [Document escalate](askhuman://todo/t2).\n\nmind the CI")
        );
        assert_eq!(answer.todo_ids, ["t2"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_stop_card_takes_one_todo_and_no_option_beside_it() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_stop_card(
        &fx,
        "stop1",
        vec![
            pick("t1", "Fix the flaky test"),
            pick("t2", "Document escalate"),
        ],
    );
    phone.recv(t::REQUEST_NEW).await;

    let cases = [
        // Two todos.
        answer_with_todos("c1", "stop1", Vec::new(), &["t1", "t2"]),
        // A todo and "Continue the conversation".
        answer_with_todos("c2", "stop1", vec![item(0, &[0], None)], &["t1"]),
    ];
    for (n, submit) in cases.into_iter().enumerate() {
        phone.send(&submit).await;
        let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
        assert_eq!(ack.status, "invalid", "case {n}");
    }
    assert!(sink.results.lock().unwrap().is_empty());

    // The option alone is the old shape and still works.
    phone
        .send(&answer("c3", "stop1", vec![item(0, &[1], None)]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
}

#[tokio::test(start_paused = true)]
async fn legacy_single_choice_whats_next_takes_one_next_task_only() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_whats_next(
        &fx,
        "next1",
        vec![
            pick("t1", "Fix the flaky test"),
            pick("t2", "Document escalate"),
        ],
    );
    phone.recv(t::REQUEST_NEW).await;

    let cases = [
        // Two todos.
        answer_with_todos("c1", "next1", Vec::new(), &["t1", "t2"]),
        // A todo and the end option.
        answer_with_todos("c2", "next1", vec![item(0, &[1], None)], &["t1"]),
    ];
    for (n, submit) in cases.into_iter().enumerate() {
        phone.send(&submit).await;
        let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
        assert_eq!(ack.status, "invalid", "case {n}");
    }
    assert!(sink.results.lock().unwrap().is_empty());

    // The option alone is the old shape and still works.
    phone
        .send(&answer("c3", "next1", vec![item(0, &[1], None)]))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
}

#[tokio::test(start_paused = true)]
async fn multi_choice_whats_next_keeps_suggestions_and_every_picked_todo() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_whats_next_with_single(
        &fx,
        "next-multi",
        vec![
            pick("t1", "Fix the flaky test"),
            pick("t2", "Document escalate"),
        ],
        false,
    );
    phone.recv(t::REQUEST_NEW).await;
    phone
        .send(&answer_with_todos(
            "c-multi",
            "next-multi",
            vec![item(0, &[0], Some("Check CI"))],
            &["t1", "t2"],
        ))
        .await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted", "{ack:?}");
    let results = sink.results.lock().unwrap();
    let answer = &results[0].answers[0];
    assert_eq!(answer.selected_options, ["Tidy the docs"]);
    assert_eq!(
        answer.user_input.as_deref(),
        Some("Please work on [Fix the flaky test](askhuman://todo/t1).\n\nPlease work on [Document escalate](askhuman://todo/t2).\n\nCheck CI")
    );
    assert_eq!(answer.todo_ids, ["t1", "t2"]);
    assert!(answer.files.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_picked_todos_are_part_of_what_makes_a_repeat_the_same_answer() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_ask_with_todos(
        &fx,
        "req1",
        vec![
            pick("t1", "Fix the flaky test"),
            pick("t2", "Document escalate"),
        ],
    );
    phone.recv(t::REQUEST_NEW).await;

    let submit = answer_with_todos("c1", "req1", vec![item(0, &[0], None)], &["t1"]);
    phone.send(&submit).await;
    let first: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(first.status, "accepted");

    // The ack got lost and the phone sends it again: replayed, not submitted twice.
    phone.send(&submit).await;
    let again: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(again, first);
    assert_eq!(sink.results.lock().unwrap().len(), 1);

    // The same client message id with other todos is a different answer.
    let other = answer_with_todos("c1", "req1", vec![item(0, &[0], None)], &["t2"]);
    phone.send(&other).await;
    let conflict: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(conflict.status, "invalid");
    assert_eq!(conflict.reason.as_deref(), Some("conflict"));
}

struct QuietFeedback(Arc<FakeAsk>);
impl super::requests::AskSink for QuietFeedback {
    fn quiet_feedback(&self) -> bool {
        true
    }
    fn try_submit_identified(
        &self,
        answer: crate::models::ChannelResult,
        receipt: &crate::daemon::recovery::Receipt,
        directive: Option<crate::daemon::away::Directive>,
        note_reply: Option<crate::history::NoteReply>,
    ) -> bool {
        super::requests::AskSink::try_submit_identified(
            &*self.0, answer, receipt, directive, note_reply,
        )
    }
    fn winner(&self) -> Option<String> {
        super::requests::AskSink::winner(&*self.0)
    }
    fn surface_lost(&self, reason: &str) {
        super::requests::AskSink::surface_lost(&*self.0, reason);
    }
}

#[tokio::test(start_paused = true)]
async fn continuation_feedback_stays_in_the_inbox_without_another_push_or_ack_fallback() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let deliver = |id| {
        let (ask, view) = sample_ask(id);
        fx.gateway.deliver(DeliverRequest {
            view,
            sink: Sink::Ask(Arc::new(QuietFeedback(FakeAsk::new()))),
            ask: Some(ask),
            deadline_ms: None,
            assets: Vec::new(),
        });
    };
    deliver("quiet-foreground");
    phone.recv(t::REQUEST_NEW).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "an unacknowledged feedback is not a new error alert"
    );
    phone.set_presence(true, false).await;
    deliver("quiet-background");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "a feedback does not ring again in the background"
    );
}

#[tokio::test(start_paused = true)]
async fn a_restored_question_keeps_its_notification_and_snapshot_waits_for_its_surface() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    phone.set_presence(true, false).await;
    deliver_ask(&fx, "req1");
    tokio::time::sleep(SECOND).await;
    assert_eq!(fx.pusher.count(), 1);
    fx.host.pending_ios.lock().unwrap().push("req1".into());
    let fx = fx.handoff().await;
    phone.set_presence(true, true).await;
    phone.clear_queue();
    phone.hello().await;
    assert!(
        !phone
            .gets(t::INBOX_SNAPSHOT, Duration::from_millis(500))
            .await
    );
    deliver_ask(&fx, "req1");
    let snapshot: wire::InboxSnapshot = phone.recv_body(t::INBOX_SNAPSHOT).await;
    assert_eq!(snapshot.items.len(), 1);
    assert_eq!(snapshot.items[0].id, "req1");
    phone.set_presence(true, false).await;
    tokio::time::sleep(SECOND).await;
    assert_eq!(
        fx.pusher.count(),
        0,
        "the successor must reuse the recorded push fact"
    );
}

async fn register_fcm(phone: &mut TestPhone, verified: Option<bool>) -> u64 {
    phone
        .send(&wire::PushRegister {
            provider: Some("fcm".into()),
            verified,
            handle: "v2.test".into(),
            env: "production".into(),
            expires_at: BASE_MS / 1000 + 86400,
            p256dh: None,
            auth: None,
        })
        .await;
    let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(state.provider.as_deref(), Some("fcm"));
    assert_eq!(state.verified, Some(false));
    assert_eq!(state.probe_status, None);
    state.reg_generation.unwrap()
}

async fn probe_status(phone: &mut TestPhone, generation: u64, expected: &str) -> wire::PushState {
    let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(state.reg_generation, Some(generation));
    assert_eq!(state.probe_status.as_deref(), Some(expected));
    assert_eq!(state.verified, Some(false));
    state
}

async fn verify_fcm(fx: &Fixture, phone: &mut TestPhone) {
    let generation = register_fcm(phone, Some(true)).await;
    phone
        .send(&wire::PushProbe {
            probe_nonce: "test-probe".into(),
            reg_generation: generation,
            delay_secs: None,
        })
        .await;
    probe_status(phone, generation, "sent").await;
    probe_status(phone, generation, "accepted").await;
    phone
        .send(&wire::PushProbeAck {
            probe_nonce: "test-probe".into(),
            reg_generation: generation,
        })
        .await;
    let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(state.verified, Some(true));
    fx.pusher.sent.lock().unwrap().clear();
}

#[tokio::test(start_paused = true)]
async fn background_ack_prevents_fallback_but_never_marks_the_request_seen() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, false).await;
    phone.android_hello(true).await;
    verify_fcm(&fx, &mut phone).await;
    assert_eq!(
        fx.gateway.state().await.unwrap().phones[0]
            .push_transport
            .as_deref(),
        Some("hybrid")
    );
    deliver_ask(&fx, "req1");
    let alert: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert_eq!(alert.payload.k, "ask");
    assert_eq!(alert.payload.eid.as_ref(), Some(&alert.event_id));
    assert_eq!(crypto::b64u_decode(&alert.event_id).unwrap().len(), 16);
    phone
        .send(&wire::PushAck {
            event_id: alert.event_id.clone(),
        })
        .await;
    tokio::time::sleep(5 * SECOND).await;
    let delivery = fx.host.recovery.lock().unwrap().clone().unwrap()["deliveries"]["req1"]
        [&phone.phone_id]
        .clone();
    assert_eq!(delivery["alert_attempted"], true);
    assert_eq!(delivery["alert_acked"], true);
    assert_eq!(delivery["acked"], false);
    assert_eq!(delivery["seen"], false);
    assert_eq!(delivery["last_alert_eid"], alert.event_id);
    fx.gateway
        .resolve_and_wait("req1", Resolution::Expired)
        .await;
    let withdrawal: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert_eq!(withdrawal.kind, "replace");
    assert_eq!(withdrawal.payload.k, "resolved");
    assert_eq!(withdrawal.collapse_id, alert.collapse_id);
    assert_ne!(withdrawal.event_id, alert.event_id);
    phone
        .send(&wire::PushAck {
            event_id: withdrawal.event_id,
        })
        .await;
    assert!(!phone.gets(t::REQUEST_RESOLVED, 5 * SECOND).await);
    assert_eq!(fx.pusher.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn background_timeout_or_disconnect_falls_back_exactly_once_with_the_same_event() {
    for disconnect in [false, true] {
        let fx = Fixture::new().await;
        let mut phone = fx.pair_phone_without_push().await;
        phone.set_presence(true, false).await;
        phone.android_hello(true).await;
        verify_fcm(&fx, &mut phone).await;
        deliver_ask(&fx, "req1");
        let alert: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
        phone
            .send(&wire::PushAck {
                event_id: "wrong".into(),
            })
            .await;
        tokio::time::sleep(2 * SECOND).await;
        assert_eq!(fx.pusher.count(), 0);
        if disconnect {
            phone.set_presence(false, false).await;
            fx.settle().await;
        } else {
            tokio::time::sleep(2 * SECOND).await;
        }
        let fallback = fx.pusher.last().unwrap();
        assert_eq!(fallback.handle, "v2.test");
        assert_eq!(fallback.collapse_id, alert.collapse_id);
        assert_eq!(
            open_push(&phone, &fallback),
            serde_json::to_value(&alert.payload).unwrap()
        );
        tokio::time::sleep(10 * SECOND).await;
        assert_eq!(fx.pusher.count(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn resolving_before_a_lost_ack_only_falls_back_for_the_withdrawal() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    phone.android_hello(true).await;
    deliver_ask(&fx, "req1");
    let alert: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    fx.gateway
        .resolve_and_wait("req1", Resolution::Expired)
        .await;
    let withdrawal: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    phone
        .send(&wire::PushAck {
            event_id: alert.event_id,
        })
        .await;
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(fx.pusher.count(), 1);
    let fallback = fx.pusher.last().unwrap();
    assert_eq!(fallback.kind, "replace");
    assert_eq!(open_push(&phone, &fallback)["eid"], withdrawal.event_id);
}

#[tokio::test(start_paused = true)]
async fn leaving_foreground_restores_the_normal_idle_delay_and_reconnect_reuses_the_event() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, true).await;
    phone.android_hello(false).await;
    fx.host.set_alert_after(60);
    fx.host.touch_input();
    deliver_ask(&fx, "req1");
    phone.recv(t::REQUEST_NEW).await;
    phone.set_presence(true, false).await;
    assert!(!phone.gets(t::PUSH_DELIVER, 5 * SECOND).await);
    fx.host.idle_for(90);
    let first: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert!(!phone.gets(t::PUSH_DELIVER, 10 * SECOND).await);
    phone.set_presence(false, false).await;
    tokio::time::advance(61 * MINUTE).await;
    phone.set_presence(true, false).await;
    assert!(!phone.gets(t::PUSH_DELIVER, SECOND).await);
    phone.android_hello(true).await;
    let second: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert!(second.payload.ts > first.payload.ts + 3_600_000);
    assert!((fx.host.now_ms() - second.payload.ts).abs() < 1000);
    let mut expected = first;
    expected.payload.ts = second.payload.ts;
    assert_eq!(expected, second);
    assert_eq!(fx.pusher.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn unverified_fcm_requires_a_sent_matching_probe_and_rotation_invalidates_old_results() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, true).await;
    phone.android_hello(false).await;
    let generation = register_fcm(&mut phone, Some(true)).await;
    let probe = wire::PushProbe {
        probe_nonce: "probe-one".into(),
        reg_generation: generation,
        delay_secs: Some(12),
    };
    let ack = wire::PushProbeAck {
        probe_nonce: probe.probe_nonce.clone(),
        reg_generation: generation,
    };
    phone.send(&probe).await;
    phone.send(&ack).await;
    assert!(!phone.gets(t::PUSH_STATE, SECOND).await);
    assert_eq!(fx.pusher.count(), 0);
    phone.set_presence(true, false).await;
    fx.settle().await;
    assert_eq!(fx.pusher.count(), 1);
    let push = fx.pusher.last().unwrap();
    let plain = open_push(&phone, &push);
    assert_eq!(plain["text"], "probe-one");
    assert_eq!(plain["k"], "probe");
    probe_status(&mut phone, generation, "sent").await;
    probe_status(&mut phone, generation, "accepted").await;
    assert!(!phone.gets(t::PUSH_DELIVER, SECOND).await);
    phone
        .send(&wire::PushProbeAck {
            probe_nonce: "wrong".into(),
            ..ack.clone()
        })
        .await;
    assert!(!phone.gets(t::PUSH_STATE, SECOND).await);
    phone.send(&ack).await;
    let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(state.verified, Some(true));
    assert_eq!(state.reg_generation, Some(generation));
    let rotated = register_fcm(&mut phone, Some(true)).await;
    assert!(rotated > generation);
    fx.gateway
        .cmd
        .send(Cmd::PushResult {
            phone_id: phone.phone_id.clone(),
            reg_generation: generation,
            probe_nonce: None,
            outcome: PushOutcome::Gone,
        })
        .unwrap();
    phone.send(&ack).await;
    phone
        .send(&wire::PushUnregister {
            reg_generation: Some(generation),
        })
        .await;
    let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(state.reg_generation, Some(rotated));
    assert_eq!(state.status, "ok");
    assert_eq!(state.verified, Some(false));
    phone
        .send(&wire::PushUnregister {
            reg_generation: Some(rotated),
        })
        .await;
    let missing: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(missing.status, "missing");
    assert_eq!(missing.reg_generation, None);
    let _fx = fx.restart().await;
    assert!(register_fcm(&mut phone, None).await > rotated);
}

#[tokio::test(start_paused = true)]
async fn fcm_probe_delay_is_capped_and_an_expired_ack_never_activates_push() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, true).await;
    phone.hello().await;
    let generation = register_fcm(&mut phone, None).await;
    assert_eq!(
        fx.gateway.state().await.unwrap().phones[0]
            .push_transport
            .as_deref(),
        Some("fcm_unverified")
    );
    phone
        .send(&wire::PushProbe {
            probe_nonce: "expired".into(),
            reg_generation: generation,
            delay_secs: Some(100),
        })
        .await;
    tokio::time::sleep(59 * SECOND).await;
    assert_eq!(fx.pusher.count(), 0);
    tokio::time::sleep(2 * SECOND).await;
    assert_eq!(fx.pusher.count(), 1);
    probe_status(&mut phone, generation, "sent").await;
    probe_status(&mut phone, generation, "accepted").await;
    tokio::time::sleep(240 * SECOND).await;
    phone
        .send(&wire::PushProbeAck {
            probe_nonce: "expired".into(),
            reg_generation: generation,
        })
        .await;
    assert!(!phone.gets(t::PUSH_STATE, SECOND).await);
    phone.set_presence(false, false).await;
    deliver_ask(&fx, "req1");
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(fx.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_probe_ack_can_beat_the_http_reply_but_only_the_current_probe_can_activate_fcm() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, false).await;
    phone.android_hello(true).await;
    let generation = register_fcm(&mut phone, None).await;
    let id = phone.phone_id.clone();
    // Process the ACK before the actor can consume the fake relay's response.
    fx.gateway
        .cmd
        .send(Cmd::Run(Box::new(move |actor| {
            actor.on_push_probe(
                &id,
                wire::PushProbe {
                    probe_nonce: "active".into(),
                    reg_generation: generation,
                    delay_secs: None,
                },
            );
            actor.on_push_result(
                &id,
                generation,
                Some("superseded".into()),
                PushOutcome::Gone,
            );
            actor.on_push_probe_ack(
                &id,
                wire::PushProbeAck {
                    probe_nonce: "active".into(),
                    reg_generation: generation,
                },
            );
            assert!(!actor.can_relay_push(&id, actor.now()));
        })))
        .unwrap();
    probe_status(&mut phone, generation, "sent").await;
    let accepted: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(accepted.probe_status.as_deref(), Some("accepted"));
    assert_eq!(accepted.verified, Some(true));
    assert_eq!(accepted.status, "ok");
}

#[tokio::test(start_paused = true)]
async fn a_failed_probe_is_reported_and_cannot_activate_fcm() {
    for (outcome, status) in [
        (PushOutcome::Failed("provider unavailable".into()), "error"),
        (PushOutcome::Gone, "gone"),
    ] {
        let fx = Fixture::new().await;
        let mut phone = fx.pair_phone_without_push().await;
        phone.set_presence(true, true).await;
        phone.hello().await;
        let generation = register_fcm(&mut phone, Some(true)).await;
        *fx.pusher.outcome.lock().unwrap() = Some(outcome);
        phone
            .send(&wire::PushProbe {
                probe_nonce: "failure".into(),
                reg_generation: generation,
                delay_secs: None,
            })
            .await;
        probe_status(&mut phone, generation, "sent").await;
        let failed = probe_status(&mut phone, generation, "failed").await;
        assert_eq!(failed.status, status);
        phone
            .send(&wire::PushProbeAck {
                probe_nonce: "failure".into(),
                reg_generation: generation,
            })
            .await;
        assert!(!phone.gets(t::PUSH_STATE, SECOND).await);
        phone.set_presence(false, false).await;
        deliver_ask(&fx, "unverified");
        tokio::time::sleep(5 * SECOND).await;
        assert_eq!(fx.pusher.count(), 1, "only the probe reached the relay");
        phone.set_presence(true, true).await;
        phone.hello().await;
        probe_status(&mut phone, generation, "failed").await;
    }
}

#[tokio::test(start_paused = true)]
async fn resolution_before_rebuild_withdraws_only_unseen_recovered_attempts_once() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, false).await;
    phone.android_hello(true).await;
    deliver_ask(&fx, "unseen");
    let alert: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    deliver_ask(&fx, "seen");
    phone.recv(t::PUSH_DELIVER).await;
    phone
        .send(&wire::RequestSeen {
            request_id: "seen".into(),
        })
        .await;
    fx.settle().await;
    let fx = fx.handoff().await;
    for id in ["seen", "unseen", "unseen"] {
        fx.gateway.resolve_and_wait(id, Resolution::Expired).await;
    }
    phone.android_hello(true).await;
    let withdrawal: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert_eq!(withdrawal.kind, "replace");
    assert_eq!(withdrawal.payload.k, "resolved");
    assert_eq!(withdrawal.collapse_id, alert.collapse_id);
    assert_ne!(withdrawal.event_id, alert.event_id);
    assert!(!phone.gets(t::PUSH_DELIVER, 5 * SECOND).await);
    assert_eq!(
        fx.host.recovery.lock().unwrap().as_ref().unwrap()["deliveries"],
        serde_json::json!({})
    );
}

#[tokio::test(start_paused = true)]
async fn legacy_push_checkpoint_migrates_and_withdraws_after_restart() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone().await;
    phone.set_presence(true, false).await;
    deliver_ask(&fx, "req1");
    fx.settle().await;
    fx.gateway.suspend().await.unwrap();
    fx.host.recovery.lock().unwrap().as_mut().unwrap()["deliveries"]["req1"][&phone.phone_id] =
        serde_json::json!({"mqtt_sent_ms": null, "acked": false, "pushed": true, "seen": false});
    let fx = Fixture::build(fx.dir, fx.broker, fx.host).await;
    phone.android_hello(true).await;
    deliver_ask(&fx, "req1");
    fx.settle().await;
    assert_eq!(
        fx.host.recovery.lock().unwrap().as_ref().unwrap()["deliveries"]["req1"][&phone.phone_id]
            ["alert_attempted"],
        true
    );
    fx.gateway
        .resolve_and_wait("req1", Resolution::Expired)
        .await;
    let withdrawal: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert_eq!(withdrawal.payload.k, "resolved");
}

#[tokio::test(start_paused = true)]
async fn offline_withdrawal_and_displayed_reconciliation_send_one_replacement() {
    let fx = Fixture::new().await;
    let mut phone = fx.pair_phone_without_push().await;
    phone.set_presence(true, false).await;
    phone.android_hello(true).await;
    deliver_ask(&fx, "req1");
    let alert: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    phone.set_presence(false, false).await;
    fx.gateway
        .resolve_and_wait("req1", Resolution::Expired)
        .await;
    phone.set_presence(true, false).await;
    phone
        .hello_with(|h| {
            h.bg_mqtt_push = true;
            h.defer_sync = true;
            h.displayed_request_ids = vec!["req1".into()];
        })
        .await;
    let replacement: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert_eq!(replacement.payload.k, "resolved");
    assert_eq!(replacement.collapse_id, alert.collapse_id);
    assert_ne!(replacement.event_id, alert.event_id);
    assert!(!phone.gets(t::PUSH_DELIVER, 5 * SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn unifiedpush_registration_probe_verification_and_direct_delivery_without_relay() {
    let fx = Fixture::new().await;
    // Clear the relay URL to prove UnifiedPush dispatches directly with zero public relay dependency.
    fx.gateway
        .cmd
        .send(Cmd::Run(Box::new(|actor| {
            actor.cfg.relay_url = String::new();
        })))
        .unwrap();
    let mut phone = fx.pair_phone_without_push().await;
    phone.hello().await;

    let sample_p256dh =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    let sample_auth = "BTBZMqHH6r4Tts7J_aSIgg";

    // Reject missing WebPush keys or invalid scheme with structured error + unchanged missing state.
    phone
        .send(&wire::PushRegister {
            provider: Some("unifiedpush".into()),
            verified: Some(true),
            handle: "https://ntfy.example.com/up_secret".into(),
            env: "direct".into(),
            expires_at: BASE_MS / 1000 + 86400,
            p256dh: None,
            auth: None,
        })
        .await;
    let err: wire::ErrorBody = phone.recv_body(t::ERROR).await;
    assert_eq!(err.code, "invalid_push_registration");
    let state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(state.status, "missing");

    // Valid UnifiedPush registration always starts unverified until a matching probe ACK returns.
    phone
        .send(&wire::PushRegister {
            provider: Some("unifiedpush".into()),
            verified: Some(true),
            handle: "https://ntfy.example.com/up_secret".into(),
            env: "direct".into(),
            expires_at: BASE_MS / 1000 + 86400,
            p256dh: Some(sample_p256dh.into()),
            auth: Some(sample_auth.into()),
        })
        .await;
    let reg_state: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(reg_state.status, "ok");
    assert_eq!(reg_state.provider.as_deref(), Some("unifiedpush"));
    assert_eq!(reg_state.verified, Some(false));
    let gen = reg_state.reg_generation.unwrap();
    assert_eq!(
        fx.gateway.state().await.unwrap().phones[0]
            .push_transport
            .as_deref(),
        Some("unifiedpush_unverified")
    );

    // Unverified UnifiedPush must NOT dispatch alerts yet.
    phone.set_presence(false, false).await;
    deliver_ask(&fx, "req-unverified");
    fx.settle().await;
    assert_eq!(fx.pusher.unified_count(), 0);
    assert_eq!(fx.pusher.count(), 0);

    // Run lock-screen probe verification end-to-end.
    phone.set_presence(true, true).await;
    phone
        .send(&wire::PushProbe {
            probe_nonce: "up-probe-1".into(),
            reg_generation: gen,
            delay_secs: Some(5),
        })
        .await;
    phone.set_presence(false, false).await;
    let sent = probe_status(&mut phone, gen, "sent").await;
    assert_eq!(sent.verified, Some(false));
    let accepted = probe_status(&mut phone, gen, "accepted").await;
    assert_eq!(accepted.verified, Some(false));
    assert_eq!(fx.pusher.unified_count(), 1);
    let probe_delivery = fx.pusher.last_unified().unwrap();
    assert_eq!(
        probe_delivery.endpoint,
        "https://ntfy.example.com/up_secret"
    );
    assert_eq!(probe_delivery.p256dh, sample_p256dh);
    assert_eq!(probe_delivery.auth, sample_auth);
    assert_eq!(probe_delivery.ttl_secs, 300);
    assert_eq!(probe_delivery.urgency, "high");
    assert_eq!(probe_delivery.topic, None);

    // Phone acknowledges lock-screen probe -> verified becomes true.
    phone.set_presence(true, true).await;
    phone
        .send(&wire::PushProbeAck {
            probe_nonce: "up-probe-1".into(),
            reg_generation: gen,
        })
        .await;
    let verified: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(verified.provider.as_deref(), Some("unifiedpush"));
    assert_eq!(verified.verified, Some(true));
    assert_eq!(
        fx.gateway.state().await.unwrap().phones[0]
            .push_transport
            .as_deref(),
        Some("unifiedpush_verified")
    );

    // Verified UnifiedPush catches up pending alerts and dispatches new offline requests directly with RFC 8030 topic & urgency.
    phone.set_presence(false, false).await;
    deliver_ask(&fx, "req-live");
    fx.settle().await;
    assert_eq!(fx.pusher.unified_count(), 3);
    assert_eq!(fx.pusher.count(), 0);
    let alert = fx.pusher.last_unified().unwrap();
    assert_eq!(alert.ttl_secs, 86_400);
    assert_eq!(alert.urgency, "high");
    assert_eq!(alert.topic.as_deref(), Some("rq-req-live"));

    // 410 Gone marks the subscription gone & unverified and notifies the phone.
    *fx.pusher.outcome.lock().unwrap() = Some(PushOutcome::Gone);
    fx.gateway
        .resolve_and_wait("req-live", Resolution::Expired)
        .await;
    let gone: wire::PushState = phone.recv_body(t::PUSH_STATE).await;
    assert_eq!(gone.status, "gone");
    assert_eq!(gone.verified, Some(false));
}
