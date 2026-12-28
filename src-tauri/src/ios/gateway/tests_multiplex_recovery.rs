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
