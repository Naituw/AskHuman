use super::{
    requests::{DeliverRequest, Resolution, Sink},
    test_multiplex::TestMultiplex,
    testkit::*,
    *,
};
use crate::ios::{multiplex::view, transport::DeliveryAction};
use serde_json::{json, Value};

fn deliver(fx: &Fixture, id: &str, text: &str) -> Arc<FakeAsk> {
    let (mut ask, mut view) = sample_ask(id);
    Arc::make_mut(&mut ask).message.text = text.into();
    view.ask.as_mut().unwrap().message.text = text.into();
    view.sequence = Some(0);
    view.agent_key = Some("codex:remote:1".into());
    let sink = FakeAsk::new();
    fx.gateway.deliver(DeliverRequest {
        view,
        ask: Some(ask),
        sink: Sink::Ask(sink.clone()),
        assets: vec![],
        deadline_ms: None,
    });
    sink
}

async fn advance(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

impl TestMultiplex {
    async fn ready_pair(&self, origin: &str, peer: &str) {
        self.pair(origin, peer).await;
        self.settle_until(|| {
            self.nodes[peer]
                .host
                .remote
                .lock()
                .unwrap()
                .iter()
                .any(|(id, t, v)| id == &self.nodes[origin].mac_id && t == "online" && v == true)
        })
        .await;
        advance(1).await;
    }

    fn fault_down(&self, origin: &str, peer: &str, ty: &'static str, action: DeliveryAction) {
        let dst = &self.nodes[peer].mac_id;
        let topic = wire::topic_down(USER, dst);
        let key = self.disk(origin).mesh_peer_keys(dst).unwrap().m2p;
        self.broker
            .fault_next_delivery(&format!("mac-{dst}"), action, move |path, bytes| {
                if path != topic {
                    return false;
                }
                envelope::parse_frame(bytes)
                    .ok()
                    .and_then(|f| envelope::open_downlink(&key, path, &f, true).ok())
                    .is_some_and(|opened| match opened {
                        Opened::Blob { head, .. } | Opened::Message(head) => head.t == ty,
                    })
            });
    }

    async fn command<M: Msg>(&self, peer: &str, origin: &str, body: &M) {
        self.mac(peer)
            .remote_send(&self.nodes[origin].mac_id, body)
            .await
            .unwrap();
    }
}

#[test]
fn inline_limits_are_inclusive_and_independent() {
    use wire::{INLINE_REQUEST_BYTES as packed, MAX_PLAIN_BYTES as plain};
    for (n, inline) in [(packed - 1, true), (packed, true), (packed + 1, false)] {
        assert_eq!(view::inline_size(plain, n), inline);
    }
    assert!(!view::inline_size(plain + 1, packed - 1));
}

#[tokio::test(start_paused = true)]
async fn large_compressible_request_survives_a_dropped_and_duplicate_body_chunk() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    net.fault_down(
        "origin",
        "peer",
        mx::RequestBodyChunk::TYPE,
        DeliveryAction::Drop,
    );
    net.fault_down(
        "origin",
        "peer",
        mx::RequestBodyChunk::TYPE,
        DeliveryAction::Duplicate,
    );
    let text = "z".repeat(600 * 1024);
    assert!(envelope::compress(text.as_bytes()).len() < wire::INLINE_REQUEST_BYTES);
    deliver(origin, "big", &text);
    net.settle_until(|| !peer.host.remote_values("body").is_empty())
        .await;
    let bodies = peer.host.remote_values("body");
    assert_eq!(bodies.len(), 1);
    let view = &bodies[0];
    assert_eq!(view["ask"]["message"]["text"].as_str(), Some(text.as_str()));
    assert_eq!(view["ask"]["questions"].as_array().unwrap().len(), 2);
    assert_eq!(view["sequence"], 0);
    assert_eq!(view["popupKind"], "ask");
    assert_eq!(view["agentKey"], "codex:remote:1");
    let topic = wire::topic_down(USER, &peer.mac_id);
    let key = net.disk("origin").mesh_peer_keys(&peer.mac_id).unwrap().m2p;
    let frames = net
        .broker
        .trace()
        .into_iter()
        .filter(|(t, _)| *t == topic)
        .filter_map(|(_, b)| {
            envelope::parse_frame(&b)
                .ok()
                .and_then(|f| envelope::open_downlink(&key, &topic, &f, true).ok())
        })
        .collect::<Vec<_>>();
    assert!(frames.iter().any(|o|matches!(o,Opened::Message(p) if p.t==t::REQUEST_NEW && p.b["full"]==false && p.b["request"]["sequence"]==0)));
    assert!(
        frames
            .iter()
            .filter(|o| matches!(o,Opened::Blob{head,..} if head.t==mx::RequestBodyChunk::TYPE))
            .count()
            >= 4
    );
}

#[tokio::test(start_paused = true)]
async fn thumbnails_survive_chunked_mac_delivery() {
    use crate::ios::crypto::{b64u, random_bytes};
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let (ask, mut request) = sample_ask("pictures");
    let file = serde_json::from_value(json!({
        "assetId": "picture", "name": "p.jpg", "mime": "image/jpeg",
        "isImage": true, "size": 8, "thumb": "dGh1bWI"
    }))
    .unwrap();
    request.ask.as_mut().unwrap().message.files.push(file);
    assert!(view::MacView::new(request.clone()).inline);
    // Independent, incompressible thumbnails exceed the packed limit alone.
    for i in 0..=wire::INLINE_REQUEST_BYTES / wire::THUMB_MAX_BYTES {
        let name = format!("inline-{i}.jpg");
        let thumb = b64u(&random_bytes::<{ wire::THUMB_MAX_BYTES }>());
        request.inline_assets.push(
            serde_json::from_value(json!({
                "refKeys": [name], "status": "file", "asset": {
                    "assetId": name, "name": name, "mime": "image/jpeg", "isImage": true,
                    "size": wire::THUMB_MAX_BYTES, "thumb": thumb
                }
            }))
            .unwrap(),
        );
    }
    let mac = view::MacView::new(request.clone());
    assert!(mac.bytes.len() <= wire::MAX_PLAIN_BYTES);
    assert!(envelope::compress(&mac.bytes).len() > wire::INLINE_REQUEST_BYTES);
    assert!(!mac.inline);
    assert!(mac.metadata().inline_assets.is_empty());
    let expected = serde_json::to_value(&request.inline_assets).unwrap();
    net.nodes["origin"].gateway.deliver(DeliverRequest {
        view: request,
        ask: Some(ask),
        sink: Sink::Ask(FakeAsk::new()),
        assets: vec![],
        deadline_ms: None,
    });
    let peer = &net.nodes["peer"];
    net.settle_until(|| !peer.host.remote_values("body").is_empty())
        .await;
    let body = &peer.host.remote_values("body")[0];
    assert_eq!(body["ask"]["message"]["files"][0]["thumb"], "dGh1bWI");
    assert_eq!(body["inlineAssets"], expected);
}

#[tokio::test(start_paused = true)]
async fn note_flags_attachment_references_and_permission_indices_survive_delivery() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let (mut ask, mut view) = sample_ask("note");
    let raw = Arc::make_mut(&mut ask);
    raw.r#async = true;
    raw.note_alert = true;
    view.note_alert = true;
    raw.quick_reply = false;
    raw.annotatable = true;
    raw.away_report = true;
    let display = view.ask.as_mut().unwrap();
    display.r#async = true;
    display.annotatable = true;
    display.away_report = true;
    display.message.files.push(
        serde_json::from_value(json!({
            "assetId":"picture","name":"p.jpg","mime":"image/jpeg","isImage":true,
            "size":8,"thumb":"dGh1bWI"
        }))
        .unwrap(),
    );
    o.gateway.deliver(DeliverRequest {
        view,
        ask: Some(ask),
        sink: Sink::Ask(FakeAsk::new()),
        assets: vec![],
        deadline_ms: None,
    });
    let sink = FakeConfirm::new();
    o.gateway.deliver(DeliverRequest {
        view: sample_confirm("permission", o.host.now_ms() + 60_000),
        ask: None,
        sink: Sink::Confirm(sink.clone()),
        assets: vec![],
        deadline_ms: None,
    });
    net.settle_until(|| p.host.remote_values("body").len() == 2)
        .await;
    let views = p.host.remote_values("body");
    let note = views.iter().find(|v| v["id"] == "note").unwrap();
    assert_eq!(note["popupKind"], "note");
    assert_eq!(note["noteAlert"], true);
    let ask = &note["ask"];
    assert_eq!(ask["async"], true);
    assert_eq!(ask["awayReport"], true);
    assert_eq!(ask["annotatable"], true);
    assert_eq!(ask["quickReply"], false);
    let file = &ask["message"]["files"][0];
    assert_eq!(file["assetId"], "picture");
    assert_eq!(file["thumb"], "dGh1bWI");
    let permission = views.iter().find(|v| v["id"] == "permission").unwrap();
    assert_eq!(permission["popupKind"], "confirm");
    assert_eq!(permission["confirm"]["choices"][1]["wireIndex"], 2);
    net.command(
        "peer",
        "origin",
        &wire::ConfirmDecide {
            client_msg_id: "decision".into(),
            request_id: "permission".into(),
            wire_index: Some(2),
            dismiss: false,
            input: None,
        },
    )
    .await;
    net.settle_until(|| !sink.decisions.lock().unwrap().is_empty())
        .await;
    assert_eq!(sink.decisions.lock().unwrap()[0].0, 2);
    assert_eq!(
        o.gateway.winner_device_kind("permission").await.as_deref(),
        Some("mac")
    );
}

#[tokio::test(start_paused = true)]
async fn only_a_peer_mac_is_told_the_repository_of_the_requests_project() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    net.phone("phone", "origin").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let phone = net.phones.get_mut("phone").unwrap();
    // `/tmp/proj` is the project of the sample request; todo sync names its repository.
    o.host
        .project_repos
        .lock()
        .unwrap()
        .insert("/tmp/proj".into(), "github.com/acme/app".into());
    deliver(o, "repo", "hello");

    // A phone has no use for it on a request.
    let new: wire::RequestNew = phone.recv_body(t::REQUEST_NEW).await;
    assert_eq!(new.request.project.repo, None);
    // The Mac that receives the request joins it with its own synced todo projects, in the body and in the
    // inbox snapshot it may be given first.
    net.settle_until(|| {
        p.host
            .remote_values("body")
            .iter()
            .any(|v| v["id"] == "repo")
    })
    .await;
    let body = p
        .host
        .remote_values("body")
        .into_iter()
        .find(|v| v["id"] == "repo")
        .unwrap();
    assert_eq!(body["project"]["repo"], "github.com/acme/app");
    let listed: Vec<Value> = p
        .host
        .remote_values("snapshot")
        .iter()
        .flat_map(|snapshot| snapshot["items"].as_array().cloned().unwrap_or_default())
        .filter(|item| item["id"] == "repo")
        .collect();
    assert!(listed
        .iter()
        .all(|item| item["project"]["repo"] == "github.com/acme/app"));
}

#[tokio::test(start_paused = true)]
async fn a_project_without_a_synced_repository_names_none_to_a_peer_mac() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    // Sync off, or no usable git remote: the host names nothing, and the request says so.
    deliver(o, "no-repo", "hello");
    net.settle_until(|| {
        p.host
            .remote_values("body")
            .iter()
            .any(|v| v["id"] == "no-repo")
    })
    .await;
    let body = p
        .host
        .remote_values("body")
        .into_iter()
        .find(|v| v["id"] == "no-repo")
        .unwrap();
    assert!(body["project"]
        .get("repo")
        .is_none_or(|repo| repo.is_null()));
}

#[tokio::test(start_paused = true)]
async fn plaintext_boundary_counts_the_view_independently_of_routing_metadata() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let topic = wire::topic_down(USER, &p.mac_id);
    let key = net.disk("origin").mesh_peer_keys(&p.mac_id).unwrap().m2p;
    for (id, size) in [
        ("exact", wire::MAX_PLAIN_BYTES),
        ("above", wire::MAX_PLAIN_BYTES + 1),
    ] {
        let (_, mut raw) = sample_ask(id);
        raw.sequence = Some(0);
        raw.agent_key = Some("codex:remote:1".into());
        let ask = raw.ask.as_mut().unwrap();
        ask.quick_reply = Some(true);
        ask.message.text.clear();
        let text = "x".repeat(size - view::MacView::new(raw).bytes.len());
        deliver(o, id, &text);
        net.settle_until(|| {
            p.host
                .remote_values("body")
                .iter()
                .any(|r| r["id"] == id && r["ask"]["message"]["text"].as_str() == Some(&text))
        })
        .await;
        assert!(net.broker.trace().into_iter().filter(|(t,_)|*t==topic).any(|(_,data)|{
            envelope::parse_frame(&data).ok().and_then(|f|envelope::open_downlink(&key,&topic,&f,true).ok())
                .is_some_and(|msg| matches!(msg, Opened::Message(p) if p.t == t::REQUEST_NEW && p.b["request"]["id"] == id && p.b["full"] == (size <= wire::MAX_PLAIN_BYTES)))
        }));
    }
}

#[tokio::test(start_paused = true)]
async fn foreground_phone_fallback_ignores_local_typing() {
    let fx = Fixture::new().await;
    let mut phone = fx.live_phone().await;
    fx.host.set_alert_after(600);
    fx.host.touch_input();
    deliver(&fx, "fallback", "hi");
    phone.recv(t::REQUEST_NEW).await;
    advance(4).await;
    assert_eq!(fx.pusher.count(), 1);
    advance(4).await;
    assert_eq!(fx.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn foreground_fallback_and_follow_release_when_the_last_peer_pauses() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    o.host
        .set_agents(vec![sample_agent("claude:s1", "working")]);
    o.host.set_alert_after(300);
    o.host.touch_input();
    net.nodes["peer"].host.touch_input();
    net.ready_pair("origin", "peer").await;
    net.phone("phone", "origin").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let phone = net.phones.get_mut("phone").unwrap();
    deliver(o, "fallback", "waiting");
    phone.recv(t::REQUEST_NEW).await;
    advance(4).await;
    assert_eq!(o.pusher.count(), 0);
    p.gateway
        .mac_set_receive_paused(&o.mac_id, true)
        .await
        .unwrap();
    advance(2).await;
    assert_eq!(o.pusher.count(), 1);
    p.gateway
        .mac_set_receive_paused(&o.mac_id, false)
        .await
        .unwrap();
    advance(2).await;
    phone
        .send(&wire::FollowSet {
            client_msg_id: "follow".into(),
            agent_key: "claude:s1".into(),
            on: true,
        })
        .await;
    phone.recv(t::FOLLOW_STATE).await;
    phone.set_presence(true, false).await;
    o.host.idle_for(400);
    o.gateway.agent_event(super::tests_agents::turn_end(true));
    advance(5).await;
    assert_eq!(o.pusher.count(), 1);
    p.gateway
        .mac_set_receive_paused(&o.mac_id, true)
        .await
        .unwrap();
    advance(2).await;
    assert_eq!(o.pusher.count(), 2);
    advance(5).await;
    assert_eq!(o.pusher.count(), 2);
}

#[tokio::test(start_paused = true)]
async fn per_request_admission_pause_and_seen_control_phone_push() {
    let mut net = TestMultiplex::new(&["origin", "first", "second"]).await;
    net.phone("phone", "origin").await;
    net.phones
        .get_mut("phone")
        .unwrap()
        .set_presence(true, false)
        .await;
    let o = &net.nodes["origin"];
    o.host.set_alert_after(120);
    o.host.idle_for(150);
    for name in ["first", "second"] {
        net.nodes[name].host.touch_input();
        net.ready_pair("origin", name).await;
    }
    for i in 0..30 {
        let id = format!("r{i}");
        deliver(o, &id, "Which?");
        tokio::time::timeout(Duration::from_secs(5), async {
            while !o.gateway.has_admitted_mac_peer(&id).await {
                net.settle().await;
            }
        })
        .await
        .unwrap();
    }
    deliver(o, "r30", "Which?");
    net.settle().await;
    net.settle_until(|| net.nodes["second"].host.remote_values("body").len() == 30)
        .await;
    assert_eq!(o.pusher.count(), 1);
    assert_eq!(o.pusher.last().unwrap().collapse_id, "rq-r30");
    assert!(!o.gateway.has_admitted_mac_peer("r30").await);
    assert!(o.gateway.has_admitted_mac_peer("r0").await);
    net.command(
        "first",
        "origin",
        &wire::RequestSeen {
            request_id: "r0".into(),
        },
    )
    .await;
    net.mac("first")
        .mac_set_receive_paused(&o.mac_id, true)
        .await
        .unwrap();
    advance(1).await;
    assert_eq!(o.pusher.count(), 1);
    net.offline("second");
    advance(1).await;
    assert_eq!(o.pusher.count(), 30);
    advance(5).await;
    assert_eq!(o.pusher.count(), 30);
    for (topic, payload) in net
        .broker
        .trace()
        .into_iter()
        .filter(|(t, _)| t.contains("/s/"))
    {
        let p: Value = serde_json::from_slice(&payload).unwrap();
        assert!(
            p.as_object()
                .unwrap()
                .keys()
                .all(|k| matches!(k.as_str(), "o" | "t" | "r" | "fg" | "e" | "u")),
            "{topic}: {p}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn activity_expires_or_crosses_the_threshold_and_zero_delay_always_pushes() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.phone("phone", "origin").await;
    net.phones
        .get_mut("phone")
        .unwrap()
        .set_presence(true, false)
        .await;
    let o = &net.nodes["origin"];
    o.host.set_alert_after(500);
    net.nodes["peer"].host.touch_input();
    net.ready_pair("origin", "peer").await;
    deliver(o, "first", "one");
    advance(2).await;
    assert_eq!(o.pusher.count(), 0);
    let up = wire::topic_up(USER, &o.mac_id);
    net.broker.drop_publishes_to(&up);
    advance(92).await;
    assert_eq!(o.pusher.count(), 1);
    net.broker.clear_faults();
    net.nodes["peer"].host.touch_input();
    advance(61).await;
    o.host.set_alert_after(70);
    deliver(o, "second", "two");
    advance(2).await;
    assert_eq!(o.pusher.count(), 1);
    advance(15).await;
    assert_eq!(o.pusher.count(), 2);
    net.nodes["peer"].host.touch_input();
    o.host.touch_input();
    o.host.set_alert_after(0);
    deliver(o, "now", "three");
    advance(1).await;
    assert_eq!(o.pusher.count(), 3);
}

struct Approval;
impl requests::ConfirmSink for Approval {
    fn decide(&self, _: usize, _: Option<String>) -> Result<bool, String> {
        panic!("approval crossed the phone audience")
    }
    fn winner(&self) -> Option<String> {
        None
    }
    fn surface_lost(&self, _: &str) {}
}

#[tokio::test(start_paused = true)]
async fn pairing_approval_only_reaches_phones_and_rings_a_foreground_phone_once() {
    let mut net = TestMultiplex::new(&["origin", "other", "claimant"]).await;
    net.phone("phone", "origin").await;
    net.nodes["other"].host.touch_input();
    let o = &net.nodes["origin"];
    o.host.set_alert_after(300);
    o.host.touch_input();
    net.ready_pair("origin", "other").await;
    net.request("origin", "claimant").await;
    let exp = o.host.now_ms() + 600_000;
    o.gateway.deliver(DeliverRequest {
        view: sample_confirm("private", exp),
        sink: Sink::PairingApproval(Arc::new(Approval)),
        assets: vec![],
        ask: None,
        deadline_ms: Some(exp),
    });
    let new = net
        .phones
        .get_mut("phone")
        .unwrap()
        .recv_body::<wire::RequestNew>(t::REQUEST_NEW)
        .await;
    assert_eq!(new.request.id, "private");
    net.settle().await;
    assert_eq!(o.pusher.count(), 1);
    net.command(
        "other",
        "origin",
        &wire::Resync {
            stream: "inbox".into(),
        },
    )
    .await;
    net.command(
        "other",
        "origin",
        &wire::RequestGet {
            request_id: "private".into(),
        },
    )
    .await;
    net.command(
        "other",
        "origin",
        &mx::RequestBodyGet {
            id: "private".into(),
            offset: None,
            max_chunks: None,
        },
    )
    .await;
    // The decision is sent after the answers to the probes arrived: a snapshot that reaches the peer while its decision
    // is still queued puts the decision on hold until the origin's outcomes settle it, and the test is about the
    // acknowledgement of a decision that is sent.
    net.settle_until(|| !net.nodes["other"].host.remote_values("error").is_empty())
        .await;
    net.settle().await;
    net.command(
        "other",
        "origin",
        &wire::ConfirmDecide {
            client_msg_id: "approval".into(),
            request_id: "private".into(),
            wire_index: Some(0),
            dismiss: false,
            input: None,
        },
    )
    .await;
    advance(4).await;
    let other = &net.nodes["other"].host;
    assert!(other
        .remote_values("snapshot")
        .iter()
        .all(|s| s["items"].as_array().unwrap().is_empty()));
    assert!(other.remote_values("body").is_empty());
    assert!(!o.gateway.has_admitted_mac_peer("private").await);
    assert_eq!(
        other.remote_values("error"),
        [json!({"op":"private","reason":"not_found"})]
    );
    assert_eq!(
        other.remote_values(t::CONFIRM_ACK)[0]["status"],
        "unresolved"
    );
    assert_eq!(o.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn sleeping_peer_recovers_exact_outcomes_after_origin_restarts() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    for id in ["caller", "cancel", "answered"] {
        deliver(&net.nodes["origin"], id, id);
    }
    net.settle_until(|| net.nodes["peer"].host.remote_values("body").len() == 3)
        .await;
    net.offline("peer");
    for (id, resolution) in [
        (
            "caller",
            Resolution::Abandoned {
                by: "Caller".into(),
                reason: "caller_disconnected",
            },
        ),
        ("cancel", Resolution::Cancelled("Popup".into())),
        ("answered", Resolution::AnsweredElsewhere("Slack".into())),
    ] {
        net.mac("origin").resolve_and_wait(id, resolution).await;
    }
    net.restart("origin").await;
    net.online("peer").await;
    net.settle_until(|| net.nodes["peer"].host.remote_values("outcome").len() == 3)
        .await;
    let outcomes = net.nodes["peer"].host.remote_values("outcome");
    assert!(outcomes
        .iter()
        .any(|o| o["id"] == "caller" && o["cancelReason"] == "caller_disconnected"));
    assert!(outcomes
        .iter()
        .any(|o| o["id"] == "cancel" && o["cancelReason"] == "user_cancelled"));
    assert!(outcomes
        .iter()
        .any(|o| o["id"] == "answered" && o["how"] == "answeredElsewhere" && o["by"] == "Slack"));
}

#[tokio::test(start_paused = true)]
async fn paused_mac_keeps_its_console_and_discards_a_previous_watch_generation() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let agent = "claude:s1";
    o.host.set_agents(vec![sample_agent(agent, "working")]);
    o.host.frames.lock().unwrap().insert(
        agent.into(),
        FrameData {
            sig: "1".into(),
            frame: json!({"text":"old"}),
            ended: false,
        },
    );
    net.ready_pair("origin", "peer").await;
    p.gateway
        .mac_set_receive_paused(&o.mac_id, true)
        .await
        .unwrap();
    advance(1).await;
    deliver(o, "silent", "hello");
    net.fault_down("origin", "peer", t::WATCH_FRAME, DeliveryAction::Hold);
    let open = wire::WatchOpen {
        agent_key: agent.into(),
    };
    net.command("peer", "origin", &open).await;
    advance(3).await;
    assert!(p.host.remote_values(t::WATCH_FRAME).is_empty());
    o.host.frames.lock().unwrap().insert(
        agent.into(),
        FrameData {
            sig: "2".into(),
            frame: json!({"text":"new"}),
            ended: false,
        },
    );
    net.command("peer", "origin", &open).await;
    advance(3).await;
    net.broker.release_deliveries();
    net.settle().await;
    let frames = p.host.remote_values(t::WATCH_FRAME);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["frame"]["text"], "new");
    net.command(
        "peer",
        "origin",
        &mx::TranscriptGet {
            agent_key: agent.into(),
            cursor: Some("page2".into()),
            limit: Some(10),
            op_id: "tr".into(),
        },
    )
    .await;
    net.command(
        "peer",
        "origin",
        &wire::InterjectSend {
            expected_revision: None,
            client_msg_id: "i".into(),
            agent_key: agent.into(),
            text: "run tests".into(),
            files: vec![],
        },
    )
    .await;
    net.command(
        "peer",
        "origin",
        &wire::TaskOptionsGet {
            req_id: Some("r2".into()),
            ..Default::default()
        },
    )
    .await;
    net.settle_until(|| !p.host.remote_values(t::TASK_OPTIONS).is_empty())
        .await;
    assert_eq!(p.host.remote_values(t::TASK_OPTIONS)[0]["reqId"], "r2");
    let skill = wire::SkillOption {
        name: "origin-only".into(),
        display_name: None,
        description: None,
        scope: crate::agents::skill_catalog::SkillScope::Project,
    };
    *o.host.task_skills_reply.lock().unwrap() = TaskSkillsReply {
        status: "ok".into(),
        delivery_mode: wire::SkillDeliveryMode::NativeMulti,
        truncated: false,
        skills: vec![skill],
    };
    net.command(
        "peer",
        "origin",
        &wire::TaskSkillsGet {
            workspace_id: "ws1".into(),
            agent_kind: "claude".into(),
            req_id: "skills".into(),
            force_reload: None,
        },
    )
    .await;
    let task=serde_json::from_value::<wire::TaskCreate>(json!({"workspaceId":"ws1","agentKind":"claude","permission":"default","text":"start","clientMsgId":"task","skills":["origin-only"]})).unwrap();
    net.command("peer", "origin", &task).await;
    net.command(
        "peer",
        "origin",
        &wire::AwaySet {
            on: true,
            note: None,
            mute_all: Some(true),
            client_msg_id: "away".into(),
        },
    )
    .await;
    advance(2).await;
    assert_eq!(
        p.host.remote_values(mx::TranscriptPage::TYPE)[0]["events"][0]["cursor"],
        "page2"
    );
    assert_eq!(o.host.interjects.lock().unwrap().len(), 1);
    assert_eq!(
        p.host.remote_values(t::TASK_SKILLS)[0]["skills"][0]["name"],
        "origin-only"
    );
    assert_eq!(o.host.launches.lock().unwrap()[0].skills, ["origin-only"]);
    assert!(p
        .host
        .remote_values(t::AWAY_STATE)
        .iter()
        .any(|a| a["muteAll"] == true));
    assert!(p.host.remote_values("body").is_empty());
}

#[tokio::test(start_paused = true)]
async fn paired_mac_retries_a_send_to_a_messageable_idle_agent_with_one_upload() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    let key = "antigravity:s1";
    let mut agent = sample_agent(key, "idle");
    agent.can_interject = wire::CanInterject {
        ok: true,
        reason: None,
    };
    origin.host.set_agents(vec![agent]);
    *origin.host.interject_result.lock().unwrap() = Some(InterjectResult {
        started_control: None,
        status: "delivered",
        reason: None,
        pending: 0,
    });
    net.ready_pair("origin", "peer").await;

    let upload = crypto::new_id();
    let bytes = b"test output";
    net.command(
        "peer",
        "origin",
        &wire::UploadBegin {
            upload_id: upload.clone(),
            name: "log.txt".into(),
            mime: "text/plain".into(),
            size: bytes.len() as u64,
            chunks: 1,
            sha256: crypto::sha256_hex(bytes),
            scope: wire::UploadScope {
                request_id: None,
                agent_key: Some(key.into()),
                task_id: None,
            },
        },
    )
    .await;
    net.settle_until(|| !peer.host.remote_values(t::UPLOAD_ACK).is_empty())
        .await;
    peer.gateway
        .remote_upload_chunk(&origin.mac_id, &upload, 0, bytes.to_vec())
        .await
        .unwrap();
    net.settle_until(|| {
        peer.host
            .remote_values(t::UPLOAD_ACK)
            .iter()
            .any(|ack| ack["status"] == "complete")
    })
    .await;

    let send = wire::InterjectSend {
        expected_revision: None,
        client_msg_id: "continue".into(),
        agent_key: key.into(),
        text: "check logs".into(),
        files: vec![upload],
    };
    for count in 1..=2 {
        net.command("peer", "origin", &send).await;
        net.settle_until(|| peer.host.remote_values(t::INTERJECT_ACK).len() == count)
            .await;
    }
    let acks = peer.host.remote_values(t::INTERJECT_ACK);
    assert_eq!(acks[0]["status"], "delivered");
    assert_eq!(acks[1], acks[0]);
    assert_eq!(*origin.host.interject_ids.lock().unwrap(), ["continue"]);
    let staged = origin.host.staged.lock().unwrap();
    assert_eq!(staged.len(), 1);
    assert_eq!(std::fs::read(&staged[0].path).unwrap(), bytes);
}

#[tokio::test(start_paused = true)]
async fn paired_mac_append_is_refused_for_an_idle_agent_without_a_message_channel() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    let key = "claude:s1";
    origin.host.set_agents(vec![sample_agent(key, "idle")]);
    net.ready_pair("origin", "peer").await;
    peer.gateway
        .remote_queue_edit(
            &origin.mac_id,
            QueueEdit::Append,
            wire::InterjectSend {
                expected_revision: None,
                client_msg_id: "append".into(),
                agent_key: key.into(),
                text: "check logs".into(),
                files: vec![],
            },
        )
        .await
        .unwrap();
    net.settle_until(|| !peer.host.remote_values(t::INTERJECT_ACK).is_empty())
        .await;
    let ack = &peer.host.remote_values(t::INTERJECT_ACK)[0];
    assert_eq!(ack["status"], "rejected");
    assert_eq!(ack["reason"], "notWorking");
    assert!(origin.host.interjects.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn lost_answer_ack_replays_after_peer_restart_without_a_second_decision() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let sink = deliver(&net.nodes["origin"], "ask", "text");
    net.settle_until(|| !net.nodes["peer"].host.remote_values("body").is_empty())
        .await;
    net.fault_down("origin", "peer", t::ANSWER_ACK, DeliveryAction::Drop);
    net.fault_down("origin", "peer", t::REQUEST_RESOLVED, DeliveryAction::Drop);
    let answer = serde_json::from_value::<wire::AnswerSubmit>(
        json!({"clientMsgId":"answer","requestId":"ask","action":"send","answers":[]}),
    )
    .unwrap();
    net.command("peer", "origin", &answer).await;
    net.settle_until(|| !sink.results.lock().unwrap().is_empty())
        .await;
    assert!(!net.disk("peer").mesh.peer_outbox.is_empty());
    net.restart("peer").await;
    net.settle_until(|| net.disk("peer").mesh.peer_outbox.is_empty())
        .await;
    assert_eq!(sink.results.lock().unwrap().len(), 1);
    assert_eq!(
        net.mac("origin").winner_device_kind("ask").await.as_deref(),
        Some("mac")
    );
    assert!(
        net.nodes["peer"]
            .host
            .remote_values(t::ANSWER_ACK)
            .iter()
            .any(|v| v["status"] == "accepted")
            || net.nodes["peer"]
                .host
                .remote_values("outcome")
                .iter()
                .any(|v| v["id"] == "ask" && v["how"] == "answered" && v["thisDesktopWon"] == true)
    );
}

#[tokio::test(start_paused = true)]
async fn serialized_mac_views_straddle_the_exact_deflate_boundary() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut state = 42u32;
    let noise: String = (0..200_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            alphabet[(state & 63) as usize] as char
        })
        .collect();
    let topic = wire::topic_down(USER, &peer.mac_id);
    let key = net.disk("origin").mesh_peer_keys(&peer.mac_id).unwrap().m2p;
    // Fixed slices of deterministic noise produce these sizes with the wire compressor.
    for (id, start, len, target) in [
        ("below", 1, 173_414, wire::INLINE_REQUEST_BYTES - 1),
        ("exact", 0, 173_415, wire::INLINE_REQUEST_BYTES),
        ("above", 0, 173_417, wire::INLINE_REQUEST_BYTES + 1),
    ] {
        let (_, mut raw) = sample_ask(id);
        raw.sequence = Some(0);
        raw.agent_key = Some("codex:remote:1".into());
        raw.ask.as_mut().unwrap().quick_reply = Some(true);
        raw.ask.as_mut().unwrap().message.text = noise[start..start + len].into();
        let mac = view::MacView::new(raw);
        assert_eq!(envelope::compress(&mac.bytes).len(), target);
        if target > wire::INLINE_REQUEST_BYTES {
            // The outer frame fits the routing allowance, but the view exceeds its own budget.
            let p = Plain::new(
                t::REQUEST_NEW,
                json!({"rev":1,"request":mac.request,"full":true}),
                0,
            );
            let f = envelope::parse_frame(&envelope::seal_plain_as(
                &key,
                Scope::Topic(&topic),
                &origin.mac_id,
                1,
                &p,
                true,
                Format::Binary,
            ))
            .unwrap();
            assert!(f.ciphertext.len() < wire::INLINE_REQUEST_BYTES + 1024);
            assert_eq!(
                envelope::open_downlink(&key, &topic, &f, true),
                Err(envelope::EnvelopeError::TooLarge)
            );
        }
        deliver(origin, id, &noise[start..start + len]);
        net.settle_until(|| {
            peer.host
                .remote_values("body")
                .iter()
                .any(|b| b["id"] == id)
        })
        .await;
        let (compressed, plain) = net
            .broker
            .trace()
            .into_iter()
            .filter(|(t, _)| *t == topic)
            .find_map(|(_, b)| {
                let frame = envelope::parse_frame(&b).ok()?;
                let Opened::Message(p) =
                    envelope::open_downlink(&key, &topic, &frame, true).ok()?
                else {
                    return None;
                };
                (p.t == t::REQUEST_NEW && p.b["request"]["id"] == id)
                    .then_some((frame.compressed, p))
            })
            .unwrap();
        assert_eq!(plain.b["full"], target <= wire::INLINE_REQUEST_BYTES);
        if target <= wire::INLINE_REQUEST_BYTES {
            assert!(compressed);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn changing_epoch_invalidates_previous_activity_and_releases_one_alert() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.phone("phone", "origin").await;
    net.phones
        .get_mut("phone")
        .unwrap()
        .set_presence(true, false)
        .await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    o.host.set_alert_after(300);
    p.host.touch_input();
    net.ready_pair("origin", "peer").await;
    deliver(o, "held", "wait");
    advance(1).await;
    assert_eq!(o.pusher.count(), 0);
    let topic = wire::topic_presence(USER, &p.mac_id);
    let new_epoch = wire::Presence {
        o: 1,
        fg: 0,
        u: None,
        r: "mac".into(),
        t: p.host.now_ms() / 1000,
        e: Some("fresh".into()),
    };
    use crate::ios::transport::BrokerTransport;
    p.transport
        .publish(&topic, serde_json::to_vec(&new_epoch).unwrap(), true)
        .await
        .unwrap();
    advance(2).await;
    assert_eq!(o.pusher.count(), 1);
    assert!(!o.gateway.has_admitted_mac_peer("held").await);
    advance(4).await;
    assert_eq!(o.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn offline_submission_reports_one_timeout_and_commits_on_reconnect() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let sink = deliver(o, "pending", "yes?");
    net.settle_until(|| !p.host.remote_values("body").is_empty())
        .await;
    net.offline("origin");
    advance(1).await;
    let answer = serde_json::from_value::<wire::AnswerSubmit>(
        json!({"clientMsgId":"op","requestId":"pending","action":"send","answers":[]}),
    )
    .unwrap();
    net.command("peer", "origin", &answer).await;
    advance(35).await;
    assert_eq!(
        p.host.remote_values("error"),
        [json!({"op":"op","reason":"timeout"})]
    );
    net.online("origin").await;
    net.settle_until(|| !p.host.remote_values(t::ANSWER_ACK).is_empty())
        .await;
    assert_eq!(sink.results.lock().unwrap().len(), 1);
    assert!(net.disk("peer").mesh.peer_outbox.is_empty());
}

#[tokio::test(start_paused = true)]
async fn revision_gap_requests_a_snapshot_and_reconciles_missed_requests() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    net.fault_down("origin", "peer", t::REQUEST_NEW, DeliveryAction::Drop);
    deliver(o, "missed", "first");
    deliver(o, "next", "second");
    net.settle_until(|| p.host.remote_values("body").len() == 2)
        .await;
    let bodies = p.host.remote_values("body");
    assert!(bodies.iter().any(|v| v["id"] == "missed"));
    assert!(bodies.iter().any(|v| v["id"] == "next"));
    net.fault_down("origin", "peer", t::REQUEST_RESOLVED, DeliveryAction::Drop);
    o.gateway
        .resolve_and_wait(
            "missed",
            Resolution::Abandoned {
                by: "client".into(),
                reason: "caller_disconnected",
            },
        )
        .await;
    deliver(o, "third", "after a lost resolution");
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|o| o["id"] == "missed" && o["cancelReason"] == "caller_disconnected")
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn asset_download_reply_upload_and_todos_use_the_authenticated_origin() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    let bytes = vec![73u8; wire::ASSET_CHUNK_BYTES + 17];
    let hash = crypto::sha256_hex(&bytes);
    let path = origin.dir.path().join("original.bin");
    std::fs::write(&path, &bytes).unwrap();
    let asset_id = crypto::new_id();
    let source = crate::ios::views::AssetSource {
        asset_id: asset_id.clone(),
        path,
        name: "original.bin".into(),
        mime: "application/octet-stream".into(),
        size: bytes.len() as u64,
        sha256: Some(hash.clone()),
    };
    let (ask, view) = sample_ask("with-file");
    let sink = FakeAsk::new();
    origin.gateway.deliver(DeliverRequest {
        view,
        ask: Some(ask),
        sink: Sink::Ask(sink.clone()),
        deadline_ms: None,
        assets: vec![source],
    });
    net.settle_until(|| !peer.host.remote_values("body").is_empty())
        .await;
    net.command(
        "peer",
        "origin",
        &wire::AssetGet {
            asset_id: asset_id.clone(),
            from: 0,
            count: 1,
            variant: None,
        },
    )
    .await;
    let upload = crypto::new_id();
    net.command(
        "peer",
        "origin",
        &wire::UploadBegin {
            upload_id: upload.clone(),
            name: "reply.bin".into(),
            mime: "application/octet-stream".into(),
            size: bytes.len() as u64,
            chunks: 2,
            sha256: hash.clone(),
            scope: wire::UploadScope {
                request_id: Some("with-file".into()),
                agent_key: None,
                task_id: None,
            },
        },
    )
    .await;
    net.settle_until(|| !peer.host.remote_values(t::UPLOAD_ACK).is_empty())
        .await;
    for (index, chunk) in bytes.chunks(wire::ASSET_CHUNK_BYTES).enumerate() {
        peer.gateway
            .remote_upload_chunk(&origin.mac_id, &upload, index as u64, chunk.to_vec())
            .await
            .unwrap();
    }
    net.settle_until(|| {
        peer.host
            .remote_values(t::UPLOAD_ACK)
            .iter()
            .any(|a| a["status"] == "complete")
    })
    .await;
    net.command(
        "peer",
        "origin",
        &wire::TodoListGet {
            id: "project".into(),
        },
    )
    .await;
    let op = serde_json::from_value::<wire::TodoOp>(
        json!({"clientMsgId":"todo","id":"project","op":"add","text":"origin todo"}),
    )
    .unwrap();
    net.command("peer", "origin", &op).await;
    let answer=serde_json::from_value::<wire::AnswerSubmit>(json!({"clientMsgId":"attach","requestId":"with-file","action":"send","answers":[{"q":0,"files":[upload]}]})).unwrap();
    net.command("peer", "origin", &answer).await;
    advance(2).await;
    assert_eq!(
        peer.host.remote_values("asset"),
        [json!({"id":asset_id,"sha256":hash})]
    );
    assert_eq!(origin.host.todo_ops.lock().unwrap().len(), 1);
    assert!(!peer.host.remote_values(t::TODO_LIST).is_empty());
    let results = sink.results.lock().unwrap();
    assert_eq!(
        std::fs::read(&results[0].answers[0].files[0]).unwrap(),
        bytes
    );
}

#[test]
fn outcome_ring_keeps_the_latest_500_and_expires_at_seven_days() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open_with(dir.path().to_owned(), false);
    let mut next = store.mesh.clone();
    for i in (0..501).rev() {
        next.record_outcome(mesh::StoredOutcome {
            result: wire::ResolvedOutcome {
                this_desktop_won: None,
                id: i.to_string(),
                how: "expired".into(),
                by: None,
                cancel_reason: None,
                resolved_at_ms: 1,
            },
            winner: None,
            winner_device_kind: None,
            winner_name: None,
            ordinal: 0,
            approval_phone_only: false,
        });
    }
    assert_eq!(next.outcomes.len(), 500);
    assert!(!next.outcomes.contains_key("500"));
    store.save_mesh(next).unwrap();
    let mut store = Store::open_with(dir.path().to_owned(), false);
    store.expire_outcomes(7 * 86_400_000).unwrap();
    assert_eq!(store.mesh.outcomes.len(), 500);
    store.expire_outcomes(1 + 7 * 86_400_000).unwrap();
    assert!(Store::open_with(dir.path().to_owned(), false)
        .mesh
        .outcomes
        .is_empty());
}

#[tokio::test(start_paused = true)]
async fn peer_mac_keeps_todo_links_and_refs_while_legacy_peer_gets_flattened_text() {
    let net = TestMultiplex::new(&["origin", "peer", "legacy"]).await;
    net.ready_pair("origin", "peer").await;
    net.pair("origin", "legacy").await;
    // Disconnect the real `legacy` actor so we can impersonate an older Mac that sends `message_refs: false`.
    let legacy_id = net.nodes["legacy"].mac_id.clone();
    net.offline("legacy");
    net.settle().await;

    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    let legacy_keys = net
        .disk("legacy")
        .mesh_host_keys(&origin.mac_id)
        .unwrap()
        .clone();
    let legacy_client = format!("legacy-mac-{legacy_id}");
    let legacy_down = wire::topic_down(USER, &legacy_id);
    let (legacy_transport, mut legacy_rx) = net.broker.connect(&legacy_client, None, None);
    legacy_transport.subscribe(&legacy_down).await.unwrap();
    legacy_transport
        .publish(
            &wire::topic_presence(USER, &legacy_id),
            serde_json::to_vec(&wire::Presence {
                u: None,
                o: 1,
                t: origin.host.now_ms(),
                r: "mac".into(),
                fg: 1,
                e: Some("legacy-epoch".into()),
            })
            .unwrap(),
            true,
        )
        .await
        .unwrap();
    net.settle().await;
    let origin_presence: Value = serde_json::from_slice(
        &net.broker
            .retained(&wire::topic_presence(USER, &origin.mac_id))
            .unwrap(),
    )
    .unwrap();
    let origin_epoch = origin_presence["e"].as_str().unwrap().to_string();
    let legacy_hello = wire::Hello {
        platform: None,
        bg_mqtt_push: false,
        defer_sync: false,
        displayed_request_ids: Vec::new(),
        displayed_overflow: false,
        foreground: None,
        device_kind: Some("mac".into()),
        mac_full_view: true,
        mac_request_deflate: true,
        receive_paused: false,
        held_request_ids: Vec::new(),
        nonce: "legacy-nonce".into(),
        proto: wire::PROTO,
        app_ver: "0.21.0".into(),
        device_name: "Legacy Mac".into(),
        device_icon: None,
        traffic_usage: false,
        traffic_sync: false,
        lifecycle_results: false,
        lean_watch: false,
        lean_agents: false,
        compression: true,
        binary: true,
        inline_snapshot: false,
        inline_assets: true,
        message_refs: false,
        agent_refs: false,
        session_marks: false,
    };
    let mut hello_body = legacy_hello.to_value();
    hello_body["receiveRev"] = 1.into();
    hello_body["peerEpoch"] = "legacy-epoch".into();
    hello_body["originEpoch"] = origin_epoch.into();
    let up_topic = wire::topic_up(USER, &origin.mac_id);
    let frame = envelope::seal_plain_as(
        &legacy_keys.p2m,
        envelope::Scope::Topic(&up_topic),
        &legacy_id,
        legacy_keys.kid,
        &envelope::Plain::new(t::HELLO, hello_body, origin.host.now_ms()),
        false,
        envelope::Format::Json,
    );
    legacy_transport
        .publish(&up_topic, frame, false)
        .await
        .unwrap();

    // Wait for `legacy` to complete handshake and receive its initial inbox snapshot.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let TransportEvent::Message { topic, payload, .. } = legacy_rx.recv().await.unwrap()
            else {
                continue;
            };
            if topic != legacy_down {
                continue;
            }
            if let Ok(Opened::Message(plain)) = envelope::parse_frame(&payload)
                .and_then(|f| envelope::open_downlink(&legacy_keys.m2p, &topic, &f, true))
            {
                if plain.t == t::INBOX_SNAPSHOT {
                    break;
                }
            }
        }
    })
    .await
    .expect("legacy peer handshake finished");

    let todo_id = "11111111-0000-4000-8000-000000000001";
    let link = crate::todo_refs::link("Fix the login", todo_id);
    let plain_text = "📌 Fix the login (#11111111)";
    let ref_item = wire::RefView::todo(todo_id, "claimed", Some("p1".into()));

    // 1) Inline delivery: modern peer keeps the link and `refs`; legacy peer gets flattened text and no `refs`.
    let (mut ask, mut view) = sample_ask("todo-inline");
    let msg = format!("See {link} first");
    let q0 = format!("Proceed with {link}?");
    Arc::make_mut(&mut ask).message.text = msg.clone();
    Arc::make_mut(&mut ask).questions[0].message = q0.clone();
    view.ask.as_mut().unwrap().message.text = msg.clone();
    view.ask.as_mut().unwrap().questions[0].text = q0.clone();
    view.refs = vec![ref_item.clone()];
    origin.gateway.deliver(DeliverRequest {
        view,
        ask: Some(ask),
        sink: Sink::Ask(FakeAsk::new()),
        assets: vec![],
        deadline_ms: None,
    });

    net.settle_until(|| {
        peer.host
            .remote_values("body")
            .iter()
            .any(|v| v["id"] == "todo-inline")
    })
    .await;
    let peer_inline = peer
        .host
        .remote_values("body")
        .into_iter()
        .find(|v| v["id"] == "todo-inline")
        .unwrap();
    assert_eq!(peer_inline["ask"]["message"]["text"], msg);
    assert_eq!(peer_inline["ask"]["questions"][0]["text"], q0);
    assert_eq!(
        peer_inline["refs"],
        json!([{ "kind": "todo", "id": todo_id, "state": "claimed", "project": "p1" }])
    );

    let legacy_inline = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let TransportEvent::Message { topic, payload, .. } = legacy_rx.recv().await.unwrap()
            else {
                continue;
            };
            if topic != legacy_down {
                continue;
            }
            if let Ok(Opened::Message(plain)) = envelope::parse_frame(&payload)
                .and_then(|f| envelope::open_downlink(&legacy_keys.m2p, &topic, &f, true))
            {
                if plain.t == t::REQUEST_NEW && plain.b["request"]["id"] == "todo-inline" {
                    break plain.b["request"].clone();
                }
            }
        }
    })
    .await
    .expect("legacy peer received inline request");
    assert_eq!(
        legacy_inline["ask"]["message"]["text"],
        format!("See {plain_text} first")
    );
    assert_eq!(
        legacy_inline["ask"]["questions"][0]["text"],
        format!("Proceed with {plain_text}?")
    );
    assert!(legacy_inline.get("refs").is_none());

    // 2) Chunked large body transfer: modern peer still keeps intact links and `refs` across chunks.
    let (mut big_ask, mut big_view) = sample_ask("todo-big");
    let big_msg = format!("See {link} {}", "z".repeat(600 * 1024));
    Arc::make_mut(&mut big_ask).message.text = big_msg.clone();
    big_view.ask.as_mut().unwrap().message.text = big_msg.clone();
    big_view.refs = vec![ref_item];
    origin.gateway.deliver(DeliverRequest {
        view: big_view,
        ask: Some(big_ask),
        sink: Sink::Ask(FakeAsk::new()),
        assets: vec![],
        deadline_ms: None,
    });
    net.settle_until(|| {
        peer.host
            .remote_values("body")
            .iter()
            .any(|v| v["id"] == "todo-big")
    })
    .await;
    let peer_big = peer
        .host
        .remote_values("body")
        .into_iter()
        .find(|v| v["id"] == "todo-big")
        .unwrap();
    assert_eq!(peer_big["ask"]["message"]["text"], big_msg);
    assert_eq!(
        peer_big["refs"],
        json!([{ "kind": "todo", "id": todo_id, "state": "claimed", "project": "p1" }])
    );
}

#[tokio::test(start_paused = true)]
async fn peer_mac_keeps_agent_links_and_refs_while_older_peer_flattens_agent_refs_only() {
    let net = TestMultiplex::new(&["origin", "peer", "older"]).await;
    net.ready_pair("origin", "peer").await;
    net.pair("origin", "older").await;
    // Disconnect `older` so we can impersonate a Stage-1 Mac sending `message_refs: true, agent_refs: false`.
    let older_id = net.nodes["older"].mac_id.clone();
    net.offline("older");
    net.settle().await;

    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    let older_keys = net
        .disk("older")
        .mesh_host_keys(&origin.mac_id)
        .unwrap()
        .clone();
    let older_client = format!("older-mac-{older_id}");
    let older_down = wire::topic_down(USER, &older_id);
    let (older_transport, mut older_rx) = net.broker.connect(&older_client, None, None);
    older_transport.subscribe(&older_down).await.unwrap();
    older_transport
        .publish(
            &wire::topic_presence(USER, &older_id),
            serde_json::to_vec(&wire::Presence {
                u: None,
                o: 1,
                t: origin.host.now_ms(),
                r: "mac".into(),
                fg: 1,
                e: Some("older-epoch".into()),
            })
            .unwrap(),
            true,
        )
        .await
        .unwrap();
    net.settle().await;
    let origin_presence: Value = serde_json::from_slice(
        &net.broker
            .retained(&wire::topic_presence(USER, &origin.mac_id))
            .unwrap(),
    )
    .unwrap();
    let origin_epoch = origin_presence["e"].as_str().unwrap().to_string();
    let older_hello = wire::Hello {
        platform: None,
        bg_mqtt_push: false,
        defer_sync: false,
        displayed_request_ids: Vec::new(),
        displayed_overflow: false,
        foreground: None,
        device_kind: Some("mac".into()),
        mac_full_view: true,
        mac_request_deflate: true,
        receive_paused: false,
        held_request_ids: Vec::new(),
        nonce: "older-nonce".into(),
        proto: wire::PROTO,
        app_ver: "0.22.0".into(),
        device_name: "Older Mac".into(),
        device_icon: None,
        traffic_usage: false,
        traffic_sync: false,
        lifecycle_results: false,
        lean_watch: false,
        lean_agents: false,
        compression: true,
        binary: true,
        inline_snapshot: false,
        inline_assets: true,
        message_refs: true,
        agent_refs: false,
        session_marks: true,
    };
    let mut hello_body = older_hello.to_value();
    hello_body["receiveRev"] = 1.into();
    hello_body["peerEpoch"] = "older-epoch".into();
    hello_body["originEpoch"] = origin_epoch.into();
    let up_topic = wire::topic_up(USER, &origin.mac_id);
    let frame = envelope::seal_plain_as(
        &older_keys.p2m,
        envelope::Scope::Topic(&up_topic),
        &older_id,
        older_keys.kid,
        &envelope::Plain::new(t::HELLO, hello_body, origin.host.now_ms()),
        false,
        envelope::Format::Json,
    );
    older_transport
        .publish(&up_topic, frame, false)
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let TransportEvent::Message { topic, payload, .. } = older_rx.recv().await.unwrap()
            else {
                continue;
            };
            if topic != older_down {
                continue;
            }
            if let Ok(Opened::Message(plain)) = envelope::parse_frame(&payload)
                .and_then(|f| envelope::open_downlink(&older_keys.m2p, &topic, &f, true))
            {
                if plain.t == t::INBOX_SNAPSHOT {
                    break;
                }
            }
        }
    })
    .await
    .expect("older peer handshake finished");

    let todo_id = "22222222-0000-4000-8000-000000000002";
    let todo_link = crate::todo_refs::link("Ship desktop refs", todo_id);
    let agent_short = "0195a1b2-3c4d-7e8f";
    let agent_key = format!("codex:{agent_short}");
    let agent_full = "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";
    let agent_link = format!("[Old label](askhuman://agent/{agent_key})");
    let todo_ref = wire::RefView::todo(todo_id, "pending", Some("p1".into()));
    let agent_ref = wire::RefView {
        kind: "agent".into(),
        id: agent_key.clone(),
        state: "working".into(),
        project: None,
        resolved_id: Some(agent_full.into()),
        agent_kind: Some("codex".into()),
        title: Some("Live Codex worker".into()),
        ambiguous: false,
    };

    let (mut ask, mut view) = sample_ask("agent-ref-inline");
    let msg = format!("Check {agent_link} and {todo_link}");
    Arc::make_mut(&mut ask).message.text = msg.clone();
    view.ask.as_mut().unwrap().message.text = msg.clone();
    view.refs = vec![agent_ref.clone(), todo_ref.clone()];
    origin.gateway.deliver(DeliverRequest {
        view,
        ask: Some(ask),
        sink: Sink::Ask(FakeAsk::new()),
        assets: vec![],
        deadline_ms: None,
    });

    // Modern Desktop peer (peer_client advertises agent_refs: true) receives intact links and both sidecars.
    net.settle_until(|| {
        peer.host
            .remote_values("body")
            .iter()
            .any(|v| v["id"] == "agent-ref-inline")
    })
    .await;
    let peer_inline = peer
        .host
        .remote_values("body")
        .into_iter()
        .find(|v| v["id"] == "agent-ref-inline")
        .unwrap();
    assert_eq!(peer_inline["ask"]["message"]["text"], msg);
    assert_eq!(
        peer_inline["refs"],
        json!([
            {
                "kind": "agent",
                "id": agent_key,
                "state": "working",
                "resolvedId": agent_full,
                "agentKind": "codex",
                "title": "Live Codex worker"
            },
            {
                "kind": "todo",
                "id": todo_id,
                "state": "pending",
                "project": "p1"
            }
        ])
    );

    // Older peer (message_refs: true, agent_refs: false) keeps todo-ref intact and flattens ONLY agent-ref.
    let older_inline = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let TransportEvent::Message { topic, payload, .. } = older_rx.recv().await.unwrap()
            else {
                continue;
            };
            if topic != older_down {
                continue;
            }
            if let Ok(Opened::Message(plain)) = envelope::parse_frame(&payload)
                .and_then(|f| envelope::open_downlink(&older_keys.m2p, &topic, &f, true))
            {
                if plain.t == t::REQUEST_NEW && plain.b["request"]["id"] == "agent-ref-inline" {
                    break plain.b["request"].clone();
                }
            }
        }
    })
    .await
    .expect("older peer received inline request");
    assert_eq!(
        older_inline["ask"]["message"]["text"],
        format!("Check [Codex] Live Codex worker and {todo_link}")
    );
    assert_eq!(
        older_inline["refs"],
        json!([{ "kind": "todo", "id": todo_id, "state": "pending", "project": "p1" }])
    );
}

#[tokio::test(start_paused = true)]
async fn mac_peer_fetches_remote_session_history_and_history_picture() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];

    let picture_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let picture_bytes = b"remote-history-png-bytes".to_vec();
    let dir = tempfile::tempdir().unwrap();
    let picture_path = dir.path().join("shot.png");
    std::fs::write(&picture_path, &picture_bytes).unwrap();
    let picture_sha256 = crate::ios::crypto::sha256_hex(&picture_bytes);
    origin.host.history_pictures.lock().unwrap().insert(
        picture_id.into(),
        crate::ios::views::AssetSource {
            asset_id: picture_id.into(),
            path: picture_path,
            name: "shot.png".into(),
            mime: "image/png".into(),
            size: picture_bytes.len() as u64,
            sha256: Some(picture_sha256.clone()),
        },
    );
    origin.host.session_pages.lock().unwrap().insert(
        "codex:remote:1".into(),
        wire::SessionHistory {
            req_id: String::new(),
            agent_key: "codex:remote:1".into(),
            items: vec![wire::SessionExchange {
                id: "ex-1".into(),
                at: 1_700_000_000_000,
                asked_at: None,
                channel: "popup".into(),
                markdown: true,
                message: "Earlier turn from origin Mac.".into(),
                attachments: 1,
                pictures: vec![wire::AssetRef {
                    asset_id: picture_id.into(),
                    name: "shot.png".into(),
                    size: picture_bytes.len() as u64,
                    mime: "image/png".into(),
                    is_image: true,
                    sha256: Some(picture_sha256),
                    thumb: None,
                    preview: false,
                    gone: false,
                    too_large: false,
                    project_file_links: false,
                }],
                qs: vec![wire::SessionQuestion {
                    text: "Ship it?".into(),
                    selected: vec!["Yes".into()],
                    input: Some("Looks good".into()),
                    images: 0,
                    files: 0,
                    pictures: vec![],
                }],
                notes: 0,
                attachment_annotations: vec![],
                r#async: false,
                away_report: false,
                note_reply: None,
                inline_assets: vec![],
                refs: vec![],
            }],
            more: true,
            title_history: vec![],
        },
    );

    net.command(
        "peer",
        "origin",
        &wire::SessionHistoryGet {
            req_id: "hist-op-1".into(),
            agent_key: "codex:remote:1".into(),
            before_ms: 1_700_000_100_000,
            before_id: None,
            limit: 5,
            pictures: true,
            inline_assets: true,
            refs: true,
            agent_refs: false,
        },
    )
    .await;

    net.settle_until(|| !peer.host.remote_values(t::HISTORY_SESSION).is_empty())
        .await;
    let pages = peer.host.remote_values(t::HISTORY_SESSION);
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0]["reqId"], "hist-op-1");
    assert_eq!(pages[0]["more"], true);
    assert_eq!(pages[0]["items"][0]["id"], "ex-1");
    assert_eq!(pages[0]["items"][0]["pictures"][0]["assetId"], picture_id);
    assert_eq!(origin.host.session_history_calls.lock().unwrap().len(), 1);

    // Fetching a history picture via `asset.get` from the same peer also completes end-to-end.
    net.command(
        "peer",
        "origin",
        &wire::AssetGet {
            asset_id: picture_id.into(),
            from: 0,
            count: 1,
            variant: None,
        },
    )
    .await;
    net.settle_until(|| !peer.host.remote_values("asset").is_empty())
        .await;
    let assets = peer.host.remote_values("asset");
    assert_eq!(assets[0]["id"], picture_id);
    assert_eq!(
        assets[0]["sha256"],
        crate::ios::crypto::sha256_hex(&picture_bytes)
    );
}

#[tokio::test(start_paused = true)]
async fn mac_peer_session_history_get_with_agent_refs_preserves_agent_ref_sidecar() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];

    let agent_short = "0195a1b2-3c4d-7e8f";
    let agent_key = format!("antigravity:{agent_short}");
    let agent_full = "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";
    let msg = format!("Earlier turn referenced [Desktop track](askhuman://agent/{agent_key}).");

    origin.host.session_pages.lock().unwrap().insert(
        "codex:remote:2".into(),
        wire::SessionHistory {
            req_id: String::new(),
            agent_key: "codex:remote:2".into(),
            items: vec![wire::SessionExchange {
                id: "ex-agent-ref".into(),
                at: 1_700_000_050_000,
                asked_at: None,
                channel: "popup".into(),
                markdown: true,
                message: msg.clone(),
                attachments: 0,
                pictures: vec![],
                qs: vec![],
                notes: 0,
                attachment_annotations: vec![],
                r#async: false,
                away_report: false,
                note_reply: None,
                inline_assets: vec![],
                refs: vec![wire::RefView {
                    kind: "agent".into(),
                    id: agent_key.clone(),
                    state: "working".into(),
                    project: None,
                    resolved_id: Some(agent_full.into()),
                    agent_kind: Some("antigravity".into()),
                    title: Some("Desktop inline agent refs".into()),
                    ambiguous: false,
                }],
            }],
            more: false,
            title_history: vec![],
        },
    );

    net.command(
        "peer",
        "origin",
        &wire::SessionHistoryGet {
            req_id: "hist-agent-refs-1".into(),
            agent_key: "codex:remote:2".into(),
            before_ms: 1_700_000_100_000,
            before_id: None,
            limit: 5,
            pictures: true,
            inline_assets: true,
            refs: true,
            agent_refs: true,
        },
    )
    .await;

    net.settle_until(|| {
        peer.host
            .remote_values(t::HISTORY_SESSION)
            .iter()
            .any(|v| v["reqId"] == "hist-agent-refs-1")
    })
    .await;

    let calls = origin.host.session_history_calls.lock().unwrap();
    let call = calls
        .iter()
        .find(|c| c.req_id == "hist-agent-refs-1")
        .expect("origin received SessionHistoryGet");
    assert!(
        call.agent_refs,
        "origin gateway must keep agent_refs=true for modern Desktop peer"
    );

    let page = peer
        .host
        .remote_values(t::HISTORY_SESSION)
        .into_iter()
        .find(|v| v["reqId"] == "hist-agent-refs-1")
        .unwrap();
    assert_eq!(page["items"][0]["id"], "ex-agent-ref");
    assert_eq!(page["items"][0]["message"], msg);
    assert_eq!(
        page["items"][0]["refs"],
        json!([
            {
                "kind": "agent",
                "id": agent_key,
                "state": "working",
                "resolvedId": agent_full,
                "agentKind": "antigravity",
                "title": "Desktop inline agent refs"
            }
        ])
    );
}

#[tokio::test(start_paused = true)]
async fn mac_peer_correlates_origin_error_for_session_history_get() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];

    // Drop the outbound `history.session.get` before origin sees it, capture its envelope message id,
    // and inject an `error` referencing that envelope id (the exact reply an older origin Mac sends).
    let up_topic = wire::topic_up(USER, &origin.mac_id);
    let (peer_p2m, peer_m2p) = {
        let disk = net.disk("origin");
        let keys = disk.mesh_peer_keys(&peer.mac_id).unwrap();
        (keys.p2m, keys.m2p)
    };
    let captured_id = Arc::new(std::sync::Mutex::new(None::<(String, String)>));
    let captured_ref = captured_id.clone();
    net.broker.fault_next_delivery(
        &format!("mac-{}", origin.mac_id),
        DeliveryAction::Drop,
        move |path, bytes| {
            if path != up_topic {
                return false;
            }
            let Ok(frame) = envelope::parse_frame(bytes) else {
                return false;
            };
            let Ok(Opened::Message(plain)) =
                envelope::open_message(&peer_p2m, Scope::Topic(path), &frame)
            else {
                return false;
            };
            if plain.t == t::HISTORY_SESSION_GET {
                let session = plain.b["macSession"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                *captured_ref.lock().unwrap() = Some((plain.i, session));
                return true;
            }
            false
        },
    );

    net.command(
        "peer",
        "origin",
        &wire::SessionHistoryGet {
            req_id: "hist-op-legacy".into(),
            agent_key: "codex:remote:1".into(),
            before_ms: 1_700_000_100_000,
            before_id: None,
            limit: 5,
            pictures: true,
            inline_assets: true,
            refs: true,
            agent_refs: false,
        },
    )
    .await;

    net.settle_until(|| captured_id.lock().unwrap().is_some())
        .await;
    let (envelope_msg_id, mac_session) = captured_id.lock().unwrap().clone().unwrap();

    // Synthesize origin's `unknown_type` error referring to the envelope id (`plain.i`).
    let down_topic = wire::topic_down(USER, &peer.mac_id);
    let mut err_body = wire::ErrorBody {
        reference: envelope_msg_id,
        code: "unknown_type".into(),
        message: None,
    }
    .to_value();
    err_body["macSession"] = mac_session.into();
    let plain = Plain::new(t::ERROR, err_body, origin.host.now_ms());
    let packet = envelope::seal_plain_as(
        &peer_m2p,
        Scope::Topic(&down_topic),
        &origin.mac_id,
        wire::KID_PAIR,
        &plain,
        false,
        Format::Binary,
    );
    let (injector, _rx) = net.broker.connect("legacy-origin-error", None, None);
    injector.publish(&down_topic, packet, false).await.unwrap();

    net.settle_until(|| {
        peer.host
            .remote_values("error")
            .iter()
            .any(|v| v["op"] == "hist-op-legacy" && v["reason"] == "unknown_type")
    })
    .await;
}

#[path = "tests_multiplex_recovery.rs"]
mod recovery;

#[tokio::test(start_paused = true)]
async fn mqtt_only_retries_resume_after_peer_activity_expires_without_another_hello() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let origin = &net.nodes["origin"];
    let peer = &net.nodes["peer"];
    origin.host.set_alert_after(15);
    origin.host.idle_for(60);
    origin
        .host
        .set_agents(vec![sample_agent("claude:s1", "working")]);
    net.ready_pair("origin", "peer").await;
    let mut phone = origin.pair_phone_without_push().await;
    phone.set_presence(true, true).await;
    phone.android_hello(false).await;
    phone.clear_queue();
    phone
        .send(&wire::FollowSet {
            client_msg_id: "follow".into(),
            agent_key: "claude:s1".into(),
            on: true,
        })
        .await;
    phone.recv(t::FOLLOW_STATE).await;
    phone.set_presence(true, false).await;
    deliver(origin, "held", "Where?");
    let request: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    origin
        .gateway
        .agent_event(super::tests_agents::turn_end(true));
    let follow: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert_eq!(follow.payload.k, "follow.failed");
    phone.set_presence(false, false).await;
    peer.host.touch_input();
    advance(2).await;
    assert!(origin.gateway.has_admitted_mac_peer("held").await);
    phone.set_presence(true, false).await;
    phone.android_hello(true).await;
    assert!(!phone.gets(t::PUSH_DELIVER, Duration::from_secs(10)).await);
    advance(5).await;
    assert!(!origin.gateway.has_admitted_mac_peer("held").await);
    let mut expected = vec![request.event_id, follow.event_id];
    for _ in 0..2 {
        let retry: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
        assert!(expected.contains(&retry.event_id));
        expected.retain(|id| id != &retry.event_id);
        phone
            .send(&wire::PushAck {
                event_id: retry.event_id,
            })
            .await;
    }
    assert!(!phone.gets(t::PUSH_DELIVER, Duration::from_secs(5)).await);
    assert_eq!(origin.pusher.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_present_mac_defers_background_mqtt_until_it_pauses_receiving() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.phone("phone", "origin").await;
    let origin = &net.nodes["origin"];
    origin.host.set_alert_after(120);
    origin.host.idle_for(150);
    net.nodes["peer"].host.touch_input();
    net.ready_pair("origin", "peer").await;
    let phone = net.phones.get_mut("phone").unwrap();
    phone.set_presence(true, false).await;
    phone.android_hello(true).await;
    deliver(origin, "held", "Where?");
    advance(5).await;
    assert!(origin.gateway.has_admitted_mac_peer("held").await);
    assert!(!phone.gets(t::PUSH_DELIVER, Duration::from_secs(1)).await);
    net.nodes["peer"]
        .gateway
        .mac_set_receive_paused(&origin.mac_id, true)
        .await
        .unwrap();
    let alert: wire::PushDeliver = phone.recv_body(t::PUSH_DELIVER).await;
    assert_eq!(alert.collapse_id, "rq-held");
}
