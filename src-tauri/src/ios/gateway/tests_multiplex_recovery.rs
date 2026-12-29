use super::*;

impl TestMultiplex {
    fn messages(&self, origin: &str, peer: &str, down: bool, ty: &str) -> Vec<Value> {
        let p = &self.nodes[peer].mac_id;
        let o = &self.nodes[origin].mac_id;
        let keys = self.disk(origin).mesh_peer_keys(p).unwrap().clone();
        let (topic, key) = if down {
            (wire::topic_down(USER, p), keys.m2p)
        } else {
            (wire::topic_up(USER, o), keys.p2m)
        };
        self.broker
            .trace()
            .into_iter()
            .filter(|(t, _)| t == &topic)
            .filter_map(|(_, bytes)| {
                let f = envelope::parse_frame(&bytes).ok()?;
                let msg = if down {
                    envelope::open_downlink(&key, &topic, &f, true).ok()?
                } else {
                    envelope::open_message(&key, Scope::Topic(&topic), &f).ok()?
                };
                let p = match msg {
                    Opened::Message(p) | Opened::Blob { head: p, .. } => p,
                };
                (p.t == ty).then_some(p.b)
            })
            .collect()
    }
}

#[tokio::test(start_paused = true)]
async fn dropped_last_delivery_cannot_suppress_the_phone_or_headless_fallback() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.phone("phone", "origin").await;
    net.phones
        .get("phone")
        .unwrap()
        .set_presence(true, false)
        .await;
    let o = &net.nodes["origin"];
    o.host.set_alert_after(120);
    o.host.idle_for(150);
    net.nodes["peer"].host.touch_input();
    net.ready_pair("origin", "peer").await;
    net.fault_down("origin", "peer", t::REQUEST_NEW, DeliveryAction::Drop);
    deliver(o, "lost", "Where?");
    advance(5).await;
    assert!(!o.gateway.has_admitted_mac_peer("lost").await);
    assert_eq!(o.pusher.count(), 1);
    assert!(net.nodes["peer"].host.remote_values("body").is_empty());
    advance(120).await;
    assert_eq!(o.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn foreground_fallback_survives_an_expired_registration_while_deferred() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.phone("phone", "origin").await;
    let o = &net.nodes["origin"];
    o.host.set_alert_after(120);
    net.nodes["peer"].host.touch_input();
    net.ready_pair("origin", "peer").await;
    let phone = net.phones.get_mut("phone").unwrap();
    let mut reg = wire::PushRegister {
        provider: None,
        verified: None,
        env: "sandbox".into(),
        handle: "ticket".into(),
        expires_at: o.host.now_ms() / 1000 + 4,
        p256dh: None,
        auth: None,
    };
    phone.send(&reg).await;
    phone.recv(t::PUSH_STATE).await;
    deliver(o, "fallback", "question");
    phone.recv(t::REQUEST_NEW).await;
    advance(5).await;
    assert!(o.gateway.has_admitted_mac_peer("fallback").await);
    net.nodes["peer"]
        .gateway
        .mac_set_receive_paused(&o.mac_id, true)
        .await
        .unwrap();
    advance(2).await;
    assert_eq!(o.pusher.count(), 0);
    reg.expires_at += 300;
    phone.send(&reg).await;
    advance(3).await;
    assert_eq!(o.pusher.count(), 1);
    advance(3).await;
    assert_eq!(o.pusher.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn missed_origin_will_and_a_lost_host_session_recover_in_both_directions() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let topic = wire::topic_presence(USER, &o.mac_id);
    net.broker.fault_next_delivery(
        &format!("mac-{}", p.mac_id),
        DeliveryAction::Drop,
        move |t, bytes| {
            t == topic && serde_json::from_slice::<Value>(bytes).is_ok_and(|v| v["o"] == 0)
        },
    );
    let before = net
        .messages("origin", "peer", false, t::HELLO)
        .last()
        .unwrap()["nonce"]
        .clone();
    net.offline("origin");
    net.settle().await;
    net.online("origin").await;
    advance(2).await;
    deliver(o, "origin-first", "hello");
    deliver(p, "peer-first", "hi");
    net.settle_until(|| {
        !o.host.remote_values("body").is_empty() && !p.host.remote_values("body").is_empty()
    })
    .await;
    assert_eq!(
        net.messages("origin", "peer", false, t::HELLO)
            .last()
            .unwrap()["nonce"],
        before
    );
    // Losing only the inbound session models a restarted Origin whose retained epoch the peer missed.
    assert_eq!(o.host.remote_values("online").last(), Some(&json!(true)));
    let key = peer_host::recipient(&p.mac_id);
    o.gateway
        .cmd
        .send(Cmd::Run(Box::new(move |a| {
            a.rt.remove(&key);
        })))
        .unwrap();
    net.command("peer", "origin", &wire::TaskOptionsGet::default())
        .await;
    net.settle_until(|| {
        p.host.remote_values("online").len() >= 2
            && net
                .messages("origin", "peer", true, t::HELLO_ACK)
                .last()
                .is_some_and(|b| b["nonce"] != before)
    })
    .await;
    assert!(net
        .messages("origin", "peer", true, t::ERROR)
        .iter()
        .any(|m| m["code"] == "hello_required"));
    deliver(o, "again", "after re-handshake");
    net.settle_until(|| {
        p.host
            .remote_values("body")
            .iter()
            .any(|b| b["id"] == "again")
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn lost_outcome_reply_stays_in_the_following_hello() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    deliver(o, "held", "draft");
    net.settle_until(|| p.host.remote_values("body").len() == 1)
        .await;
    net.fault_down("origin", "peer", t::REQUEST_RESOLVED, DeliveryAction::Drop);
    net.fault_down(
        "origin",
        "peer",
        mx::RequestOutcomeReply::TYPE,
        DeliveryAction::Drop,
    );
    o.gateway
        .resolve_and_wait(
            "held",
            Resolution::Abandoned {
                by: "caller".into(),
                reason: "caller_disconnected",
            },
        )
        .await;
    deliver(o, "another", "force resync");
    net.settle_until(|| {
        !net.messages("origin", "peer", true, mx::RequestOutcomeReply::TYPE)
            .is_empty()
    })
    .await;
    assert!(p.host.remote_values("outcome").is_empty());
    net.offline("peer");
    net.settle().await;
    net.online("peer").await;
    net.settle_until(|| !p.host.remote_values("outcome").is_empty())
        .await;
    assert!(net
        .messages("origin", "peer", false, t::HELLO)
        .last()
        .unwrap()["heldRequestIds"]
        .as_array()
        .unwrap()
        .contains(&json!("held")));
    assert_eq!(
        p.host.remote_values("outcome")[0]["cancelReason"],
        "caller_disconnected"
    );
}

#[tokio::test(start_paused = true)]
async fn offline_away_writes_replay_in_enqueue_order_after_restart() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    net.offline("peer");
    net.settle().await;
    for (op, on) in [("z-first", true), ("a-second", false)] {
        net.command(
            "peer",
            "origin",
            &wire::AwaySet {
                client_msg_id: op.into(),
                on,
                note: None,
                mute_all: None,
            },
        )
        .await;
    }
    let old_dir = tempfile::tempdir().unwrap();
    let queued = net.disk("peer").mesh;
    let mut legacy = serde_json::to_value(&queued).unwrap();
    let peer = &net.nodes["origin"].mac_id;
    legacy["peers"][peer]
        .as_object_mut()
        .unwrap()
        .remove("lastEnqueueSeq");
    for op in legacy["peerOutbox"].as_object_mut().unwrap().values_mut() {
        op.as_object_mut().unwrap().remove("enqueueSeq");
        op["createdAtMs"] = if op["body"]["on"] == true {
            100.into()
        } else {
            101.into()
        };
    }
    std::fs::write(
        old_dir.path().join("multiplex_state.json"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let mut old = Store::open_with(old_dir.path().into(), false);
    old.save_mesh(old.mesh.clone()).unwrap();
    let migrated = Store::open_with(old_dir.path().into(), false).mesh;
    assert_eq!(
        migrated.peer_outbox[&format!("{peer}/z-first")].enqueue_seq,
        1
    );
    assert_eq!(
        migrated.peer_outbox[&format!("{peer}/a-second")].enqueue_seq,
        2
    );
    assert_eq!(migrated.peers[peer].last_enqueue_seq, 2);
    net.restart("peer").await;
    net.online("peer").await;
    net.settle_until(|| net.disk("peer").mesh.peer_outbox.is_empty())
        .await;
    let ops = net.messages("origin", "peer", false, t::AWAY_SET);
    assert_eq!(
        ops.iter()
            .map(|m| m["on"].as_bool().unwrap())
            .collect::<Vec<_>>(),
        [true, false]
    );
    assert!(net.nodes["origin"].host.away().unwrap().global.is_none());
}

#[tokio::test(start_paused = true)]
async fn lost_todo_ack_replays_once_across_restart() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    net.fault_down("origin", "peer", t::TODO_ACK, DeliveryAction::Drop);
    let op = serde_json::from_value::<wire::TodoOp>(
        json!({"clientMsgId":"stable","id":"project","op":"add","text":"only once"}),
    )
    .unwrap();
    net.command("peer", "origin", &op).await;
    net.settle_until(|| net.nodes["origin"].host.todo_ops.lock().unwrap().len() == 1)
        .await;
    assert_eq!(net.disk("peer").mesh.peer_outbox.len(), 1);
    net.restart("peer").await;
    net.settle_until(|| net.disk("peer").mesh.peer_outbox.is_empty())
        .await;
    assert_eq!(net.nodes["origin"].host.todo_ops.lock().unwrap().len(), 1);
    assert_eq!(
        net.nodes["peer"].host.remote_values(t::TODO_ACK)[0]["clientMsgId"],
        "stable"
    );
}

#[tokio::test(start_paused = true)]
async fn three_unanswered_hellos_cool_down_and_recover_without_new_presence() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let baseline = net.messages("origin", "peer", false, t::HELLO).len();
    net.offline("peer");
    net.settle().await;
    for _ in 0..3 {
        net.fault_down("origin", "peer", t::HELLO_ACK, DeliveryAction::Drop);
    }
    net.online("peer").await;
    advance(21).await;
    assert_eq!(
        net.messages("origin", "peer", false, t::HELLO).len(),
        baseline + 3
    );
    assert!(net.nodes["peer"]
        .host
        .remote_values("error")
        .iter()
        .any(|e| e["reason"] == "hello_timeout"));
    advance(25).await;
    assert_eq!(
        net.messages("origin", "peer", false, t::HELLO).len(),
        baseline + 4
    );
    deliver(&net.nodes["origin"], "recovered", "online");
    net.settle_until(|| {
        net.nodes["peer"]
            .host
            .remote_values("body")
            .iter()
            .any(|b| b["id"] == "recovered")
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn watch_switches_a_b_a_with_the_same_agent_key_and_late_frames() {
    let net = TestMultiplex::new(&["A", "B", "peer"]).await;
    let agent = "codex:shared";
    for name in ["A", "B"] {
        let h = &net.nodes[name].host;
        h.set_agents(vec![sample_agent(agent, "working")]);
        h.set_frame(agent, "1", name, false);
        net.ready_pair(name, "peer").await;
        net.fault_down(name, "peer", t::WATCH_FRAME, DeliveryAction::Hold);
    }
    let open = wire::WatchOpen {
        agent_key: agent.into(),
    };
    let close = wire::WatchClose {
        agent_key: agent.into(),
    };
    for name in ["A", "B"] {
        net.command("peer", name, &open).await;
        net.settle_until(|| !net.messages(name, "peer", true, t::WATCH_FRAME).is_empty())
            .await;
        net.command("peer", name, &close).await;
    }
    net.nodes["A"].host.set_frame(agent, "2", "new A", false);
    net.command("peer", "A", &open).await;
    net.settle_until(|| {
        !net.nodes["peer"]
            .host
            .remote_values(t::WATCH_FRAME)
            .is_empty()
    })
    .await;
    net.broker.release_deliveries();
    net.settle().await;
    let frames = net.nodes["peer"].host.remote.lock().unwrap();
    let frames: Vec<_> = frames
        .iter()
        .filter(|(_, t, _)| t == t::WATCH_FRAME)
        .collect();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].0, net.nodes["A"].mac_id);
    assert_eq!(frames[0].2["frame"]["text"], "new A");
}

#[tokio::test(start_paused = true)]
async fn unknown_and_phone_only_requests_have_the_same_mac_wire_replies() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.phone("phone", "origin").await;
    net.ready_pair("origin", "peer").await;
    let o = &net.nodes["origin"];
    let id = "test-card";
    let mut replies = vec![];
    for private in [false, true] {
        if private {
            let exp = o.host.now_ms() + 60_000;
            o.gateway.deliver(DeliverRequest {
                view: sample_confirm(id, exp),
                sink: Sink::PairingApproval(Arc::new(Approval)),
                ask: None,
                assets: vec![],
                deadline_ms: Some(exp),
            });
            net.settle().await;
        }
        net.broker.record_trace();
        net.command(
            "peer",
            "origin",
            &wire::RequestGet {
                request_id: id.into(),
            },
        )
        .await;
        net.command(
            "peer",
            "origin",
            &mx::RequestBodyGet {
                id: id.into(),
                offset: None,
                max_chunks: None,
            },
        )
        .await;
        net.command(
            "peer",
            "origin",
            &wire::ConfirmDecide {
                request_id: id.into(),
                client_msg_id: "same".into(),
                wire_index: Some(0),
                dismiss: false,
                input: None,
            },
        )
        .await;
        net.settle_until(|| {
            !net.messages("origin", "peer", true, t::CONFIRM_ACK)
                .is_empty()
        })
        .await;
        let mut result = vec![];
        for ty in [mx::RequestOutcomeReply::TYPE, t::ERROR, t::CONFIRM_ACK] {
            let messages = net.messages("origin", "peer", true, ty);
            assert_eq!(messages.len(), 1);
            result.push(messages[0].clone());
        }
        replies.push(result);
        net.settle_until(|| net.disk("peer").mesh.peer_outbox.is_empty())
            .await;
    }
    assert_eq!(replies[0], replies[1]);
}

#[tokio::test(start_paused = true)]
async fn pausing_preserves_inflight_console_work_and_independent_asset_variants() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let agent = "codex:agent";
    o.host.set_agents(vec![sample_agent(agent, "working")]);
    o.host.set_frame(agent, "1", "frame before pause", false);
    net.ready_pair("origin", "peer").await;
    let contents = vec![88; wire::ASSET_CHUNK_BYTES + 15];
    let hash = crypto::sha256_hex(&contents);
    let path = o.dir.path().join("example.bin");
    std::fs::write(&path, &contents).unwrap();
    let asset_id = crypto::new_id();
    let source = crate::ios::views::AssetSource {
        asset_id: asset_id.clone(),
        path,
        name: "example.bin".into(),
        mime: "application/octet-stream".into(),
        size: contents.len() as u64,
        sha256: Some(hash.clone()),
    };
    let (ask, view) = sample_ask("file");
    o.gateway.deliver(DeliverRequest {
        view,
        ask: Some(ask),
        assets: vec![source],
        deadline_ms: None,
        sink: Sink::Ask(FakeAsk::new()),
    });
    net.settle_until(|| p.host.remote_values("body").len() == 1)
        .await;
    for ty in [
        t::WATCH_FRAME,
        mx::TranscriptPage::TYPE,
        t::ASSET_CHUNK,
        t::ASSET_CHUNK,
    ] {
        net.fault_down("origin", "peer", ty, DeliveryAction::Hold);
    }
    net.command(
        "peer",
        "origin",
        &wire::WatchOpen {
            agent_key: agent.into(),
        },
    )
    .await;
    net.command(
        "peer",
        "origin",
        &mx::TranscriptGet {
            agent_key: agent.into(),
            op_id: "page".into(),
            cursor: None,
            limit: None,
        },
    )
    .await;
    for variant in ["preview", "original"] {
        net.command(
            "peer",
            "origin",
            &wire::AssetGet {
                asset_id: asset_id.clone(),
                from: 0,
                count: 1,
                variant: Some(variant.into()),
            },
        )
        .await;
    }
    net.settle_until(|| {
        net.messages("origin", "peer", true, t::ASSET_CHUNK).len() == 2
            && !net
                .messages("origin", "peer", true, t::WATCH_FRAME)
                .is_empty()
            && !net
                .messages("origin", "peer", true, mx::TranscriptPage::TYPE)
                .is_empty()
    })
    .await;
    for paused in [true, false] {
        p.gateway
            .mac_set_receive_paused(&o.mac_id, paused)
            .await
            .unwrap();
        net.settle_until(|| {
            net.messages("origin", "peer", false, t::HELLO)
                .last()
                .unwrap()["receivePaused"]
                .as_bool()
                .unwrap_or(false)
                == paused
        })
        .await;
    }
    let hellos = net.messages("origin", "peer", false, t::HELLO);
    assert!(hellos.iter().all(|h| h["nonce"] == hellos[0]["nonce"]));
    assert!(p.host.remote_values("asset").is_empty());
    net.broker.release_deliveries();
    net.settle_until(|| p.host.remote_values("asset").len() == 2)
        .await;
    assert_eq!(p.host.remote_values(t::WATCH_FRAME).len(), 1);
    assert_eq!(p.host.remote_values(mx::TranscriptPage::TYPE).len(), 1);
    let assets = p.host.remote_values("asset");
    for requested in ["original", "preview"] {
        assert!(assets.iter().any(|a| a["requested"] == requested
            && a["actual"] == "original"
            && a["sha256"] == hash));
    }
    assert_eq!(
        net.messages("origin", "peer", false, t::WATCH_OPEN).len(),
        1
    );
    assert_eq!(
        net.messages("origin", "peer", false, mx::TranscriptGet::TYPE)
            .len(),
        1
    );
}

#[test]
fn receiver_refuses_inline_views_outside_either_negotiated_limit() {
    let key = [23; 32];
    let topic = "ah/test/d/peer";
    let scope = Scope::Topic(topic);
    let sender = crypto::new_id();
    let mut seed = 42u32;
    let noise: String = (0..230_000)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            char::from(b'!' + ((seed >> 24) % 85) as u8)
        })
        .collect();
    for (text, oversize_plain) in [(noise, false), ("x".repeat(wire::MAX_PLAIN_BYTES), true)] {
        let (_, mut view) = sample_ask("inline");
        view.ask.as_mut().unwrap().message.text = text;
        let view = view::MacView::new(view);
        assert_eq!(view.bytes.len() > wire::MAX_PLAIN_BYTES, oversize_plain);
        assert_eq!(
            envelope::compress(&view.bytes).len() > wire::INLINE_REQUEST_BYTES,
            !oversize_plain
        );
        for ty in [t::REQUEST_NEW, t::REQUEST_FULL] {
            let p = Plain::new(ty, json!({"full":true,"request":view.request}), 0);
            for compressed in [false, true] {
                let frame = envelope::parse_frame(&envelope::seal_plain_as(
                    &key,
                    scope,
                    &sender,
                    1,
                    &p,
                    compressed,
                    Format::Binary,
                ))
                .unwrap();
                assert!(envelope::open_downlink(&key, topic, &frame, true).is_err());
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn unresolved_head_submission_does_not_block_later_requests_or_control_ops_and_converges() {
    let mut net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    let origin_id = net.nodes["origin"].mac_id.clone();

    // Deliver two requests: "ghost" disappears from Origin without a recorded outcome, while
    // "live" stays pending and answerable.
    deliver(&net.nodes["origin"], "ghost", "vanished on origin");
    let live_sink = deliver(&net.nodes["origin"], "live", "still pending");
    net.settle_until(|| net.nodes["peer"].host.remote_values("body").len() == 2)
        .await;

    // Simulate Origin losing "ghost" from pending without recording an outcome (e.g. crash/retire).
    let (done, wait) = oneshot::channel();
    net.nodes["origin"]
        .gateway
        .cmd
        .send(Cmd::Run(Box::new(move |actor| {
            actor.requests.pending.retain(|p| p.view.id != "ghost");
            let _ = done.send(());
        })))
        .unwrap();
    wait.await.unwrap();

    // 1) Direct submission to an online Origin that returns status="unresolved" converges
    //    immediately and removes itself from peer_outbox instead of sticking for 7 days.
    let ghost_answer = serde_json::from_value::<wire::AnswerSubmit>(
        json!({"clientMsgId":"op-ghost-1","requestId":"ghost","action":"send","answers":[]}),
    )
    .unwrap();
    net.command("peer", "origin", &ghost_answer).await;
    net.settle_until(|| {
        net.disk("peer").mesh.peer_outbox.is_empty()
            && net.nodes["peer"]
                .host
                .remote_values("outcome")
                .iter()
                .any(|o| o["id"] == "ghost" && o["cancelReason"] == "origin_unresolved")
    })
    .await;

    // 2) Take Peer offline, enqueue a zombie request submission ahead of both a live request
    //    submission and an away.set control write, then restart Peer so snapshot puts "zombie"
    //    into unresolved_held at enqueue_seq=1.
    net.offline("peer");
    net.settle().await;
    let zombie = serde_json::from_value::<wire::AnswerSubmit>(
        json!({"clientMsgId":"op-zombie","requestId":"zombie-missing","action":"send","answers":[]}),
    )
    .unwrap();
    let live = serde_json::from_value::<wire::AnswerSubmit>(
        json!({"clientMsgId":"op-live","requestId":"live","action":"send","answers":[]}),
    )
    .unwrap();
    let away = wire::AwaySet {
        client_msg_id: "op-away".into(),
        on: true,
        note: None,
        mute_all: None,
    };
    net.command("peer", "origin", &zombie).await;
    net.command("peer", "origin", &live).await;
    net.command("peer", "origin", &away).await;
    assert_eq!(net.disk("peer").mesh.peer_outbox.len(), 3);

    net.restart("peer").await;
    net.online("peer").await;

    // "live" and "away.set" must commit immediately without waiting behind "zombie-missing".
    net.settle_until(|| {
        !live_sink.results.lock().unwrap().is_empty()
            && net.nodes["origin"].host.away().unwrap().global.is_some()
    })
    .await;
    assert_eq!(live_sink.results.lock().unwrap().len(), 1);
    assert!(
        net.disk("peer")
            .mesh
            .peer_outbox
            .contains_key(&format!("{origin_id}/op-zombie")),
        "zombie stays tracked briefly while probing Origin outcomes"
    );

    // After 3 consecutive empty request.outcome replies (~10-15s), "zombie-missing" converges
    // and clears out of peer_outbox instead of polling for 7 days.
    advance(16).await;
    net.settle_until(|| net.disk("peer").mesh.peer_outbox.is_empty())
        .await;
    assert!(net.nodes["peer"]
        .host
        .remote_values("outcome")
        .iter()
        .any(|o| o["id"] == "zombie-missing" && o["cancelReason"] == "origin_unresolved"));
}

#[tokio::test(start_paused = true)]
async fn origin_records_mac_outcome_after_surface_drop_without_leaking_phone_only_approvals() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.ready_pair("origin", "peer").await;
    deliver(&net.nodes["origin"], "dropped", "hello");
    net.settle_until(|| !net.nodes["peer"].host.remote_values("body").is_empty())
        .await;

    // Drop the pending slot on Origin as if gateway retired or surface_lost occurred.
    let (done, wait) = oneshot::channel();
    net.nodes["origin"]
        .gateway
        .cmd
        .send(Cmd::Run(Box::new(move |actor| {
            actor.requests.pending.retain(|p| p.view.id != "dropped");
            let _ = done.send(());
        })))
        .unwrap();
    wait.await.unwrap();

    // Phone-only pairing approval privacy must still refuse recording a Mac-visible outcome.
    net.nodes["origin"]
        .gateway
        .resolve_and_wait_with_privacy(
            "private-pairing-card",
            Resolution::Cancelled("Popup".into()),
            true,
        )
        .await;
    assert!(!net
        .disk("origin")
        .mesh
        .outcomes
        .contains_key("private-pairing-card"));

    // Ordinary request finishes locally -> fallback outcome persists and reaches Peer.
    net.nodes["origin"]
        .gateway
        .record_mac_outcome("dropped", Resolution::AnsweredElsewhere("Popup".into()));
    net.settle_until(|| {
        net.disk("origin").mesh.outcomes.contains_key("dropped")
            && net.nodes["peer"]
                .host
                .remote_values("outcome")
                .iter()
                .any(|o| o["id"] == "dropped" && o["how"] == "answeredElsewhere")
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn dismissed_tracked_request_survives_second_disconnect_and_cleans_up_without_blocking_admission(
) {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let origin_id = o.mac_id.clone();
    o.host.set_alert_after(120);
    p.host.touch_input();
    net.ready_pair("origin", "peer").await;

    deliver(o, "dismissed", "Dismissed locally");
    deliver(o, "active", "Still open");
    net.settle_until(|| p.host.remote_values("body").len() == 2)
        .await;

    // Simulate local PopupClosed on a shown request: host refuses future popup admission but keeps
    // tracking the request ID until terminal resolution arrives.
    p.host
        .remote_tracked
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("dismissed".into());
    p.host
        .remote_dismissed
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("dismissed".into());
    p.gateway.remote_withdraw_request(&origin_id, "dismissed");
    net.settle().await;

    // Disconnect #1 -> Reconnect #1 while both requests remain pending on Origin.
    let hello_before_r1 = net.messages("origin", "peer", false, t::HELLO).len();
    let acks_before_r1 = net.messages("origin", "peer", false, t::REQUEST_ACK).len();
    let gets_before_r1 = net.messages("origin", "peer", false, t::REQUEST_GET).len();
    net.offline("peer");
    net.settle().await;
    net.online("peer").await;
    net.settle_until(|| {
        net.messages("origin", "peer", false, t::HELLO).len() > hello_before_r1
            && net.messages("origin", "peer", false, t::REQUEST_ACK).len() > acks_before_r1
    })
    .await;
    advance(1).await;

    let hello_r1 = net
        .messages("origin", "peer", false, t::HELLO)
        .pop()
        .unwrap();
    assert!(
        hello_r1["heldRequestIds"]
            .as_array()
            .unwrap()
            .contains(&json!("dismissed")),
        "Reconnect #1 HELLO must retain dismissed tracked ID: {hello_r1}"
    );
    let r1_acks = &net.messages("origin", "peer", false, t::REQUEST_ACK)[acks_before_r1..];
    let r1_gets = &net.messages("origin", "peer", false, t::REQUEST_GET)[gets_before_r1..];
    assert!(
        r1_acks.iter().all(|m| m["requestId"] != "dismissed"),
        "dismissed request must not send REQUEST_ACK on reconnect: {r1_acks:?}"
    );
    assert!(
        r1_gets.iter().all(|m| m["requestId"] != "dismissed"),
        "dismissed request must not fetch body on reconnect: {r1_gets:?}"
    );
    assert!(o.gateway.has_admitted_mac_peer("active").await);
    assert!(!o.gateway.has_admitted_mac_peer("dismissed").await);

    // Verify peer_client does not keep the dismissed ID in popup-admission `held` or probe it
    // while still pending on Origin.
    let (done, wait) = oneshot::channel();
    let origin_for_check = origin_id.clone();
    p.gateway
        .cmd
        .send(Cmd::Run(Box::new(move |actor| {
            let s = &actor.host_sessions[&origin_for_check];
            let _ = done.send((
                s.is_held("dismissed"),
                s.is_held("active"),
                s.is_unresolved("dismissed"),
            ));
        })))
        .unwrap();
    let (dismissed_in_held, active_in_held, dismissed_unresolved) = wait.await.unwrap();
    assert!(
        !dismissed_in_held,
        "dismissed request must not occupy popup admission slot"
    );
    assert!(active_in_held, "active request must stay admitted");
    assert!(
        !dismissed_unresolved,
        "pending dismissed request must not be probed as unresolved"
    );

    // Disconnect #2 -> Origin settles the dismissed request elsewhere -> Reconnect #2.
    let hello_before_r2 = net.messages("origin", "peer", false, t::HELLO).len();
    net.offline("peer");
    net.settle().await;
    o.gateway
        .resolve_and_wait(
            "dismissed",
            Resolution::AnsweredElsewhere("iPhone 15".into()),
        )
        .await;
    net.online("peer").await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "dismissed")
    })
    .await;

    let hello_r2 = net
        .messages("origin", "peer", false, t::HELLO)
        .into_iter()
        .skip(hello_before_r2)
        .last()
        .unwrap();
    assert!(
        hello_r2["heldRequestIds"]
            .as_array()
            .unwrap()
            .contains(&json!("dismissed")),
        "Reconnect #2 HELLO must still carry dismissed tracked ID: {hello_r2}"
    );
    let outcome = p
        .host
        .remote_values("outcome")
        .into_iter()
        .find(|v| v["id"] == "dismissed")
        .unwrap();
    assert_eq!(outcome["how"], "answeredElsewhere");
    assert_eq!(outcome["by"], "iPhone 15");

    // Disconnect #3 -> Reconnect #3: resolved ID must be gone from HELLO (no unbounded leak).
    let hello_before_r3 = net.messages("origin", "peer", false, t::HELLO).len();
    net.offline("peer");
    net.settle().await;
    net.online("peer").await;
    net.settle_until(|| net.messages("origin", "peer", false, t::HELLO).len() > hello_before_r3)
        .await;
    let hello_r3 = net
        .messages("origin", "peer", false, t::HELLO)
        .pop()
        .unwrap();
    assert!(
        !hello_r3["heldRequestIds"]
            .as_array()
            .unwrap()
            .contains(&json!("dismissed")),
        "resolved dismissed ID must be cleaned up before subsequent HELLO: {hello_r3}"
    );

    // Vanished dismissed tracked request (unknown to Origin) must converge via bounded
    // RequestOutcomeGet probes and clean up instead of leaking forever.
    p.host
        .remote_tracked
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("vanished-dismissed".into());
    p.host
        .remote_dismissed
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("vanished-dismissed".into());
    let hello_before_vanish = net.messages("origin", "peer", false, t::HELLO).len();
    net.offline("peer");
    net.settle().await;
    net.online("peer").await;
    net.settle_until(|| {
        net.messages("origin", "peer", false, t::HELLO).len() > hello_before_vanish
    })
    .await;
    advance(16).await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "vanished-dismissed" && v["cancelReason"] == "origin_unresolved")
    })
    .await;
    assert!(p.host.remote_held_ids(&origin_id).is_empty());

    // Toggling receive_paused after local dismissal must still deliver online REQUEST_RESOLVED.
    deliver(o, "paused-dismissed", "Dismissed before pause");
    net.settle_until(|| {
        p.host
            .remote_values("body")
            .iter()
            .any(|b| b["id"] == "paused-dismissed")
    })
    .await;
    p.host
        .remote_tracked
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("paused-dismissed".into());
    p.host
        .remote_dismissed
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("paused-dismissed".into());
    p.gateway
        .remote_withdraw_request(&origin_id, "paused-dismissed");
    net.settle().await;
    p.gateway
        .mac_set_receive_paused(&origin_id, true)
        .await
        .unwrap();
    net.settle_until(|| {
        net.messages("origin", "peer", false, t::HELLO)
            .last()
            .is_some_and(|h| h["receivePaused"] == true)
    })
    .await;
    o.gateway
        .resolve_and_wait(
            "paused-dismissed",
            Resolution::AnsweredElsewhere("Studio Mac".into()),
        )
        .await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "paused-dismissed" && v["how"] == "answeredElsewhere")
    })
    .await;
    assert!(p.host.remote_held_ids(&origin_id).is_empty());
}

#[tokio::test(start_paused = true)]
async fn truncated_snapshot_does_not_falsely_expire_or_reopen_dismissed_request_beyond_cap() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let origin_id = o.mac_id.clone();
    o.host.set_alert_after(120);
    p.host.touch_input();
    net.ready_pair("origin", "peer").await;

    // Deliver R1..R31 (Origin reserves R1..R30 and leaves R31 pending).
    for n in 1..=31 {
        deliver(o, &format!("r-{n}"), &format!("Pending {n}"));
    }
    net.settle_until(|| p.host.remote_values("body").len() == 30)
        .await;

    // Resolve R1 so R32 takes the freed reservation, then locally dismiss R32 while keeping it
    // tracked for terminal outcome reconciliation.
    o.gateway
        .resolve_and_wait("r-1", Resolution::AnsweredElsewhere("iPhone 15".into()))
        .await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "r-1")
    })
    .await;
    deliver(o, "r-32", "Dismissed beyond snapshot cap");
    net.settle_until(|| {
        p.host
            .remote_values("body")
            .iter()
            .any(|b| b["id"] == "r-32")
    })
    .await;
    p.host
        .remote_tracked
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("r-32".into());
    p.host
        .remote_dismissed
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("r-32".into());
    p.gateway.remote_withdraw_request(&origin_id, "r-32");
    net.settle().await;

    // Reconnect while R2..R32 (31 requests) stay pending: snapshot contains R2..R31 only.
    let queries_before = net
        .messages("origin", "peer", false, mx::RequestOutcomeGet::TYPE)
        .len();
    net.offline("peer");
    net.settle().await;
    net.online("peer").await;
    advance(25).await;

    assert!(
        p.host
            .remote_values("outcome")
            .iter()
            .all(|v| v["id"] != "r-32"),
        "truncated snapshot must not synthetically expire still-pending r-32"
    );
    assert_eq!(p.host.remote_held_ids(&origin_id), ["r-32"]);
    let queries_after = net
        .messages("origin", "peer", false, mx::RequestOutcomeGet::TYPE)
        .len();
    assert_eq!(
        queries_after - queries_before,
        1,
        "truncated snapshot must pause probing after one empty reply instead of polling every 5s"
    );

    // Enabling receive_paused and reconnecting Origin (`s.reset()`) while R32 stays pending must
    // NOT defeat the truncation safeguard or falsely expire R32.
    p.gateway
        .mac_set_receive_paused(&origin_id, true)
        .await
        .unwrap();
    net.settle_until(|| {
        net.messages("origin", "peer", false, t::HELLO)
            .last()
            .is_some_and(|h| h["receivePaused"] == true)
    })
    .await;
    net.offline("origin");
    net.settle().await;
    net.online("origin").await;
    advance(25).await;
    assert!(
        p.host
            .remote_values("outcome")
            .iter()
            .all(|v| v["id"] != "r-32"),
        "paused Origin reconnect must not falsely expire still-pending r-32"
    );
    assert_eq!(p.host.remote_held_ids(&origin_id), ["r-32"]);
    p.gateway
        .mac_set_receive_paused(&origin_id, false)
        .await
        .unwrap();
    net.settle_until(|| {
        net.messages("origin", "peer", false, t::HELLO)
            .last()
            .is_some_and(|h| h["receivePaused"] != true)
    })
    .await;

    // Resolve R2 and reconnect: R32 now fits into the 30-item snapshot (R3..R32), stays dismissed
    // (no ACK / GET), and leaves unresolved_held.
    o.gateway
        .resolve_and_wait("r-2", Resolution::AnsweredElsewhere("iPhone 15".into()))
        .await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "r-2")
    })
    .await;
    let acks_before = net.messages("origin", "peer", false, t::REQUEST_ACK).len();
    let gets_before = net.messages("origin", "peer", false, t::REQUEST_GET).len();
    net.offline("peer");
    net.settle().await;
    net.online("peer").await;
    net.settle_until(|| net.messages("origin", "peer", false, t::REQUEST_ACK).len() > acks_before)
        .await;
    advance(1).await;

    let r2_acks = &net.messages("origin", "peer", false, t::REQUEST_ACK)[acks_before..];
    let r2_gets = &net.messages("origin", "peer", false, t::REQUEST_GET)[gets_before..];
    assert!(r2_acks.iter().all(|m| m["requestId"] != "r-32"));
    assert!(r2_gets.iter().all(|m| m["requestId"] != "r-32"));

    // Settling R32 now delivers the authentic terminal outcome and cleans up tracking.
    o.gateway
        .resolve_and_wait("r-32", Resolution::AnsweredElsewhere("Studio Mac".into()))
        .await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "r-32")
    })
    .await;
    let outcome = p
        .host
        .remote_values("outcome")
        .into_iter()
        .find(|v| v["id"] == "r-32")
        .unwrap();
    assert_eq!(outcome["how"], "answeredElsewhere");
    assert_eq!(outcome["by"], "Studio Mac");
    assert!(p.host.remote_held_ids(&origin_id).is_empty());
}

#[tokio::test(start_paused = true)]
async fn same_session_resync_preserves_outcome_delivery_for_displaced_request_beyond_cap() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let origin_id = o.mac_id.clone();
    net.ready_pair("origin", "peer").await;

    // After HELLO completes, deliver R1..R33 (Origin reserves R1..R30; leaves R31..R33 pending).
    for n in 1..=33 {
        deliver(o, &format!("s-{n}"), &format!("Pending {n}"));
    }
    net.settle_until(|| p.host.remote_values("body").len() == 30)
        .await;

    // Resolve R1 so R34 takes the freed reservation, then locally dismiss R34.
    o.gateway
        .resolve_and_wait("s-1", Resolution::AnsweredElsewhere("iPhone 15".into()))
        .await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "s-1")
    })
    .await;
    deliver(o, "s-34", "Delivered after HELLO");
    net.settle_until(|| {
        p.host
            .remote_values("body")
            .iter()
            .any(|b| b["id"] == "s-34")
    })
    .await;
    p.host
        .remote_tracked
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("s-34".into());
    p.host
        .remote_dismissed
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("s-34".into());
    p.gateway.remote_withdraw_request(&origin_id, "s-34");
    net.settle().await;

    // Drop s-2's resolution and deliver s-3's resolution to trigger a same-session RESYNC whose
    // snapshot (s-4..s-33) displaces s-34 from Origin's `m.reserved`.
    net.fault_down("origin", "peer", t::REQUEST_RESOLVED, DeliveryAction::Drop);
    o.gateway
        .resolve_and_wait("s-2", Resolution::AnsweredElsewhere("iPhone 15".into()))
        .await;
    o.gateway
        .resolve_and_wait("s-3", Resolution::AnsweredElsewhere("iPhone 15".into()))
        .await;
    net.settle_until(|| {
        !net.messages("origin", "peer", false, t::RESYNC).is_empty()
            && p.host
                .remote_values("outcome")
                .iter()
                .any(|v| v["id"] == "s-3")
    })
    .await;
    advance(15).await;
    assert!(
        p.host
            .remote_values("outcome")
            .iter()
            .all(|v| v["id"] != "s-34"),
        "still-pending displaced s-34 must not falsely expire"
    );

    // Resolving s-34 on Origin must still push REQUEST_RESOLVED without another HELLO.
    o.gateway
        .resolve_and_wait("s-34", Resolution::AnsweredElsewhere("Studio Mac".into()))
        .await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "s-34" && v["how"] == "answeredElsewhere")
    })
    .await;
    assert!(p.host.remote_held_ids(&origin_id).is_empty());

    // Evicting a previously displaced ID from Origin's outcome store and triggering another
    // snapshot must prune it from Origin's `m.held` rather than leaking across a long session.
    let (done, wait) = oneshot::channel();
    let peer_key = peer_host::recipient(&p.mac_id);
    o.gateway
        .cmd
        .send(Cmd::Run(Box::new(move |actor| {
            let mut next = actor.store.mesh.clone();
            next.outcomes.remove("s-34");
            actor.store.save_mesh(next).unwrap();
            actor.send_mac_snapshot(&peer_key);
            let still_held = actor
                .mac_receiver(&peer_key)
                .is_some_and(|m| m.held.contains(&"s-34".to_string()));
            let _ = done.send(still_held);
        })))
        .unwrap();
    assert!(
        !wait.await.unwrap(),
        "snapshot must prune evicted non-pending IDs from Origin m.held"
    );
}

#[tokio::test(start_paused = true)]
async fn vanished_dismissed_request_resumes_and_converges_when_full_snapshot_drains() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let origin_id = o.mac_id.clone();
    net.ready_pair("origin", "peer").await;

    // Fill Origin with exactly MAX_PENDING_PER_PEER (30) pending requests.
    for n in 1..=30 {
        deliver(o, &format!("cap-{n}"), &format!("Full {n}"));
    }
    net.settle_until(|| p.host.remote_values("body").len() == 30)
        .await;

    // Reconnect with one genuinely vanished dismissed ID alongside the 30 pending requests.
    p.host
        .remote_tracked
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("vanished-under-cap".into());
    p.host
        .remote_dismissed
        .lock()
        .unwrap()
        .entry(origin_id.clone())
        .or_default()
        .insert("vanished-under-cap".into());
    net.offline("peer");
    net.settle().await;
    net.online("peer").await;
    advance(16).await;
    assert!(
        p.host
            .remote_values("outcome")
            .iter()
            .all(|v| v["id"] != "vanished-under-cap"),
        "while snapshot is full, vanished-under-cap stays safely paused"
    );

    // Resolving one visible request drops pending below 30 -> event-driven RESYNC delivers a
    // non-truncated 29-item snapshot, resuming probing and converging without a disconnect.
    let resync_before = net.messages("origin", "peer", false, t::RESYNC).len();
    o.gateway
        .resolve_and_wait("cap-1", Resolution::AnsweredElsewhere("iPhone 15".into()))
        .await;
    net.settle_until(|| net.messages("origin", "peer", false, t::RESYNC).len() > resync_before)
        .await;
    advance(16).await;
    net.settle_until(|| {
        p.host
            .remote_values("outcome")
            .iter()
            .any(|v| v["id"] == "vanished-under-cap" && v["cancelReason"] == "origin_unresolved")
    })
    .await;
    assert!(p.host.remote_held_ids(&origin_id).is_empty());
}

#[tokio::test(start_paused = true)]
async fn paused_resync_recovers_dropped_resolution_for_dismissed_requests() {
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    let o = &net.nodes["origin"];
    let p = &net.nodes["peer"];
    let origin_id = o.mac_id.clone();
    net.ready_pair("origin", "peer").await;

    deliver(o, "paused-a", "First dismissed");
    deliver(o, "paused-b", "Second dismissed");
    net.settle_until(|| p.host.remote_values("body").len() == 2)
        .await;

    for id in ["paused-a", "paused-b"] {
        p.host
            .remote_tracked
            .lock()
            .unwrap()
            .entry(origin_id.clone())
            .or_default()
            .insert(id.into());
        p.host
            .remote_dismissed
            .lock()
            .unwrap()
            .entry(origin_id.clone())
            .or_default()
            .insert(id.into());
        p.gateway.remote_withdraw_request(&origin_id, id);
    }
    net.settle().await;

    // Enable receive pause and complete its HELLO + paused snapshot.
    p.gateway
        .mac_set_receive_paused(&origin_id, true)
        .await
        .unwrap();
    net.settle_until(|| {
        net.messages("origin", "peer", false, t::HELLO)
            .last()
            .is_some_and(|h| h["receivePaused"] == true)
    })
    .await;
    advance(1).await;

    // Drop A's REQUEST_RESOLVED (rev n+1), then let B's (rev n+2) force a paused RESYNC.
    net.fault_down("origin", "peer", t::REQUEST_RESOLVED, DeliveryAction::Drop);
    o.gateway
        .resolve_and_wait(
            "paused-a",
            Resolution::AnsweredElsewhere("iPhone 15".into()),
        )
        .await;
    o.gateway
        .resolve_and_wait(
            "paused-b",
            Resolution::AnsweredElsewhere("Studio Mac".into()),
        )
        .await;

    net.settle_until(|| {
        let outcomes = p.host.remote_values("outcome");
        outcomes.iter().any(|v| v["id"] == "paused-a")
            && outcomes.iter().any(|v| v["id"] == "paused-b")
    })
    .await;
    assert!(p.host.remote_held_ids(&origin_id).is_empty());
}
