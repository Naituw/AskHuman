use std::sync::atomic::Ordering;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::testkit::*;
use super::*;
use crate::agents::skill_catalog::SkillScope;
use crate::codex_desktop::LaunchTarget;
use crate::ios::wire::{self, t, TodoOption};

const SECOND: Duration = Duration::from_secs(1);

/// Lets the hello burst and the one the Mac repeats a second after it connected pass.
async fn settle_hello(phone: &mut TestPhone) {
    phone.recv(t::SLOT_STATE).await;
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    phone.clear_queue();
}

/// A live phone and a working Agent `claude:s1`.
async fn with_agent() -> (Fixture, TestPhone) {
    let fx = Fixture::new().await;
    fx.host.set_agents(vec![
        sample_agent("claude:s1", "working"),
        sample_agent("claude:s2", "working"),
    ]);
    let mut phone = fx.live_phone().await;
    settle_hello(&mut phone).await;
    (fx, phone)
}

fn interject(id: &str, agent_key: &str, text: &str) -> wire::InterjectSend {
    wire::InterjectSend {
        expected_revision: None,
        client_msg_id: id.into(),
        agent_key: agent_key.into(),
        text: text.into(),
        files: Vec::new(),
    }
}

async fn ack(phone: &mut TestPhone) -> wire::InterjectAck {
    phone.recv_body(t::INTERJECT_ACK).await
}

// ---------------------------------------------------------------- interjections

#[tokio::test(start_paused = true)]
async fn an_interjection_reaches_a_working_agent() {
    let (fx, mut phone) = with_agent().await;
    phone
        .send(&interject("i1", "claude:s1", "  also run the linter \n"))
        .await;
    let reply = ack(&mut phone).await;
    assert_eq!(reply.client_msg_id, "i1");
    assert_eq!(reply.agent_key, "claude:s1");
    assert_eq!(reply.status, "queued");
    assert_eq!(reply.pending, 1);
    assert!(reply.reason.is_none());
    assert_eq!(
        *fx.host.interjects.lock().unwrap(),
        [(
            phone.phone_id.clone(),
            "claude:s1".to_string(),
            "also run the linter".to_string(),
            0
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn interjections_are_refused_with_a_reason() {
    let (fx, mut phone) = with_agent().await;
    fx.host.update_agent("claude:s2", |a| {
        a.state = "idle".into();
        a.can_interject.ok = false;
        a.can_interject.reason = Some("notWorking".into());
    });
    fx.host.agents.lock().unwrap().push({
        let mut other = sample_agent("codex:s3", "working");
        other.can_interject.ok = false;
        other.can_interject.reason = Some("unsupported".into());
        other
    });
    let cases = [
        ("i1", "claude:s2", "go on", "notWorking"),
        ("i2", "claude:nope", "go on", "notFound"),
        ("i3", "claude:s1", "   ", "empty"),
        ("i4", "codex:s3", "go on", "unsupported"),
    ];
    for (id, key, text, reason) in cases {
        phone.send(&interject(id, key, text)).await;
        let reply = ack(&mut phone).await;
        assert_eq!(reply.status, "rejected", "{id}");
        assert_eq!(reply.reason.as_deref(), Some(reason), "{id}");
    }
    phone
        .send(&interject("i5", "claude:s1", &"x".repeat(20_001)))
        .await;
    assert_eq!(ack(&mut phone).await.reason.as_deref(), Some("tooLong"));
    assert!(
        fx.host.interjects.lock().unwrap().is_empty(),
        "nothing reached the Agent"
    );
}

#[tokio::test(start_paused = true)]
async fn what_the_host_says_is_passed_on() {
    let (fx, mut phone) = with_agent().await;
    *fx.host.interject_result.lock().unwrap() = Some(InterjectResult {
        started_control: None,
        status: "delivered",
        reason: None,
        pending: 0,
    });
    phone.send(&interject("i1", "claude:s1", "now")).await;
    assert_eq!(ack(&mut phone).await.status, "delivered");

    *fx.host.interject_result.lock().unwrap() = Some(InterjectResult::rejected("hooksOff"));
    phone.send(&interject("i2", "claude:s1", "again")).await;
    let reply = ack(&mut phone).await;
    assert_eq!(reply.status, "rejected");
    assert_eq!(reply.reason.as_deref(), Some("hooksOff"));
}

#[tokio::test(start_paused = true)]
async fn repeating_an_interjection_does_not_queue_it_twice() {
    let (fx, mut phone) = with_agent().await;
    let send = interject("i1", "claude:s1", "stop using unwrap");
    phone.send(&send).await;
    let first = ack(&mut phone).await;
    phone.send(&send).await;
    let again = ack(&mut phone).await;
    assert_eq!(first, again);
    assert_eq!(fx.host.interjects.lock().unwrap().len(), 1);

    phone
        .send(&interject("i1", "claude:s1", "something else"))
        .await;
    let conflict = ack(&mut phone).await;
    assert_eq!(conflict.status, "rejected");
    assert_eq!(conflict.reason.as_deref(), Some("conflict"));
    assert_eq!(fx.host.interjects.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_slow_desktop_send_does_not_block_requests_or_submit_duplicates() {
    let (fx, mut phone) = with_agent().await;
    fx.host
        .set_agents(vec![sample_agent("codex:desktop", "idle")]);
    fx.host.update_agent("codex:desktop", |agent| {
        agent.can_interject = wire::CanInterject {
            ok: true,
            reason: None,
        }
    });
    fx.host.interject_delay_ms.store(5_000, Ordering::SeqCst);
    *fx.host.interject_result.lock().unwrap() = Some(InterjectResult {
        started_control: None,
        status: "delivered",
        reason: None,
        pending: 0,
    });
    let message = interject("desktop-message", "codex:desktop", "continue");
    phone.send(&message).await;
    phone.send(&message).await;
    // An unrelated query must be answered while the native app is still sending.
    phone
        .send(&wire::InterjectQuery {
            client_msg_id: None,
            editable: false,
            take: false,
            agent_key: "codex:desktop".into(),
        })
        .await;
    assert!(phone
        .recv_within(t::INTERJECT_STATE, SECOND)
        .await
        .is_some());
    assert!(
        !phone.gets(t::INTERJECT_ACK, SECOND).await,
        "no premature success or rejection"
    );
    let first = ack(&mut phone).await;
    assert_eq!(first.status, "delivered");
    assert_eq!(first.pending, 0);
    phone.send(&message).await;
    assert_eq!(ack(&mut phone).await, first);
    assert_eq!(fx.host.interjects.lock().unwrap().len(), 1);
    assert_eq!(*fx.host.interject_ids.lock().unwrap(), ["desktop-message"]);
}

#[tokio::test(start_paused = true)]
async fn an_uncertain_desktop_send_is_replayed_without_sending_again() {
    let (fx, mut phone) = with_agent().await;
    fx.host
        .set_agents(vec![sample_agent("codex:desktop", "working")]);
    *fx.host.interject_result.lock().unwrap() = Some(InterjectResult::rejected("desktopUnknown"));
    let message = interject("desktop-unknown", "codex:desktop", "also check this");
    phone.send(&message).await;
    let first = ack(&mut phone).await;
    assert_eq!(first.reason.as_deref(), Some("desktopUnknown"));
    phone.send(&message).await;
    assert_eq!(ack(&mut phone).await, first);
    assert_eq!(fx.host.interjects.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn editable_query_only_takes_when_requested() {
    let (fx, mut phone) = with_agent().await;
    *fx.host.interject_pending.lock().unwrap() = (1, "draft".into());
    for (take, recalled, pending) in [(false, None, 1), (true, Some(1), 0), (true, Some(0), 0)] {
        phone
            .send(&wire::InterjectQuery {
                client_msg_id: None,
                agent_key: "claude:s1".into(),
                editable: true,
                take,
            })
            .await;
        let result: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
        assert_eq!((result.recalled, result.pending), (recalled, pending));
        assert_eq!(
            result.text.as_deref(),
            Some(if recalled == Some(0) { "" } else { "draft" })
        );
    }
}

#[tokio::test(start_paused = true)]
async fn journaled_recall_replays_the_original_text_and_rejects_conflicts() {
    let (fx, mut phone) = with_agent().await;
    *fx.host.interject_pending.lock().unwrap() = (2, "first\n\nsecond".into());
    let mut query = wire::InterjectQuery {
        client_msg_id: Some("recall".into()),
        agent_key: "claude:s1".into(),
        editable: true,
        take: true,
    };
    phone.send(&query).await;
    let first: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
    assert_eq!(first.client_msg_id, query.client_msg_id);
    assert_eq!(first.text.as_deref(), Some("first\n\nsecond"));
    assert_eq!((first.recalled, first.pending), (Some(2), 0));
    assert_eq!(fx.host.interject_pending.lock().unwrap().0, 0);
    phone.send(&query).await;
    let replay: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
    assert_eq!(replay, first);

    *fx.host.interject_pending.lock().unwrap() = (1, "later".into());
    query.agent_key = "claude:s2".into();
    phone.send(&query).await;
    let conflict: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
    assert_eq!(conflict.client_msg_id, query.client_msg_id);
    assert_eq!(
        (conflict.pending, conflict.recalled, conflict.text),
        (1, None, None)
    );
    assert_eq!(
        *fx.host.interject_pending.lock().unwrap(),
        (1, "later".into())
    );
}

#[tokio::test(start_paused = true)]
async fn oversized_recall_refuses_without_removing_queued_entries() {
    let (fx, mut phone) = with_agent().await;
    // 700 KB ASCII fits raw JSON but exceeds the 900 KB limit once sealed into a JSON envelope.
    let huge = "x".repeat(700_000);
    *fx.host.interject_pending.lock().unwrap() = (1, huge.clone());
    phone
        .send(&wire::InterjectQuery {
            client_msg_id: Some("oversized".into()),
            agent_key: "claude:s1".into(),
            editable: true,
            take: true,
        })
        .await;
    let result: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
    assert_eq!(result.client_msg_id.as_deref(), Some("oversized"));
    assert_eq!(result.recalled, None);
    assert_eq!(result.text, None);
    assert_eq!(result.pending, 1);
    assert_eq!(
        *fx.host.interject_pending.lock().unwrap(),
        (1, huge.clone())
    );

    // Untracked take without clientMsgId enforces the same downlink wire-size bound.
    phone
        .send(&wire::InterjectQuery {
            client_msg_id: None,
            agent_key: "claude:s1".into(),
            editable: true,
            take: true,
        })
        .await;
    let untagged: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
    assert_eq!(untagged.recalled, None);
    assert_eq!(untagged.text, None);
    assert_eq!(untagged.pending, 1);
    assert_eq!(*fx.host.interject_pending.lock().unwrap(), (1, huge));
}

#[tokio::test(start_paused = true)]
async fn queued_interjections_can_be_read_and_withdrawn() {
    let (fx, mut phone) = with_agent().await;
    *fx.host.interject_pending.lock().unwrap() = (2, "first\n\nsecond".into());
    phone
        .send(&wire::InterjectQuery {
            client_msg_id: Some("preview".into()),
            editable: false,
            take: false,
            agent_key: "claude:s1".into(),
        })
        .await;
    let state: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
    assert_eq!(state.client_msg_id.as_deref(), Some("preview"));
    assert_eq!(state.pending, 2);
    assert_eq!(state.text.as_deref(), Some("first\n\nsecond"));

    phone
        .send(&wire::InterjectClear {
            client_msg_id: "c1".into(),
            agent_key: "claude:s1".into(),
        })
        .await;
    let state: wire::InterjectState = phone.recv_body(t::INTERJECT_STATE).await;
    assert_eq!(state.pending, 0);
    assert_eq!(state.client_msg_id.as_deref(), Some("c1"));
    assert!(state.text.is_none());
    assert_eq!(*fx.host.cleared.lock().unwrap(), ["claude:s1"]);
}

#[tokio::test(start_paused = true)]
async fn the_phone_hears_when_an_interjection_was_read_by_the_agent() {
    let (fx, mut phone) = with_agent().await;
    fx.gateway.interject_consumed(&phone.phone_id, "claude:s1");
    let consumed: wire::InterjectConsumed = phone.recv_body(t::INTERJECT_CONSUMED).await;
    assert_eq!(consumed.agent_key, "claude:s1");

    phone.set_presence(true, false).await;
    fx.gateway.interject_consumed(&phone.phone_id, "claude:s1");
    assert!(!phone.gets(t::INTERJECT_CONSUMED, 2 * SECOND).await);
}

// ---------------------------------------------------------------- interjection files

fn sha_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Uploads `data` for an Agent in one chunk and waits until the Mac has it; returns the upload id.
async fn upload_for_agent(
    phone: &mut TestPhone,
    name: &str,
    mime: &str,
    data: &[u8],
    key: &str,
) -> String {
    let begin = agent_upload(name, mime, data, key);
    upload_one_chunk(phone, &begin, data).await;
    begin.upload_id
}

fn agent_upload(name: &str, mime: &str, data: &[u8], key: &str) -> wire::UploadBegin {
    wire::UploadBegin {
        upload_id: crypto::new_id(),
        name: name.into(),
        mime: mime.into(),
        size: data.len() as u64,
        chunks: 1,
        sha256: sha_hex(data),
        scope: wire::UploadScope {
            task_id: None,
            request_id: None,
            agent_key: Some(key.into()),
        },
    }
}

async fn upload_one_chunk(phone: &mut TestPhone, begin: &wire::UploadBegin, data: &[u8]) {
    phone.send(begin).await;
    let begun: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(begun.status, "ok", "{:?}", begun.reason);
    phone
        .send(&wire::UploadChunk {
            upload_id: begin.upload_id.clone(),
            index: 0,
            data: crypto::b64u(data),
        })
        .await;
    loop {
        let reply: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
        if reply.status != "ok" {
            assert_eq!(reply.status, "complete", "{:?}", reply.reason);
            return;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn retrying_a_consumed_upload_replays_the_ack_and_preserves_the_file() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let mut other_phone = fx.live_phone().await;
    settle_hello(&mut other_phone).await;
    let data = b"note";
    let begin = agent_upload("note.txt", "text/plain", data, "claude:s1");
    upload_one_chunk(&mut phone, &begin, data).await;
    let mut send = interject("m1", "claude:s1", "see attached");
    send.files.push(begin.upload_id.clone());
    phone.send(&send).await;
    let first = ack(&mut phone).await;
    assert_eq!(first.status, "queued");
    let path = fx.host.staged.lock().unwrap()[0].path.clone();

    // Another phone, different filename, or different scope/agent cannot hijack the consumed upload.
    other_phone.send(&begin).await;
    let cross_phone: wire::UploadAck = other_phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(cross_phone.status, "error");
    assert_eq!(cross_phone.reason.as_deref(), Some("invalid"));

    let mut wrong_name = begin.clone();
    wrong_name.name = "sibling.txt".into();
    phone.send(&wrong_name).await;
    let sibling_ack: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(sibling_ack.status, "error");
    assert_eq!(sibling_ack.reason.as_deref(), Some("invalid"));
    assert!(!path.parent().unwrap().join("sibling.txt").exists());
    assert_eq!(std::fs::read(&path).unwrap(), data);

    let mut wrong_agent = begin.clone();
    wrong_agent.scope.agent_key = Some("claude:s2".into());
    phone.send(&wrong_agent).await;
    let cross_agent: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(cross_agent.status, "error");
    assert_eq!(cross_agent.reason.as_deref(), Some("invalid"));

    let mut wrong_scope = begin.clone();
    wrong_scope.scope.agent_key = None;
    wrong_scope.scope.task_id = Some("other-task".into());
    phone.send(&wrong_scope).await;
    let cross_scope: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(cross_scope.status, "error");
    assert_eq!(cross_scope.reason.as_deref(), Some("invalid"));

    // A restarted phone no longer knows the Mac has the file.
    phone.send(&begin).await;
    let reply: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(reply.status, "complete");
    assert_eq!(reply.next_index, begin.chunks);
    phone.send(&send).await;
    assert_eq!(ack(&mut phone).await, first);
    assert_eq!(fx.host.interjects.lock().unwrap().len(), 1);

    // Revalidating an active staged upload refreshes touched_ms so it outlives the original deadline,
    // while an untouched idle upload expires on the same tick.
    let kept = agent_upload("kept.txt", "text/plain", data, "claude:s1");
    upload_one_chunk(&mut phone, &kept, data).await;
    let idle = upload_for_agent(&mut phone, "idle.txt", "text/plain", data, "claude:s1").await;
    let kept_path = fx
        .dir
        .path()
        .join("uploads")
        .join(&kept.upload_id)
        .join("kept.txt");
    let idle_path = fx.dir.path().join("uploads").join(idle).join("idle.txt");
    assert!(kept_path.exists() && idle_path.exists());
    tokio::time::advance(Duration::from_millis((assets::UPLOAD_IDLE_MS / 2) as u64)).await;
    phone.send(&kept).await;
    let refreshed: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(refreshed.status, "complete");
    tokio::time::advance(Duration::from_millis(
        (assets::UPLOAD_IDLE_MS / 2 + 60_000) as u64,
    ))
    .await;
    tokio::time::sleep(SECOND).await;
    assert!(!idle_path.exists());
    assert!(kept_path.exists());
    assert_eq!(std::fs::read(&path).unwrap(), data);

    let mut wrong = begin;
    wrong.sha256 = sha_hex(b"oops");
    phone.send(&wrong).await;
    let reply: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(reply.status, "error");
    assert_eq!(reply.reason.as_deref(), Some("invalid"));
    assert_eq!(std::fs::read(&path).unwrap(), data);
}

#[tokio::test(start_paused = true)]
async fn rejection_before_taking_uploads_frees_staging_quota_for_rotated_retry() {
    let (fx, mut phone) = with_agent().await;
    let mut ids = Vec::new();
    for i in 0..wire::MAX_REPLY_ATTACHMENTS {
        ids.push(
            upload_for_agent(
                &mut phone,
                &format!("p{i}.txt"),
                "text/plain",
                b"x",
                "claude:s1",
            )
            .await,
        );
    }
    // Agent stops being interjectable before send arrives -> prepare_interject rejects before take.
    fx.host.agents.lock().unwrap()[0].can_interject = wire::CanInterject {
        ok: false,
        reason: Some("notWorking".into()),
    };
    let mut failed = interject("m-fail", "claude:s1", "hello");
    failed.files = ids;
    phone.send(&failed).await;
    assert_eq!(ack(&mut phone).await.reason.as_deref(), Some("notWorking"));

    // Agent becomes interjectable again; rotated fresh uploads must not hit "tooMany".
    fx.host.agents.lock().unwrap()[0].can_interject = wire::CanInterject {
        ok: true,
        reason: None,
    };
    let fresh = upload_for_agent(&mut phone, "retry.txt", "text/plain", b"x", "claude:s1").await;
    let mut ok_send = interject("m-ok", "claude:s1", "hello");
    ok_send.files = vec![fresh];
    phone.send(&ok_send).await;
    assert_eq!(ack(&mut phone).await.status, "queued");
}

#[tokio::test(start_paused = true)]
async fn replaying_five_attachments_releases_borrowed_quota_and_corrupt_borrowed_file_does_not_break_restore(
) {
    let (fx, mut phone) = with_agent().await;
    let mut begins = Vec::new();
    for i in 0..wire::MAX_REPLY_ATTACHMENTS {
        let data = format!("file-{i}");
        let begin = agent_upload(
            &format!("f{i}.txt"),
            "text/plain",
            data.as_bytes(),
            "claude:s1",
        );
        upload_one_chunk(&mut phone, &begin, data.as_bytes()).await;
        begins.push(begin);
    }
    let mut send = interject("m-five", "claude:s1", "five files");
    send.files = begins.iter().map(|b| b.upload_id.clone()).collect();
    phone.send(&send).await;
    let first = ack(&mut phone).await;
    assert_eq!(first.status, "queued");

    // Replaying all 5 uploads + InterjectSend must release the borrowed staging quota immediately.
    for begin in &begins {
        phone.send(begin).await;
        let reply: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
        assert_eq!(reply.status, "complete");
    }
    phone.send(&send).await;
    assert_eq!(ack(&mut phone).await, first);

    // A fresh upload to the same Agent must NOT fail with "tooMany".
    let extra = agent_upload("extra.txt", "text/plain", b"more", "claude:s1");
    upload_one_chunk(&mut phone, &extra, b"more").await;

    // Borrow one consumed upload again, corrupt the consumed file on disk, and verify Uploads::restore
    // discards the borrowed reference instead of rejecting the whole checkpoint.
    phone.send(&begins[0]).await;
    let borrowed: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(borrowed.status, "complete");
    let borrowed_path = fx
        .dir
        .path()
        .join("uploads")
        .join(&begins[0].upload_id)
        .join(&begins[0].name);
    let owned_path = fx
        .dir
        .path()
        .join("uploads")
        .join(&extra.upload_id)
        .join(&extra.name);
    assert!(owned_path.exists());
    // Force a snapshot check via Uploads::restore on an explicit borrowed+owned snapshot.
    let snapshot = serde_json::json!({
        "by_id": {
            &begins[0].upload_id: {
                "phone_id": phone.phone_id,
                "name": begins[0].name,
                "mime": begins[0].mime,
                "size": begins[0].size,
                "chunks": begins[0].chunks,
                "sha256": begins[0].sha256,
                "request_id": null,
                "agent_key": "claude:s1",
                "task_id": null,
                "next": begins[0].chunks,
                "received": begins[0].size,
                "path": borrowed_path,
                "complete": true,
                "touched_ms": 0,
                "owns_file": false
            },
            &extra.upload_id: {
                "phone_id": phone.phone_id,
                "name": extra.name,
                "mime": extra.mime,
                "size": extra.size,
                "chunks": extra.chunks,
                "sha256": extra.sha256,
                "request_id": null,
                "agent_key": "claude:s1",
                "task_id": null,
                "next": extra.chunks,
                "received": extra.size,
                "path": owned_path,
                "complete": true,
                "touched_ms": 0,
                "owns_file": true
            }
        }
    });
    std::fs::write(&borrowed_path, b"modified-by-recipient").unwrap();
    let restored = assets::Uploads::restore(snapshot, fx.dir.path()).unwrap();
    assert_eq!(
        restored.snapshot().unwrap()["by_id"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn a_new_interjection_can_reuse_a_file_consumed_before_rejection() {
    let (fx, mut phone) = with_agent().await;
    let data = b"note";
    let begin = agent_upload("note.txt", "text/plain", data, "claude:s1");
    upload_one_chunk(&mut phone, &begin, data).await;
    let mut send = interject("m1", "claude:s1", "see attached");
    send.files.push(begin.upload_id.clone());
    *fx.host.interject_result.lock().unwrap() =
        Some(InterjectResult::rejected("desktopSendFailed"));
    phone.send(&send).await;
    assert_eq!(
        ack(&mut phone).await.reason.as_deref(),
        Some("desktopSendFailed")
    );
    let path = fx.host.staged.lock().unwrap()[0].path.clone();

    *fx.host.interject_result.lock().unwrap() = None;
    phone.send(&begin).await;
    let reply: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(reply.status, "complete");
    send.client_msg_id = "m2".into();
    phone.send(&send).await;
    assert_eq!(ack(&mut phone).await.status, "queued");
    assert_eq!(fx.host.staged.lock().unwrap()[0].path, path);
    assert_eq!(std::fs::read(path).unwrap(), data);
}

#[tokio::test(start_paused = true)]
async fn files_are_uploaded_for_an_agent_and_handed_to_the_host() {
    let (fx, mut phone) = with_agent().await;
    let data = b"fn main() {}\n";
    let id = upload_for_agent(&mut phone, "main.rs", "text/x-rust", data, "claude:s1").await;
    let mut send = interject("i1", "claude:s1", "see attached");
    send.files = vec![id];
    phone.send(&send).await;
    assert_eq!(ack(&mut phone).await.status, "queued");

    let staged = fx.host.staged.lock().unwrap().clone();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].name, "main.rs");
    assert_eq!(staged[0].size, data.len() as u64);
    assert!(!staged[0].is_image);
    assert_eq!(std::fs::read(&staged[0].path).unwrap(), data);
}

#[tokio::test(start_paused = true)]
async fn an_upload_only_belongs_to_the_agent_it_was_made_for() {
    let (fx, mut phone) = with_agent().await;
    let id = upload_for_agent(&mut phone, "a.png", "image/png", b"png", "claude:s1").await;
    let mut send = interject("i1", "claude:s2", "wrong agent");
    send.files = vec![id.clone()];
    phone.send(&send).await;
    let reply = ack(&mut phone).await;
    assert_eq!(reply.status, "rejected");
    assert_eq!(reply.reason.as_deref(), Some("attachment"));
    assert!(fx.host.interjects.lock().unwrap().is_empty());

    // The upload survives the failed attempt: the right agent can still use it.
    let mut send = interject("i2", "claude:s1", "right agent");
    send.files = vec![id];
    phone.send(&send).await;
    assert_eq!(ack(&mut phone).await.status, "queued");
    assert!(fx.host.staged.lock().unwrap()[0].is_image);
}

#[tokio::test(start_paused = true)]
async fn uploads_for_unknown_agents_are_refused() {
    let (_fx, mut phone) = with_agent().await;
    phone
        .send(&wire::UploadBegin {
            upload_id: crypto::new_id(),
            name: "a.txt".into(),
            mime: "text/plain".into(),
            size: 1,
            chunks: 1,
            sha256: sha_hex(b"a"),
            scope: wire::UploadScope {
                task_id: None,
                request_id: None,
                agent_key: Some("claude:nope".into()),
            },
        })
        .await;
    let reply: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(reply.status, "error");
    assert_eq!(reply.reason.as_deref(), Some("gone"));
}

// ---------------------------------------------------------------- new tasks

fn create(id: &str, text: &str) -> wire::TaskCreate {
    wire::TaskCreate {
        files: Vec::new(),
        skills: Vec::new(),
        speed: None,
        allow_max: false,
        client_msg_id: id.into(),
        workspace_id: "ws1".into(),
        agent_kind: "claude".into(),
        permission: "default".into(),
        todo_id: None,
        text: text.into(),
        model: None,
        effort: None,
        mark: None,
    }
}

async fn status(phone: &mut TestPhone) -> wire::TaskStatus {
    phone.recv_body(t::TASK_STATUS).await
}

/// Asks for the options the way the app does before creating anything.
async fn load_options(phone: &mut TestPhone) -> wire::TaskOptions {
    phone.send(&wire::TaskOptionsGet::default()).await;
    phone.recv_body(t::TASK_OPTIONS).await
}

#[tokio::test(start_paused = true)]
async fn options_forward_selective_refresh_to_host() {
    let (fx, mut phone) = with_agent().await;
    let request = wire::TaskOptionsGet {
        req_id: Some("r2".into()),
        force_reload: Some(true),
        agent_kind: Some("antigravity".into()),
    };
    phone.send(&request).await;
    let options: wire::TaskOptions = phone.recv_body(t::TASK_OPTIONS).await;
    assert_eq!(options.req_id, request.req_id);
    assert_eq!(*fx.host.options_requests.lock().unwrap(), [request]);
}

#[tokio::test(start_paused = true)]
async fn options_come_from_the_host() {
    let (fx, mut phone) = with_agent().await;
    let options = load_options(&mut phone).await;
    assert!(options.enabled);
    assert_eq!(options.workspaces.len(), 1);
    assert_eq!(options.workspaces[0].id, "ws1");
    assert_eq!(options.agents[0].kind, "claude");

    fx.host.choices.lock().unwrap().options.enabled = false;
    fx.host.choices.lock().unwrap().options.blocked = Some("disabled".into());
    let options = load_options(&mut phone).await;
    assert!(!options.enabled);
    assert_eq!(options.blocked.as_deref(), Some("disabled"));
}

#[tokio::test(start_paused = true)]
async fn todos_are_only_offered_for_workspaces_from_the_options() {
    let (fx, mut phone) = with_agent().await;
    let choices: Vec<_> = (1..=15)
        .map(|i| TodoOption {
            id: format!("t{i}"),
            text: format!("Fix flaky test {i}"),
            auto: i % 2 == 0,
            attachments: 1,
        })
        .collect();
    fx.host.todos.lock().unwrap().todos = choices.clone();
    fx.host.todos.lock().unwrap().overflow = 3;
    let ask = wire::TaskTodosGet {
        workspace_id: "ws1".into(),
    };
    phone.send(&ask).await;
    let todos: wire::TaskTodos = phone.recv_body(t::TASK_TODOS).await;
    assert!(todos.todos.is_empty(), "no options loaded yet");

    load_options(&mut phone).await;
    phone.send(&ask).await;
    let todos: wire::TaskTodos = phone.recv_body(t::TASK_TODOS).await;
    assert_eq!(todos.workspace_id, "ws1");
    assert_eq!(todos.todos, choices, "the full list reaches the phone");
    assert_eq!(todos.overflow, 3);

    phone
        .send(&wire::TaskTodosGet {
            workspace_id: "elsewhere".into(),
        })
        .await;
    let todos: wire::TaskTodos = phone.recv_body(t::TASK_TODOS).await;
    assert!(todos.todos.is_empty());
}

#[tokio::test(start_paused = true)]
async fn skill_requests_echo_the_selection_and_only_use_live_workspace_ids() {
    let (fx, mut phone) = with_agent().await;
    let skill = wire::SkillOption {
        name: "review".into(),
        display_name: Some("Review changes".into()),
        description: None,
        scope: SkillScope::Project,
    };
    *fx.host.task_skills_reply.lock().unwrap() = TaskSkillsReply {
        status: "ok".into(),
        delivery_mode: wire::SkillDeliveryMode::FirstNativeRestGuided,
        truncated: true,
        skills: vec![skill.clone()],
    };
    let mut get = wire::TaskSkillsGet {
        req_id: "skills-1".into(),
        workspace_id: "ws1".into(),
        agent_kind: "claude".into(),
        force_reload: None,
    };
    phone.send(&get).await;
    let expired: wire::TaskSkills = phone.recv_body(t::TASK_SKILLS).await;
    assert_eq!(
        expired,
        wire::TaskSkills {
            req_id: get.req_id.clone(),
            workspace_id: get.workspace_id.clone(),
            agent_kind: get.agent_kind.clone(),
            status: "workspaceExpired".into(),
            delivery_mode: wire::SkillDeliveryMode::NativeMulti,
            truncated: None,
            skills: Vec::new(),
        }
    );
    assert!(fx.host.task_skills_calls.lock().unwrap().is_empty());

    load_options(&mut phone).await;
    for reload in [None, Some(true)] {
        get.force_reload = reload;
        phone.send(&get).await;
        let reply: wire::TaskSkills = phone.recv_body(t::TASK_SKILLS).await;
        assert_eq!(
            reply,
            wire::TaskSkills {
                status: "ok".into(),
                delivery_mode: wire::SkillDeliveryMode::FirstNativeRestGuided,
                truncated: Some(true),
                skills: vec![skill.clone()],
                ..expired.clone()
            }
        );
    }
    assert_eq!(
        *fx.host.task_skills_calls.lock().unwrap(),
        [
            ("/tmp/proj".into(), "claude".into(), false),
            ("/tmp/proj".into(), "claude".into(), true),
        ]
    );

    tokio::time::advance(Duration::from_secs(30 * 60 + 1)).await;
    phone.send(&get).await;
    let reply: wire::TaskSkills = phone.recv_body(t::TASK_SKILLS).await;
    assert_eq!(reply, expired);
    assert_eq!(fx.host.task_skills_calls.lock().unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_skill_only_task_replays_but_reordering_its_skills_conflicts() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let mut task = create("skill-only", "  ");
    task.skills = vec!["review".into(), "test".into()];
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    let launched = status(&mut phone).await;
    assert_eq!(launched.stage, "launched");

    phone.send(&task).await;
    assert_eq!(status(&mut phone).await, launched);
    {
        let launches = fx.host.launches.lock().unwrap();
        assert_eq!(launches.len(), 1);
        assert!(launches[0].text.is_empty());
        assert_eq!(launches[0].skills, task.skills);
    }
    task.skills.reverse();
    phone.send(&task).await;
    let failed = status(&mut phone).await;
    assert_eq!(failed.stage, "failed");
    assert_eq!(failed.reason.as_deref(), Some("conflict"));
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_task_carries_its_mark_to_the_host_and_a_different_mark_conflicts() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let mark = wire::MarkView {
        glyph: "R".into(),
        color: "green".into(),
        label: "发布".into(),
    };
    let mut task = create("marked", "build it");
    task.mark = Some(mark.clone());
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    let launched = status(&mut phone).await;
    assert_eq!(launched.stage, "launched");

    // The same task asked again is the same launch, mark included.
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await, launched);
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
    assert_eq!(fx.host.launches.lock().unwrap()[0].mark, Some(mark.clone()));

    // Another mark, or none, under the same id is another task.
    task.mark = Some(wire::MarkView {
        color: "blue".into(),
        ..mark
    });
    phone.send(&task).await;
    let failed = status(&mut phone).await;
    assert_eq!(failed.stage, "failed");
    assert_eq!(failed.reason.as_deref(), Some("conflict"));
    task.mark = None;
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.reason.as_deref(), Some("conflict"));
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_task_without_a_mark_launches_without_one() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    phone.send(&create("plain", "build it")).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    assert_eq!(fx.host.launches.lock().unwrap()[0].mark, None);
}

#[tokio::test(start_paused = true)]
async fn invalid_skill_names_are_refused_before_launch() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let invalid = [
        vec!["review".into(); 9],
        vec![String::new()],
        vec!["界".repeat(129)],
        vec!["review\0".into()],
        vec!["review\n".into()],
    ];
    for (i, skills) in invalid.into_iter().enumerate() {
        let mut task = create(&format!("invalid-skill-{i}"), "build it");
        task.skills = skills;
        phone.send(&task).await;
        let failed = status(&mut phone).await;
        assert_eq!(failed.stage, "failed");
        assert_eq!(failed.reason.as_deref(), Some("invalid"));
    }
    assert!(fx.host.launches.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_skill_unavailable_rejection_replays_without_starting_again() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    *fx.host.task_result.lock().unwrap() = Err("skillUnavailable".into());
    let mut task = create("missing-skill", "");
    task.skills = vec!["gone".into()];
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    let rejected = status(&mut phone).await;
    assert_eq!(rejected.stage, "failed");
    assert_eq!(rejected.reason.as_deref(), Some("skillUnavailable"));

    phone.send(&task).await;
    assert_eq!(status(&mut phone).await, rejected);
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_task_is_launched_once_and_its_agent_followed() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let task = create("n1", "  add dark mode  ");
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    let launched = status(&mut phone).await;
    assert_eq!(launched.stage, "launched");
    assert!(launched.agent_key.is_none());
    {
        let launches = fx.host.launches.lock().unwrap();
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].workspace, "/tmp/proj");
        assert_eq!(launches[0].agent_kind, "claude");
        assert_eq!(launches[0].permission, "default");
        assert_eq!(launches[0].text, "add dark mode");
        assert_eq!(launches[0].phone_id, phone.phone_id);
    }

    fx.gateway.task_matched(&phone.phone_id, "n1", "claude:s9");
    let watching = status(&mut phone).await;
    assert_eq!(watching.stage, "watching");
    assert_eq!(watching.agent_key.as_deref(), Some("claude:s9"));
    let follow: wire::FollowState = phone.recv_body(t::FOLLOW_STATE).await;
    assert_eq!(follow.keys, ["claude:s9"]);

    // The same message again changes nothing: the journal answers.
    phone.send(&task).await;
    let replay = status(&mut phone).await;
    assert_eq!(replay.stage, "launched");
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_task_that_is_still_starting_is_not_started_twice() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    fx.host.task_delay_ms.store(500, Ordering::SeqCst);
    let task = create("n1", "build it");
    phone.send(&task).await;
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
    assert!(!phone.gets(t::TASK_STATUS, 2 * SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn a_session_that_beats_the_launcher_is_still_matched() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    fx.host.task_delay_ms.store(500, Ordering::SeqCst);
    let mut task = create("n1", "build it");
    task.agent_kind = "codex".into();
    phone.send(&task).await;
    let accepted = status(&mut phone).await;
    assert_eq!(accepted.stage, "accepted");
    assert_eq!(accepted.launch_target, None);
    fx.gateway
        .task_launching(&phone.phone_id, "n1", LaunchTarget::Desktop);
    let launching = status(&mut phone).await;
    assert_eq!(launching.stage, "launching");
    assert_eq!(launching.launch_target, Some(LaunchTarget::Desktop));
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await, launching);
    // The desktop app reports the session before the launch call returns.
    fx.gateway.task_matched(&phone.phone_id, "n1", "codex:s9");
    let launched = status(&mut phone).await;
    assert_eq!(launched.stage, "launched");
    assert_eq!(launched.launch_target, launching.launch_target);
    let watching = status(&mut phone).await;
    assert_eq!(watching.stage, "watching");
    assert_eq!(watching.agent_key.as_deref(), Some("codex:s9"));
    assert_eq!(watching.launch_target, launching.launch_target);
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await, launched);
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
    // Nothing is left to time out later.
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert!(!phone.gets(t::TASK_STATUS, SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn a_failed_launch_is_reported_and_replayed() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    *fx.host.task_result.lock().unwrap() = Err("terminalFailed".into());
    let task = create("n1", "build it");
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    let failed = status(&mut phone).await;
    assert_eq!(failed.stage, "failed");
    assert_eq!(failed.reason.as_deref(), Some("terminalFailed"));

    phone.send(&task).await;
    let replay = status(&mut phone).await;
    assert_eq!(
        (replay.stage.as_str(), replay.reason),
        ("failed", failed.reason)
    );
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);

    // Another attempt is a new message and may succeed.
    *fx.host.task_result.lock().unwrap() = Ok(());
    phone.send(&create("n2", "build it")).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
}

#[tokio::test(start_paused = true)]
async fn invalid_tasks_are_refused_before_anything_starts() {
    let (fx, mut phone) = with_agent().await;
    phone.send(&create("n0", "no options loaded")).await;
    let failed = status(&mut phone).await;
    assert_eq!(failed.reason.as_deref(), Some("workspaceExpired"));

    load_options(&mut phone).await;
    let mut unknown = create("n1", "text");
    unknown.workspace_id = "not-offered".into();
    let mut bad_permission = create("n2", "text");
    bad_permission.permission = "root".into();
    let mut no_agent = create("n3", "text");
    no_agent.agent_kind = " ".into();
    let cases = [
        (unknown, "workspaceExpired"),
        (bad_permission, "invalid"),
        (no_agent, "invalid"),
        (create("n4", "   "), "empty"),
        (create("n5", "a\0b"), "invalid"),
        (create("n6", &"x".repeat(3_001)), "invalid"),
    ];
    for (task, reason) in cases {
        let id = task.client_msg_id.clone();
        phone.send(&task).await;
        let failed = status(&mut phone).await;
        assert_eq!(failed.stage, "failed", "{id}");
        assert_eq!(failed.reason.as_deref(), Some(reason), "{id}");
    }
    assert!(fx.host.launches.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_todo_can_stand_in_for_the_text() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let mut task = create("n1", "");
    task.todo_id = Some("t1".into());
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    let launches = fx.host.launches.lock().unwrap();
    assert_eq!(launches[0].todo_id.as_deref(), Some("t1"));
    assert!(launches[0].text.is_empty());
}

// ---------------------------------------------------------------- model and effort

fn with_model(mut task: wire::TaskCreate, model: &str, effort: Option<&str>) -> wire::TaskCreate {
    task.model = Some(model.into());
    task.effort = effort.map(str::to_string);
    task
}

#[tokio::test(start_paused = true)]
async fn the_models_an_agent_offers_reach_the_phone_with_the_options() {
    let (fx, mut phone) = with_agent().await;
    let models = vec![
        wire::ModelOption {
            fast_supported: None,
            max_required: None,
            id: "model-a".into(),
            label: "Model A".into(),
            note: Some("flagship".into()),
            efforts: Some(vec!["low".into(), "high".into()]),
            default_effort: Some("high".into()),
        },
        wire::ModelOption {
            fast_supported: None,
            max_required: None,
            id: "model-b".into(),
            label: "Model B".into(),
            note: None,
            efforts: None,
            default_effort: None,
        },
    ];
    let default_model = wire::DefaultModel {
        fast_supported: None,
        max_required: None,
        label: Some("Model A".into()),
        efforts: Some(vec!["low".into(), "high".into()]),
        default_effort: Some("high".into()),
    };
    {
        let mut choices = fx.host.choices.lock().unwrap();
        choices.options.agents[0].models = Some(models.clone());
        choices.options.agents[0].default_model = Some(default_model.clone());
    }
    let options = load_options(&mut phone).await;
    assert_eq!(options.agents[0].models, Some(models));
    assert_eq!(options.agents[0].default_model, Some(default_model));
}

#[tokio::test(start_paused = true)]
async fn a_picked_model_and_effort_reach_the_host_and_none_means_none() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    phone
        .send(&with_model(
            create("n1", "build it"),
            "model-a",
            Some("high"),
        ))
        .await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    phone.send(&create("n2", "build it too")).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    phone
        .send(&with_model(create("n3", "model only"), "model-b", None))
        .await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    let launches = fx.host.launches.lock().unwrap();
    assert_eq!(launches.len(), 3);
    assert_eq!(launches[0].model.as_deref(), Some("model-a"));
    assert_eq!(launches[0].effort.as_deref(), Some("high"));
    assert_eq!(
        (launches[1].model.as_deref(), launches[1].effort.as_deref()),
        (None, None)
    );
    assert_eq!(launches[2].model.as_deref(), Some("model-b"));
    assert_eq!(launches[2].effort, None);
}

#[tokio::test(start_paused = true)]
async fn a_task_that_names_a_model_is_not_the_same_task_as_one_that_does_not() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let plain = create("n1", "build it");
    phone.send(&plain).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    // Sent again as it was: answered from the journal, nothing starts.
    phone.send(&plain).await;
    assert_eq!(status(&mut phone).await.stage, "launched");
    // The same id with a model is a different message.
    phone
        .send(&with_model(plain.clone(), "model-a", None))
        .await;
    let conflict = status(&mut phone).await;
    assert_eq!(conflict.stage, "failed");
    assert_eq!(conflict.reason.as_deref(), Some("conflict"));
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);

    // And the other way round: a task that carries a model replays as itself, and another
    // model or effort under the same id is a conflict.
    let picked = with_model(create("n2", "build it"), "model-a", Some("high"));
    phone.send(&picked).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    phone.send(&picked).await;
    assert_eq!(status(&mut phone).await.stage, "launched");
    for other in [
        with_model(create("n2", "build it"), "model-b", Some("high")),
        with_model(create("n2", "build it"), "model-a", Some("low")),
        with_model(create("n2", "build it"), "model-a", None),
    ] {
        phone.send(&other).await;
        let conflict = status(&mut phone).await;
        assert_eq!(conflict.reason.as_deref(), Some("conflict"), "{other:?}");
    }
    assert_eq!(fx.host.launches.lock().unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn values_that_cannot_be_a_model_or_an_effort_are_refused_before_anything_starts() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let long = "a".repeat(129);
    let bad_models = [
        "--yolo",
        "-m",
        "a b",
        "a:high",
        "",
        " ",
        "a\nb",
        long.as_str(),
    ];
    for (i, model) in bad_models.iter().enumerate() {
        phone
            .send(&with_model(create(&format!("m{i}"), "text"), model, None))
            .await;
        let failed = status(&mut phone).await;
        assert_eq!(failed.reason.as_deref(), Some("invalid"), "{model:?}");
    }
    for (i, effort) in ["High", "-x", "", "a b", "1x"].iter().enumerate() {
        phone
            .send(&with_model(
                create(&format!("e{i}"), "text"),
                "model-a",
                Some(effort),
            ))
            .await;
        let failed = status(&mut phone).await;
        assert_eq!(failed.reason.as_deref(), Some("invalid"), "{effort:?}");
    }
    // An effort alone (for "Default") is a fine shape; only a bad one is refused.
    let mut effort_only = create("e-only", "text");
    effort_only.effort = Some("--bad".into());
    phone.send(&effort_only).await;
    assert_eq!(status(&mut phone).await.reason.as_deref(), Some("invalid"));
    assert!(fx.host.launches.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_task_that_never_shows_up_is_reported_as_unmatched() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    fx.host.task_delay_ms.store(500, Ordering::SeqCst);
    phone.send(&create("n1", "build it")).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    fx.gateway
        .task_launching(&phone.phone_id, "n1", LaunchTarget::Terminal);
    assert_eq!(status(&mut phone).await.stage, "launching");
    assert_eq!(status(&mut phone).await.stage, "launched");
    tokio::time::sleep(Duration::from_secs(55)).await;
    assert!(!phone.gets(t::TASK_STATUS, SECOND).await);
    let unmatched = status(&mut phone).await;
    assert_eq!(unmatched.stage, "unmatched");
    assert_eq!(unmatched.client_msg_id, "n1");
    assert_eq!(unmatched.launch_target, Some(LaunchTarget::Terminal));

    // A late match is ignored: the phone already moved on.
    fx.gateway.task_matched(&phone.phone_id, "n1", "claude:s9");
    assert!(!phone.gets(t::TASK_STATUS, 2 * SECOND).await);
}

#[tokio::test(start_paused = true)]
async fn a_full_follow_list_leaves_the_new_agent_unfollowed() {
    let (fx, mut phone) = with_agent().await;
    let many: Vec<_> = (0..5)
        .map(|i| sample_agent(&format!("claude:f{i}"), "working"))
        .collect();
    fx.host.agents.lock().unwrap().extend(many);
    // The phone follows what its list shows: give the gateway time to read the new sessions.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    phone.clear_queue();
    for i in 0..5 {
        phone
            .send(&wire::FollowSet {
                client_msg_id: format!("f{i}"),
                agent_key: format!("claude:f{i}"),
                on: true,
            })
            .await;
        let state: wire::FollowState = phone.recv_body(t::FOLLOW_STATE).await;
        assert_eq!(state.keys.len(), i + 1);
    }
    load_options(&mut phone).await;
    phone.send(&create("n1", "build it")).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    fx.gateway.task_matched(&phone.phone_id, "n1", "claude:s9");
    let matched = status(&mut phone).await;
    assert_eq!(matched.stage, "launched");
    assert_eq!(matched.reason.as_deref(), Some("followLimit"));
    assert_eq!(matched.agent_key.as_deref(), Some("claude:s9"));
}

// ---------------------------------------------------------------- the slot

#[tokio::test(start_paused = true)]
async fn taking_over_questions_goes_through_the_host() {
    let (fx, mut phone) = with_agent().await;
    fx.host.slot.lock().unwrap().active = false;
    phone
        .send(&wire::SlotTake {
            client_msg_id: "s1".into(),
        })
        .await;
    let state: wire::SlotState = phone.recv_body(t::SLOT_STATE).await;
    assert!(state.active);
    assert_eq!(fx.host.slot_taken.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn task_speed_is_forwarded_replayed_and_conflicting_changes_do_not_launch() {
    use crate::agents::model_catalog::TaskSpeed;
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let mut task = create("speed-task", "do it");
    task.agent_kind = "codex".into();
    task.speed = Some(TaskSpeed::Fast);
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "launched");
    task.speed = Some(TaskSpeed::Standard);
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.reason.as_deref(), Some("conflict"));
    let launches = fx.host.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].speed, Some(TaskSpeed::Fast));
}

#[tokio::test(start_paused = true)]
async fn allow_max_is_forwarded_replayed_and_only_a_cursor_task_may_carry_it() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    // Only Cursor has a Max mode: asking for it on another Agent is refused before anything starts.
    let mut other = create("max-claude", "do it");
    other.allow_max = true;
    phone.send(&other).await;
    assert_eq!(status(&mut phone).await.reason.as_deref(), Some("invalid"));

    let mut task = create("max-task", "do it");
    task.agent_kind = "cursor".into();
    task.allow_max = true;
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    // Sent again as it was: answered from the journal, nothing starts.
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "launched");
    // The same id without the permission is a different message, not a quieter copy of the first.
    task.allow_max = false;
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.reason.as_deref(), Some("conflict"));
    let launches = fx.host.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    assert!(launches[0].allow_max);
}

#[tokio::test(start_paused = true)]
async fn a_cursor_task_without_allow_max_keeps_the_identity_it_always_had() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let mut task = create("plain-cursor", "do it");
    task.agent_kind = "cursor".into();
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    // An older phone never sends the field; the same task replays as itself.
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "launched");
    let launches = fx.host.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    assert!(!launches[0].allow_max);
}

async fn upload_for_task(phone: &mut TestPhone, task_id: &str, complete: bool) -> String {
    let id = crypto::new_id();
    let data = b"task attachment";
    phone
        .send(&wire::UploadBegin {
            upload_id: id.clone(),
            name: "Notes.txt".into(),
            mime: "text/plain".into(),
            size: data.len() as u64,
            chunks: 1,
            sha256: sha_hex(data),
            scope: wire::UploadScope {
                task_id: Some(task_id.into()),
                request_id: None,
                agent_key: None,
            },
        })
        .await;
    let begun: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(begun.status, "ok", "{:?}", begun.reason);
    if complete {
        phone
            .send(&wire::UploadChunk {
                upload_id: id.clone(),
                index: 0,
                data: crypto::b64u(data),
            })
            .await;
        let ack: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
        assert_eq!(ack.status, "complete");
    }
    id
}

#[tokio::test(start_paused = true)]
async fn task_attachments_are_delivered_once_and_their_ids_are_part_of_the_identity() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let id = upload_for_task(&mut phone, "task-files", true).await;
    let mut task = create("task-files", "review attached");
    task.todo_id = Some("todo-existing".into());
    task.files = vec![id];
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.stage, "launched");
    {
        let launches = fx.host.launches.lock().unwrap();
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].todo_id.as_deref(), Some("todo-existing"));
        assert_eq!(launches[0].files.len(), 1);
        assert_eq!(launches[0].files[0].name, "Notes.txt");
        assert_eq!(
            std::fs::read(&launches[0].files[0].path).unwrap(),
            b"task attachment"
        );
    }
    task.files.clear();
    phone.send(&task).await;
    assert_eq!(status(&mut phone).await.reason.as_deref(), Some("conflict"));
    assert_eq!(fx.host.launches.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn task_attachments_cannot_be_taken_by_another_task_or_an_interjection() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let id = upload_for_task(&mut phone, "owner-task", true).await;
    let mut other = create("other-task", "review");
    other.files = vec![id.clone()];
    phone.send(&other).await;
    assert_eq!(
        status(&mut phone).await.reason.as_deref(),
        Some("attachment")
    );
    let mut message = interject("wrong-purpose", "claude:s1", "review");
    message.files = vec![id.clone()];
    phone.send(&message).await;
    assert_eq!(ack(&mut phone).await.reason.as_deref(), Some("attachment"));
    assert!(fx.host.launches.lock().unwrap().is_empty());
    let mut owner = create("owner-task", "review");
    owner.files = vec![id];
    phone.send(&owner).await;
    assert_eq!(status(&mut phone).await.stage, "accepted");
    assert_eq!(status(&mut phone).await.stage, "launched");
}

#[tokio::test(start_paused = true)]
async fn incomplete_duplicate_and_interjection_uploads_are_refused_for_tasks() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let incomplete = upload_for_task(&mut phone, "incomplete-task", false).await;
    let mut task = create("incomplete-task", "review");
    task.files = vec![incomplete];
    phone.send(&task).await;
    assert_eq!(
        status(&mut phone).await.reason.as_deref(),
        Some("attachment")
    );
    let id = upload_for_task(&mut phone, "duplicate-task", true).await;
    let mut task = create("duplicate-task", "review");
    task.files = vec![id.clone(), id];
    phone.send(&task).await;
    assert_eq!(
        status(&mut phone).await.reason.as_deref(),
        Some("attachment")
    );
    let id = upload_for_agent(&mut phone, "notes.txt", "text/plain", b"hello", "claude:s1").await;
    let mut task = create("wrong-scope", "review");
    task.files = vec![id];
    phone.send(&task).await;
    assert_eq!(
        status(&mut phone).await.reason.as_deref(),
        Some("attachment")
    );
    assert!(fx.host.launches.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn task_upload_reports_workspace_expired_after_catalog_ttl() {
    let (_fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    tokio::time::advance(Duration::from_secs(31 * 60)).await;
    let id = crypto::new_id();
    let data = b"late attachment";
    phone
        .send(&wire::UploadBegin {
            upload_id: id.clone(),
            name: "Late.txt".into(),
            mime: "text/plain".into(),
            size: data.len() as u64,
            chunks: 1,
            sha256: sha_hex(data),
            scope: wire::UploadScope {
                task_id: Some("expired-task".into()),
                request_id: None,
                agent_key: None,
            },
        })
        .await;
    let ack: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(ack.status, "error");
    assert_eq!(ack.reason.as_deref(), Some("workspaceExpired"));
}

#[tokio::test(start_paused = true)]
async fn task_create_failure_after_workspace_expiry_releases_staged_uploads() {
    let (_fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    // Advance nearly to the 30-minute workspace TTL before uploading so the staged upload is only
    // 2 minutes old (well under upload GC) when workspace expiry hits task.create.
    tokio::time::advance(Duration::from_secs(29 * 60)).await;
    let first = upload_for_task(&mut phone, "expiring-task", true).await;
    tokio::time::advance(Duration::from_secs(2 * 60)).await;
    let mut task = create("expiring-task", "late submit");
    task.files = vec![first];
    phone.send(&task).await;
    assert_eq!(
        status(&mut phone).await.reason.as_deref(),
        Some("workspaceExpired")
    );
    // Refreshing options and uploading the full 12-file staging quota must not be blocked by the
    // freshly staged upload from the expired task.
    load_options(&mut phone).await;
    for batch in 0..3 {
        let count = if batch < 2 { 5 } else { 2 };
        let task_id = format!("fresh-task-{batch}");
        for _ in 0..count {
            upload_for_task(&mut phone, &task_id, true).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn task_attachments_cannot_be_taken_by_another_phone() {
    let (fx, mut owner) = with_agent().await;
    load_options(&mut owner).await;
    let id = upload_for_task(&mut owner, "shared-id", true).await;
    let mut other = fx.live_phone().await;
    settle_hello(&mut other).await;
    load_options(&mut other).await;
    let mut task = create("shared-id", "review");
    task.files = vec![id];
    other.send(&task).await;
    assert_eq!(
        status(&mut other).await.reason.as_deref(),
        Some("attachment")
    );
    assert!(fx.host.launches.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn task_attachments_are_bounded_even_when_all_uploads_are_complete() {
    let (fx, mut phone) = with_agent().await;
    load_options(&mut phone).await;
    let mut task = create("too-many-files", "review");
    for _ in 0..wire::MAX_REPLY_ATTACHMENTS {
        task.files
            .push(upload_for_task(&mut phone, "too-many-files", true).await);
    }
    task.files
        .push(upload_for_task(&mut phone, "other-task", true).await);
    phone.send(&task).await;
    assert_eq!(
        status(&mut phone).await.reason.as_deref(),
        Some("attachment")
    );
    assert!(fx.host.launches.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn interject_reaches_resumable_ended_session_beyond_list_truncation_limit() {
    let fx = Fixture::new().await;
    let mut agents = Vec::new();
    let mut resumable = sample_agent("cursor:ended-0", "ended");
    resumable.last_activity_at = BASE_MS - 20_000;
    resumable.can_interject = wire::CanInterject {
        ok: true,
        reason: None,
    };
    agents.push(resumable);

    let mut unresumable = sample_agent("claude:ended-1", "ended");
    unresumable.last_activity_at = BASE_MS - 19_000;
    unresumable.can_interject = wire::CanInterject {
        ok: false,
        reason: Some("idleUnsupported".into()),
    };
    agents.push(unresumable);

    for i in 2..12 {
        let mut newer = sample_agent(&format!("claude:ended-{i}"), "ended");
        newer.last_activity_at = BASE_MS - 18_000 + (i as i64) * 1_000;
        newer.can_interject = wire::CanInterject {
            ok: false,
            reason: Some("idleUnsupported".into()),
        };
        agents.push(newer);
    }
    fx.host.set_agents(agents);
    let mut phone = fx.live_phone().await;
    let snap: wire::AgentsSnapshot = phone.recv_body(t::AGENTS_SNAPSHOT).await;
    assert_eq!(snap.agents.len(), 10);
    assert!(snap.agents.iter().all(|a| a.key != "cursor:ended-0"));
    assert!(snap.agents.iter().all(|a| a.key != "claude:ended-1"));
    settle_hello(&mut phone).await;

    phone
        .send(&interject("i-wake", "cursor:ended-0", "resume beyond cap"))
        .await;
    let reply = ack(&mut phone).await;
    assert_eq!(reply.status, "queued");
    assert!(reply.reason.is_none());
    assert_eq!(
        *fx.host.interjects.lock().unwrap(),
        [(
            phone.phone_id.clone(),
            "cursor:ended-0".to_string(),
            "resume beyond cap".to_string(),
            0
        )]
    );

    phone
        .send(&interject("i-dead", "claude:ended-1", "cannot wake"))
        .await;
    let rejected = ack(&mut phone).await;
    assert_eq!(rejected.status, "rejected");
    assert_eq!(rejected.reason.as_deref(), Some("idleUnsupported"));

    phone
        .send(&interject("i-missing", "claude:missing", "nope"))
        .await;
    let missing = ack(&mut phone).await;
    assert_eq!(missing.status, "rejected");
    assert_eq!(missing.reason.as_deref(), Some("notFound"));
}

#[tokio::test(start_paused = true)]
async fn interject_attachment_reaches_resumable_ended_session_beyond_list_truncation_limit() {
    let fx = Fixture::new().await;
    let mut agents = Vec::new();
    let mut resumable = sample_agent("cursor:ended-0", "ended");
    resumable.last_activity_at = BASE_MS - 20_000;
    resumable.can_interject = wire::CanInterject {
        ok: true,
        reason: None,
    };
    agents.push(resumable);
    for i in 1..12 {
        let mut newer = sample_agent(&format!("claude:ended-{i}"), "ended");
        newer.last_activity_at = BASE_MS - 19_000 + (i as i64) * 1_000;
        newer.can_interject = wire::CanInterject {
            ok: false,
            reason: Some("idleUnsupported".into()),
        };
        agents.push(newer);
    }
    fx.host.set_agents(agents);
    let mut phone = fx.live_phone().await;
    let snap: wire::AgentsSnapshot = phone.recv_body(t::AGENTS_SNAPSHOT).await;
    assert_eq!(snap.agents.len(), 10);
    assert!(snap.agents.iter().all(|a| a.key != "cursor:ended-0"));
    settle_hello(&mut phone).await;

    let data = b"resume with attachment\n";
    let upload_id = upload_for_agent(
        &mut phone,
        "patch.txt",
        "text/plain",
        data,
        "cursor:ended-0",
    )
    .await;
    let mut send = interject("i-wake-file", "cursor:ended-0", "check patch");
    send.files = vec![upload_id];
    phone.send(&send).await;
    let reply = ack(&mut phone).await;
    assert_eq!(reply.status, "queued");
    assert!(reply.reason.is_none());
    assert_eq!(
        *fx.host.interjects.lock().unwrap(),
        [(
            phone.phone_id.clone(),
            "cursor:ended-0".to_string(),
            "check patch".to_string(),
            1
        )]
    );
    let staged = fx.host.staged.lock().unwrap().clone();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].name, "patch.txt");
    assert_eq!(std::fs::read(&staged[0].path).unwrap(), data);

    // A genuinely missing agent is still rejected with "gone".
    phone
        .send(&wire::UploadBegin {
            upload_id: crypto::new_id(),
            name: "missing.txt".into(),
            mime: "text/plain".into(),
            size: 1,
            chunks: 1,
            sha256: sha_hex(b"x"),
            scope: wire::UploadScope {
                task_id: None,
                request_id: None,
                agent_key: Some("claude:missing".into()),
            },
        })
        .await;
    let rejected: wire::UploadAck = phone.recv_body(t::UPLOAD_ACK).await;
    assert_eq!(rejected.status, "error");
    assert_eq!(rejected.reason.as_deref(), Some("gone"));
}
