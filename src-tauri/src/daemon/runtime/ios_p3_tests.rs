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
    state.config.lock().unwrap().general.history_limit = Some(50);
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
    state.config.lock().unwrap().general.history_limit = Some(50);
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
    state.config.lock().unwrap().general.history_limit = Some(0);
    shown_mirror(&state, "a", "off");
    h.on_remote_resolved("a", &ended("off", "answeredElsewhere", false, None));
    // The request never reached the popup UI of this Mac.
    state.config.lock().unwrap().general.history_limit = Some(50);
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

fn note_mirror(
    state: &Arc<ServerState>,
    peer: &str,
    id: &str,
) -> Arc<crate::daemon::request::RemoteEntry> {
    let entry = open_mirror(state, peer, id);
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

fn shown_note_mirror(
    state: &Arc<ServerState>,
    peer: &str,
    id: &str,
) -> Arc<crate::daemon::request::RemoteEntry> {
    let entry = note_mirror(state, peer, id);
    entry.shown.store(true, Ordering::SeqCst);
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
    state.config.lock().unwrap().general.history_limit = Some(50);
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

fn handoff_restore(
    dir: &std::path::Path,
    previous: &Arc<ServerState>,
) -> (serde_json::Value, Arc<ServerState>) {
    let path = dir.join("handoff.sqlite3");
    let checkpoint = previous.remote.checkpoint(previous);
    let before = serde_json::to_value(&checkpoint).unwrap();
    crate::daemon::recovery::Store::open(&path)
        .unwrap()
        .set_metadata("multiplex_checkpoint", &checkpoint)
        .unwrap();
    let mut successor = super::super::test_state(dir);
    {
        let mut cfg = successor.config.lock().unwrap();
        cfg.channels.popup.enabled = false;
        cfg.general.history_limit = previous.config_snapshot().general.history_limit;
    }
    let runtime = super::super::live_update::Runtime::open_at(&path, &successor.registry).unwrap();
    Arc::get_mut(&mut successor).unwrap().recovery = Some(runtime);
    (before, successor)
}

#[tokio::test]
async fn legacy_multiplex_checkpoint_without_shown_forms_restores_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let entry = open_mirror(&state, "origin", "legacy-held");
    entry.held.store(true, Ordering::SeqCst);
    entry.shown.store(true, Ordering::SeqCst);
    let op = submission(entry.request.clone(), "legacy-op");
    super::super::ios_multiplex::persist_submission(&state, &op, "origin", "legacy-op", async {
        Ok(())
    })
    .await
    .unwrap();

    // Simulate an older binary checkpoint that lacks additive shown/accepted fields.
    let mut legacy = serde_json::to_value(state.remote.checkpoint(&state)).unwrap();
    let obj = legacy.as_object_mut().unwrap();
    obj.remove("shown_forms");
    obj.remove("accepted_answers");
    assert!(obj.get("shown_forms").is_none());
    assert!(obj.get("accepted_answers").is_none());

    let path = dir.path().join("legacy.sqlite3");
    crate::daemon::recovery::Store::open(&path)
        .unwrap()
        .set_metadata("multiplex_checkpoint", &legacy)
        .unwrap();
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

    let restored = successor
        .registry
        .remote_by_origin("origin", "legacy-held")
        .expect("legacy mirror restored");
    assert!(restored.held.load(Ordering::SeqCst));
    assert!(!restored.shown.load(Ordering::SeqCst));
    assert_eq!(entry.show().draft_key, restored.show().draft_key);
    assert!(!super::super::replacement_drain_ready(&successor));

    // An orphan entry in shown_forms without a matching mirror must not leak into retained or busy.
    let orphan = json!({
        "version": 1,
        "generation": 0,
        "mirrors": [],
        "held_forms": [],
        "shown_forms": [{
            "uiKey": "remote/orphan",
            "targetHost": "origin",
            "originRequestId": "gone"
        }],
        "draft_bindings": {},
        "pending_submissions": {}
    });
    let orphan_path = dir.path().join("orphan.sqlite3");
    crate::daemon::recovery::Store::open(&orphan_path)
        .unwrap()
        .set_metadata("multiplex_checkpoint", &orphan)
        .unwrap();
    let mut orphan_successor = super::super::test_state(dir.path());
    let orphan_rt =
        super::super::live_update::Runtime::open_at(&orphan_path, &orphan_successor.registry)
            .unwrap();
    Arc::get_mut(&mut orphan_successor).unwrap().recovery = Some(orphan_rt.clone());
    orphan_rt.restore(&orphan_successor).await.unwrap();
    assert!(host(&orphan_successor).remote_held_ids("origin").is_empty());
    assert!(super::super::replacement_drain_ready(&orphan_successor));
}

#[cfg(unix)]
#[tokio::test]
async fn checkpoint_restore_preserves_shown_asks_and_notes_across_live_update() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "checkpoint_restore_preserves_shown_asks_and_notes_across_live_update",
        );
        return;
    }
    testutil::throwaway_home();
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().general.history_limit = Some(50);

    // 1. Held + shown regular ask.
    let ask_held_shown = shown_mirror(&state, "origin", "ask-held-shown");
    ask_held_shown.held.store(true, Ordering::SeqCst);

    // 2. Locally dismissed (held = false) + shown regular ask.
    let ask_closed_shown = shown_mirror(&state, "origin", "ask-closed-shown");
    ask_closed_shown.held.store(true, Ordering::SeqCst);
    super::super::ios_multiplex::popup_op(
        &state,
        &DesktopOp::PopupClosed {
            request: ask_closed_shown.request.clone(),
        },
    )
    .await
    .unwrap();
    assert!(!ask_closed_shown.held.load(Ordering::SeqCst));
    assert!(ask_closed_shown.shown.load(Ordering::SeqCst));

    // 3. Held + shown remote --no-reply note (will settle elsewhere on iPhone).
    let note_held_shown = shown_note_mirror(&state, "origin", "note-held-shown");
    note_held_shown.held.store(true, Ordering::SeqCst);

    // 4. Locally dismissed + shown remote --no-reply note (will settle on Origin popup).
    let note_closed_shown = shown_note_mirror(&state, "origin", "note-closed-shown");
    note_closed_shown.held.store(true, Ordering::SeqCst);
    super::super::ios_multiplex::popup_op(
        &state,
        &DesktopOp::PopupClosed {
            request: note_closed_shown.request.clone(),
        },
    )
    .await
    .unwrap();

    // 5. Held + shown remote --no-reply note that will be cancelled (must stay dropped).
    let note_cancelled = shown_note_mirror(&state, "origin", "note-cancelled");
    note_cancelled.held.store(true, Ordering::SeqCst);

    // 6. Held + unseen regular ask and note (persistent inbox unread items; must stay dropped).
    let ask_unseen = open_mirror(&state, "origin", "ask-unseen");
    ask_unseen.held.store(true, Ordering::SeqCst);
    let note_unseen = note_mirror(&state, "origin", "note-unseen");
    note_unseen.held.store(true, Ordering::SeqCst);

    let (before, successor) = handoff_restore(dir.path(), &state);
    drop(state);
    successor
        .recovery
        .as_ref()
        .unwrap()
        .restore(&successor)
        .await
        .unwrap();

    // Exact flag restoration across live update.
    for (id, expected_held, expected_shown) in [
        ("ask-held-shown", true, true),
        ("ask-closed-shown", false, true),
        ("note-held-shown", true, true),
        ("note-closed-shown", false, true),
        ("note-cancelled", true, true),
        ("ask-unseen", true, false),
        ("note-unseen", true, false),
    ] {
        let restored = successor
            .registry
            .remote_by_origin("origin", id)
            .unwrap_or_else(|| panic!("missing restored mirror {id}"));
        assert_eq!(
            restored.held.load(Ordering::SeqCst),
            expected_held,
            "{id} held mismatch"
        );
        assert_eq!(
            restored.shown.load(Ordering::SeqCst),
            expected_shown,
            "{id} shown mismatch"
        );
    }

    // Round-trip checkpoint stability.
    assert_eq!(
        before,
        serde_json::to_value(successor.remote.checkpoint(&successor)).unwrap()
    );

    // Locally dismissed mirrors must not open phantom popups even when PendingSnapshot arrives.
    let h = host(&successor);
    let closed_summary = successor
        .registry
        .remote_by_origin("origin", "ask-closed-shown")
        .unwrap()
        .mirror
        .lock()
        .unwrap()
        .summary
        .clone();
    assert!(!h.on_remote_upsert("origin", &closed_summary, true));
    let still_closed = successor
        .registry
        .remote_by_origin("origin", "ask-closed-shown")
        .unwrap();
    assert!(!still_closed.held.load(Ordering::SeqCst));
    assert!(still_closed.shown.load(Ordering::SeqCst));
    assert!(successor
        .popup_inbox
        .lock()
        .unwrap()
        .get(&still_closed.request.ui_key)
        .is_none());

    // Settle all seven items after restore.
    let ask_elsewhere = ended(
        "ask-held-shown",
        "answeredElsewhere",
        false,
        Some("iPhone 15"),
    );
    h.on_remote_resolved("origin", &ask_elsewhere);
    h.on_remote_resolved(
        "origin",
        &ended(
            "ask-closed-shown",
            "answeredElsewhere",
            false,
            Some("Studio Mac"),
        ),
    );
    let note_elsewhere = ended(
        "note-held-shown",
        "answeredElsewhere",
        false,
        Some("iPhone 15"),
    );
    h.on_remote_resolved("origin", &note_elsewhere);
    h.on_remote_resolved(
        "origin",
        &ended("note-closed-shown", "answered", false, None),
    );
    h.on_remote_resolved("origin", &ended("note-cancelled", "cancelled", false, None));
    h.on_remote_resolved(
        "origin",
        &ended("ask-unseen", "answeredElsewhere", false, Some("iPhone 15")),
    );
    h.on_remote_resolved(
        "origin",
        &ended("note-unseen", "answeredElsewhere", false, Some("iPhone 15")),
    );

    // Duplicate resolution replays must not create duplicate history entries.
    h.on_remote_resolved("origin", &ask_elsewhere);
    h.on_remote_resolved("origin", &note_elsewhere);

    assert_eq!(crate::history::count(), 4);

    let kept_ask = crate::history::entry_by_id("mac:origin:ask-held-shown")
        .expect("shown held ask preserved in history");
    assert!(!kept_ask.r#async);
    assert_eq!(
        kept_ask.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(
        kept_ask.remote.as_ref().unwrap().by.as_deref(),
        Some("iPhone 15")
    );

    let kept_closed_ask = crate::history::entry_by_id("mac:origin:ask-closed-shown")
        .expect("shown closed ask preserved in history");
    assert_eq!(
        kept_closed_ask.remote.as_ref().unwrap().by.as_deref(),
        Some("Studio Mac")
    );

    let kept_note = crate::history::entry_by_id("mac:origin:note-held-shown")
        .expect("shown held note settled elsewhere preserved in history");
    assert!(kept_note.r#async);
    assert_eq!(kept_note.message.text, "Build finished cleanly");
    assert_eq!(
        kept_note.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(
        kept_note.remote.as_ref().unwrap().by.as_deref(),
        Some("iPhone 15")
    );

    let kept_closed_note = crate::history::entry_by_id("mac:origin:note-closed-shown")
        .expect("shown closed note settled on origin preserved in history");
    assert!(kept_closed_note.r#async);
    assert_eq!(
        kept_closed_note.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(kept_closed_note.remote.as_ref().unwrap().by, None);

    assert!(crate::history::entry_by_id("mac:origin:note-cancelled").is_none());
    assert!(crate::history::entry_by_id("mac:origin:ask-unseen").is_none());
    assert!(crate::history::entry_by_id("mac:origin:note-unseen").is_none());
    assert_eq!(
        crate::history::recent_sends_for_session("claude", "shared", 5).total,
        0
    );
    assert!(!crate::history::has_agent_origin());
}

#[cfg(unix)]
#[tokio::test]
async fn checkpoint_restore_preserves_accepted_answer_and_post_restore_reply() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "checkpoint_restore_preserves_accepted_answer_and_post_restore_reply",
        );
        return;
    }
    testutil::throwaway_home();
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().general.history_limit = Some(50);
    let h_before = host(&state);

    // 1. Answer accepted before live update, REQUEST_RESOLVED arrives after restore.
    let accepted_ask = shown_mirror(&state, "origin", "ask-accepted");
    let answer_op = DesktopOp::PopupAnswer {
        request: accepted_ask.request.clone(),
        submission: serde_json::from_value(json!({
            "requestId": "ask-accepted",
            "clientMsgId": "op-accepted",
            "action": "send",
            "answers": [{"q": 0, "sel": [1], "text": "ship it"}]
        }))
        .unwrap(),
    };
    super::super::ios_multiplex::persist_submission(
        &state,
        &answer_op,
        "origin",
        "op-accepted",
        async { Ok(()) },
    )
    .await
    .unwrap();
    h_before.on_remote_submit_ack(RemoteReply {
        origin: "origin",
        message_type: wire::t::ANSWER_ACK,
        body: &json!({"requestId": "ask-accepted", "clientMsgId": "op-accepted", "status": "accepted"}),
    });

    // 2. Local cancel on a remote note accepted before live update must not be misrecorded as Send.
    let cancelled_note = shown_note_mirror(&state, "origin", "note-cancel-accepted");
    let cancel_op = DesktopOp::PopupAnswer {
        request: cancelled_note.request.clone(),
        submission: serde_json::from_value(json!({
            "requestId": "note-cancel-accepted",
            "clientMsgId": "op-cancel-note",
            "action": "cancel"
        }))
        .unwrap(),
    };
    super::super::ios_multiplex::persist_submission(
        &state,
        &cancel_op,
        "origin",
        "op-cancel-note",
        async { Ok(()) },
    )
    .await
    .unwrap();
    h_before.on_remote_submit_ack(RemoteReply {
        origin: "origin",
        message_type: wire::t::ANSWER_ACK,
        body: &json!({"requestId": "note-cancel-accepted", "clientMsgId": "op-cancel-note", "status": "accepted"}),
    });

    // 3. Shown ask answered by the user AFTER restore (following snapshot upsert).
    let after_ask = shown_mirror(&state, "origin", "ask-after");
    after_ask.held.store(true, Ordering::SeqCst);

    let (before, successor) = handoff_restore(dir.path(), &state);
    drop(state);
    successor
        .recovery
        .as_ref()
        .unwrap()
        .restore(&successor)
        .await
        .unwrap();

    let h = host(&successor);
    let after_restore = serde_json::to_value(successor.remote.checkpoint(&successor)).unwrap();
    h.on_remote_resolved("origin", &ended("ask-accepted", "answered", true, None));
    h.on_remote_resolved(
        "origin",
        &ended("note-cancel-accepted", "answered", true, None),
    );

    let restored_after = successor
        .registry
        .remote_by_origin("origin", "ask-after")
        .unwrap();
    let after_summary = restored_after.mirror.lock().unwrap().summary.clone();
    h.on_remote_upsert("origin", &after_summary, true);
    assert!(restored_after.shown.load(Ordering::SeqCst));
    let after_op = submission(restored_after.request.clone(), "op-after");
    super::super::ios_multiplex::persist_submission(
        &successor,
        &after_op,
        "origin",
        "op-after",
        async { Ok(()) },
    )
    .await
    .unwrap();
    h.on_remote_submit_ack(RemoteReply {
        origin: "origin",
        message_type: wire::t::ANSWER_ACK,
        body: &json!({"requestId": "ask-after", "clientMsgId": "op-after", "status": "accepted"}),
    });
    h.on_remote_resolved("origin", &ended("ask-after", "answered", true, None));

    assert_eq!(crate::history::count(), 2);
    let kept_accepted = crate::history::entry_by_id("mac:origin:ask-accepted")
        .expect("ask accepted before live update preserved with its answer");
    assert_eq!(kept_accepted.action, ChannelAction::Send);
    assert_eq!(kept_accepted.channel, "popup");
    assert_eq!(kept_accepted.answers[0].selected_options, ["production"]);
    assert_eq!(
        kept_accepted.answers[0].user_input.as_deref(),
        Some("ship it")
    );
    assert_eq!(
        kept_accepted.remote.unwrap().outcome,
        crate::history::RemoteOutcome::Answered
    );

    assert!(
        crate::history::entry_by_id("mac:origin:note-cancel-accepted").is_none(),
        "a remote note cancelled locally before live update must stay omitted"
    );

    let kept_after = crate::history::entry_by_id("mac:origin:ask-after")
        .expect("ask answered after restore preserved with its answer");
    assert_eq!(kept_after.action, ChannelAction::Send);
    assert_eq!(kept_after.answers[0].user_input.as_deref(), Some("yes"));
    assert_eq!(
        kept_after.remote.unwrap().outcome,
        crate::history::RemoteOutcome::Answered
    );
    assert_eq!(before, after_restore);
}

struct ClockedDaemonHost {
    inner: DaemonHost,
    start: tokio::time::Instant,
}

#[async_trait::async_trait]
impl Host for ClockedDaemonHost {
    fn now_ms(&self) -> i64 {
        testkit::BASE_MS + self.start.elapsed().as_millis() as i64
    }
    fn mac_idle_secs(&self) -> Option<u64> {
        Some(0)
    }
    fn mac_name(&self) -> String {
        self.inner.mac_name()
    }
    fn caps(&self) -> wire::Caps {
        self.inner.caps()
    }
    fn note_reply_mode(&self, request_id: &str) -> Option<crate::models::ReplyMode> {
        self.inner.note_reply_mode(request_id)
    }
    async fn route_note_reply(
        &self,
        request_id: &str,
        result: &crate::models::ChannelResult,
        wake: bool,
    ) -> Result<Option<crate::history::NoteReply>, String> {
        self.inner.route_note_reply(request_id, result, wake).await
    }
    fn slot(&self) -> wire::SlotInfo {
        self.inner.slot()
    }
    fn remote_held_ids(&self, origin: &str) -> Vec<String> {
        self.inner.remote_held_ids(origin)
    }
    fn on_remote_upsert(
        &self,
        origin: &str,
        summary: &wire::RequestSummary,
        from_snapshot: bool,
    ) -> bool {
        self.inner.on_remote_upsert(origin, summary, from_snapshot)
    }
    fn on_remote_hello(&self, peer: &crate::ios::multiplex::store::MacPeer, ack: &wire::HelloAck) {
        self.inner.on_remote_hello(peer, ack);
    }
    fn on_remote_body_ready(&self, origin: &str, view: &wire::RequestView) {
        self.inner.on_remote_body_ready(origin, view);
    }
    fn on_remote_resolved(&self, origin: &str, outcome: &wire::ResolvedOutcome) {
        self.inner.on_remote_resolved(origin, outcome);
    }
    fn on_remote_submit_ack(&self, reply: RemoteReply<'_>) {
        self.inner.on_remote_submit_ack(reply);
    }
    fn on_remote_connection(&self, origin: &str, online: bool) {
        self.inner.on_remote_connection(origin, online);
    }
    fn on_remote_unpaired(&self, origin: &str) {
        self.inner.on_remote_unpaired(origin);
    }
    fn on_remote_error(&self, origin: &str, op: &str, reason: &str) {
        self.inner.on_remote_error(origin, op, reason);
    }
}

#[cfg(unix)]
fn run_in_child_with_display(module_path: &str, name: &str) {
    #[cfg(not(target_os = "linux"))]
    {
        crate::onboarding::testutil::run_in_child(module_path, name);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let wayland = home.join("wayland-0");
        let _display = std::os::unix::net::UnixListener::bind(&wayland).unwrap();
        let state = home.join("state");
        std::fs::create_dir(&state).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        let relative = module_path
            .split_once("::")
            .map_or(module_path, |(_, rest)| rest);
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{relative}::{name}"), "--nocapture"])
            .env("ASKHUMAN_TEST_ONBOARDING_CHILD", "1")
            .env("HOME", &home)
            .env("WAYLAND_DISPLAY", &wayland)
            .env_remove("CODEX_HOME")
            .env_remove(crate::development::session::PROFILE_ENV)
            .env_remove(crate::development::workbench::WINDOW_ENV)
            .env(
                crate::development::routing::TARGET_ENV,
                crate::development::testkit::isolated_target_json(&state),
            )
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "child `{relative}::{name}` failed\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("running 1 test"),
            "child did not run exactly the requested test `{relative}::{name}`"
        );
    }
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn live_update_handoff_reconciles_shown_note_and_ask_settled_during_suspension() {
    use crate::ios::gateway::requests::{DeliverRequest, Resolution, Sink};
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "live_update_handoff_reconciles_shown_note_and_ask_settled_during_suspension",
        );
        return;
    }
    testutil::throwaway_home();

    let clock_start = tokio::time::Instant::now();
    let mut net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin_id = net.nodes["origin"].mac_id.clone();

    // Stand up a real DaemonHost-backed gateway on the paired desktop peer using the virtual clock.
    let desktop_fixture = net.nodes.remove("desktop").unwrap();
    desktop_fixture.gateway.suspend().await.unwrap();
    let desktop_dir = desktop_fixture.dir;
    let broker = desktop_fixture.broker;

    let attach_persistent_popup_host = |daemon_state: &Arc<ServerState>| {
        let (popup_tx, popup_rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut inbox = daemon_state.popup_inbox.lock().unwrap();
            let lease = inbox.start().unwrap();
            inbox
                .connect_protocol(&lease.token, popup_tx, crate::ipc::PROTOCOL_VERSION)
                .unwrap();
            inbox.set_effective_persistent(true);
        }
        popup_rx
    };

    let state = super::super::test_state(desktop_dir.path());
    state.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let _popup_rx1 = attach_persistent_popup_host(&state);
    let gw1 = reconcile_ios_gateway(&state, |st, _| {
        start_clocked_daemon_gateway(desktop_dir.path(), &broker, st, clock_start)
    })
    .await
    .unwrap();
    wait_peer_ready(&gw1, &origin_id).await;

    // Deliver two remote --no-reply notes and one regular remote ask from origin.
    let make_note = |id: &str, text: &str| {
        let (ask, mut view) = testkit::sample_ask(id);
        let mut note = (*ask).clone();
        note.r#async = true;
        note.message.text = text.into();
        view.popup_kind = Some("note".into());
        let ask_view = view.ask.as_mut().unwrap();
        ask_view.r#async = true;
        ask_view.message.text = text.into();
        (Arc::new(note), view)
    };
    let (note_held_ask, note_held_view) = make_note("note-settled-offline", "Deploy succeeded");
    let (note_closed_ask, note_closed_view) = make_note("note-closed-offline", "Tests passed");
    let (still_ask, still_view) = testkit::sample_ask("ask-still-pending");
    for (ask, view) in [
        (note_held_ask, note_held_view),
        (note_closed_ask, note_closed_view),
        (still_ask, still_view),
    ] {
        net.nodes["origin"].gateway.deliver(DeliverRequest {
            view,
            ask: Some(ask),
            sink: Sink::Ask(testkit::FakeAsk::new()),
            assets: vec![],
            deadline_ms: None,
        });
    }
    net.settle_until(|| {
        [
            "note-settled-offline",
            "note-closed-offline",
            "ask-still-pending",
        ]
        .iter()
        .all(|id| {
            state
                .registry
                .remote_by_origin(&origin_id, id)
                .is_some_and(|e| e.mirror.lock().unwrap().view.is_some())
        })
    })
    .await;

    // Mark all three shown via real DesktopOp::PopupSeen (persistent inbox does not auto-mark).
    let note_held = state
        .registry
        .remote_by_origin(&origin_id, "note-settled-offline")
        .unwrap();
    let note_closed = state
        .registry
        .remote_by_origin(&origin_id, "note-closed-offline")
        .unwrap();
    let ask_pending = state
        .registry
        .remote_by_origin(&origin_id, "ask-still-pending")
        .unwrap();
    for entry in [&note_held, &note_closed, &ask_pending] {
        assert!(!entry.shown.load(Ordering::SeqCst));
        super::super::ios_multiplex::popup_op(
            &state,
            &DesktopOp::PopupSeen {
                request: entry.request.clone(),
            },
        )
        .await
        .unwrap();
        assert!(entry.shown.load(Ordering::SeqCst));
    }

    // Dismiss note-closed-offline locally while keeping the other two held.
    super::super::ios_multiplex::popup_op(
        &state,
        &DesktopOp::PopupClosed {
            request: note_closed.request.clone(),
        },
    )
    .await
    .unwrap();
    assert!(!note_closed.held.load(Ordering::SeqCst));

    // Live update handoff: suspend gateway and persist multiplex_checkpoint.
    gw1.suspend().await.unwrap();
    let recovery_path = desktop_dir.path().join("recovery.sqlite3");
    let store = crate::daemon::recovery::Store::open(&recovery_path).unwrap();
    store
        .set_metadata("multiplex_checkpoint", &state.remote.checkpoint(&state))
        .unwrap();
    drop(store);
    drop(state);

    // While desktop is offline during handoff, both notes settle on other devices.
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "note-settled-offline",
            Resolution::AnsweredElsewhere("iPhone 15".into()),
        )
        .await;
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "note-closed-offline",
            Resolution::AnsweredElsewhere("Studio Mac".into()),
        )
        .await;

    // Successor daemon connects a persistent v7 popup host, restores checkpoint, and restarts gateway.
    let mut successor = super::super::test_state(desktop_dir.path());
    successor.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = successor.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let mut popup_rx = attach_persistent_popup_host(&successor);
    assert!(matches!(
        popup_rx.recv().await,
        Some(ServerMsg::PopupHostAccepted { .. })
    ));
    let runtime =
        super::super::live_update::Runtime::open_at(&recovery_path, &successor.registry).unwrap();
    Arc::get_mut(&mut successor).unwrap().recovery = Some(runtime.clone());
    runtime.restore(&successor).await.unwrap();

    // Drain initial Show frames from restore and confirm closed note was NOT re-shown.
    let mut shown_on_restore = Vec::new();
    while let Ok(msg) = popup_rx.try_recv() {
        if let ServerMsg::Show(payload) = msg {
            shown_on_restore.push(payload.request_id);
        }
    }
    assert!(shown_on_restore.contains(&note_held.request.ui_key));
    assert!(shown_on_restore.contains(&ask_pending.request.ui_key));
    assert!(
        !shown_on_restore.contains(&note_closed.request.ui_key),
        "locally closed note must not reopen as a phantom popup on restore"
    );

    let gw2 = start_clocked_daemon_gateway(desktop_dir.path(), &broker, &successor, clock_start);
    reconcile_ios_gateway(&successor, |_, _| gw2.clone())
        .await
        .unwrap();

    // Reconnect reconciles the two settled notes via InboxSnapshot/RequestOutcomeReply.
    net.settle_until(|| {
        successor
            .registry
            .remote_by_origin(&origin_id, "note-settled-offline")
            .is_none()
            && successor
                .registry
                .remote_by_origin(&origin_id, "note-closed-offline")
                .is_none()
    })
    .await;

    let mut cancelled_keys = Vec::new();
    while let Ok(msg) = popup_rx.try_recv() {
        if let ServerMsg::DesktopV7(ev) = msg {
            if let DesktopEvent::Cancel { request, .. } = *ev {
                cancelled_keys.push(request.ui_key);
            }
        }
    }
    assert!(
        cancelled_keys.contains(&note_held.request.ui_key),
        "popup host must be told to dismiss the settled held note"
    );

    let kept_held_note =
        crate::history::entry_by_id(&format!("mac:{origin_id}:note-settled-offline"))
            .expect("shown held note settled during handoff must be recorded");
    assert!(kept_held_note.r#async);
    assert_eq!(kept_held_note.message.text, "Deploy succeeded");
    assert_eq!(
        kept_held_note.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(
        kept_held_note.remote.as_ref().unwrap().by.as_deref(),
        Some("iPhone 15")
    );

    let kept_closed_note =
        crate::history::entry_by_id(&format!("mac:{origin_id}:note-closed-offline"))
            .expect("shown closed note settled during handoff must be recorded");
    assert!(kept_closed_note.r#async);
    assert_eq!(kept_closed_note.message.text, "Tests passed");
    assert_eq!(
        kept_closed_note.remote.as_ref().unwrap().by.as_deref(),
        Some("Studio Mac")
    );
    assert!(successor
        .popup_inbox
        .lock()
        .unwrap()
        .get(&note_closed.request.ui_key)
        .is_none());

    // The still-pending ask remains active with shown = true and records once it expires later.
    let restored_pending = successor
        .registry
        .remote_by_origin(&origin_id, "ask-still-pending")
        .expect("still-pending ask remains in registry");
    assert!(restored_pending.shown.load(Ordering::SeqCst));
    assert!(restored_pending.held.load(Ordering::SeqCst));

    // Late popup host reconciliation for the already-settled note must not duplicate history.
    super::super::ios_multiplex::RemoteBridge::reconcile(
        &successor,
        vec![note_held.request.clone()],
    )
    .await;
    net.settle_until(|| {
        successor
            .remote
            .held_ids(&successor.registry, &origin_id)
            .iter()
            .all(|id| id != "note-settled-offline")
    })
    .await;
    assert_eq!(crate::history::count(), 2);

    // Settling the still-pending ask after reconnect records it once.
    net.nodes["origin"]
        .gateway
        .resolve_and_wait("ask-still-pending", Resolution::Expired)
        .await;
    net.settle_until(|| {
        successor
            .registry
            .remote_by_origin(&origin_id, "ask-still-pending")
            .is_none()
    })
    .await;
    assert_eq!(crate::history::count(), 3);
    let kept_pending = crate::history::entry_by_id(&format!("mac:{origin_id}:ask-still-pending"))
        .expect("still-pending ask recorded once settled");
    assert_eq!(
        kept_pending.remote.unwrap().outcome,
        crate::history::RemoteOutcome::Expired
    );

    gw2.suspend().await.unwrap();
}

#[cfg(unix)]
fn start_clocked_daemon_gateway_with_transport(
    dir: &std::path::Path,
    broker: &crate::ios::transport::LoopbackBroker,
    daemon_state: &Arc<ServerState>,
    clock_start: tokio::time::Instant,
) -> (
    Arc<crate::ios::gateway::IosGateway>,
    Arc<crate::ios::transport::LoopbackTransport>,
    String,
) {
    let store = crate::ios::store::Store::open_with(dir.to_path_buf(), false);
    let mac_id = store.state.mac_id.clone();
    let will = crate::ios::transport::Will {
        topic: wire::topic_presence(testkit::USER, &mac_id),
        payload: serde_json::to_vec(&wire::Presence {
            u: None,
            o: 0,
            t: 0,
            r: "mac".into(),
            fg: 0,
            e: None,
        })
        .unwrap(),
        retain: true,
    };
    let id = format!("mac-{mac_id}");
    let prefix = format!("ah/{}/", testkit::USER);
    let (transport, events) = broker.connect(&id, Some(will), Some(&prefix));
    let gateway = Arc::new(crate::ios::gateway::IosGateway::start(
        crate::ios::gateway::GatewayDeps {
            host: Arc::new(ClockedDaemonHost {
                inner: host(daemon_state),
                start: clock_start,
            }),
            cfg: testkit::test_config(),
            store,
            transport: transport.clone(),
            events,
            pusher: Arc::new(testkit::FakePusher::default()),
        },
    ));
    (gateway, transport, mac_id)
}

#[cfg(unix)]
fn start_clocked_daemon_gateway(
    dir: &std::path::Path,
    broker: &crate::ios::transport::LoopbackBroker,
    daemon_state: &Arc<ServerState>,
    clock_start: tokio::time::Instant,
) -> Arc<crate::ios::gateway::IosGateway> {
    start_clocked_daemon_gateway_with_transport(dir, broker, daemon_state, clock_start).0
}

#[cfg(unix)]
fn uplink_hellos(
    broker: &crate::ios::transport::LoopbackBroker,
    origin_dir: &std::path::Path,
    desktop_mac_id: &str,
    origin_id: &str,
) -> Vec<serde_json::Value> {
    let keys = crate::ios::store::Store::open_with(origin_dir.to_path_buf(), false)
        .mesh_peer_keys(desktop_mac_id)
        .unwrap()
        .clone();
    let topic = wire::topic_up(testkit::USER, origin_id);
    broker
        .trace()
        .into_iter()
        .filter(|(t, _)| t == &topic)
        .filter_map(|(_, bytes)| {
            let frame = crate::ios::envelope::parse_frame(&bytes).ok()?;
            let opened = crate::ios::envelope::open_message(
                &keys.p2m,
                crate::ios::envelope::Scope::Topic(&topic),
                &frame,
            )
            .ok()?;
            let plain = match opened {
                crate::ios::envelope::Opened::Message(p)
                | crate::ios::envelope::Opened::Blob { head: p, .. } => p,
            };
            (plain.t == wire::t::HELLO).then_some(plain.b)
        })
        .collect()
}

#[cfg(unix)]
async fn wait_peer_offline(gateway: &crate::ios::gateway::IosGateway, origin_id: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if gateway.state().await.is_some_and(|s| {
                s.mac_peers
                    .iter()
                    .any(|p| p.peer.host_id == origin_id && !p.hello_ready)
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("peer gateway observed offline state before virtual deadline");
}

#[cfg(unix)]
async fn wait_peer_ready(gateway: &crate::ios::gateway::IosGateway, origin_id: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if gateway.state().await.is_some_and(|s| {
                s.mac_peers
                    .iter()
                    .any(|p| p.peer.host_id == origin_id && p.hello_ready)
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("peer gateway completed HELLO before virtual deadline");
    // Allow one tick so PeerActivity reaches origin before deliver().
    tokio::time::sleep(Duration::from_secs(1)).await;
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn early_handoff_restore_hydrates_shown_note_before_gateway_starts() {
    use crate::ios::gateway::requests::{DeliverRequest, Resolution, Sink};
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "early_handoff_restore_hydrates_shown_note_before_gateway_starts",
        );
        return;
    }
    testutil::throwaway_home();

    let clock_start = tokio::time::Instant::now();
    let mut net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin_id = net.nodes["origin"].mac_id.clone();
    let desktop_fixture = net.nodes.remove("desktop").unwrap();
    desktop_fixture.gateway.suspend().await.unwrap();
    let desktop_dir = desktop_fixture.dir;
    let broker = desktop_fixture.broker;

    let state = super::super::test_state(desktop_dir.path());
    state.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let (tx1, _rx1) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut inbox = state.popup_inbox.lock().unwrap();
        let lease = inbox.start().unwrap();
        inbox
            .connect_protocol(&lease.token, tx1, crate::ipc::PROTOCOL_VERSION)
            .unwrap();
        inbox.set_effective_persistent(true);
    }
    let gw1 = reconcile_ios_gateway(&state, |st, _| {
        start_clocked_daemon_gateway(desktop_dir.path(), &broker, st, clock_start)
    })
    .await
    .unwrap();
    wait_peer_ready(&gw1, &origin_id).await;

    let (ask, mut view) = testkit::sample_ask("note-early-settled");
    let mut note = (*ask).clone();
    note.r#async = true;
    note.message.text = "Early handoff note".into();
    view.popup_kind = Some("note".into());
    let ask_view = view.ask.as_mut().unwrap();
    ask_view.r#async = true;
    ask_view.message.text = "Early handoff note".into();
    net.nodes["origin"].gateway.deliver(DeliverRequest {
        view,
        ask: Some(Arc::new(note)),
        sink: Sink::Ask(testkit::FakeAsk::new()),
        assets: vec![],
        deadline_ms: None,
    });
    net.settle_until(|| {
        state
            .registry
            .remote_by_origin(&origin_id, "note-early-settled")
            .is_some_and(|e| e.mirror.lock().unwrap().view.is_some())
    })
    .await;
    let entry = state
        .registry
        .remote_by_origin(&origin_id, "note-early-settled")
        .unwrap();
    super::super::ios_multiplex::popup_op(
        &state,
        &DesktopOp::PopupSeen {
            request: entry.request.clone(),
        },
    )
    .await
    .unwrap();

    gw1.suspend().await.unwrap();
    let recovery_path = desktop_dir.path().join("recovery.sqlite3");
    let store = crate::daemon::recovery::Store::open(&recovery_path).unwrap();
    store
        .set_metadata("multiplex_checkpoint", &state.remote.checkpoint(&state))
        .unwrap();
    drop(store);
    drop(state);

    // Origin settles the note while the desktop daemon is restarting.
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "note-early-settled",
            Resolution::AnsweredElsewhere("iPhone 15".into()),
        )
        .await;

    // Successor runs synchronous `restore_handoff_state` BEFORE starting the gateway or full `restore`.
    let mut successor = super::super::test_state(desktop_dir.path());
    successor.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = successor.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let runtime =
        super::super::live_update::Runtime::open_at(&recovery_path, &successor.registry).unwrap();
    runtime.restore_handoff_state(&successor).unwrap();
    Arc::get_mut(&mut successor).unwrap().recovery = Some(runtime.clone());
    assert!(runtime.is_restoring());
    assert_eq!(
        host(&successor).remote_held_ids(&origin_id),
        ["note-early-settled"]
    );

    // Gateway starts and completes HELLO + InboxSnapshot BEFORE `runtime.restore()` runs.
    let gw2 = start_clocked_daemon_gateway(desktop_dir.path(), &broker, &successor, clock_start);
    reconcile_ios_gateway(&successor, |_, _| gw2.clone())
        .await
        .unwrap();
    net.settle_until(|| {
        successor
            .registry
            .remote_by_origin(&origin_id, "note-early-settled")
            .is_none()
    })
    .await;

    // Full restore completes cleanly afterwards without recreating the resolved mirror.
    runtime.restore(&successor).await.unwrap();
    assert!(successor
        .registry
        .remote_by_origin(&origin_id, "note-early-settled")
        .is_none());
    assert_eq!(crate::history::count(), 1);
    let kept = crate::history::entry_by_id(&format!("mac:{origin_id}:note-early-settled"))
        .expect("early-hydrated shown note must be recorded when resolved before full restore");
    assert!(kept.r#async);
    assert_eq!(kept.message.text, "Early handoff note");
    assert_eq!(kept.remote.unwrap().by.as_deref(), Some("iPhone 15"));

    gw2.suspend().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn gateway_first_reconnect_keeps_loading_held_form_and_buffers_cancel_for_late_adopted_host()
{
    use crate::ios::gateway::requests::{DeliverRequest, Resolution, Sink};
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "gateway_first_reconnect_keeps_loading_held_form_and_buffers_cancel_for_late_adopted_host",
        );
        return;
    }
    testutil::throwaway_home();

    let clock_start = tokio::time::Instant::now();
    let mut net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin_id = net.nodes["origin"].mac_id.clone();
    let desktop_fixture = net.nodes.remove("desktop").unwrap();
    desktop_fixture.gateway.suspend().await.unwrap();
    let desktop_dir = desktop_fixture.dir;
    let broker = desktop_fixture.broker;

    // Deliver three requests on origin: one held ask whose body has not loaded yet, one dismissed
    // shown note, and one held shown note that will settle during handoff.
    let make_note = |id: &str, text: &str| {
        let (ask, mut view) = testkit::sample_ask(id);
        let mut note = (*ask).clone();
        note.r#async = true;
        note.message.text = text.into();
        view.popup_kind = Some("note".into());
        let ask_view = view.ask.as_mut().unwrap();
        ask_view.r#async = true;
        ask_view.message.text = text.into();
        (Arc::new(note), view)
    };
    let (loading_ask, loading_view) = testkit::sample_ask("ask-loading");
    let (dismissed_ask, dismissed_view) = make_note("note-dismissed", "Dismissed note");
    let (late_cancel_ask, late_cancel_view) = make_note("note-late-cancel", "Late cancel note");
    for (ask, view) in [
        (loading_ask, loading_view),
        (dismissed_ask, dismissed_view),
        (late_cancel_ask, late_cancel_view),
    ] {
        net.nodes["origin"].gateway.deliver(DeliverRequest {
            view,
            ask: Some(ask),
            sink: Sink::Ask(testkit::FakeAsk::new()),
            assets: vec![],
            deadline_ms: None,
        });
    }

    // Build pre-handoff desktop state with a live saved popup host lease.
    let state = super::super::test_state(desktop_dir.path());
    state.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let saved_host = crate::daemon::popup_inbox::SavedHost {
        fingerprint: None,
        lease: crate::daemon::popup_inbox::Lease {
            generation: 9,
            token: "adopted-v7-token".into(),
        },
        pid: std::process::id(),
        birth: crate::daemon::recovery::process_birth(std::process::id()),
    };

    let loading_entry = open_mirror(&state, &origin_id, "ask-loading");
    loading_entry.mirror.lock().unwrap().view = None;
    loading_entry.held.store(true, Ordering::SeqCst);
    loading_entry.shown.store(true, Ordering::SeqCst);

    let dismissed_entry = shown_note_mirror(&state, &origin_id, "note-dismissed");
    dismissed_entry.held.store(false, Ordering::SeqCst);

    let late_cancel_entry = shown_note_mirror(&state, &origin_id, "note-late-cancel");
    late_cancel_entry.held.store(true, Ordering::SeqCst);

    let recovery_path = desktop_dir.path().join("recovery.sqlite3");
    let store = crate::daemon::recovery::Store::open(&recovery_path).unwrap();
    store.set_metadata("popup/host", &Some(saved_host)).unwrap();
    store
        .set_metadata("multiplex_checkpoint", &state.remote.checkpoint(&state))
        .unwrap();
    drop(store);
    drop(state);

    // Origin resolves note-late-cancel while desktop is restarting.
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "note-late-cancel",
            Resolution::AnsweredElsewhere("iPhone 15".into()),
        )
        .await;

    // Successor restores with the adopted popup host still waiting (v7_sender is None).
    let mut successor = super::super::test_state(desktop_dir.path());
    successor.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = successor.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let runtime =
        super::super::live_update::Runtime::open_at(&recovery_path, &successor.registry).unwrap();
    runtime.restore_handoff_state(&successor).unwrap();
    Arc::get_mut(&mut successor).unwrap().recovery = Some(runtime.clone());
    runtime.restore(&successor).await.unwrap();
    {
        let inbox = successor.popup_inbox.lock().unwrap();
        assert!(inbox.adopted());
        assert!(inbox.adopted_waiting().is_some());
        assert!(inbox.v7_sender().is_none());
        assert!(inbox.get(&loading_entry.request.ui_key).is_none());
    }

    // Gateway connects FIRST while the adopted popup host has not reconnected yet.
    let gw2 = start_clocked_daemon_gateway(desktop_dir.path(), &broker, &successor, clock_start);
    reconcile_ios_gateway(&successor, |_, _| gw2.clone())
        .await
        .unwrap();

    // 1. ask-loading stays admitted and receives its full body; note-late-cancel resolves and writes
    //    history; note-dismissed stays hidden (held = false).
    net.settle_until(|| {
        successor
            .registry
            .remote_by_origin(&origin_id, "ask-loading")
            .is_some_and(|e| e.mirror.lock().unwrap().view.is_some())
            && successor
                .registry
                .remote_by_origin(&origin_id, "note-late-cancel")
                .is_none()
    })
    .await;
    let restored_loading = successor
        .registry
        .remote_by_origin(&origin_id, "ask-loading")
        .unwrap();
    assert!(restored_loading.held.load(Ordering::SeqCst));
    assert!(restored_loading.shown.load(Ordering::SeqCst));
    assert!(restored_loading.mirror.lock().unwrap().view.is_some());

    let restored_dismissed = successor
        .registry
        .remote_by_origin(&origin_id, "note-dismissed")
        .unwrap();
    assert!(!restored_dismissed.held.load(Ordering::SeqCst));
    assert!(restored_dismissed.shown.load(Ordering::SeqCst));

    assert_eq!(crate::history::count(), 1);
    let kept = crate::history::entry_by_id(&format!("mac:{origin_id}:note-late-cancel"))
        .expect("resolved note recorded while adopted host waited");
    assert!(kept.r#async);
    assert_eq!(kept.remote.unwrap().by.as_deref(), Some("iPhone 15"));

    // 2. Origin/gateway goes completely offline BEFORE the adopted popup host reconnects.
    gw2.suspend().await.unwrap();
    successor.ios.invalidate();

    let (popup_tx, mut popup_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut inbox = successor.popup_inbox.lock().unwrap();
        inbox
            .connect_protocol("adopted-v7-token", popup_tx, crate::ipc::PROTOCOL_VERSION)
            .unwrap();
    }
    assert!(matches!(
        popup_rx.recv().await,
        Some(ServerMsg::PopupHostAccepted { .. })
    ));

    // Reconcile delivers the buffered Cancel immediately even with no gateway / offline Origin,
    // without retaining stale refs or duplicating history.
    super::super::ios_multiplex::RemoteBridge::reconcile(
        &successor,
        vec![
            loading_entry.request.clone(),
            late_cancel_entry.request.clone(),
        ],
    )
    .await;
    let cancel_msg = popup_rx.try_recv().expect("buffered Cancel delivered");
    assert!(matches!(
        cancel_msg,
        ServerMsg::DesktopV7(ev)
            if matches!(
                ev.as_ref(),
                DesktopEvent::Cancel {
                    request,
                    winner,
                    how,
                    ..
                } if *request == late_cancel_entry.request
                    && winner.as_deref() == Some("iPhone 15")
                    && how == "answeredElsewhere"
            )
    ));
    assert!(
        !host(&successor)
            .remote_held_ids(&origin_id)
            .iter()
            .any(|id| id == "note-late-cancel"),
        "resolved late-cancel ref must not remain stuck in retained"
    );
    assert_eq!(crate::history::count(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn popup_seen_marks_restored_mirror_shown_even_without_gateway() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "popup_seen_marks_restored_mirror_shown_even_without_gateway",
        );
        return;
    }
    testutil::throwaway_home();

    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.config.lock().unwrap().general.history_limit = Some(50);
    let unseen_note = note_mirror(&state, "origin", "note-seen-no-gw");
    unseen_note.held.store(true, Ordering::SeqCst);
    assert!(!unseen_note.shown.load(Ordering::SeqCst));

    let (_before, successor) = handoff_restore(dir.path(), &state);
    drop(state);
    successor
        .recovery
        .as_ref()
        .unwrap()
        .restore(&successor)
        .await
        .unwrap();

    let restored = successor
        .registry
        .remote_by_origin("origin", "note-seen-no-gw")
        .unwrap();
    assert!(!restored.shown.load(Ordering::SeqCst));

    // No gateway is installed yet: PopupSeen reports the transport error but still records `shown`.
    let err = super::super::ios_multiplex::popup_op(
        &successor,
        &DesktopOp::PopupSeen {
            request: restored.request.clone(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err, "gateway unavailable");
    assert!(restored.shown.load(Ordering::SeqCst));

    host(&successor).on_remote_resolved(
        "origin",
        &ended(
            "note-seen-no-gw",
            "answeredElsewhere",
            false,
            Some("iPhone 15"),
        ),
    );
    assert_eq!(crate::history::count(), 1);
    let kept = crate::history::entry_by_id("mac:origin:note-seen-no-gw")
        .expect("note marked shown without gateway must be recorded on resolution");
    assert!(kept.r#async);
    assert_eq!(kept.remote.unwrap().by.as_deref(), Some("iPhone 15"));
}

#[cfg(unix)]
#[tokio::test]
async fn adopted_v7_reconnect_interval_preserves_loading_admission_and_avoids_stale_retained() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "adopted_v7_reconnect_interval_preserves_loading_admission_and_avoids_stale_retained",
        );
        return;
    }
    testutil::throwaway_home();

    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.channels.popup.enabled = true;
    }

    let loading = open_mirror(&state, "origin", "ask-mid-reconnect");
    loading.mirror.lock().unwrap().view = None;
    loading.held.store(true, Ordering::SeqCst);
    loading.shown.store(true, Ordering::SeqCst);

    let dismissed = shown_note_mirror(&state, "origin", "note-dismissed-mid");
    dismissed.held.store(false, Ordering::SeqCst);

    let unpaired_note = shown_note_mirror(&state, "unpaired-origin", "note-mid-unpair");
    unpaired_note.held.store(true, Ordering::SeqCst);

    let saved_host = crate::daemon::popup_inbox::SavedHost {
        fingerprint: None,
        lease: crate::daemon::popup_inbox::Lease {
            generation: 11,
            token: "mid-reconnect-v7".into(),
        },
        pid: std::process::id(),
        birth: crate::daemon::recovery::process_birth(std::process::id()),
    };
    let path = dir.path().join("mid-reconnect.sqlite3");
    let store = crate::daemon::recovery::Store::open(&path).unwrap();
    store.set_metadata("popup/host", &Some(saved_host)).unwrap();
    store
        .set_metadata("multiplex_checkpoint", &state.remote.checkpoint(&state))
        .unwrap();
    drop(store);
    drop(state);

    let mut successor = super::super::test_state(dir.path());
    successor.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = successor.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.channels.popup.enabled = true;
    }
    let runtime = super::super::live_update::Runtime::open_at(&path, &successor.registry).unwrap();
    runtime.restore_handoff_state(&successor).unwrap();
    Arc::get_mut(&mut successor).unwrap().recovery = Some(runtime.clone());
    runtime.restore(&successor).await.unwrap();

    // Authenticate adopted v7 host, stopping BEFORE `reconcile` and held-mirror enqueue run.
    let (popup_tx, mut popup_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut inbox = successor.popup_inbox.lock().unwrap();
        inbox
            .connect_protocol("mid-reconnect-v7", popup_tx, crate::ipc::PROTOCOL_VERSION)
            .unwrap();
        assert!(inbox.v7_sender().is_some());
        assert!(inbox.get(&loading.request.ui_key).is_none());
    }
    assert!(matches!(
        popup_rx.recv().await,
        Some(ServerMsg::PopupHostAccepted { .. })
    ));

    let h = host(&successor);
    // 1. Snapshot upsert during this interval must keep restored loading form admitted and keep
    //    dismissed form excluded.
    let loading_summary = loading.mirror.lock().unwrap().summary.clone();
    let dismissed_summary = dismissed.mirror.lock().unwrap().summary.clone();
    assert!(
        h.on_remote_upsert("origin", &loading_summary, true),
        "restored held loading form must remain admitted between connect_protocol and enqueue"
    );
    assert!(
        !h.on_remote_upsert("origin", &dismissed_summary, true),
        "dismissed shown form must stay excluded during reconnect interval"
    );

    // 2. Unpairing an origin between connect_protocol and reconcile emits Cancel once directly and
    //    must not resurrect a stale retained ref when reconcile runs afterwards.
    h.on_remote_unpaired("unpaired-origin");
    let first_cancel = popup_rx
        .try_recv()
        .expect("direct Cancel emitted on unpair");
    assert!(matches!(
        first_cancel,
        ServerMsg::DesktopV7(ev)
            if matches!(
                ev.as_ref(),
                DesktopEvent::Cancel {
                    request,
                    cancel_reason,
                    ..
                } if *request == unpaired_note.request
                    && cancel_reason.as_deref() == Some("unpaired")
            )
    ));

    super::super::ios_multiplex::RemoteBridge::reconcile(
        &successor,
        vec![loading.request.clone(), unpaired_note.request.clone()],
    )
    .await;
    assert!(
        popup_rx.try_recv().is_err(),
        "reconcile must not emit a duplicate Cancel for a ref already cancelled directly"
    );
    assert!(
        h.remote_held_ids("unpaired-origin").is_empty(),
        "reconcile must not resurrect a resolved ref into retained"
    );

    // Closing the remaining held loading form must leave drain unblocked.
    super::super::ios_multiplex::popup_op(
        &successor,
        &DesktopOp::PopupClosed {
            request: loading.request.clone(),
        },
    )
    .await
    .unwrap();
    assert!(super::super::replacement_drain_ready(&successor));
    assert_eq!(crate::history::count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn connected_adopted_v6_host_does_not_acknowledge_remote_requests() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "connected_adopted_v6_host_does_not_acknowledge_remote_requests",
        );
        return;
    }
    testutil::throwaway_home();

    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state.draining.store(false, Ordering::SeqCst);
    state.config.lock().unwrap().channels.popup.enabled = true;

    let saved_host = crate::daemon::popup_inbox::SavedHost {
        fingerprint: None,
        lease: crate::daemon::popup_inbox::Lease {
            generation: 4,
            token: "adopted-v6-token".into(),
        },
        pid: std::process::id(),
        birth: crate::daemon::recovery::process_birth(std::process::id()),
    };
    *state.popup_inbox.lock().unwrap() = crate::daemon::popup_inbox::Host::restore(saved_host);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut inbox = state.popup_inbox.lock().unwrap();
        inbox.connect_protocol("adopted-v6-token", tx, 6).unwrap();
        assert!(inbox.adopted());
        assert!(inbox.sender().is_some());
        assert!(inbox.v7_sender().is_none());
    }

    let (_, view) = testkit::sample_ask("v6-remote");
    let summary: wire::RequestSummary = serde_json::from_value(json!({
        "id": "v6-remote",
        "kind": "ask",
        "project": view.project,
        "agent": view.agent,
        "createdAt": 1,
        "preview": "ask",
        "contentHash": "hash",
        "size": 123
    }))
    .unwrap();
    assert!(
        !host(&state).on_remote_upsert("origin", &summary, false),
        "a connected legacy v6 host must never acknowledge remote request admission"
    );
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn dismissed_shown_ask_and_note_reconcile_after_second_disconnect_in_same_process() {
    use crate::ios::gateway::requests::{DeliverRequest, Resolution, Sink};
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "dismissed_shown_ask_and_note_reconcile_after_second_disconnect_in_same_process",
        );
        return;
    }
    testutil::throwaway_home();

    let clock_start = tokio::time::Instant::now();
    let mut net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.nodes["origin"].host.set_alert_after(120);
    net.pair("origin", "desktop").await;
    let origin_id = net.nodes["origin"].mac_id.clone();
    let origin_dir = net.nodes["origin"].dir.path().to_path_buf();

    let desktop_fixture = net.nodes.remove("desktop").unwrap();
    desktop_fixture.gateway.suspend().await.unwrap();
    let desktop_dir = desktop_fixture.dir;
    let broker = desktop_fixture.broker;

    let state = super::super::test_state(desktop_dir.path());
    state.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let (popup_tx, mut popup_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut inbox = state.popup_inbox.lock().unwrap();
        let lease = inbox.start().unwrap();
        inbox
            .connect_protocol(&lease.token, popup_tx, crate::ipc::PROTOCOL_VERSION)
            .unwrap();
        inbox.set_effective_persistent(true);
    }
    assert!(matches!(
        popup_rx.recv().await,
        Some(ServerMsg::PopupHostAccepted { .. })
    ));

    let (gw, desktop_transport, desktop_mac_id) = start_clocked_daemon_gateway_with_transport(
        desktop_dir.path(),
        &broker,
        &state,
        clock_start,
    );
    reconcile_ios_gateway(&state, |_, _| gw.clone())
        .await
        .unwrap();
    wait_peer_ready(&gw, &origin_id).await;

    let make_note = |id: &str, text: &str| {
        let (ask, mut view) = testkit::sample_ask(id);
        let mut note = (*ask).clone();
        note.r#async = true;
        note.message.text = text.into();
        view.popup_kind = Some("note".into());
        let ask_view = view.ask.as_mut().unwrap();
        ask_view.r#async = true;
        ask_view.message.text = text.into();
        (Arc::new(note), view)
    };
    let (ask_req, ask_view) = testkit::sample_ask("ask-live-dismissed");
    let (note_req, note_view) = make_note("note-live-dismissed", "Same-process dismissed note");
    let (unseen_req, unseen_view) = testkit::sample_ask("ask-live-unseen");
    for (ask, view) in [
        (ask_req, ask_view),
        (note_req, note_view),
        (unseen_req, unseen_view),
    ] {
        net.nodes["origin"].gateway.deliver(DeliverRequest {
            view,
            ask: Some(ask),
            sink: Sink::Ask(testkit::FakeAsk::new()),
            assets: vec![],
            deadline_ms: None,
        });
    }
    net.settle_until(|| {
        [
            "ask-live-dismissed",
            "note-live-dismissed",
            "ask-live-unseen",
        ]
        .iter()
        .all(|id| {
            state
                .registry
                .remote_by_origin(&origin_id, id)
                .is_some_and(|e| e.mirror.lock().unwrap().view.is_some())
        })
    })
    .await;

    let ask_entry = state
        .registry
        .remote_by_origin(&origin_id, "ask-live-dismissed")
        .unwrap();
    let note_entry = state
        .registry
        .remote_by_origin(&origin_id, "note-live-dismissed")
        .unwrap();
    let unseen_entry = state
        .registry
        .remote_by_origin(&origin_id, "ask-live-unseen")
        .unwrap();

    for entry in [&ask_entry, &note_entry] {
        super::super::ios_multiplex::popup_op(
            &state,
            &DesktopOp::PopupSeen {
                request: entry.request.clone(),
            },
        )
        .await
        .unwrap();
        assert!(entry.shown.load(Ordering::SeqCst));
    }
    assert!(!unseen_entry.shown.load(Ordering::SeqCst));

    for entry in [&ask_entry, &note_entry, &unseen_entry] {
        super::super::ios_multiplex::popup_op(
            &state,
            &DesktopOp::PopupClosed {
                request: entry.request.clone(),
            },
        )
        .await
        .unwrap();
        assert!(!entry.held.load(Ordering::SeqCst));
    }
    assert!(
        super::super::replacement_drain_ready(&state),
        "dismissed shown mirrors must not block drain readiness"
    );
    assert!(!state.remote.busy(&state.registry));
    while popup_rx.try_recv().is_ok() {}

    // Disconnect #1 (peer drops broker link) -> Reconnect #1 while all three stay pending on Origin.
    broker.drop_connection(&format!("mac-{desktop_mac_id}"));
    wait_peer_offline(&gw, &origin_id).await;
    desktop_transport.reconnect();
    wait_peer_ready(&gw, &origin_id).await;

    while let Ok(msg) = popup_rx.try_recv() {
        assert!(
            !matches!(msg, ServerMsg::Show(_)),
            "Reconnect #1 must not reopen a phantom popup for locally dismissed requests"
        );
    }
    for (id, entry) in [
        ("ask-live-dismissed", &ask_entry),
        ("note-live-dismissed", &note_entry),
        ("ask-live-unseen", &unseen_entry),
    ] {
        assert!(!entry.held.load(Ordering::SeqCst), "{id} must stay hidden");
        assert!(
            state
                .popup_inbox
                .lock()
                .unwrap()
                .get(&entry.request.ui_key)
                .is_none(),
            "{id} must not be enqueued into popup_inbox"
        );
        assert!(
            !net.nodes["origin"].gateway.has_admitted_mac_peer(id).await,
            "{id} must not be acknowledged as an admitted popup"
        );
    }
    assert!(super::super::replacement_drain_ready(&state));

    // Disconnect #2 (origin goes offline) -> Origin settles all three -> Reconnect #2.
    net.offline("origin");
    wait_peer_offline(&gw, &origin_id).await;
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "ask-live-dismissed",
            Resolution::AnsweredElsewhere("iPhone 15".into()),
        )
        .await;
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "note-live-dismissed",
            Resolution::AnsweredElsewhere("Studio Mac".into()),
        )
        .await;
    net.nodes["origin"]
        .gateway
        .resolve_and_wait("ask-live-unseen", Resolution::Expired)
        .await;
    net.nodes["origin"].transport.reconnect();
    wait_peer_ready(&gw, &origin_id).await;

    net.settle_until(|| {
        [
            "ask-live-dismissed",
            "note-live-dismissed",
            "ask-live-unseen",
        ]
        .iter()
        .all(|id| state.registry.remote_by_origin(&origin_id, id).is_none())
    })
    .await;

    while let Ok(msg) = popup_rx.try_recv() {
        assert!(
            !matches!(msg, ServerMsg::Show(_)),
            "Reconnect #2 must not reopen any phantom popup"
        );
    }
    assert_eq!(crate::history::count(), 2);

    let kept_ask = crate::history::entry_by_id(&format!("mac:{origin_id}:ask-live-dismissed"))
        .expect("dismissed shown ask must record outcome after second disconnect");
    assert!(!kept_ask.r#async);
    assert_eq!(
        kept_ask.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(
        kept_ask.remote.as_ref().unwrap().by.as_deref(),
        Some("iPhone 15")
    );

    let kept_note = crate::history::entry_by_id(&format!("mac:{origin_id}:note-live-dismissed"))
        .expect("dismissed shown --no-reply note must record outcome after second disconnect");
    assert!(kept_note.r#async);
    assert_eq!(kept_note.message.text, "Same-process dismissed note");
    assert_eq!(
        kept_note.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(
        kept_note.remote.as_ref().unwrap().by.as_deref(),
        Some("Studio Mac")
    );
    assert!(
        crate::history::entry_by_id(&format!("mac:{origin_id}:ask-live-unseen")).is_none(),
        "unseen dismissed ask must still be omitted from history"
    );

    // Clean cleanup: no tracked IDs remain and Disconnect #3 -> Reconnect #3 sends empty HELLO.
    assert!(state
        .remote
        .held_ids(&state.registry, &origin_id)
        .is_empty());
    let hellos_before_r3 = uplink_hellos(&broker, &origin_dir, &desktop_mac_id, &origin_id).len();
    broker.drop_connection(&format!("mac-{desktop_mac_id}"));
    wait_peer_offline(&gw, &origin_id).await;
    desktop_transport.reconnect();
    wait_peer_ready(&gw, &origin_id).await;
    let hellos_after_r3 = uplink_hellos(&broker, &origin_dir, &desktop_mac_id, &origin_id);
    assert!(hellos_after_r3.len() > hellos_before_r3);
    let last_hello = hellos_after_r3.last().unwrap();
    assert!(
        last_hello
            .get("heldRequestIds")
            .and_then(|v| v.as_array())
            .is_none_or(|ids| ids.is_empty()),
        "subsequent HELLO must not leak already-resolved request IDs: {last_hello}"
    );

    gw.suspend().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn restored_dismissed_shown_ask_and_note_reconcile_after_second_disconnect() {
    use crate::ios::gateway::requests::{DeliverRequest, Resolution, Sink};
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "restored_dismissed_shown_ask_and_note_reconcile_after_second_disconnect",
        );
        return;
    }
    testutil::throwaway_home();

    let clock_start = tokio::time::Instant::now();
    let mut net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.nodes["origin"].host.set_alert_after(120);
    net.pair("origin", "desktop").await;
    let origin_id = net.nodes["origin"].mac_id.clone();
    let origin_dir = net.nodes["origin"].dir.path().to_path_buf();

    let desktop_fixture = net.nodes.remove("desktop").unwrap();
    desktop_fixture.gateway.suspend().await.unwrap();
    let desktop_dir = desktop_fixture.dir;
    let broker = desktop_fixture.broker;

    let attach_persistent_popup_host = |daemon_state: &Arc<ServerState>| {
        let (popup_tx, popup_rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut inbox = daemon_state.popup_inbox.lock().unwrap();
            let lease = inbox.start().unwrap();
            inbox
                .connect_protocol(&lease.token, popup_tx, crate::ipc::PROTOCOL_VERSION)
                .unwrap();
            inbox.set_effective_persistent(true);
        }
        popup_rx
    };

    let state = super::super::test_state(desktop_dir.path());
    state.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let _popup_rx1 = attach_persistent_popup_host(&state);
    let gw1 = reconcile_ios_gateway(&state, |st, _| {
        start_clocked_daemon_gateway(desktop_dir.path(), &broker, st, clock_start)
    })
    .await
    .unwrap();
    wait_peer_ready(&gw1, &origin_id).await;

    let make_note = |id: &str, text: &str| {
        let (ask, mut view) = testkit::sample_ask(id);
        let mut note = (*ask).clone();
        note.r#async = true;
        note.message.text = text.into();
        view.popup_kind = Some("note".into());
        let ask_view = view.ask.as_mut().unwrap();
        ask_view.r#async = true;
        ask_view.message.text = text.into();
        (Arc::new(note), view)
    };
    let (ask_req, ask_view) = testkit::sample_ask("ask-restored-dismissed");
    let (note_req, note_view) = make_note("note-restored-dismissed", "Restored dismissed note");
    let (cancel_note_req, cancel_note_view) =
        make_note("note-restored-cancelled", "Restored cancelled note");
    for (ask, view) in [
        (ask_req, ask_view),
        (note_req, note_view),
        (cancel_note_req, cancel_note_view),
    ] {
        net.nodes["origin"].gateway.deliver(DeliverRequest {
            view,
            ask: Some(ask),
            sink: Sink::Ask(testkit::FakeAsk::new()),
            assets: vec![],
            deadline_ms: None,
        });
    }
    net.settle_until(|| {
        [
            "ask-restored-dismissed",
            "note-restored-dismissed",
            "note-restored-cancelled",
        ]
        .iter()
        .all(|id| {
            state
                .registry
                .remote_by_origin(&origin_id, id)
                .is_some_and(|e| e.mirror.lock().unwrap().view.is_some())
        })
    })
    .await;

    for id in [
        "ask-restored-dismissed",
        "note-restored-dismissed",
        "note-restored-cancelled",
    ] {
        let entry = state.registry.remote_by_origin(&origin_id, id).unwrap();
        super::super::ios_multiplex::popup_op(
            &state,
            &DesktopOp::PopupSeen {
                request: entry.request.clone(),
            },
        )
        .await
        .unwrap();
        super::super::ios_multiplex::popup_op(
            &state,
            &DesktopOp::PopupClosed {
                request: entry.request.clone(),
            },
        )
        .await
        .unwrap();
        assert!(!entry.held.load(Ordering::SeqCst));
        assert!(entry.shown.load(Ordering::SeqCst));
    }
    assert!(super::super::replacement_drain_ready(&state));

    // Live-update handoff while all three dismissed shown mirrors are still pending on Origin.
    gw1.suspend().await.unwrap();
    let recovery_path = desktop_dir.path().join("recovery.sqlite3");
    let store = crate::daemon::recovery::Store::open(&recovery_path).unwrap();
    store
        .set_metadata("multiplex_checkpoint", &state.remote.checkpoint(&state))
        .unwrap();
    drop(store);
    drop(state);

    let mut successor = super::super::test_state(desktop_dir.path());
    successor.draining.store(false, Ordering::SeqCst);
    {
        let mut cfg = successor.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.general.new_window_design = true;
        cfg.channels.popup.enabled = true;
        cfg.channels.ios = testkit::test_config();
    }
    let mut popup_rx = attach_persistent_popup_host(&successor);
    assert!(matches!(
        popup_rx.recv().await,
        Some(ServerMsg::PopupHostAccepted { .. })
    ));
    let runtime =
        super::super::live_update::Runtime::open_at(&recovery_path, &successor.registry).unwrap();
    runtime.restore_handoff_state(&successor).unwrap();
    Arc::get_mut(&mut successor).unwrap().recovery = Some(runtime.clone());
    runtime.restore(&successor).await.unwrap();
    assert!(super::super::replacement_drain_ready(&successor));

    // Reconnect #1 on the restored daemon while all three requests remain pending on Origin.
    let (gw2, desktop_transport, desktop_mac_id) = start_clocked_daemon_gateway_with_transport(
        desktop_dir.path(),
        &broker,
        &successor,
        clock_start,
    );
    reconcile_ios_gateway(&successor, |_, _| gw2.clone())
        .await
        .unwrap();
    wait_peer_ready(&gw2, &origin_id).await;

    while let Ok(msg) = popup_rx.try_recv() {
        assert!(
            !matches!(msg, ServerMsg::Show(_)),
            "restored dismissed mirrors must not open phantom popups on Reconnect #1"
        );
    }
    for id in [
        "ask-restored-dismissed",
        "note-restored-dismissed",
        "note-restored-cancelled",
    ] {
        let entry = successor
            .registry
            .remote_by_origin(&origin_id, id)
            .expect("restored dismissed mirror remains tracked while pending");
        assert!(!entry.held.load(Ordering::SeqCst));
        assert!(entry.shown.load(Ordering::SeqCst));
        assert!(successor
            .popup_inbox
            .lock()
            .unwrap()
            .get(&entry.request.ui_key)
            .is_none());
        assert!(!net.nodes["origin"].gateway.has_admitted_mac_peer(id).await);
    }
    assert!(super::super::replacement_drain_ready(&successor));

    // Disconnect #2 -> Origin settles all three -> Reconnect #2.
    broker.drop_connection(&format!("mac-{desktop_mac_id}"));
    wait_peer_offline(&gw2, &origin_id).await;
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "ask-restored-dismissed",
            Resolution::AnsweredElsewhere("iPhone 15".into()),
        )
        .await;
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "note-restored-dismissed",
            Resolution::AnsweredElsewhere("Studio Mac".into()),
        )
        .await;
    net.nodes["origin"]
        .gateway
        .resolve_and_wait(
            "note-restored-cancelled",
            Resolution::Cancelled("Popup".into()),
        )
        .await;
    desktop_transport.reconnect();
    wait_peer_ready(&gw2, &origin_id).await;

    net.settle_until(|| {
        [
            "ask-restored-dismissed",
            "note-restored-dismissed",
            "note-restored-cancelled",
        ]
        .iter()
        .all(|id| {
            successor
                .registry
                .remote_by_origin(&origin_id, id)
                .is_none()
        })
    })
    .await;

    while let Ok(msg) = popup_rx.try_recv() {
        assert!(
            !matches!(msg, ServerMsg::Show(_)),
            "Reconnect #2 must not open any phantom popup"
        );
    }
    assert_eq!(crate::history::count(), 2);

    let kept_ask = crate::history::entry_by_id(&format!("mac:{origin_id}:ask-restored-dismissed"))
        .expect("restored dismissed shown ask must record outcome after second disconnect");
    assert!(!kept_ask.r#async);
    assert_eq!(
        kept_ask.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(
        kept_ask.remote.as_ref().unwrap().by.as_deref(),
        Some("iPhone 15")
    );

    let kept_note =
        crate::history::entry_by_id(&format!("mac:{origin_id}:note-restored-dismissed"))
            .expect("restored dismissed shown note must record outcome after second disconnect");
    assert!(kept_note.r#async);
    assert_eq!(kept_note.message.text, "Restored dismissed note");
    assert_eq!(
        kept_note.remote.as_ref().unwrap().outcome,
        crate::history::RemoteOutcome::AnsweredElsewhere
    );
    assert_eq!(
        kept_note.remote.as_ref().unwrap().by.as_deref(),
        Some("Studio Mac")
    );
    assert!(
        crate::history::entry_by_id(&format!("mac:{origin_id}:note-restored-cancelled")).is_none(),
        "cancelled note must be omitted from history while still cleaning up"
    );

    // Disconnect #3 -> Reconnect #3 confirms zero leaked IDs in HELLO.
    assert!(successor
        .remote
        .held_ids(&successor.registry, &origin_id)
        .is_empty());
    let hellos_before_r3 = uplink_hellos(&broker, &origin_dir, &desktop_mac_id, &origin_id).len();
    broker.drop_connection(&format!("mac-{desktop_mac_id}"));
    wait_peer_offline(&gw2, &origin_id).await;
    desktop_transport.reconnect();
    wait_peer_ready(&gw2, &origin_id).await;
    let hellos_after_r3 = uplink_hellos(&broker, &origin_dir, &desktop_mac_id, &origin_id);
    assert!(hellos_after_r3.len() > hellos_before_r3);
    let last_hello = hellos_after_r3.last().unwrap();
    assert!(
        last_hello
            .get("heldRequestIds")
            .and_then(|v| v.as_array())
            .is_none_or(|ids| ids.is_empty()),
        "subsequent HELLO must not leak already-resolved restored request IDs: {last_hello}"
    );

    gw2.suspend().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn mac_revoke_without_active_gateway_session_cleans_up_dismissed_mirrors() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        run_in_child_with_display(
            module_path!(),
            "mac_revoke_without_active_gateway_session_cleans_up_dismissed_mirrors",
        );
        return;
    }
    testutil::throwaway_home();

    let net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin_id = net.nodes["origin"].mac_id.clone();
    let desktop_dir = net.nodes["desktop"].dir.path().to_path_buf();
    let desktop_broker = net.nodes["desktop"].broker.clone();
    net.nodes["desktop"].gateway.suspend().await.unwrap();

    // Start a replacement gateway configured for a different broker so `active_pair(&origin_id)`
    // is false and `host_sessions` has no session for `origin_id` (simulating a broker switch).
    let state = super::super::test_state(&desktop_dir);
    state.draining.store(false, Ordering::SeqCst);
    let mut switched_cfg = testkit::test_config();
    switched_cfg.host = "other-broker.example.invalid".into();
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.general.history_limit = Some(50);
        cfg.channels.ios = switched_cfg.clone();
    }
    let store = crate::ios::store::Store::open_with(desktop_dir.clone(), false);
    let mac_id = store.state.mac_id.clone();
    let (transport, events) = desktop_broker.connect(&format!("mac-{mac_id}"), None, None);
    let gw = Arc::new(crate::ios::gateway::IosGateway::start(
        crate::ios::gateway::GatewayDeps {
            host: Arc::new(host(&state)),
            cfg: switched_cfg,
            store,
            transport,
            events,
            pusher: Arc::new(testkit::FakePusher::default()),
        },
    ));
    reconcile_ios_gateway(&state, |_, _| gw.clone())
        .await
        .unwrap();

    // Seed a dismissed shown mirror from the old broker's peer.
    let dismissed = shown_mirror(&state, &origin_id, "stale-broker-ask");
    dismissed.held.store(false, Ordering::SeqCst);
    assert_eq!(
        state.remote.held_ids(&state.registry, &origin_id),
        ["stale-broker-ask"]
    );

    // Revoking via the daemon IosOp must clean up the mirror even without an active HostSession.
    let res = super::handle_ios_op(
        &state,
        crate::ipc::IosOp::MacRevoke {
            host_id: origin_id.clone(),
        },
    )
    .await;
    assert!(matches!(
        res,
        Ok(crate::ipc::IosResult::Done { found: true })
    ));
    assert!(state
        .registry
        .remote_by_origin(&origin_id, "stale-broker-ask")
        .is_none());
    assert!(state
        .remote
        .held_ids(&state.registry, &origin_id)
        .is_empty());
    assert_eq!(crate::history::count(), 0);

    gw.suspend().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn popup_closed_during_inflight_submission_releases_admission_without_dropping_outbox() {
    use crate::onboarding::testutil;
    if !testutil::in_child() {
        testutil::run_in_child(
            module_path!(),
            "popup_closed_during_inflight_submission_releases_admission_without_dropping_outbox",
        );
        return;
    }
    testutil::throwaway_home();

    let net = TestMultiplex::new(&["origin", "desktop"]).await;
    net.pair("origin", "desktop").await;
    let origin = &net.nodes["origin"];
    let origin_id = origin.mac_id.clone();
    let peer = &net.nodes["desktop"];

    let (ask, view) = testkit::sample_ask("close-inflight");
    let sink = testkit::FakeAsk::new();
    origin
        .gateway
        .deliver(crate::ios::gateway::requests::DeliverRequest {
            view,
            ask: Some(ask),
            sink: crate::ios::gateway::requests::Sink::Ask(sink.clone()),
            assets: vec![],
            deadline_ms: None,
        });
    net.settle_until(|| {
        peer.host
            .remote_values("body")
            .iter()
            .any(|b| b["id"] == "close-inflight")
    })
    .await;

    let state = super::super::test_state(peer.dir.path());
    state.config.lock().unwrap().channels.ios = testkit::test_config();
    reconcile_ios_gateway(&state, |_, _| Arc::new(peer.gateway.clone()))
        .await
        .unwrap();
    let form = open_mirror(&state, &origin_id, "close-inflight");
    form.held.store(true, Ordering::SeqCst);

    // Pause Origin offline so the submission stays in flight when PopupClosed runs.
    net.offline("origin");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let op = submission(form.request.clone(), "inflight-op");
    super::super::ios_multiplex::popup_op(&state, &op)
        .await
        .unwrap();
    assert!(peer.gateway.has_pending_outbound());

    super::super::ios_multiplex::popup_op(
        &state,
        &DesktopOp::PopupClosed {
            request: form.request.clone(),
        },
    )
    .await
    .unwrap();
    assert!(!form.held.load(Ordering::SeqCst));
    assert!(
        peer.gateway.has_pending_outbound(),
        "closing a popup with an in-flight submission must keep the submission queued"
    );

    // Popup admission (`s.held`) must already be cleared on the gateway even before ACK/timeout.
    assert!(
        !peer
            .gateway
            .peer_holds_request(&origin_id, "close-inflight")
            .await,
        "PopupClosed during an in-flight submission must release gateway popup admission"
    );

    // Reconnecting Origin still commits the in-flight submission cleanly.
    net.nodes["origin"].transport.reconnect();
    net.settle_until(|| !sink.results.lock().unwrap().is_empty())
        .await;
    assert_eq!(sink.results.lock().unwrap().len(), 1);
}
