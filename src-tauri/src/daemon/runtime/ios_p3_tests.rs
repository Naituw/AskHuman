//! Daemon integration tests for desktop requests, including the gateway's real loopback transport.
use super::*;
use crate::daemon::away::{AwayOp, Effective, GlobalMode};
use crate::ios::gateway::{test_multiplex::TestMultiplex, testkit, MacPairingRequest};
use crate::ipc::{DesktopEvent, DesktopOp};
use serde_json::json;

fn host(state: &Arc<ServerState>) -> DaemonHost {
    DaemonHost {
        state: Arc::downgrade(state),
        computer_name: "Home".into(),
        projects: ProjectCache::default(),
    }
}

fn open_mirror(
    state: &Arc<ServerState>,
    peer: &str,
    id: &str,
) -> Arc<crate::daemon::request::RemoteEntry> {
    state.draining.store(false, Ordering::SeqCst);
    state.config.lock().unwrap().channels.popup.enabled = false;
    let h = host(state);
    let (_, mut view) = testkit::sample_ask(id);
    view.sequence = Some(0);
    view.agent_key = Some("claude:shared".into());
    let summary:wire::RequestSummary=serde_json::from_value(json!({
        "id":id,"kind":"ask","project":view.project,"agent":view.agent,"createdAt":1,"preview":"ask","contentHash":"hash","size":123
    })).unwrap();
    assert!(
        !h.on_remote_upsert(peer, &summary, false),
        "a disabled popup must not acknowledge admission"
    );
    h.on_remote_draft_binding(
        peer,
        id,
        crate::history::DraftKey {
            session_key: Some("sid:shared".into()),
            fingerprint: "ask-fingerprint".into(),
        },
    );
    h.on_remote_body_ready(peer, &view);
    state.registry.remote_by_origin(peer, id).unwrap()
}

#[tokio::test]
async fn same_ids_on_two_origins_are_isolated_from_owned_requests_and_agent_export() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let a = open_mirror(&state, "a", "same");
    let b = open_mirror(&state, "b", "same");
    assert_ne!(a.request.ui_key, b.request.ui_key);
    let again = open_mirror(&state, "a", "same");
    assert!(Arc::ptr_eq(&a, &again));
    assert_ne!(a.show().draft_key, b.show().draft_key);
    assert!(state.registry.ask(&a.request.ui_key).is_none());
    assert!(state.registry.ask("same").is_none());
    assert_eq!(state.registry.active_count(), 0);
    assert_eq!(state.registry.in_flight_count(), 0);
    assert!(state
        .registry
        .try_attach("sid:shared", "ask-fingerprint")
        .is_none());
    assert!(state.registry.pending_infos().is_empty());
    assert!(state.registry.in_flight_entries().is_empty());
    assert!(state.registry.in_flight_agent_requests().is_empty());
    state
        .agents
        .upsert_working(AgentKind::Claude, "local", None, None);
    let h = host(&state);
    for peer in ["a", "b"] {
        h.on_remote_agents(peer, &[testkit::sample_agent("claude:shared", "working")]);
    }
    let DesktopEvent::ConsoleState { hosts } = subs::console_state_v7(&state) else {
        panic!()
    };
    assert_eq!(hosts.len(), 3);
    for remote in &hosts[1..] {
        assert_eq!(remote.agents[0]["key"], "claude:shared");
    }
    assert_eq!(
        subs::agents_snapshot_for_gui(&state)
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let export = ios_agents::agent_views(&state, &h.projects);
    assert_eq!(export.len(), 1);
    assert_eq!(export[0].key, "claude:local");
    h.on_remote_resolved(
        "a",
        &wire::ResolvedOutcome {
            id: "same".into(),
            how: "answered".into(),
            by: Some("phone".into()),
            cancel_reason: None,
            this_desktop_won: Some(false),
            resolved_at_ms: 2,
        },
    );
    assert_eq!(h.remote_held_ids("b"), ["same"]);
    assert!(h.remote_held_ids("a").is_empty());
    assert!(crate::history::entry_by_id(&a.request.ui_key).is_none());
}

#[tokio::test]
async fn transcript_pages_are_read_from_the_registered_origin_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let id = uuid::Uuid::new_v4().to_string();
    let path = dir.path().join(format!("{id}.jsonl"));
    let lines = ["first", "second", "third"]
        .map(|text| json!({"type":"user","message":{"role":"user","content":text}}).to_string());
    std::fs::write(&path, lines.join("\n")).unwrap();
    assert!(crate::agents::session_paths::register(
        AgentKind::Claude,
        &id,
        path.to_str().unwrap(),
        None
    )
    .is_some());
    state
        .agents
        .upsert_working(AgentKind::Claude, &id, None, None);
    let h = host(&state);
    let get = |cursor| crate::ios::multiplex::wire::TranscriptGet {
        op_id: "read".into(),
        agent_key: format!("claude:{id}"),
        cursor,
        limit: Some(2),
    };
    let first = h.read_transcript_page(get(None)).await;
    assert_eq!(first.error, None);
    assert_eq!(first.events.len(), 2);
    assert!(first.events[0].to_string().contains("second"));
    assert!(first.events[1].to_string().contains("third"));
    let second = h
        .read_transcript_page(get(Some(first.next_cursor.unwrap())))
        .await;
    assert_eq!(second.events.len(), 1);
    assert!(second.events[0].to_string().contains("first"));
    assert_eq!(second.next_cursor, None);
    assert!(h
        .read_transcript_page(get(Some("bad".into())))
        .await
        .error
        .is_some());
}

#[tokio::test]
async fn target_away_reports_offline_hosts_and_global_mute_covers_future_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let h = host(&state);
    h.on_remote_connection("offline", false);
    let results = super::super::away_ops::target_away(
        &state,
        ipc::AwayScope::AllOnline,
        "change",
        AwayOp::SetGlobal {
            mode: GlobalMode::Mute,
            note: None,
        },
    )
    .await;
    assert!(matches!(results["local"], ipc::AwayResult::Applied(_)));
    assert!(matches!(results["offline"], ipc::AwayResult::Offline));
    assert!(matches!(
        state.away.effective(Some("sid:future")),
        Effective::Mute { .. }
    ));
    assert!(h.away().unwrap().paused_since_ms.is_some());
    assert!(!state.away.is_away());
    assert!(h.away().unwrap().global.is_none());
    let legacy: wire::AwayState =
        serde_json::from_value(json!({"rev":7,"global":{"sinceMs":20,"replies":1},"sessions":[]}))
            .unwrap();
    assert_eq!(legacy.mute_all, None);
    assert!(serde_json::to_value(legacy)
        .unwrap()
        .get("muteAll")
        .is_none());
    assert!(h.away_apply(&AwayOp::SetGlobal {
        mode: GlobalMode::Off,
        note: None
    }));
    assert!(matches!(
        state.away.effective(Some("sid:future")),
        Effective::Normal
    ));
}

fn away_since(since_ms: i64) -> wire::AwayState {
    wire::AwayState {
        paused_since_ms: None,
        mute_all: None,
        rev: 1,
        global: Some(wire::AwayGlobal {
            since_ms,
            note: None,
            replies: 0,
        }),
        sessions: Vec::new(),
        escalated_waiting: 0,
    }
}

#[tokio::test]
async fn ending_every_away_mac_lists_only_the_macs_that_are_away() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let h = host(&state);
    // Studio went away and then dropped offline; Office is offline but was not away; Attic has
    // not reported anything since this daemon started.
    h.on_remote_away("studio", &away_since(5_000));
    h.on_remote_connection("studio", false);
    let mut office = away_since(0);
    office.global = None;
    h.on_remote_away("office", &office);
    h.on_remote_connection("office", false);
    h.on_remote_connection("attic", false);
    super::super::away_ops::apply_away_op(&state, &AwayOp::Start { note: None });
    assert!(state.away.is_away());

    let results =
        super::super::away_ops::target_away(&state, ipc::AwayScope::AllAway, "end", AwayOp::End)
            .await;
    assert!(matches!(results["local"], ipc::AwayResult::Applied(_)));
    assert!(
        matches!(results["studio"], ipc::AwayResult::Offline),
        "an away Mac that cannot be reached is reported, not skipped"
    );
    assert_eq!(
        results.len(),
        2,
        "Macs that are not away are neither touched nor listed: {results:?}"
    );
    assert!(!state.away.is_away());

    // The unreachable Mac keeps its marker, with the time it went away.
    let peers = state.remote.tray_peers();
    let studio = peers.iter().find(|p| p.host_id == "studio").unwrap();
    assert!(studio.away && !studio.online);
    assert_eq!(studio.away_since_ms, Some(5_000));
    assert!(peers
        .iter()
        .filter(|p| p.host_id != "studio")
        .all(|p| !p.away && p.away_since_ms.is_none()));
}

#[tokio::test]
async fn only_ending_applies_to_every_away_mac() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let results = super::super::away_ops::target_away(
        &state,
        ipc::AwayScope::AllAway,
        "start",
        AwayOp::Start { note: None },
    )
    .await;
    assert!(matches!(results["allAway"], ipc::AwayResult::Failed(_)));
    assert!(
        !results.contains_key("local") && !state.away.is_away(),
        "a refused request changes nothing"
    );
}

fn submission(request: ipc::PopupRef, id: &str) -> DesktopOp {
    let answer=serde_json::from_value(json!({"requestId":request.origin_request_id,"clientMsgId":id,"action":"send","answers":[{"q":0,"text":"yes"}]})).unwrap();
    DesktopOp::PopupAnswer {
        request,
        submission: answer,
    }
}

#[tokio::test]
async fn compatible_restore_preserves_pending_offline_form_and_stop_only_detaches() {
    use crate::daemon::handoff::Intent;
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let entry = open_mirror(&state, "origin", "held");
    entry.held.store(true, Ordering::SeqCst);
    let op = submission(entry.request.clone(), "answer");
    let receipt_key = "origin/answer";
    super::super::ios_multiplex::persist_submission(&state, &op, "origin", "answer", async {
        Ok(())
    })
    .await
    .unwrap();
    assert!(!super::super::replacement_drain_ready(&state));
    let path = dir.path().join("handoff.sqlite3");
    let checkpoint = state.remote.checkpoint(&state);
    let before = serde_json::to_value(&checkpoint).unwrap();
    assert_eq!(before["version"], 1);
    assert_eq!(before["held_forms"][0]["uiKey"], entry.request.ui_key);
    assert_eq!(
        before["draft_bindings"][&entry.request.ui_key]["fingerprint"],
        "ask-fingerprint"
    );
    assert_eq!(
        before["pending_submissions"][receipt_key]["submission"]["clientMsgId"],
        "answer"
    );
    crate::daemon::recovery::Store::open(&path)
        .unwrap()
        .set_metadata("multiplex_checkpoint", &checkpoint)
        .unwrap();
    drop(state);
    let mut successor = super::super::test_state(dir.path());
    Arc::get_mut(&mut successor)
        .unwrap()
        .config
        .lock()
        .unwrap()
        .channels
        .popup
        .enabled = false;
    let runtime = super::super::live_update::Runtime::open_at(&path, &successor.registry).unwrap();
    Arc::get_mut(&mut successor).unwrap().recovery = Some(runtime.clone());
    runtime.restore(&successor).await.unwrap();
    assert!(!runtime.is_restoring());
    assert_eq!(host(&successor).remote_held_ids("origin"), ["held"]);
    let restored = successor
        .registry
        .remote_by_origin("origin", "held")
        .unwrap();
    assert_eq!(entry.request, restored.request);
    assert_eq!(entry.show().draft_key, restored.show().draft_key);
    assert_eq!(
        before,
        serde_json::to_value(successor.remote.checkpoint(&successor)).unwrap()
    );
    assert_eq!(successor.registry.active_count(), 0);
    assert!(!super::super::replacement_drain_ready(&successor));
    super::super::ios_multiplex::popup_op(
        &successor,
        &DesktopOp::PopupClosed {
            request: restored.request.clone(),
        },
    )
    .await
    .unwrap();
    assert!(
        !super::super::replacement_drain_ready(&successor),
        "the immutable submission still needs an acknowledgement"
    );
    host(&successor).on_remote_submit_ack(RemoteReply {
        origin: "origin",
        message_type: wire::t::ANSWER_ACK,
        body: &json!({"requestId":"held","clientMsgId":"answer","status":"accepted"}),
    });
    assert!(super::super::replacement_drain_ready(&successor));
    restored.held.store(true, Ordering::SeqCst);
    super::super::request_exit(&successor, Intent::Stop);
    assert!(super::super::replacement_drain_ready(&successor));
    assert!(host(&successor).remote_held_ids("origin").is_empty());
    let error = super::super::ios_multiplex::popup_op(&successor, &op)
        .await
        .unwrap_err();
    assert!(error.contains("reconciliation"));
}

#[tokio::test]
async fn registry_pairing_card_has_one_decision_and_a_ticket_bound_lifetime() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let claim = MacPairingRequest {
        ticket_id: "ticket".into(),
        claim_id: "claim".into(),
        mac_id: "peer".into(),
        mac_name: "Laptop".into(),
        sas: "123456".into(),
        expires_at_ms: now_ms() as i64 + 60_000,
    };
    let seq = state.registry.reserve_sequence();
    let (entry, mut rx) = state
        .registry
        .pairing_approval(&claim, "en")
        .unwrap()
        .unwrap();
    assert_eq!(entry.seq, seq + 1);
    assert!(entry.pairing.is_some());
    let computer = &entry.request.context[0];
    assert_eq!(computer.id, "mac");
    assert_eq!(computer.label, "Device");
    assert_eq!(computer.value, claim.mac_name);
    assert_eq!(entry.request.expires_at_ms, claim.expires_at_ms as u64);
    assert!(entry
        .request
        .context
        .iter()
        .any(|field| field.value == claim.sas));
    assert!(state
        .registry
        .pairing_approval(&claim, "en")
        .unwrap()
        .is_none());
    assert_eq!(state.registry.active_count(), 0);
    entry.start_delivery("popup");
    entry.start_delivery("ios");
    assert!(entry.mark_ready("ios", "phone".into()));
    assert!(entry.mark_ready("popup", String::new()));
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles = ["popup", "ios"]
        .into_iter()
        .enumerate()
        .map(|(index, surface)| {
            let b = barrier.clone();
            let c = entry.coordinator.clone();
            std::thread::spawn(move || {
                b.wait();
                c.submit_wire(index, None, surface).unwrap()
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .filter(|won| *won)
            .count(),
        1
    );
    assert!(matches!(rx.recv().await, Some(ConfirmOutcome::Final(_))));
    assert!(rx.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn per_request_admission_controls_headless_im_fallback() {
    use crate::ios::gateway::requests::{DeliverRequest, Sink};
    let net = TestMultiplex::new(&["origin", "peer"]).await;
    net.nodes["origin"].host.set_alert_after(120);
    net.nodes["peer"].host.touch_input();
    net.pair("origin", "peer").await;
    let peer = &net.nodes["peer"];
    net.settle_until(|| peer.host.remote_values("online").iter().any(|v| v == true))
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let g = net.mac("origin");
    for n in 0..31 {
        let id = format!("request-{n}");
        let (ask, view) = testkit::sample_ask(&id);
        g.deliver(DeliverRequest {
            view,
            ask: Some(ask),
            sink: Sink::Ask(testkit::FakeAsk::new()),
            assets: vec![],
            deadline_ms: None,
        });
        let admitted = g.wait_for_mac_admission(&id).await;
        assert_eq!(admitted, n < 30, "{id}");
        let routes = super::super::select_im_delivery_candidates(
            true,
            &["slack"],
            Some("popup"),
            &[],
            admitted,
        );
        assert_eq!(routes.contains(&"slack"), n == 30);
    }
}

#[tokio::test(start_paused = true)]
async fn mac_answer_interrupts_the_origin_popup_and_records_one_result_for_four_surfaces() {
    // History and the active channel are process-wide files. Give this test its own instance.
    const TEST:&str="daemon::server_impl::ios::p3_tests::mac_answer_interrupts_the_origin_popup_and_records_one_result_for_four_surfaces";
    if std::env::var_os("ASKHUMAN_P3_RACE_CHILD").is_none() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST])
            .env("ASKHUMAN_P3_RACE_CHILD", "1")
            // The child's own sandbox replaces any inherited target, which would pin its home to
            // the real account.
            .env(
                crate::development::routing::TARGET_ENV,
                crate::development::testkit::isolated_target_json(dir.path()),
            )
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut net = TestMultiplex::new(&["origin", "a", "b"]).await;
    net.phone("phone", "origin").await;
    for peer in ["a", "b"] {
        net.pair("origin", peer).await;
        net.settle_until(|| {
            net.nodes[peer]
                .host
                .remote_values("online")
                .iter()
                .any(|v| v == true)
        })
        .await;
    }
    let origin = &net.nodes["origin"];
    let state = super::super::test_state(origin.dir.path());
    let task:TaskRequest=serde_json::from_value(json!({"message":{"text":"Choose a release"},"questions":[{"message":"Which?","predefinedOptions":["green","blue"]}],"isMarkdown":true,"source":"Codex","lang":"en","recordHistory":true})).unwrap();
    let (entry, mut result) = state.registry.create(task, None);
    let id = &entry.request_id;
    let (tx, mut local) = tokio::sync::mpsc::unbounded_channel();
    *entry.gui.lock().unwrap() = Some(tx);
    entry
        .coordinator
        .register(Arc::new(GuiHelperPopupChannel::new(
            id.clone(),
            entry.gui.clone(),
        )));
    let channel = Arc::new(crate::channels::ios::IosChannel::new(
        Arc::new(origin.gateway.clone()),
        id,
        entry.seq,
    ));
    entry.coordinator.register(channel.clone());
    // `IosChannel::start` prepares the request on Tauri's runtime and blocking pool; resume
    // real time so paused-clock auto-advance cannot exhaust `settle_until` before delivery.
    tokio::time::resume();
    channel.start(
        entry.request(),
        &im_conversation_origin(&entry, None),
        entry.coordinator.clone(),
    );
    net.settle_until(|| {
        ["a", "b"].iter().all(|peer| {
            net.nodes[*peer]
                .host
                .remote_values("body")
                .iter()
                .any(|v| v["id"] == id.as_str())
        })
    })
    .await;
    let answer = |op: &str| {
        serde_json::from_value::<wire::AnswerSubmit>(
            json!({"requestId":id,"clientMsgId":op,"action":"send","answers":[{"q":0,"sel":[0]}]}),
        )
        .unwrap()
    };
    let new: wire::RequestNew = net
        .phones
        .get_mut("phone")
        .unwrap()
        .recv_body(wire::t::REQUEST_NEW)
        .await;
    assert_eq!(new.request.id, *id);
    let a = answer("mac-a");
    let b = answer("mac-b");
    let (r1, r2) = tokio::join!(
        net.mac("a").remote_send(&origin.mac_id, &a),
        net.mac("b").remote_send(&origin.mac_id, &b)
    );
    r1.unwrap();
    r2.unwrap();
    let phone = net.phones.get_mut("phone").unwrap();
    let event = local.recv().await.unwrap();
    phone.send(&answer("phone")).await;
    assert!(matches!(event,ServerMsg::Cancel{request_id,keep_draft:false,..} if request_id==*id));
    assert!(!entry.coordinator.try_submit(ChannelResult::cancel("popup")));
    assert_eq!(result.recv().await.unwrap().exit_code, 0);
    assert_eq!(
        entry.coordinator.winner_channel_id().as_deref(),
        Some("ios")
    );
    assert!(entry.coordinator.mac_winner.load(Ordering::SeqCst));
    super::super::finish_request_bookkeeping(&state, &entry, id, true).await;
    assert_eq!(
        state.active_channel.lock().unwrap().as_deref(),
        Some("popup")
    );
    let history = crate::history::load(None, true);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, *id);
    let ack: wire::AnswerAck = phone.recv_body(wire::t::ANSWER_ACK).await;
    assert_ne!(ack.status, "accepted");
    assert_eq!(state.registry.active_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn phone_decision_on_the_registry_card_completes_real_pairing_without_third_mac_delivery() {
    let mut net = TestMultiplex::new(&["origin", "trusted", "joining"]).await;
    net.phone("phone", "origin").await;
    net.pair("origin", "trusted").await;
    let (invite, join) = net.request("origin", "joining").await;
    let origin = &net.nodes["origin"];
    let state = super::super::test_state(origin.dir.path());
    {
        let mut config = state.config.lock().unwrap();
        config.channels.ios = testkit::test_config();
        config.channels.popup.enabled = false;
    }
    reconcile_ios_gateway(&state, |_, _| Arc::new(origin.gateway.clone()))
        .await
        .unwrap();
    let claim = origin
        .host
        .mac_requests
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.claim_id == join.claim_id)
        .unwrap()
        .clone();
    host(&state).on_mac_pairing_request(&claim);
    let phone = net.phones.get_mut("phone").unwrap();
    let new: wire::RequestNew = phone.recv_body(wire::t::REQUEST_NEW).await;
    assert_eq!(new.request.id, format!("mac-pairing/{}", invite.t));
    let allow = new.request.confirm.unwrap().choices[0].wire_index;
    assert_eq!(origin.pusher.count(), 1);
    phone
        .send(&wire::ConfirmDecide {
            client_msg_id: "phone-decision".into(),
            request_id: new.request.id.clone(),
            wire_index: Some(allow),
            dismiss: false,
            input: None,
        })
        .await;
    let ack: wire::ConfirmAck = phone.recv_body(wire::t::CONFIRM_ACK).await;
    assert_eq!(ack.status, "accepted");
    net.settle_until(|| state.registry.in_flight_confirm_entries().is_empty())
        .await;
    let gateway = origin.gateway.state().await.unwrap();
    assert!(gateway
        .mac_peers
        .iter()
        .any(|p| p.host_id == net.nodes["joining"].mac_id));
    assert!(!origin.gateway.has_admitted_mac_peer(&new.request.id).await);
    assert!(net.nodes["trusted"]
        .host
        .remote_values("body")
        .iter()
        .all(|r| r["id"] != new.request.id));
}

#[tokio::test(start_paused = true)]
async fn suspended_gateway_replays_one_checkpointed_submission_when_origin_returns() {
    use crate::ios::gateway::requests::{DeliverRequest, Sink};
    // The receiver's history, hooks and todo queue use the instance home.
    const TEST: &str = "daemon::server_impl::ios::p3_tests::suspended_gateway_replays_one_checkpointed_submission_when_origin_returns";
    if std::env::var_os("ASKHUMAN_P3_RECEIVER_CHILD").is_none() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("ASKHUMAN_P3_RECEIVER_CHILD", "1")
            // The child's own sandbox replaces any inherited target, which would pin its home to
            // the real account.
            .env(
                crate::development::routing::TARGET_ENV,
                crate::development::testkit::isolated_target_json(dir.path()),
            )
            .status()
            .unwrap();
        assert!(status.success());
        assert!(!dir.path().join("hook-fired").exists());
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hooks = crate::hooks::hooks_dir();
        std::fs::create_dir_all(&hooks).unwrap();
        let script = hooks.join("ask-received");
        let marker = crate::paths::config_dir().join("hook-fired");
        std::fs::write(&script, format!("#!/bin/sh\n: > '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin = &net.nodes["origin"];
    let origin_id = origin.mac_id.clone();
    let peer = &net.nodes["desktop"];
    let (ask, view) = testkit::sample_ask("waiting");
    let project = view.project.key.clone();
    let local_todo = crate::todos::add(&project, "receiver todo").unwrap();
    origin.host.todo_pick_store.lock().unwrap().insert(
        project.clone(),
        vec![crate::ios::gateway::TodoPick {
            id: local_todo.id.clone(),
            assignment: crate::todo_refs::assignment(
                crate::i18n::Lang::En,
                "Origin todo",
                &local_todo.id,
            ),
        }],
    );
    let sink = testkit::FakeAsk::new();
    origin.gateway.deliver(DeliverRequest {
        view,
        ask: Some(ask),
        sink: Sink::Ask(sink.clone()),
        assets: vec![],
        deadline_ms: None,
    });
    net.settle_until(|| !peer.host.remote_values("body").is_empty())
        .await;
    let state = super::super::test_state(peer.dir.path());
    state.config.lock().unwrap().channels.ios = testkit::test_config();
    reconcile_ios_gateway(&state, |_, _| Arc::new(peer.gateway.clone()))
        .await
        .unwrap();
    let form = open_mirror(&state, &origin_id, "waiting");
    form.held.store(true, Ordering::SeqCst);
    origin.broker.drop_connection(&format!("mac-{origin_id}"));
    let mut op = submission(form.request.clone(), "offline-operation");
    let DesktopOp::PopupAnswer { submission, .. } = &mut op else {
        unreachable!()
    };
    submission.todo_ids.push(local_todo.id.clone());
    super::super::ios_multiplex::popup_op(&state, &op)
        .await
        .unwrap();
    assert!(peer.gateway.has_pending_outbound());
    let path = peer.dir.path().join("recovery.sqlite3");
    peer.gateway.suspend().await.unwrap();
    let store = crate::daemon::recovery::Store::open(&path).unwrap();
    store
        .set_metadata("multiplex_checkpoint", &state.remote.checkpoint(&state))
        .unwrap();
    drop(store);
    drop(state);
    let peer = net.nodes.remove("desktop").unwrap();
    let mut state = super::super::test_state(peer.dir.path());
    state.config.lock().unwrap().channels.popup.enabled = false;
    let runtime = super::super::live_update::Runtime::open_at(&path, &state.registry).unwrap();
    Arc::get_mut(&mut state).unwrap().recovery = Some(runtime.clone());
    runtime.restore(&state).await.unwrap();
    assert_eq!(host(&state).remote_held_ids(&origin_id), ["waiting"]);
    let restored = state
        .registry
        .remote_by_origin(&origin_id, "waiting")
        .unwrap();
    assert_eq!(restored.request, form.request);
    assert_eq!(restored.show().draft_key, form.show().draft_key);
    let fresh = testkit::Fixture::build(peer.dir, peer.broker, peer.host).await;
    assert!(fresh.gateway.has_pending_outbound());
    assert!(sink.results.lock().unwrap().is_empty());
    net.nodes["origin"].transport.reconnect();
    net.settle_until(|| !fresh.host.remote_values(wire::t::ANSWER_ACK).is_empty())
        .await;
    let ack = fresh.host.remote_values(wire::t::ANSWER_ACK).pop().unwrap();
    assert_eq!(ack["status"], "accepted");
    assert_eq!(ack["clientMsgId"], "offline-operation");
    host(&state).on_remote_submit_ack(RemoteReply {
        origin: &origin_id,
        message_type: wire::t::ANSWER_ACK,
        body: &ack,
    });
    assert!(!fresh.gateway.has_pending_outbound());
    assert_eq!(sink.results.lock().unwrap().len(), 1);
    assert_eq!(crate::todos::list(&project), [local_todo]);
    assert!(!crate::paths::history_file().exists());
    assert_eq!(
        serde_json::to_value(state.remote.checkpoint(&state)).unwrap()["pending_submissions"],
        json!({})
    );
}

#[tokio::test(start_paused = true)]
async fn remote_submission_timeout_withdraws_outbox_emits_timeout_and_blocks_stale_replay() {
    let net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin = &net.nodes["origin"];
    let origin_id = origin.mac_id.clone();
    let peer = &net.nodes["desktop"];

    let state = super::super::test_state(peer.dir.path());
    state.config.lock().unwrap().channels.ios = testkit::test_config();
    reconcile_ios_gateway(&state, |_, _| Arc::new(peer.gateway.clone()))
        .await
        .unwrap();
    let form = open_mirror(&state, &origin_id, "slow-req");
    form.held.store(true, Ordering::SeqCst);

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let connected = state.popup_inbox.lock().unwrap().connect_protocol(
        lease.token.as_str(),
        tx,
        crate::ipc::PROTOCOL_VERSION,
    );
    assert!(connected.is_some());
    assert!(matches!(
        rx.recv().await,
        Some(ServerMsg::PopupHostAccepted { .. })
    ));

    let op = submission(form.request.clone(), "timed-out-op");
    super::super::ios_multiplex::popup_op(&state, &op)
        .await
        .unwrap();
    assert!(peer.gateway.has_pending_outbound());

    // Simulate the 30s peer_client submission timeout callback.
    super::super::ios_multiplex::error(&state, &origin_id, "timed-out-op", "timeout");

    // 1) Popup receives status="timeout" (NOT "retry") so popup_recovery forwards it.
    let event = rx.recv().await.unwrap();
    assert!(matches!(
        event,
        ServerMsg::DesktopV7(ev)
            if matches!(
                ev.as_ref(),
                DesktopEvent::PopupSubmissionAck {
                    client_msg_id,
                    status,
                    error,
                    ..
                } if client_msg_id == "timed-out-op"
                    && status == "timeout"
                    && error.as_deref() == Some("timeout")
            )
    ));

    // 2) The durable peer_outbox entry is withdrawn so no stale answer sits in the queue.
    net.settle_until(|| !peer.gateway.has_pending_outbound())
        .await;
    assert_eq!(
        serde_json::to_value(state.remote.checkpoint(&state)).unwrap()["pending_submissions"],
        json!({})
    );

    // 3) A racing replay of the same client_msg_id from popup_recovery is rejected rather than
    //    re-enqueued, while a fresh retry with a new client_msg_id succeeds.
    let err = super::super::ios_multiplex::popup_op(&state, &op)
        .await
        .unwrap_err();
    assert!(err.contains("timed out") || err.contains("cancelled"));
    assert!(!peer.gateway.has_pending_outbound());

    let fresh = submission(form.request.clone(), "fresh-retry-op");
    super::super::ios_multiplex::popup_op(&state, &fresh)
        .await
        .unwrap();
    assert!(peer.gateway.has_pending_outbound());
}

// ------------------------------------------------------------------ remote task creation

fn create_task(op_id: &str, client_msg_id: &str, origin: &str) -> DesktopOp {
    DesktopOp::TargetTask {
        target_host: origin.into(),
        op_id: op_id.into(),
        generation: 1,
        operation: crate::ipc::TaskOp::Create {
            body: Box::new(wire::TaskCreate {
                files: vec![],
                skills: vec![],
                speed: None,
                allow_max: false,
                client_msg_id: client_msg_id.into(),
                workspace_id: "workspace".into(),
                agent_kind: "claude".into(),
                permission: "default".into(),
                todo_id: None,
                text: "do it".into(),
                model: None,
                effort: None,
                mark: None,
            }),
        },
    }
}

/// The next event of a desktop control stream, `None` when it stays quiet for a (virtual) second.
async fn next_desktop_event<R: tokio::io::AsyncBufRead + Unpin>(
    events: &mut crate::ipc::MessageReader<R>,
) -> Option<DesktopEvent> {
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        events.read::<crate::ipc::ServerMsg>(),
    )
    .await;
    match read {
        Ok(Ok(Some(crate::ipc::ServerMsg::DesktopV7(event)))) => Some(*event),
        Ok(other) => panic!("unexpected read {other:?}"),
        Err(_) => None,
    }
}

#[tokio::test(start_paused = true)]
async fn a_create_nobody_answered_is_told_to_its_asker_and_can_be_asked_again() {
    let net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin_id = net.nodes["origin"].mac_id.clone();
    let peer = &net.nodes["desktop"];
    let state = super::super::test_state(peer.dir.path());
    state.draining.store(false, Ordering::SeqCst);
    state.config.lock().unwrap().channels.ios = testkit::test_config();
    reconcile_ios_gateway(&state, |_, _| Arc::new(peer.gateway.clone()))
        .await
        .unwrap();
    state.remote.connection(&origin_id, true);
    // The origin does not answer, so the create stays in the outbox of this Mac.
    net.offline("origin");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    // One control stream of the desktop, which the console and the new-task form of a window share.
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (server_read, server_write) = tokio::io::split(server);
    let (client_read, mut client_write) = tokio::io::split(client);
    let connection = tokio::spawn({
        let state = state.clone();
        let first = create_task("first", "message", &origin_id);
        async move {
            super::super::ios_multiplex::desktop_connection(
                &state,
                first,
                Box::new(tokio::io::BufReader::new(server_read)),
                Box::new(server_write),
            )
            .await
        }
    });
    let mut events = crate::ipc::MessageReader::new(tokio::io::BufReader::new(client_read));

    // The create is queued: nothing is said until it is answered or fails.
    assert!(next_desktop_event(&mut events).await.is_none());
    assert!(peer.gateway.has_pending_outbound());

    // The outbox gave up waiting, and says so under the id the origin knows the create by.
    super::super::ios_multiplex::error(&state, &origin_id, "message", "timeout");
    assert!(matches!(
        next_desktop_event(&mut events).await,
        Some(DesktopEvent::OperationError { op_id, error, .. })
            if op_id == "first" && error == "timeout"
    ));

    // The same create asked again is accepted, though the outbox reports no second timeout for it,
    // and so is a third ask when the second one gave up without any word.
    for asker in ["second", "third"] {
        let op = create_task(asker, "message", &origin_id);
        crate::ipc::write_msg(
            &mut client_write,
            &crate::ipc::ClientMsg::DesktopV7(Box::new(op)),
        )
        .await
        .unwrap();
        assert!(
            next_desktop_event(&mut events).await.is_none(),
            "{asker} is accepted"
        );
    }
    assert!(peer.gateway.has_pending_outbound(), "still one create");

    // The one durable create is answered to whoever asked last.
    host(&state).on_remote_task_result(RemoteReply {
        origin: &origin_id,
        message_type: wire::t::TASK_STATUS,
        body: &json!({"clientMsgId": "message", "stage": "launched", "agentKey": "claude:session"}),
    });
    assert!(matches!(
        next_desktop_event(&mut events).await,
        Some(DesktopEvent::TargetTaskResult { op_id, body, .. })
            if op_id == "third" && body["agentKey"] == "claude:session"
    ));

    drop(client_write);
    drop(events);
    connection.await.unwrap();
}

// ------------------------------------------------------------------ remote requests in the history

/// A remote request that was put in front of the user, the only kind that leaves a history entry.
fn shown_mirror(
    state: &Arc<ServerState>,
    peer: &str,
    id: &str,
) -> Arc<crate::daemon::request::RemoteEntry> {
    let entry = open_mirror(state, peer, id);
    entry.shown.store(true, Ordering::SeqCst);
    entry
}

fn ended(id: &str, how: &str, won: bool, by: Option<&str>) -> wire::ResolvedOutcome {
    wire::ResolvedOutcome {
        this_desktop_won: Some(won),
        id: id.into(),
        how: how.into(),
        by: by.map(str::to_owned),
        cancel_reason: None,
        resolved_at_ms: now_ms() as i64,
    }
}

/// Runs in a child process with a home of its own: these tests write the history file.
#[cfg(unix)]
#[tokio::test]
async fn a_remote_request_the_user_was_shown_is_kept_when_another_device_answers() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "a_remote_request_the_user_was_shown_is_kept_when_another_device_answers",
        );
        return;
    }
    testutil::throwaway_home();
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().general.history_limit = 50;
    let h = host(&state);
    shown_mirror(&state, "a", "r1");
    let outcome = ended("r1", "answeredElsewhere", false, Some("iPhone 15"));
    h.on_remote_resolved("a", &outcome);

    let kept = crate::history::entry_by_id("mac:a:r1").expect("the request is in the history");
    assert_eq!(kept.project, "mac:a:/tmp/proj");
    assert_eq!(kept.agent_kind.as_deref(), Some("claude"));
    assert_eq!(kept.agent_session_id.as_deref(), Some("shared"));
    assert_eq!(kept.message.text, "Pick a deployment strategy");
    assert_eq!(kept.questions.len(), 2);
    let remote = kept.remote.expect("it is marked as another Mac's");
    assert_eq!(remote.host_id, "a");
    assert_eq!(
        remote.outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(remote.by.as_deref(), Some("iPhone 15"));

    // Hearing the same outcome again, as a reconnecting origin replays it, adds nothing.
    h.on_remote_resolved("a", &outcome);
    assert_eq!(crate::history::count(), 1);
    // No Agent of this Mac got a reply to it.
    assert_eq!(
        crate::history::recent_sends_for_session("claude", "shared", 5).total,
        0
    );
    assert!(!crate::history::has_agent_origin());
}

#[cfg(unix)]
#[tokio::test]
async fn a_remote_request_this_mac_won_is_kept_with_the_answer_it_sent() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "a_remote_request_this_mac_won_is_kept_with_the_answer_it_sent",
        );
        return;
    }
    testutil::throwaway_home();
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().general.history_limit = 50;
    let h = host(&state);
    // The origin's reply to the answer arrives before it reports the request ended.
    let accepted = shown_mirror(&state, "origin", "r2");
    let op = submission(accepted.request.clone(), "answer-1");
    super::super::ios_multiplex::persist_submission(&state, &op, "origin", "answer-1", async {
        Ok(())
    })
    .await
    .unwrap();
    h.on_remote_submit_ack(RemoteReply {
        origin: "origin",
        message_type: wire::t::ANSWER_ACK,
        body: &json!({"requestId":"r2","clientMsgId":"answer-1","status":"accepted"}),
    });
    h.on_remote_resolved("origin", &ended("r2", "answered", true, None));
    // And the other way round: the report comes while the answer still waits for its reply.
    let waiting = shown_mirror(&state, "origin", "r3");
    let op = submission(waiting.request.clone(), "answer-2");
    super::super::ios_multiplex::persist_submission(&state, &op, "origin", "answer-2", async {
        Ok(())
    })
    .await
    .unwrap();
    h.on_remote_resolved("origin", &ended("r3", "answered", true, None));

    for id in ["mac:origin:r2", "mac:origin:r3"] {
        let kept = crate::history::entry_by_id(id).unwrap_or_else(|| panic!("{id} is kept"));
        assert_eq!(kept.action, ChannelAction::Send, "{id}");
        assert_eq!(kept.channel, "popup", "{id}");
        assert_eq!(kept.answers[0].user_input.as_deref(), Some("yes"), "{id}");
        assert_eq!(
            kept.remote.unwrap().outcome,
            crate::history::RemoteOutcome::Answered,
            "{id}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_remote_request_nobody_saw_or_whose_pairing_ended_is_not_kept() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "a_remote_request_nobody_saw_or_whose_pairing_ended_is_not_kept",
        );
        return;
    }
    testutil::throwaway_home();
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let h = host(&state);
    // The history is off.
    state.config.lock().unwrap().general.history_limit = 0;
    shown_mirror(&state, "a", "off");
    h.on_remote_resolved("a", &ended("off", "answeredElsewhere", false, None));
    // The request never reached the popup UI of this Mac.
    state.config.lock().unwrap().general.history_limit = 50;
    open_mirror(&state, "a", "unseen");
    h.on_remote_resolved("a", &ended("unseen", "answeredElsewhere", false, None));
    // The Mac that asked it was unpaired.
    shown_mirror(&state, "gone", "unpaired");
    h.on_remote_unpaired("gone");
    assert_eq!(crate::history::count(), 0);
    // The same setup does record a request that was shown while the history is on.
    shown_mirror(&state, "a", "seen");
    h.on_remote_resolved("a", &ended("seen", "expired", false, None));
    assert_eq!(crate::history::count(), 1);
    assert!(crate::history::entry_by_id("mac:a:seen").is_some());
}

fn shown_note_mirror(
    state: &Arc<ServerState>,
    peer: &str,
    id: &str,
) -> Arc<crate::daemon::request::RemoteEntry> {
    let entry = shown_mirror(state, peer, id);
    let mut mirror = entry.mirror.lock().unwrap();
    mirror.summary.popup_kind = Some("note".into());
    mirror.summary.created_at = 1_700_000_000_000;
    mirror.summary.preview = "Build finished cleanly".into();
    let view = mirror.view.as_mut().unwrap();
    view.popup_kind = Some("note".into());
    let ask = view.ask.as_mut().unwrap();
    ask.r#async = true;
    ask.message.text = "Build finished cleanly".into();
    drop(mirror);
    entry
}

#[cfg(unix)]
#[tokio::test]
async fn a_shown_remote_note_settled_elsewhere_is_kept_while_unhandled_notes_are_dropped() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "a_shown_remote_note_settled_elsewhere_is_kept_while_unhandled_notes_are_dropped",
        );
        return;
    }
    testutil::throwaway_home();
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().general.history_limit = 50;
    let h = host(&state);

    // Note acknowledged on iPhone (e.g. note.ackBatch) -> peer receives answeredElsewhere.
    shown_note_mirror(&state, "a", "n-phone");
    let phone_ack = ended("n-phone", "answeredElsewhere", false, Some("iPhone 15"));
    h.on_remote_resolved("a", &phone_ack);

    let kept = crate::history::entry_by_id("mac:a:n-phone")
        .expect("a shown remote note settled elsewhere must be persisted in peer history");
    assert!(kept.r#async);
    assert!(!crate::history::is_own(&kept));
    assert_eq!(kept.project, "mac:a:/tmp/proj");
    assert_eq!(kept.agent_kind.as_deref(), Some("claude"));
    assert_eq!(kept.agent_session_id.as_deref(), Some("shared"));
    assert_eq!(kept.asked_at_ms, Some(1_700_000_000_000));
    assert_eq!(kept.message.text, "Build finished cleanly");
    let remote = kept.remote.as_ref().expect("marked as remote");
    assert_eq!(
        remote.outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(remote.by.as_deref(), Some("iPhone 15"));

    // Replay after reconnect must dedupe cleanly.
    h.on_remote_resolved("a", &phone_ack);
    assert_eq!(crate::history::count(), 1);

    // Genuinely cancelled / expired remote notes stay omitted from peer history.
    shown_note_mirror(&state, "a", "n-cancelled");
    h.on_remote_resolved("a", &ended("n-cancelled", "cancelled", false, None));
    shown_note_mirror(&state, "a", "n-expired");
    h.on_remote_resolved("a", &ended("n-expired", "expired", false, None));
    assert_eq!(crate::history::count(), 1);
    assert!(crate::history::entry_by_id("mac:a:n-cancelled").is_none());
    assert!(crate::history::entry_by_id("mac:a:n-expired").is_none());

    // Local own-only lookups must still exclude remote notes.
    assert_eq!(
        crate::history::recent_sends_for_session("claude", "shared", 5).total,
        0
    );
    assert!(!crate::history::has_agent_origin());
}
