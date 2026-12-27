use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::requests::{DeliverRequest, Resolution, Sink};
use super::testkit::*;
use super::*;
use crate::ios::views::AssetSource;
use crate::ios::wire::{self, t, AnswerItem, ASSET_CHUNK_BYTES, MAX_ASSET_BYTES};

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn sha_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn deliver_with_assets(
    fx: &Fixture,
    id: &str,
    assets: Vec<AssetSource>,
) -> Arc<FakeAsk> {
    let (ask, view) = sample_ask(id);
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        sink: Sink::Ask(sink.clone()),
        ask: Some(ask),
        deadline_ms: None,
        assets,
    });
    sink
}

pub(super) fn asset_file(dir: &std::path::Path, name: &str, data: &[u8]) -> AssetSource {
    let path = dir.join(name);
    std::fs::write(&path, data).unwrap();
    AssetSource {
        asset_id: crypto::new_id(),
        path,
        name: name.to_string(),
        mime: "application/octet-stream".into(),
        size: data.len() as u64,
        sha256: None,
    }
}

fn get(asset_id: &str, from: u64, count: u64) -> wire::AssetGet {
    wire::AssetGet {
        asset_id: asset_id.into(),
        from,
        count,
        variant: None,
    }
}

async fn recv_chunks(phone: &mut TestPhone, n: usize) -> Vec<wire::AssetChunk> {
    let mut chunks = Vec::new();
    for _ in 0..n {
        chunks.push(phone.recv_body(t::ASSET_CHUNK).await);
    }
    chunks
}

// ---------------------------------------------------------------- downloads

#[tokio::test(start_paused = true)]
async fn an_attachment_is_downloaded_in_chunks_and_verifies() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let data = bytes(ASSET_CHUNK_BYTES * 2 + 5_000, 1);
    let asset = asset_file(fx.dir.path(), "report.bin", &data);
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;

    phone.send(&get(&asset.asset_id, 0, 8)).await;
    let chunks = recv_chunks(&mut phone, 3).await;
    assert_eq!(
        chunks.iter().map(|c| c.index).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert!(chunks.iter().all(|c| c.total == 3));
    assert!(chunks.iter().all(|c| c.size == data.len() as u64));
    assert_eq!(chunks[0].sha256.as_deref(), Some(sha_hex(&data).as_str()));
    assert!(chunks[1].sha256.is_none() && chunks[2].sha256.is_none());
    let mut joined = Vec::new();
    for chunk in &chunks {
        joined.extend(crypto::b64u_decode(&chunk.data).unwrap());
    }
    assert_eq!(joined, data);
}

#[tokio::test(start_paused = true)]
async fn a_window_returns_only_the_requested_chunks() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let data = bytes(ASSET_CHUNK_BYTES * 3, 2);
    let asset = asset_file(fx.dir.path(), "big.bin", &data);
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;

    phone.send(&get(&asset.asset_id, 1, 1)).await;
    let chunk: wire::AssetChunk = phone.recv_body(t::ASSET_CHUNK).await;
    assert_eq!((chunk.index, chunk.total), (1, 3));
    assert!(chunk.sha256.is_none());
    assert!(
        !phone
            .gets(t::ASSET_CHUNK, std::time::Duration::from_secs(1))
            .await
    );
}

#[tokio::test(start_paused = true)]
async fn unknown_oversized_and_finished_assets_are_refused() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let mut huge = asset_file(fx.dir.path(), "huge.bin", b"x");
    huge.size = MAX_ASSET_BYTES + 1;
    let small = asset_file(fx.dir.path(), "small.bin", b"hello");
    deliver_with_assets(&fx, "req1", vec![huge.clone(), small.clone()]);
    phone.recv(t::REQUEST_NEW).await;

    for (asset_id, reason) in [
        (crypto::new_id(), "notFound"),
        (huge.asset_id.clone(), "tooLarge"),
    ] {
        phone.send(&get(&asset_id, 0, 1)).await;
        let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
        assert_eq!((error.asset_id, error.reason.as_str()), (asset_id, reason));
    }

    // Once the request is over its files are no longer served.
    fx.gateway.resolve("req1", Resolution::Expired);
    phone.recv(t::REQUEST_RESOLVED).await;
    phone.send(&get(&small.asset_id, 0, 1)).await;
    let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
    assert_eq!(error.reason, "notFound");
}

#[tokio::test(start_paused = true)]
async fn a_file_that_disappeared_is_not_found() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let asset = asset_file(fx.dir.path(), "gone.bin", b"data");
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;
    std::fs::remove_file(&asset.path).unwrap();

    phone.send(&get(&asset.asset_id, 0, 1)).await;
    let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
    assert_eq!(error.reason, "notFound");
}

// ---------------------------------------------------------------- uploads

fn begin(
    id: &str,
    name: &str,
    mime: &str,
    data: &[u8],
    request_id: Option<&str>,
) -> wire::UploadBegin {
    wire::UploadBegin {
        upload_id: id.into(),
        name: name.into(),
        mime: mime.into(),
        size: data.len() as u64,
        chunks: (data.len() as u64)
            .div_ceil(ASSET_CHUNK_BYTES as u64)
            .max(1),
        sha256: sha_hex(data),
        scope: wire::UploadScope {
            task_id: None,
            request_id: request_id.map(str::to_string),
            agent_key: None,
        },
    }
}

fn chunk(id: &str, index: u64, data: &[u8]) -> wire::UploadChunk {
    wire::UploadChunk {
        upload_id: id.into(),
        index,
        data: crypto::b64u(data),
    }
}

async fn ack(phone: &mut TestPhone) -> wire::UploadAck {
    phone.recv_body(t::UPLOAD_ACK).await
}

/// Uploads `data` completely and returns the final acknowledgement.
async fn upload(
    phone: &mut TestPhone,
    id: &str,
    name: &str,
    mime: &str,
    data: &[u8],
    request_id: &str,
) -> wire::UploadAck {
    phone
        .send(&begin(id, name, mime, data, Some(request_id)))
        .await;
    assert_eq!(ack(phone).await.status, "ok");
    for (index, piece) in data.chunks(ASSET_CHUNK_BYTES).enumerate() {
        phone.send(&chunk(id, index as u64, piece)).await;
    }
    loop {
        let reply = ack(phone).await;
        if reply.status != "ok" {
            return reply;
        }
    }
}

fn with_attachments(q: usize, images: &[&str], files: &[&str]) -> AnswerItem {
    AnswerItem {
        q,
        sel: vec![0],
        text: Some("see attached".into()),
        images: images.iter().map(|s| s.to_string()).collect(),
        files: files.iter().map(|s| s.to_string()).collect(),
    }
}

fn submit(client_msg_id: &str, request_id: &str, items: Vec<AnswerItem>) -> wire::AnswerSubmit {
    wire::AnswerSubmit {
        client_msg_id: client_msg_id.into(),
        request_id: request_id.into(),
        action: "send".into(),
        answers: items,
        todo_ids: Vec::new(),
        directive: None,
        annotations: Vec::new(),
        attachment_annotations: Vec::new(),
        wake: false,
    }
}

#[tokio::test(start_paused = true)]
async fn uploads_become_images_and_files_of_the_answer() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;

    let image = bytes(ASSET_CHUNK_BYTES * 4 + 777, 3);
    let image_id = crypto::new_id();
    // Five chunks: acknowledged after the fourth (`ok`), then `complete`.
    phone
        .send(&begin(
            &image_id,
            "photo.png",
            "image/png",
            &image,
            Some("req1"),
        ))
        .await;
    assert_eq!(ack(&mut phone).await.status, "ok");
    for (index, piece) in image.chunks(ASSET_CHUNK_BYTES).enumerate() {
        phone.send(&chunk(&image_id, index as u64, piece)).await;
    }
    let mid = ack(&mut phone).await;
    assert_eq!((mid.status.as_str(), mid.next_index), ("ok", 4));
    let done = ack(&mut phone).await;
    assert_eq!((done.status.as_str(), done.next_index), ("complete", 5));

    let notes = b"remember the milk".to_vec();
    let file_id = crypto::new_id();
    let done = upload(
        &mut phone,
        &file_id,
        "notes.txt",
        "text/plain",
        &notes,
        "req1",
    )
    .await;
    assert_eq!(done.status, "complete");

    phone
        .send(&submit(
            "c1",
            "req1",
            vec![with_attachments(0, &[&image_id], &[&file_id])],
        ))
        .await;
    let reply: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(reply.status, "accepted", "{:?}", reply.reason);

    let results = sink.results.lock().unwrap();
    let answer = &results[0].answers[0];
    use base64::Engine;
    assert_eq!(answer.images.len(), 1);
    assert_eq!(answer.images[0].media_type, "image/png");
    assert_eq!(answer.images[0].filename.as_deref(), Some("photo.png"));
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&answer.images[0].data)
            .unwrap(),
        image
    );
    assert_eq!(answer.files.len(), 1);
    assert_eq!(std::fs::read(&answer.files[0]).unwrap(), notes);
    assert!(answer.files[0].ends_with("notes.txt"));
    // The image travelled inside the answer, so its staged copy is gone; the file stays for the
    // Agent to read.
    assert!(!fx.dir.path().join("uploads").join(&image_id).exists());
    assert!(fx.dir.path().join("uploads").join(&file_id).exists());
}

#[tokio::test(start_paused = true)]
async fn a_corrupted_upload_is_rejected_and_removed() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;

    let data = bytes(1_000, 4);
    let id = crypto::new_id();
    let mut declared = begin(
        &id,
        "a.bin",
        "application/octet-stream",
        &data,
        Some("req1"),
    );
    declared.sha256 = sha_hex(b"something else");
    phone.send(&declared).await;
    assert_eq!(ack(&mut phone).await.status, "ok");
    phone.send(&chunk(&id, 0, &data)).await;
    let reply = ack(&mut phone).await;
    assert_eq!(
        (reply.status.as_str(), reply.reason.as_deref()),
        ("error", Some("checksum"))
    );
    assert!(!fx.dir.path().join("uploads").join(&id).exists());
    // The upload is gone: referencing it fails the answer.
    phone
        .send(&submit(
            "c1",
            "req1",
            vec![with_attachments(0, &[], &[&id])],
        ))
        .await;
    let reply: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(reply.status, "invalid");
}

#[tokio::test(start_paused = true)]
async fn upload_begin_is_validated() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let data = bytes(100, 5);

    let mut cases: Vec<(wire::UploadBegin, &str)> = Vec::new();
    cases.push((
        begin(&crypto::new_id(), "a", "image/png", &data, Some("unknown")),
        "gone",
    ));
    cases.push((
        begin(&crypto::new_id(), "a", "image/png", &data, None),
        "invalid",
    ));
    cases.push((
        begin("not-an-id", "a", "image/png", &data, Some("req1")),
        "invalid",
    ));
    let mut too_big = begin(&crypto::new_id(), "a", "image/png", &data, Some("req1"));
    too_big.size = MAX_ASSET_BYTES + 1;
    cases.push((too_big, "tooLarge"));
    let mut wrong_chunks = begin(&crypto::new_id(), "a", "image/png", &data, Some("req1"));
    wrong_chunks.chunks = 7;
    cases.push((wrong_chunks, "invalid"));
    let mut bad_hash = begin(&crypto::new_id(), "a", "image/png", &data, Some("req1"));
    bad_hash.sha256 = "zz".into();
    cases.push((bad_hash, "invalid"));

    for (case, reason) in cases {
        phone.send(&case).await;
        let reply = ack(&mut phone).await;
        assert_eq!(
            (reply.status.as_str(), reply.reason.as_deref()),
            ("error", Some(reason)),
            "{}",
            case.upload_id
        );
    }
}

#[tokio::test(start_paused = true)]
async fn at_most_five_attachments_per_request() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let data = bytes(10, 6);
    for _ in 0..5 {
        phone
            .send(&begin(
                &crypto::new_id(),
                "a",
                "text/plain",
                &data,
                Some("req1"),
            ))
            .await;
        assert_eq!(ack(&mut phone).await.status, "ok");
    }
    phone
        .send(&begin(
            &crypto::new_id(),
            "a",
            "text/plain",
            &data,
            Some("req1"),
        ))
        .await;
    let reply = ack(&mut phone).await;
    assert_eq!(reply.reason.as_deref(), Some("tooMany"));
}

#[tokio::test(start_paused = true)]
async fn out_of_order_chunks_report_where_to_continue() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;

    let data = bytes(ASSET_CHUNK_BYTES * 2, 7);
    let id = crypto::new_id();
    phone
        .send(&begin(
            &id,
            "a.bin",
            "application/octet-stream",
            &data,
            Some("req1"),
        ))
        .await;
    assert_eq!(ack(&mut phone).await.status, "ok");
    // Chunk 1 arrives before chunk 0.
    phone.send(&chunk(&id, 1, &data[ASSET_CHUNK_BYTES..])).await;
    let reply = ack(&mut phone).await;
    assert_eq!((reply.status.as_str(), reply.next_index), ("ok", 0));
    // A repeated begin (lost ack) reports the same position.
    phone
        .send(&begin(
            &id,
            "a.bin",
            "application/octet-stream",
            &data,
            Some("req1"),
        ))
        .await;
    assert_eq!(ack(&mut phone).await.next_index, 0);
    phone.send(&chunk(&id, 0, &data[..ASSET_CHUNK_BYTES])).await;
    phone.send(&chunk(&id, 1, &data[ASSET_CHUNK_BYTES..])).await;
    assert_eq!(ack(&mut phone).await.status, "complete");
}

#[tokio::test(start_paused = true)]
async fn a_rejected_answer_keeps_its_uploads_for_the_retry() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let notes = bytes(300, 8);
    let id = crypto::new_id();
    assert_eq!(
        upload(&mut phone, &id, "n.txt", "text/plain", &notes, "req1")
            .await
            .status,
        "complete"
    );

    // Question 9 does not exist: the answer is invalid and must not consume the upload.
    let mut broken = with_attachments(9, &[], &[&id]);
    broken.sel.clear();
    phone.send(&submit("c1", "req1", vec![broken])).await;
    let reply: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(reply.status, "invalid");
    assert!(sink.results.lock().unwrap().is_empty());

    phone
        .send(&submit(
            "c2",
            "req1",
            vec![with_attachments(0, &[], &[&id])],
        ))
        .await;
    let reply: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(reply.status, "accepted", "{:?}", reply.reason);
}

#[tokio::test(start_paused = true)]
async fn another_phone_cannot_use_an_upload() {
    let fx = Fixture::new().await;
    let mut owner = fx.live_phone().await;
    let mut other = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    owner.recv(t::REQUEST_NEW).await;
    other.recv(t::REQUEST_NEW).await;
    let data = bytes(50, 9);
    let id = crypto::new_id();
    assert_eq!(
        upload(&mut owner, &id, "a.txt", "text/plain", &data, "req1")
            .await
            .status,
        "complete"
    );

    other
        .send(&submit(
            "c1",
            "req1",
            vec![with_attachments(0, &[], &[&id])],
        ))
        .await;
    let reply: wire::AnswerAck = other.recv_body(t::ANSWER_ACK).await;
    assert_eq!(reply.status, "invalid");
    // Nor can it feed chunks into somebody else's transfer.
    other.send(&chunk(&id, 0, &data)).await;
    let reply = ack(&mut other).await;
    assert_eq!(reply.reason.as_deref(), Some("gone"));
}

#[tokio::test(start_paused = true)]
async fn uploads_of_finished_requests_and_idle_uploads_are_cleaned_up() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let data = bytes(50, 10);
    let id = crypto::new_id();
    assert_eq!(
        upload(&mut phone, &id, "a.txt", "text/plain", &data, "req1")
            .await
            .status,
        "complete"
    );
    assert!(fx.dir.path().join("uploads").join(&id).exists());

    // The request ends (answered elsewhere): its attachments are no longer needed.
    fx.gateway
        .resolve("req1", Resolution::AnsweredElsewhere("Popup".into()));
    phone.recv(t::REQUEST_RESOLVED).await;
    fx.settle().await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(!fx.dir.path().join("uploads").join(&id).exists());
}

#[tokio::test(start_paused = true)]
async fn revoking_a_phone_discards_its_uploads() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let data = bytes(50, 11);
    let id = crypto::new_id();
    assert_eq!(
        upload(&mut phone, &id, "a.txt", "text/plain", &data, "req1")
            .await
            .status,
        "complete"
    );
    assert!(fx.gateway.revoke(&phone.phone_id).await);
    assert!(!fx.dir.path().join("uploads").join(&id).exists());
}

#[tokio::test(start_paused = true)]
async fn upload_file_names_cannot_escape_their_directory() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let data = bytes(20, 12);
    let id = crypto::new_id();
    assert_eq!(
        upload(
            &mut phone,
            &id,
            "../../etc/.passwd",
            "text/plain",
            &data,
            "req1"
        )
        .await
        .status,
        "complete"
    );
    phone
        .send(&submit(
            "c1",
            "req1",
            vec![with_attachments(0, &[], &[&id])],
        ))
        .await;
    let reply: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(reply.status, "accepted");
    let path = sink.results.lock().unwrap()[0].answers[0].files[0].clone();
    let expected = fx.dir.path().join("uploads").join(&id).join("passwd");
    assert_eq!(std::path::PathBuf::from(path), expected);
}

#[tokio::test(start_paused = true)]
async fn an_upload_resumes_at_its_saved_chunk_after_a_daemon_handoff() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let data = bytes(ASSET_CHUNK_BYTES * 5 + 17, 23);
    let id = crypto::new_id();
    let begin = begin(
        &id,
        "resume.bin",
        "application/octet-stream",
        &data,
        Some("req1"),
    );
    phone.send(&begin).await;
    assert_eq!(ack(&mut phone).await.next_index, 0);
    for (index, piece) in data.chunks(ASSET_CHUNK_BYTES).take(4).enumerate() {
        phone.send(&chunk(&id, index as u64, piece)).await;
    }
    assert_eq!(ack(&mut phone).await.next_index, 4);
    fx.host.pending_ios.lock().unwrap().push("req1".into());
    let fx = fx.handoff().await;
    let sink = deliver_with_assets(&fx, "req1", Vec::new());
    phone.clear_queue();
    phone.hello().await;
    phone.send(&begin).await;
    assert_eq!(ack(&mut phone).await.next_index, 4);
    for (index, piece) in data.chunks(ASSET_CHUNK_BYTES).enumerate().skip(4) {
        phone.send(&chunk(&id, index as u64, piece)).await;
    }
    assert_eq!(ack(&mut phone).await.status, "complete");
    let fx = fx.handoff().await;
    let _ = sink;
    let sink = deliver_with_assets(&fx, "req1", Vec::new());
    phone.clear_queue();
    phone.hello().await;
    phone.send(&begin).await;
    assert_eq!(ack(&mut phone).await.status, "complete");
    phone
        .send(&submit(
            "restored-upload",
            "req1",
            vec![with_attachments(0, &[], &[&id])],
        ))
        .await;
    let result: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(result.status, "accepted");
    let results = sink.results.lock().unwrap();
    assert_eq!(
        std::fs::read(&results[0].answers[0].files[0]).unwrap(),
        data
    );
}

#[tokio::test(start_paused = true)]
async fn an_uncommitted_submission_keeps_its_upload_for_the_same_submission_retry() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let sink = deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;
    let data = b"keep until accepted";
    let id = crypto::new_id();
    upload(&mut phone, &id, "keep.txt", "text/plain", data, "req1").await;
    let submission = submit("same-retry", "req1", vec![with_attachments(0, &[], &[&id])]);
    sink.unavailable
        .store(true, std::sync::atomic::Ordering::SeqCst);
    phone.send(&submission).await;
    assert!(
        !phone
            .gets(t::ANSWER_ACK, std::time::Duration::from_millis(500))
            .await
    );
    assert!(sink.results.lock().unwrap().is_empty());
    sink.unavailable
        .store(false, std::sync::atomic::Ordering::SeqCst);
    phone.send(&submission).await;
    let ack: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(ack.status, "accepted");
    assert_eq!(ack.client_msg_id, "same-retry");
    let results = sink.results.lock().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(
        std::fs::read(&results[0].answers[0].files[0]).unwrap(),
        data
    );
}

// ---------------------------------------------------------------- pictures of the history

/// A picture of the history that the scripted host finds by its asset id.
fn history_picture(fx: &Fixture, name: &str, data: &[u8]) -> AssetSource {
    let source = asset_file(fx.dir.path(), name, data);
    fx.host
        .history_pictures
        .lock()
        .unwrap()
        .insert(source.asset_id.clone(), source.clone());
    source
}

fn asked_of_the_host(fx: &Fixture) -> Vec<String> {
    fx.host.history_picture_calls.lock().unwrap().clone()
}

async fn fetch_first_chunk(phone: &mut TestPhone, asset_id: &str) {
    phone.send(&get(asset_id, 0, 1)).await;
    let _: wire::AssetChunk = phone.recv_body(t::ASSET_CHUNK).await;
}

#[tokio::test(start_paused = true)]
async fn a_picture_of_the_history_is_downloaded_through_the_host_and_remembered() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let data = bytes(ASSET_CHUNK_BYTES + 1_000, 3);
    let picture = history_picture(&fx, "shot.png", &data);

    // No request is pending, so the id is not one of a request's files: the host is asked.
    phone.send(&get(&picture.asset_id, 0, 1)).await;
    let first: wire::AssetChunk = phone.recv_body(t::ASSET_CHUNK).await;
    assert_eq!(
        (first.index, first.total, first.size),
        (0, 2, data.len() as u64)
    );
    assert_eq!(first.sha256.as_deref(), Some(sha_hex(&data).as_str()));

    phone.send(&get(&picture.asset_id, 1, 1)).await;
    let second: wire::AssetChunk = phone.recv_body(t::ASSET_CHUNK).await;
    assert_eq!(second.index, 1);
    assert!(second.sha256.is_none());
    let mut joined = crypto::b64u_decode(&first.data).unwrap();
    joined.extend(crypto::b64u_decode(&second.data).unwrap());
    assert_eq!(joined, data);

    // The host looked for the file once; the second window came from the gateway's memory.
    assert_eq!(asked_of_the_host(&fx), vec![picture.asset_id.clone()]);
}

#[tokio::test(start_paused = true)]
async fn a_picture_nobody_knows_is_not_found_and_an_id_of_the_wrong_shape_is_not_even_asked_about()
{
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let stranger = crypto::new_id();
    phone.send(&get(&stranger, 0, 1)).await;
    let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
    assert_eq!(
        (error.asset_id.as_str(), error.reason.as_str()),
        (stranger.as_str(), "notFound")
    );

    for malformed in ["not-an-id", "", &"a".repeat(80), "../etc/passwd"] {
        phone.send(&get(malformed, 0, 1)).await;
        let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
        assert_eq!(error.reason, "notFound", "{malformed:?}");
        assert_eq!(error.asset_id, malformed);
    }
    assert_eq!(asked_of_the_host(&fx), [stranger]);
}

#[tokio::test(start_paused = true)]
async fn a_picture_whose_file_vanished_or_is_too_large_is_refused_like_any_asset() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;

    let vanished = history_picture(&fx, "vanished.png", b"pixels");
    std::fs::remove_file(&vanished.path).unwrap();
    phone.send(&get(&vanished.asset_id, 0, 1)).await;
    let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
    assert_eq!(error.reason, "notFound");

    let mut huge = history_picture(&fx, "huge.png", b"x");
    huge.size = MAX_ASSET_BYTES + 1;
    fx.host
        .history_pictures
        .lock()
        .unwrap()
        .insert(huge.asset_id.clone(), huge.clone());
    phone.send(&get(&huge.asset_id, 0, 1)).await;
    let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
    assert_eq!(error.reason, "tooLarge");
}

#[tokio::test(start_paused = true)]
async fn the_gateway_forgets_a_picture_after_a_while_and_asks_the_host_again() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let picture = history_picture(&fx, "shot.png", &bytes(2_000, 4));

    fetch_first_chunk(&mut phone, &picture.asset_id).await;
    tokio::time::sleep(std::time::Duration::from_secs(9 * 60)).await;
    fetch_first_chunk(&mut phone, &picture.asset_id).await;
    assert_eq!(
        asked_of_the_host(&fx).len(),
        1,
        "still remembered after nine minutes"
    );

    tokio::time::sleep(std::time::Duration::from_secs(2 * 60)).await;
    fetch_first_chunk(&mut phone, &picture.asset_id).await;
    assert_eq!(asked_of_the_host(&fx).len(), 2, "forgotten after eleven");
}

#[tokio::test(start_paused = true)]
async fn a_file_of_a_pending_request_is_served_without_asking_the_host() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let asset = asset_file(fx.dir.path(), "attached.bin", b"hello");
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;
    phone.send(&get(&asset.asset_id, 0, 1)).await;
    let chunk: wire::AssetChunk = phone.recv_body(t::ASSET_CHUNK).await;
    assert_eq!(crypto::b64u_decode(&chunk.data).unwrap(), b"hello");
    assert!(asked_of_the_host(&fx).is_empty());
}

#[test]
fn the_gateway_remembers_at_most_a_few_hundred_pictures_and_drops_the_oldest() {
    let source = |n: usize| AssetSource {
        asset_id: format!("id{n}"),
        path: format!("/p/{n}.png").into(),
        name: format!("{n}.png"),
        mime: "image/png".into(),
        size: 1,
        sha256: None,
    };
    let mut memory = assets::HistoryAssets::default();
    for n in 0..300 {
        memory.insert(source(n), 1_000);
    }
    assert!(memory.get("id0", 1_000).is_none(), "the oldest is gone");
    assert!(memory.get("id43", 1_000).is_none());
    assert!(memory.get("id44", 1_000).is_some());
    assert!(memory.get("id299", 1_000).is_some());
    // Remembering one again does not make room for it by forgetting another.
    memory.insert(source(299), 2_000);
    assert!(memory.get("id44", 2_000).is_some());
    // And a picture is only believed for ten minutes from when it was remembered (again).
    assert!(memory.get("id299", 2_000 + 10 * 60 * 1000).is_some());
    assert!(memory.get("id299", 2_000 + 10 * 60 * 1000 + 1).is_none());
}

// ---------------------------------------------------------------- blob frames (docs/specs/ios-attachment-traffic.md §5.2)

/// Puts the chunks together after checking what the first one says.
fn joined(chunks: &[wire::AssetChunk], data: &[u8]) -> Vec<u8> {
    assert_eq!(chunks[0].sha256.as_deref(), Some(sha_hex(data).as_str()));
    let mut out = Vec::new();
    for chunk in chunks {
        out.extend(crypto::b64u_decode(&chunk.data).unwrap());
    }
    out
}

/// The wire bytes of what the phone was sent after `mark`.
fn wire_bytes_since(phone: &TestPhone, mark: usize) -> usize {
    phone.received[mark..].iter().map(|r| r.bytes).sum()
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_takes_binary_is_sent_the_chunks_as_blob_frames() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    let data = bytes(ASSET_CHUNK_BYTES * 2 + 5_000, 1);
    let asset = asset_file(fx.dir.path(), "report.bin", &data);
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;

    let mark = phone.received.len();
    phone.send(&get(&asset.asset_id, 0, 8)).await;
    let chunks = recv_chunks(&mut phone, 3).await;
    assert_eq!(
        chunks.iter().map(|c| c.index).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert!(chunks
        .iter()
        .all(|c| c.total == 3 && c.size == data.len() as u64));
    assert_eq!(joined(&chunks, &data), data);

    let frames = &phone.received[mark..];
    assert_eq!(frames.len(), 3, "{frames:?}");
    assert!(
        frames
            .iter()
            .all(|r| r.ty == t::ASSET_CHUNK && r.binary && r.blob && !r.compressed),
        "{frames:?}"
    );
    // The bytes of the file and a few hundred more for each chunk: no base64 on top of the base64.
    let on_the_wire = wire_bytes_since(&phone, mark);
    assert!(on_the_wire > data.len());
    assert!(on_the_wire < data.len() + 3 * 700, "{on_the_wire} bytes");
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_does_not_take_binary_is_sent_json_chunks_that_take_far_more_bytes() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let data = bytes(ASSET_CHUNK_BYTES * 2 + 5_000, 1);
    let asset = asset_file(fx.dir.path(), "report.bin", &data);
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;

    let mark = phone.received.len();
    phone.send(&get(&asset.asset_id, 0, 8)).await;
    let chunks = recv_chunks(&mut phone, 3).await;
    assert_eq!(joined(&chunks, &data), data);
    let frames = &phone.received[mark..];
    assert!(
        frames.iter().all(|r| !r.binary && !r.blob),
        "an older phone gets what it always got: {frames:?}"
    );
    // The bytes were base64 and then the whole message was base64 again.
    assert!(wire_bytes_since(&phone, mark) > data.len() * 17 / 10);
}

#[tokio::test(start_paused = true)]
async fn the_chunks_of_a_picture_of_the_history_come_as_blob_frames_too() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    let data = bytes(ASSET_CHUNK_BYTES + 1_000, 3);
    let picture = history_picture(&fx, "shot.png", &data);

    let mark = phone.received.len();
    phone.send(&get(&picture.asset_id, 0, 8)).await;
    let chunks = recv_chunks(&mut phone, 2).await;
    assert_eq!(joined(&chunks, &data), data);
    assert!(phone.received[mark..].iter().all(|r| r.blob));
}

#[tokio::test(start_paused = true)]
async fn the_attachment_errors_stay_ordinary_messages() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    let missing = crypto::new_id();
    phone.send(&get(&missing, 0, 1)).await;
    let error: wire::AssetError = phone.recv_body(t::ASSET_ERROR).await;
    assert_eq!(error.reason, "notFound");
    let last = phone.received.last().unwrap();
    assert!(last.binary && !last.blob, "{last:?}");
}

#[tokio::test(start_paused = true)]
async fn a_phone_uploads_in_blob_frames_and_the_file_arrives_intact() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    let sink = deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;

    let data = bytes(ASSET_CHUNK_BYTES * 2 + 123, 4);
    let id = crypto::new_id();
    let done = upload(
        &mut phone,
        &id,
        "photo.bin",
        "application/octet-stream",
        &data,
        "req1",
    )
    .await;
    assert_eq!(done.status, "complete");
    assert_eq!(phone.blobs_sent, 3, "every chunk went as a blob frame");

    phone
        .send(&submit(
            "c1",
            "req1",
            vec![with_attachments(0, &[], &[&id])],
        ))
        .await;
    let reply: wire::AnswerAck = phone.recv_body(t::ANSWER_ACK).await;
    assert_eq!(reply.status, "accepted", "{:?}", reply.reason);
    let results = sink.results.lock().unwrap();
    let answer = &results[0].answers[0];
    assert_eq!(std::fs::read(&answer.files[0]).unwrap(), data);
}

#[tokio::test(start_paused = true)]
async fn blob_chunks_and_json_chunks_can_be_mixed_in_one_upload() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;

    let data = bytes(ASSET_CHUNK_BYTES * 2 + 10, 5);
    let id = crypto::new_id();
    phone
        .send(&begin(
            &id,
            "mixed.bin",
            "application/octet-stream",
            &data,
            Some("req1"),
        ))
        .await;
    assert_eq!(ack(&mut phone).await.status, "ok");
    let pieces: Vec<&[u8]> = data.chunks(ASSET_CHUNK_BYTES).collect();
    // The first chunk as a blob frame, the second as the JSON message (a phone that lost the Mac's binary promise
    // part-way through), the third as a blob frame again.
    phone.send(&chunk(&id, 0, pieces[0])).await;
    phone.binary = false;
    phone.send(&chunk(&id, 1, pieces[1])).await;
    phone.binary = true;
    phone.send(&chunk(&id, 2, pieces[2])).await;
    let done = loop {
        let reply = ack(&mut phone).await;
        if reply.status != "ok" {
            break reply;
        }
    };
    assert_eq!((done.status.as_str(), done.next_index), ("complete", 3));
    assert_eq!(phone.blobs_sent, 2);
}

#[tokio::test(start_paused = true)]
async fn a_blob_chunk_of_the_wrong_size_fails_the_upload_like_a_json_one() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    deliver_with_assets(&fx, "req1", Vec::new());
    phone.recv(t::REQUEST_NEW).await;

    let data = bytes(ASSET_CHUNK_BYTES * 2, 6);
    let id = crypto::new_id();
    phone
        .send(&begin(
            &id,
            "short.bin",
            "application/octet-stream",
            &data,
            Some("req1"),
        ))
        .await;
    assert_eq!(ack(&mut phone).await.status, "ok");
    // The first of two chunks must be a full chunk.
    phone.send(&chunk(&id, 0, &data[..100])).await;
    let failure = ack(&mut phone).await;
    assert_eq!(
        (failure.status.as_str(), failure.reason.as_deref()),
        ("error", Some("invalid"))
    );
    assert!(!fx.dir.path().join("uploads").join(&id).exists());
}

#[tokio::test(start_paused = true)]
async fn a_mac_whose_id_does_not_fit_the_binary_header_keeps_to_json_chunks() {
    // An id the binary header cannot carry (the padding bits of its last character are set) is still a valid id.
    let odd_id = format!("{}b", "a".repeat(25));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("state.json"),
        format!(r#"{{"macId":"{odd_id}"}}"#),
    )
    .unwrap();
    let fx = Fixture::build(
        dir,
        crate::ios::transport::LoopbackBroker::new(),
        TestHost::new(),
    )
    .await;
    assert_eq!(fx.mac_id, odd_id);

    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    let data = bytes(ASSET_CHUNK_BYTES + 77, 7);
    let asset = asset_file(fx.dir.path(), "odd.bin", &data);
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;
    phone.send(&get(&asset.asset_id, 0, 8)).await;
    let chunks = recv_chunks(&mut phone, 2).await;
    assert_eq!(joined(&chunks, &data), data);
    assert!(
        phone.received.iter().all(|r| !r.binary && !r.blob),
        "everything the Mac sent was JSON: {:?}",
        phone.received
    );
}

/// An empty file is one chunk with no bytes. Older phones read a chunk only when it has a `data` key, so the JSON
/// message keeps it, empty; only the header of a blob frame leaves it out.
#[tokio::test(start_paused = true)]
async fn an_empty_file_keeps_an_empty_data_key_in_the_json_chunk() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let asset = asset_file(fx.dir.path(), "empty.txt", b"");
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;

    phone.send(&get(&asset.asset_id, 0, 8)).await;
    let chunk = phone.recv(t::ASSET_CHUNK).await;
    assert_eq!(
        chunk.b["data"], "",
        "the key is there, and empty: {chunk:?}"
    );
    assert_eq!(
        (chunk.b["total"].as_u64(), chunk.b["size"].as_u64()),
        (Some(1), Some(0))
    );
    assert_eq!(chunk.b["sha256"], sha_hex(b"").as_str());
    assert!(!phone.received.last().unwrap().blob);
}

#[tokio::test(start_paused = true)]
async fn an_empty_file_is_a_blob_frame_with_no_bytes_for_a_phone_that_takes_binary() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone_with(|p| p.binary = true).await;
    let asset = asset_file(fx.dir.path(), "empty.txt", b"");
    deliver_with_assets(&fx, "req1", vec![asset.clone()]);
    phone.recv(t::REQUEST_NEW).await;

    phone.send(&get(&asset.asset_id, 0, 8)).await;
    let chunk: wire::AssetChunk = phone.recv_body(t::ASSET_CHUNK).await;
    assert_eq!((chunk.index, chunk.total, chunk.size), (0, 1, 0));
    assert_eq!(chunk.sha256.as_deref(), Some(sha_hex(b"").as_str()));
    assert!(chunk.data.is_empty());
    let last = phone.received.last().unwrap();
    assert!(last.binary && last.blob, "{last:?}");
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn temporary_markdown_only_opens_authored_project_files_from_an_original_attachment() {
    use crate::{
        channels::ConversationOrigin, inline_links::compute_ref_key, ios::views,
        models::FileAttachment,
    };
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    let temp = fx.dir.path();
    let root = temp.join("project");
    std::fs::create_dir(&root).unwrap();
    let project_file = root.join("项目 guide.md");
    let outside = temp.join("README.md");
    let escape = root.join("escape");
    std::fs::write(&project_file, "project").unwrap();
    std::fs::write(&outside, "outside").unwrap();
    std::fs::write(root.join("README.md"), "different").unwrap();
    std::os::unix::fs::symlink(&outside, &escape).unwrap();
    let text = format!(
        "[guide](<{}#L3>) [other](<{}>) [sibling](README.md) [escape](<{}>)",
        project_file.display(),
        outside.display(),
        escape.display()
    );
    let report = asset_file(temp, "report.md", text.as_bytes());
    let inline = asset_file(temp, "inline.md", text.as_bytes());
    let body = asset_file(&root, "start.md", text.as_bytes());
    let (mut ask, _) = sample_ask("temp-links");
    let request = Arc::make_mut(&mut ask);
    request.is_markdown = true;
    request.message.text = format!(
        "[inline](<{}>) [start](<{}>)",
        inline.path.display(),
        body.path.display()
    );
    request.message.files.push(FileAttachment {
        path: report.path.display().to_string(),
        name: report.name,
        size: report.size,
        is_image: false,
    });
    let origin = ConversationOrigin::new("test", None, root.to_str().unwrap());
    let built = views::ask_view_with(&ask, &origin, BASE_MS, 1, &|_| Vec::new());
    let file = &built.view.ask.as_ref().unwrap().message.files[0];
    assert!(file.project_file_links);
    let id = file.asset_id.clone();
    let other = built.view.inline_assets[0].asset.as_ref().unwrap();
    assert!(!other.project_file_links);
    let other_id = other.asset_id.clone();
    let start = built.view.inline_assets[1].asset.as_ref().unwrap();
    assert!(start.project_file_links);
    let start_id = start.asset_id.clone();
    fx.gateway.deliver(DeliverRequest {
        view: built.view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: built.assets,
    });
    phone.recv(t::REQUEST_NEW).await;
    let tap = |asset: &str, path: &str| wire::AssetLinkGet {
        req_id: crypto::new_id(),
        asset_id: asset.into(),
        ref_key: compute_ref_key(path),
        image: false,
    };
    let target = project_file.to_str().unwrap();
    phone.send(&tap(&id, target)).await;
    let reply: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
    let opened = reply.asset.unwrap();
    assert_eq!(opened.name, "项目 guide.md");
    assert!(opened.project_file_links);
    for (path, name) in [(target, "项目 guide.md"), ("README.md", "README.md")] {
        phone.send(&tap(&start_id, path)).await;
        let reply: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
        assert_eq!(reply.asset.unwrap().name, name);
    }
    for (parent, path, reason) in [
        (&other_id, target, "outsideProject"),
        (&start_id, outside.to_str().unwrap(), "outsideProject"),
        (&id, outside.to_str().unwrap(), "outsideProject"),
        (&id, "README.md", "outsideProject"),
        (&id, escape.to_str().unwrap(), "outsideProject"),
        (&id, root.join("README.md").to_str().unwrap(), "notFound"),
    ] {
        phone.send(&tap(parent, path)).await;
        let denied: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
        assert_eq!(denied.reason.as_deref(), Some(reason), "{path}");
    }
    std::fs::write(&report.path, text.replace("guide", "other")).unwrap();
    phone.send(&tap(&id, target)).await;
    let changed: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
    assert_eq!(changed.reason.as_deref(), Some("changed"));
}

#[tokio::test(start_paused = true)]
async fn paired_mac_resolves_and_downloads_a_markdown_image() {
    use super::test_multiplex::TestMultiplex;
    use crate::{
        channels::ConversationOrigin, inline_links::compute_ref_key, ios::views,
        models::FileAttachment,
    };

    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.pair("origin", "peer").await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    net.settle_until(|| {
        peer.host
            .remote_values("online")
            .contains(&serde_json::Value::Bool(true))
    })
    .await;
    let root = origin.dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let image_path = root.join("figure.png");
    image::RgbImage::new(12, 8).save(&image_path).unwrap();
    let file = asset_file(&root, "README.md", b"![figure](figure.png)");
    let (mut ask, _) = sample_ask("document-image");
    Arc::make_mut(&mut ask).message.files.push(FileAttachment {
        path: file.path.display().to_string(),
        name: file.name,
        size: file.size,
        is_image: false,
    });
    let context = ConversationOrigin::new("test", None, root.to_str().unwrap());
    let built = views::ask_view_with(&ask, &context, BASE_MS, 1, &|_| Vec::new());
    origin.gateway.deliver(DeliverRequest {
        view: built.view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: built.assets,
    });
    net.settle_until(|| !peer.host.remote_values("body").is_empty())
        .await;
    let view: wire::RequestView =
        serde_json::from_value(peer.host.remote_values("body").remove(0)).unwrap();
    let get_link = wire::AssetLinkGet {
        req_id: crypto::new_id(),
        asset_id: view.remote_asset_at(0).unwrap().asset_id.clone(),
        ref_key: compute_ref_key("figure.png"),
        image: true,
    };
    peer.gateway
        .remote_send(&origin.mac_id, &get_link)
        .await
        .unwrap();
    net.settle_until(|| !peer.host.remote_values(t::ASSET_LINK).is_empty())
        .await;
    let link: wire::AssetLink =
        serde_json::from_value(peer.host.remote_values(t::ASSET_LINK).remove(0)).unwrap();
    assert_eq!(link.req_id, get_link.req_id);
    let asset = link.asset.unwrap();
    assert!(asset.is_image);
    let thumb = crypto::b64u_decode(asset.thumb.as_deref().unwrap()).unwrap();
    assert_eq!(
        image::guess_format(&thumb).unwrap(),
        image::ImageFormat::Jpeg
    );
    peer.gateway
        .remote_send(&origin.mac_id, &get(&asset.asset_id, 0, 1))
        .await
        .unwrap();
    net.settle_until(|| !peer.host.remote_values("asset").is_empty())
        .await;
    assert_eq!(
        peer.host.remote_values("asset"),
        [serde_json::json!({
            "id": asset.asset_id, "sha256": crypto::sha256_hex(&std::fs::read(image_path).unwrap())
        })]
    );
}

#[tokio::test(start_paused = true)]
async fn attachment_link_only_resolves_the_tapped_file_for_the_pending_request() {
    use crate::{
        channels::ConversationOrigin, inline_links::compute_ref_key, ios::views,
        models::FileAttachment,
    };
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    // On Windows the drive path must keep the separator before the dot.
    let root = fx.dir.path().join(".project");
    let docs = root.join("docs/release-notes");
    std::fs::create_dir_all(&docs).unwrap();
    let mut md = (0..100)
        .map(|i| format!("[other](unused-{i}.txt)\n"))
        .collect::<String>();
    md.push_str("[version](v0.21.0.md) [config](../../cliff.toml) [away](../../../away) [outside](escape) [folder](../) [big](huge) ![image](hidden.png)");
    md.push_str("\n\n<picture>\n<source media='(prefers-color-scheme: dark)' srcset='dark.png'>\n<img src='light.png'>\n</picture>\n\n![fake](../../cliff.toml) ![escape](../../../away)");
    let absolute = root.join("cliff.toml").display().to_string();
    let absolute_links = [
        #[cfg(windows)]
        absolute.replace('\\', "/"),
        absolute,
    ];
    for path in &absolute_links {
        md.push_str(&format!("\n\n[absolute](<{path}>)"));
    }
    let outside = root.join("..").join("away").display().to_string();
    md.push_str(&format!(
        "\n\n[away](<{outside}>) [url](https://example.invalid/file) [relative](C:foo)"
    ));
    let file = asset_file(&docs, "README.md", md.as_bytes());
    let (mut ask, _) = sample_ask("links");
    Arc::make_mut(&mut ask).message.files.push(FileAttachment {
        path: file.path.display().to_string(),
        name: file.name,
        size: file.size,
        is_image: false,
    });
    let origin = ConversationOrigin::new("test", None, root.to_str().unwrap());
    let built = views::ask_view_with(&ask, &origin, BASE_MS, 1, &|_| Vec::new());
    assert_eq!(built.assets.len(), 1);
    assert!(built.view.inline_assets.is_empty());
    let id = built.assets[0].asset_id.clone();
    fx.gateway.deliver(DeliverRequest {
        view: built.view,
        sink: Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: built.assets,
    });
    let message = phone.recv(t::REQUEST_NEW).await;
    assert!(!message.b.to_string().contains("unused-"));
    // The targets need not exist until the tap, even beyond the inline link count limit.
    std::fs::write(root.join("cliff.toml"), b"config").unwrap();
    std::fs::write(docs.join("v0.21.0.md"), "[nested](../../cliff.toml#L3)").unwrap();
    std::fs::write(fx.dir.path().join("away"), b"outside").unwrap();
    std::fs::File::create(docs.join("huge"))
        .unwrap()
        .set_len(MAX_ASSET_BYTES + 1)
        .unwrap();
    let tap = |asset: &str, path: &str| wire::AssetLinkGet {
        req_id: crypto::new_id(),
        asset_id: asset.into(),
        ref_key: compute_ref_key(path),
        image: false,
    };
    for name in ["dark.png", "light.png", "hidden.png"] {
        image::RgbImage::new(12, 8).save(docs.join(name)).unwrap();
        phone
            .send(&wire::AssetLinkGet {
                image: true,
                ..tap(&id, name)
            })
            .await;
        let result: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
        let asset = result.asset.unwrap();
        assert_eq!(asset.name, name);
        assert!(asset.is_image && asset.thumb.is_some());
    }
    for (name, reason) in [
        ("../../cliff.toml", "notFound"),
        ("../../../away", "outsideProject"),
        ("v0.21.0.md", "notFound"),
    ] {
        phone
            .send(&wire::AssetLinkGet {
                image: true,
                ..tap(&id, name)
            })
            .await;
        let result: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
        assert_eq!(result.reason.as_deref(), Some(reason));
    }
    phone.send(&tap(&id, "v0.21.0.md")).await;
    let first: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
    let version = first.asset.unwrap();
    assert_eq!(version.name, "v0.21.0.md");
    let click = tap(&version.asset_id, "../../cliff.toml");
    phone.send(&click).await;
    let next: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
    assert_eq!(next.req_id, click.req_id);
    let config = next.asset.unwrap();
    assert_eq!(config.sha256, Some(sha_hex(b"config")));
    phone.send(&get(&config.asset_id, 0, 1)).await;
    assert_eq!(recv_chunks(&mut phone, 1).await[0].sha256, config.sha256);
    for path in std::iter::once("../../cliff.toml").chain(absolute_links.iter().map(String::as_str))
    {
        phone.send(&tap(&id, path)).await;
        let repeat: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
        assert_eq!(repeat.asset.as_ref(), Some(&config), "{path}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(fx.dir.path().join("away"), docs.join("escape")).unwrap();
    for (path, reason) in [
        ("not-listed", "notFound"),
        ("hidden.png", "notFound"),
        ("unused-1.txt", "notFound"),
        ("../../../away", "outsideProject"),
        (&outside, "outsideProject"),
        ("https://example.invalid/file", "outsideProject"),
        ("C:foo", "outsideProject"),
        ("../", "directory"),
        ("huge", "tooLarge"),
        #[cfg(unix)]
        ("escape", "outsideProject"),
    ] {
        phone.send(&tap(&id, path)).await;
        let failed: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
        assert_eq!(failed.reason.as_deref(), Some(reason), "{path}");
        assert!(failed.asset.is_none());
    }
    std::fs::write(&file.path, "[edited](new.txt)").unwrap();
    phone.send(&tap(&id, "new.txt")).await;
    let edited: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
    assert_eq!(edited.reason.as_deref(), Some("changed"));
    fx.gateway.resolve("links", Resolution::Expired);
    phone.recv(t::REQUEST_RESOLVED).await;
    phone.send(&click).await;
    let expired: wire::AssetLink = phone.recv_body(t::ASSET_LINK).await;
    assert_eq!(expired.reason.as_deref(), Some("expired"));
    phone.send(&get(&config.asset_id, 0, 1)).await;
    phone.recv(t::ASSET_ERROR).await;
}
