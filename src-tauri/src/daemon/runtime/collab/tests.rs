use super::*;
use crate::agents::LifecycleEvent;

#[test]
fn only_omitted_permissions_inherit_when_allowed_and_supported() {
    use SpawnPermission::*;
    let mut rules = AgentCollaborationConfig {
        allow_yolo_spawn: true,
        ..Default::default()
    };
    for target in AgentKind::ALL {
        let resolve = |rules, requested, omitted, parent| {
            resolve_spawn_permission(rules, target, requested, omitted, || parent)
        };
        assert_eq!(
            resolve(&rules, AgentDefault, true, true),
            if target == AgentKind::Pi {
                AgentDefault
            } else {
                Yolo
            }
        );
        assert_eq!(resolve(&rules, AgentDefault, true, false), AgentDefault);
        for preset in [AgentDefault, ReadOnly, Yolo] {
            assert_eq!(resolve(&rules, preset, false, true), preset);
            assert_eq!(resolve(&rules, preset, false, false), preset);
        }
    }
    let omitted = |rules: &AgentCollaborationConfig| {
        resolve_spawn_permission(rules, AgentKind::Codex, AgentDefault, true, || true)
    };
    rules.default_spawn_permission = DefaultSpawnPermission::AgentDefault;
    assert_eq!(omitted(&rules), AgentDefault);
    rules.default_spawn_permission = DefaultSpawnPermission::Inherit;
    rules.allow_yolo_spawn = false;
    assert_eq!(omitted(&rules), AgentDefault);
}

#[test]
fn spawn_limits_include_hard_depth_and_explicit_yolo_opt_in() {
    use SpawnPermission::*;
    let mut cfg = AgentCollaborationConfig::default();
    assert_eq!(guardrails(&cfg, 3, 23, ReadOnly), Ok(4));
    assert_eq!(
        guardrails(&cfg, 4, 0, AgentDefault),
        Err("maxDepthExceeded")
    );
    assert_eq!(
        guardrails(&cfg, 0, 24, AgentDefault),
        Err("maxChildrenExceeded")
    );
    assert_eq!(guardrails(&cfg, 0, 0, Yolo), Err("yoloNotAllowed"));
    cfg.allow_yolo_spawn = true;
    cfg.max_depth = 16;
    assert_eq!(guardrails(&cfg, 14, 0, Yolo), Ok(15));
    assert_eq!(guardrails(&cfg, 15, 0, Yolo), Err("maxDepthExceeded"));
}

fn pending_child() -> PendingSpawn {
    PendingSpawn {
        agent: AgentKind::Pi,
        permission: SpawnPermission::AgentDefault,
        cwd: "/tmp".into(),
        task_sha256: String::new(),
        min_session_seq: 0,
        armed: true,
        parent_kind: Some(AgentKind::Codex),
        parent_session_id: Some("parent".into()),
        spawn_label: Some("review".into()),
        title: None,
        spawn_depth: 1,
        supervisor: Some((AgentKind::Codex, "parent".into())),
        placement_label: Some("tab".into()),
        terminal: None,
        keep_open: false,
        process_ownership: None,
        rex: None,
        created_at: Instant::now(),
        waiting_trust: false,
        resolved_session: None,
    }
}

#[test]
fn dock_tracks_pending_children_in_their_own_shared_tab() {
    let mut pending = PendingSpawns::default();
    for (block, window, dedicated) in [
        ("child", "tab", false),
        ("other", "other-tab", false),
        ("dedicated", "tab", true),
    ] {
        let mut entry = pending_child();
        entry.supervisor = None;
        entry.rex = Some(OwnedRexBlock {
            server: None,
            session_id: "rex".into(),
            window_id: window.into(),
            block_id: block.into(),
            parent_window_id: Some("tab".into()),
            parent_block_id: Some("master".into()),
            dedicated_window: dedicated,
            launch_id: block.into(),
        });
        pending.reserve(block.into(), entry).unwrap();
    }
    let items = pending.rex_children(&(None, "rex".into(), "tab".into()));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].block_id, "child");
    assert_eq!(items[0].session_id, None);
    assert_eq!(items[0].label, "review");
    assert!(items[0].detached_supervision);
    let key = (None, "rex".into(), "tab".into());
    pending.0.get_mut("child").unwrap().waiting_trust = true;
    assert_eq!(pending.count("parent"), 3);
    pending.release_closed_blocks(&key, &["child".into(), "other".into(), "dedicated".into()]);
    assert_eq!(pending.count("parent"), 2);
    assert!(pending.rex_children(&key).is_empty());
    assert!(pending.0.contains_key("other") && pending.0.contains_key("dedicated"));
}

#[test]
fn pending_capacity_preserves_unresolved_children_until_expiry() {
    let mut pending = PendingSpawns::default();
    for i in 0..128 {
        pending.reserve(i.to_string(), pending_child()).unwrap();
    }
    assert_eq!(
        pending.reserve("extra".into(), pending_child()),
        Err("tooManyPendingSpawns")
    );
    pending.0.get_mut("0").unwrap().created_at -= Duration::from_secs(1801);
    pending.reserve("extra".into(), pending_child()).unwrap();
    assert!(!pending.0.contains_key("0"));
    assert_eq!(pending.count("parent"), 128);
}

#[tokio::test]
async fn spawn_mode_follows_the_live_process_and_main_hooks_in_either_order() {
    use crate::agents::result::Observation;
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let agents = &state.agents;
    agents.upsert_working(AgentKind::Codex, "parent", None, None);
    let kind = AgentKind::Claude;
    let child = PendingSpawn {
        agent: kind,
        permission: SpawnPermission::Yolo,
        ..pending_child()
    };
    let report = |id, pid, yolo, subagent| {
        agents.apply_observed(
            kind,
            LifecycleEvent::Activity,
            id,
            Some(pid),
            None,
            1,
            Some(&Observation {
                session_yolo: yolo,
                subagent,
                ..Default::default()
            }),
        );
    };
    report("first", 100, None, false);
    assert!(child.bind(&state, "first", 0));
    assert!(agents.session_yolo(kind, "first"));
    report("first", 100, Some(false), true);
    assert!(agents.session_yolo(kind, "first"));
    report("first", 100, Some(false), false);
    assert!(!agents.session_yolo(kind, "first"));
    report("second", 101, Some(false), false);
    assert!(child.bind(&state, "second", 0));
    assert!(!agents.session_yolo(kind, "second"));
    report("second", 101, Some(true), false);
    assert!(agents.session_yolo(kind, "second"));
    report("second", 102, None, false);
    assert!(!agents.session_yolo(kind, "second"));
    assert!(!child.bind(&state, "second", 0));
    report("second", 102, Some(true), false);
    agents.apply_event(
        kind,
        LifecycleEvent::SessionEnd,
        "second",
        Some(102),
        None,
        2,
    );
    assert!(!agents.session_yolo(kind, "second"));
    agents.apply_event(kind, LifecycleEvent::SessionStart, "second", None, None, 3);
    assert!(!agents.session_yolo(kind, "second"));
}

#[tokio::test]
async fn pending_spawn_binds_once_to_the_expected_family() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Codex, "parent", None, None);
    state
        .agents
        .upsert_working(AgentKind::Pi, "child", None, None);
    {
        let mut pending = state.pending_spawns.lock().unwrap();
        pending.reserve("op".into(), pending_child()).unwrap();
        pending.arm("op", "launch").unwrap();
        assert_eq!(
            pending.cwd("launch", AgentKind::Pi).as_deref(),
            Some("/tmp")
        );
        assert_eq!(pending.cwd("launch", AgentKind::Dsh), None);
    }
    assert!(
        !observe_spawn(
            &state,
            Some("launch"),
            AgentKind::Dsh,
            "wrong",
            None,
            None,
            false
        )
        .bound
    );
    assert!(
        observe_spawn(
            &state,
            Some("launch"),
            AgentKind::Pi,
            "child",
            None,
            None,
            false
        )
        .bound
    );
    assert!(
        !observe_spawn(
            &state,
            Some("launch"),
            AgentKind::Pi,
            "other",
            None,
            None,
            false
        )
        .bound
    );
    assert_eq!(
        wait_for_spawn(&state, "launch").await.as_deref(),
        Some("child")
    );
    assert_eq!(state.pending_spawns.lock().unwrap().count("parent"), 0);
    assert_eq!(state.agents.active_children_count("parent"), 1);
    let snapshot = state.agents.snapshot();
    let child = status(
        &state,
        snapshot
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sessionId"] == "child")
            .unwrap(),
    );
    assert_eq!(child["spawnDepth"], 1);
    assert_eq!(child["parentSessionId"], "parent");
    assert_eq!(child["supervisorSessionId"], "parent");
    assert_eq!(child["spawnLabel"], "review");
    assert_eq!(child["placementLabel"], "tab");
}

#[test]
fn folded_children_block_idle_only_while_running() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let row = json!({"kind":"antigravity","sessionId":"root","state":"idle"});
    state.antigravity_trees.link("root", "child");
    assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);
    state
        .antigravity_trees
        .record("child", super::super::antigravity_tree::Seen::Final);
    assert_eq!(quiescence(&state, &row), Quiescence::Idle);
    state.antigravity_trees.park_for_test("root");
    assert_eq!(quiescence(&state, &row), Quiescence::ParkedOnBackground);
}

#[test]
fn a_claim_without_a_process_is_never_an_identity() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Pi, "sender", None, None);
    let mut claim = CollabCaller {
        human_script_candidate: true,
        ..Default::default()
    };
    assert!(verify(&state, &claim).is_none());
    claim.mcp_bound = true;
    claim.kind = Some(AgentKind::Pi);
    claim.session_id = Some("sender".into());
    assert!(verify(&state, &claim).is_none());
}

#[tokio::test]
async fn working_delivery_uses_attributed_hook_and_records_both_sides() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state
        .agents
        .upsert_working(AgentKind::Claude, "receiver", None, None);
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Pi,
        session_id: "sender".into(),
        title: None,
    };
    let action = CollabAction::Send {
        target: "receiver".into(),
        message: "hello".into(),
        attachments: vec![],
        no_wake: false,
        idle_only: false,
        dry_run: false,
    };
    let snapshot = state.agents.snapshot();
    let result = send(&state, &cfg, &caller, &snapshot[0], action)
        .await
        .unwrap();
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(state.interject.pending_count("receiver"), 1);
    assert_eq!(
        state.collab_audit.query(Some("receiver"), 1).unwrap()[0].from_kind,
        Some(AgentKind::Pi)
    );
    assert_eq!(
        state.activity_timeline.recent(AgentKind::Pi, "sender", 1)[0].name,
        "sent"
    );
    assert_eq!(
        state
            .activity_timeline
            .recent(AgentKind::Claude, "receiver", 1)[0]
            .name,
        "received"
    );
}

#[test]
fn only_user_and_assistant_messages_are_counted_and_clipped_by_scalar() {
    let doc = transcript_full::TranscriptDoc {
        truncated_head: false,
        partial: false,
        events: vec![
            TranscriptEvent::UserText {
                text: "question".into(),
                at: None,
                at_label: None,
            },
            TranscriptEvent::Meta("meta".into()),
            TranscriptEvent::AssistantText {
                text: "完成了".into(),
                at: Some(5),
                at_label: None,
            },
        ],
    };
    let (tail, count, clipped) = messages(doc, 1, 2);
    assert_eq!(count, 2);
    assert!(clipped);
    assert_eq!(
        tail,
        vec![json!({"role":"assistant","text":"完成","at":5,"clipped":true})]
    );
}

#[test]
fn default_working_codex_send_and_dry_run_pin_the_same_native_turn() {
    let mut row = json!({"kind":"codex","state":"working","activeTurnId":"turn-A"});
    let wake = check_send(Quiescence::Working, false, false).unwrap();
    assert_eq!(send_turn_id(&row, wake, true), Some("turn-A"));
    assert_eq!(send_turn_id(&row, wake, false), Some("turn-A"));
    row["syntheticTurnId"] = json!(true);
    assert_eq!(send_turn_id(&row, wake, true), None);
    assert_eq!(send_turn_id(&row, wake, false), Some("turn-A"));
}

#[tokio::test]
async fn a_working_send_cannot_steer_a_turn_replaced_while_waiting_for_the_gate() {
    check_turn_replaced_at_gate(Some("turn-A"), Some("turn-B")).await;
    check_turn_replaced_at_gate(None, None).await;
}

async fn check_turn_replaced_at_gate(first: Option<&str>, second: Option<&str>) {
    use crate::agents::result::Observation;
    use crate::integrations::rex_terminal::fake;

    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let start = |id: Option<&str>| {
        state.agents.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s",
            Some(4242),
            None,
            0,
            Some(&Observation {
                turn_id: id.map(str::to_owned),
                ..Observation::default()
            }),
        );
    };
    start(first);
    state.agents.set_terminal_for_test("s", "rex");
    let rex = fake::install(None);
    let cfg = AppConfig::default();
    let snapshot = state.agents.snapshot();
    assert_eq!(snapshot[0]["activeTurnId"].as_str(), first);
    assert_eq!(snapshot[0]["turnGen"], 1);
    let action = CollabAction::Send {
        target: "s".into(),
        message: "hello".into(),
        attachments: vec![],
        no_wake: false,
        idle_only: false,
        dry_run: false,
    };
    let gate = state.agent_controls.send_gate.lock().await;
    let mut sending = Box::pin(send(
        &state,
        &cfg,
        &VerifiedCaller::HumanScript,
        &snapshot[0],
        action,
    ));
    assert!(futures_util::poll!(&mut sending).is_pending());
    start(second);
    let live = state.agents.snapshot();
    assert_eq!(live[0]["activeTurnId"].as_str(), second);
    assert_eq!(live[0]["turnGen"], 2);
    drop(gate);

    let result = sending.await.unwrap();
    assert_eq!(result["code"], "notWorking");
    let id = result["operationId"].as_str().unwrap();
    assert!(state.agent_controls.existing(id).unwrap().is_none());
    assert!(rex.typed().is_empty());
    assert_eq!(state.interject.pending_count("s"), 0);
}

#[test]
fn send_modes_protect_paused_and_terminal_sessions() {
    use Quiescence::*;
    for q in [Idle, Failed, Ended] {
        assert_eq!(check_send(q, false, false), Ok(true));
        assert_eq!(check_send(q, false, true), Ok(true));
        assert_eq!(check_send(q, true, false), Err("notWorking"));
    }
    for q in [Working, ParkedOnBackground] {
        assert_eq!(check_send(q, false, true), Err("targetWorking"));
        assert_eq!(check_send(q, true, false), Ok(false));
    }
    for q in [WaitingHuman, WaitingChildren, WaitingSupervisor] {
        assert!(check_send(q, false, false).is_err());
    }
}

#[tokio::test]
async fn wait_any_tracks_children_before_unrelated_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let kind = AgentKind::Dsh;
    let caller = VerifiedCaller::Agent {
        kind,
        session_id: "parent".into(),
        title: None,
    };
    for id in ["parent", "child", "peer"] {
        state.agents.upsert_working(kind, id, None, None);
    }
    assert!(state
        .agents
        .set_spawn_lineage(kind, "child", kind, "parent", None, 1, None, None));
    let waiting = wait(&state, &caller, None, true, 60);
    tokio::pin!(waiting);
    tokio::select! {biased; r=&mut waiting=>panic!("unexpected {r:?}"),_=tokio::task::yield_now()=>{}}
    state.agents.force_idle("peer");
    state.collab_notify.notify_waiters();
    tokio::select! {biased; r=&mut waiting=>panic!("unexpected {r:?}"),_=tokio::task::yield_now()=>{}}
    state.agents.force_idle("child");
    state.collab_notify.notify_waiters();
    assert_eq!(
        waiting.await.unwrap()["session"]["status"]["sessionId"],
        "child"
    );
}

#[tokio::test]
async fn spawn_gate_and_audit_use_effective_permissions_for_agents_and_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Antigravity,
        session_id: "lead".into(),
        title: None,
    };
    state
        .agents
        .upsert_working(AgentKind::Codex, "parent", None, None);
    state
        .agents
        .upsert_working(AgentKind::Antigravity, "lead", None, None);
    let parent = PendingSpawn {
        agent: AgentKind::Antigravity,
        permission: SpawnPermission::Yolo,
        ..pending_child()
    };
    assert!(parent.bind(&state, "lead", 0));
    let request = |permission, omitted| {
        serde_json::from_value(json!({
            "action":"spawn", "agent":"codex", "task":"review", "cwd":dir.path(),
            "permission":permission, "permissionOmitted":omitted
        }))
        .unwrap()
    };
    assert_eq!(
        spawn(
            &state,
            &cfg,
            &caller,
            std::process::id(),
            request("yolo", false)
        )
        .await
        .unwrap()["code"],
        "yoloNotAllowed"
    );
    for (allow, source, requested, omitted, summary) in [
        (false, &caller, "agent-default", true, "default"),
        (
            false,
            &VerifiedCaller::HumanScript,
            "yolo",
            false,
            "yolo (explicit request)",
        ),
        (
            true,
            &VerifiedCaller::HumanScript,
            "agent-default",
            true,
            "default",
        ),
        (
            true,
            &caller,
            "agent-default",
            true,
            "yolo (inherited from parent)",
        ),
        (true, &caller, "agent-default", false, "default"),
        (true, &caller, "read-only", false, "read-only"),
        (true, &caller, "yolo", false, "yolo (explicit request)"),
    ] {
        cfg.agent_collaboration.allow_yolo_spawn = allow;
        let result = spawn(
            &state,
            &cfg,
            source,
            std::process::id(),
            request(requested, omitted),
        )
        .await
        .unwrap();
        assert_eq!(result["code"], "policyDenied");
        let entries = state.collab_audit.query(None, 1).unwrap();
        assert!(
            entries[0]
                .summary
                .starts_with(&format!("permission={summary}  ")),
            "{entries:?}"
        );
    }
}

#[test]
fn merged_spawn_approval_spec_discloses_untrusted_workspace_in_single_card() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let cwd = dir.path().to_str().unwrap();
    let ctx = ApprovalContext {
        from_kind: AgentKind::Claude,
        from_session_id: "parent",
        from_title: None,
        to_kind: AgentKind::Pi,
        cwd,
        action: ApprovalAction::Spawn {
            trust: &TrustAssessment::Distrusted,
            permission: SpawnPermission::Yolo,
            inherited_yolo: false,
            label: None,
            title: None,
            model: None,
            effort: None,
            detached: false,
            task: "review",
        },
    };
    for (lang, title, summary, body) in [
        (Lang::Zh, "并信任目录", "信任", "**目录信任**"),
        (
            Lang::En,
            "and trust folder",
            "also trusts",
            "**Workspace trust**",
        ),
    ] {
        let spec = build_approval_spec(lang, &ctx);
        assert!(spec.validate().is_ok(), "{:?}", spec.validate());
        assert!(!serde_json::to_string(&spec)
            .unwrap()
            .chars()
            .any(|c| matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f300}'..='\u{1faff}')));
        assert!(spec.title.contains(title));
        assert!(spec.detail.summary.contains(summary));
        assert!(spec.detail.summary.contains(if lang == Lang::Zh {
            "明确"
        } else {
            "explicitly distrusted"
        }));
        assert!(spec.detail.summary.contains(cwd));
        assert!(spec.detail.summary.contains("YOLO"));
        assert!(spec.detail.body_md.contains(body));
        assert!(spec.detail.body_md.contains(cwd));
        assert!(spec.choices[0].description.contains("--approve"));
        assert_eq!(
            spec.choices
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            [
                "allow_once",
                "allow_pair",
                "allow_target",
                "allow_once_terminal_trust",
                "deny",
                "deny_pair"
            ]
        );
        assert_eq!(spec.choices[3].role, crate::confirm::ActionRole::Default);
    }
    assert!(!state.workspace_trust_roots().pi_trust_json.exists());
}

#[tokio::test]
async fn finalize_spawn_status_surfaces_waiting_trust_when_rex_detects_trust_dialog() {
    use crate::integrations::rex_terminal::{fake, TrustScreenStatus};
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let cwd = dir.path().to_str().unwrap();
    let agent = AgentKind::Claude;
    let mut started = super::super::task_launch::SpawnStarted {
        route: "terminal",
        session_id: None,
        launch_id: Some("launch".into()),
        placement_label: String::new(),
        terminal: Some("rex".into()),
        keep_open: false,
        process_ownership: None,
        #[cfg(target_os = "macos")]
        dock_update: None,
        rex: Some(OwnedRexBlock {
            server: None,
            session_id: "rex".into(),
            window_id: "window".into(),
            block_id: "block-1".into(),
            parent_window_id: None,
            parent_block_id: None,
            dedicated_window: false,
            launch_id: "launch".into(),
        }),
    };
    let pending = PendingSpawn {
        agent,
        rex: started.rex.clone(),
        ..pending_child()
    };
    state
        .pending_spawns
        .lock()
        .unwrap()
        .reserve("launch".into(), pending)
        .unwrap();
    let dock_status = || {
        state
            .pending_spawns
            .lock()
            .unwrap()
            .rex_children(&(None, "rex".into(), "window".into()))[0]
            .status
    };
    let waiting = TrustScreenStatus::WaitingTrust {
        reason: "claude_trust_dialog",
    };
    fake::set_trust_inspection(agent, "block-1", waiting);
    started.session_id = Some("registered".into());
    assert_eq!(
        finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
        ("started", None)
    );
    // The one-shot inspection must still be available after registration.
    started.session_id = None;
    let (status, detail) = finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await;
    assert_eq!(status, "waitingTrust");
    assert_eq!(
        dock_status(),
        crate::integrations::rex_dock::DockStatus::WaitingHuman
    );
    let (reason, notice) = detail.unwrap();
    assert_eq!(reason, "claude_trust_dialog");
    assert!(notice.contains(cwd));
    assert!(notice.contains("Confirm trust in that terminal pane"));
    assert!(notice.contains("do not spawn a duplicate child"));
    for screen in [
        TrustScreenStatus::NotWaitingTrust,
        TrustScreenStatus::Unavailable,
    ] {
        fake::set_trust_inspection(agent, "block-1", screen);
        assert_eq!(
            finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
            ("launched", None)
        );
    }
    // The registration wins even when the snapshot still contains the prompt.
    state
        .pending_spawns
        .lock()
        .unwrap()
        .0
        .get_mut("launch")
        .unwrap()
        .resolved_session = Some((agent, "late".into(), 1));
    fake::set_trust_inspection(agent, "block-1", waiting);
    assert_eq!(
        finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
        ("started", None)
    );
    assert_eq!(started.session_id.as_deref(), Some("late"));
    assert_eq!(
        dock_status(),
        crate::integrations::rex_dock::DockStatus::Idle
    );
    started.session_id = None;
    started.rex = None;
    assert_eq!(
        finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
        ("launched", None)
    );
}

#[tokio::test]
async fn standalone_trust_declined_blocks_spawn_without_writing_config() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let config = state.workspace_trust_roots().claude_json;
    assert!(config.starts_with(dir.path()));
    assert!(!config.exists());
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Pi,
        session_id: "parent".into(),
        title: None,
    };
    let action = CollabAction::Spawn {
        agent: AgentKind::Claude,
        task: "review".into(),
        cwd: Some(dir.path().to_string_lossy().into_owned()),
        title: None,
        label: None,
        model: None,
        effort: None,
        permission: SpawnPermission::AgentDefault,
        permission_omitted: false,
        placement: None,
        keep_open: false,
        detached: false,
    };
    let result = spawn(&state, &cfg, &caller, std::process::id(), action)
        .await
        .unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(result["code"], "workspaceTrustDeclined");
    assert!(!config.exists());
    let entries = state.collab_audit.query(Some("parent"), 1).unwrap();
    assert_eq!(entries[0].outcome, "denied");
    assert_eq!(entries[0].reason.as_deref(), Some("workspaceTrustDeclined"));
}

#[tokio::test]
async fn collab_spawn_trust_uses_resolved_yolo_permission_and_never_trusts_when_yolo_denied() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let clean = home.join("work/container");
    let dirty = home.join("work/dirty");
    std::fs::create_dir_all(clean.join("sub")).unwrap();
    std::fs::write(clean.join("BRIEF.md"), "# Task\n").unwrap();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::create_dir_all(dirty.join(".claude")).unwrap();
    let mut state = super::super::test_state(dir.path());
    Arc::get_mut(&mut state).unwrap().trust_roots =
        Some(workspace_trust::TrustRoots::under(&dir.path().join("trust-home")).with_home(home));
    let clean_canon = clean.canonicalize().unwrap();
    let dirty_canon = dirty.canonicalize().unwrap();

    // Register a confirmed YOLO parent session.
    state.agents.apply_observed(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "parent",
        Some(std::process::id()),
        Some(clean_canon.to_string_lossy().into_owned()),
        0,
        Some(&crate::agents::result::Observation {
            session_yolo: Some(true),
            ..Default::default()
        }),
    );
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Claude,
        session_id: "parent".into(),
        title: None,
    };
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
    cfg.agent_collaboration.default_spawn_permission = DefaultSpawnPermission::Inherit;

    // 1. Explicit YOLO denied when allow_yolo_spawn is false -> yoloNotAllowed, zero trust write.
    cfg.agent_collaboration.allow_yolo_spawn = false;
    let explicit_denied = spawn(
        &state,
        &cfg,
        &caller,
        std::process::id(),
        CollabAction::Spawn {
            agent: AgentKind::Claude,
            task: "review".into(),
            cwd: Some(clean_canon.to_string_lossy().into_owned()),
            title: None,
            label: None,
            model: None,
            effort: None,
            permission: SpawnPermission::Yolo,
            permission_omitted: false,
            placement: None,
            keep_open: false,
            detached: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(explicit_denied["code"], "yoloNotAllowed");
    assert!(!state.workspace_trust_roots().claude_json.exists());

    // 2. Omitted permission from YOLO parent falls back to default when allow_yolo_spawn is false ->
    //    must prompt (declined in draining test_state) and never auto-trust.
    let omitted_denied = spawn(
        &state,
        &cfg,
        &caller,
        std::process::id(),
        CollabAction::Spawn {
            agent: AgentKind::Claude,
            task: "review".into(),
            cwd: Some(clean_canon.to_string_lossy().into_owned()),
            title: None,
            label: None,
            model: None,
            effort: None,
            permission: SpawnPermission::AgentDefault,
            permission_omitted: true,
            placement: None,
            keep_open: false,
            detached: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(omitted_denied["code"], "workspaceTrustDeclined");
    assert!(!state.workspace_trust_roots().claude_json.exists());

    // 3. When allow_yolo_spawn is true, dirty dir still declines even with inherited YOLO.
    cfg.agent_collaboration.allow_yolo_spawn = true;
    let dirty_yolo = spawn(
        &state,
        &cfg,
        &caller,
        std::process::id(),
        CollabAction::Spawn {
            agent: AgentKind::Claude,
            task: "review".into(),
            cwd: Some(dirty_canon.to_string_lossy().into_owned()),
            title: None,
            label: None,
            model: None,
            effort: None,
            permission: SpawnPermission::AgentDefault,
            permission_omitted: true,
            placement: None,
            keep_open: false,
            detached: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(dirty_yolo["code"], "workspaceTrustDeclined");
    assert!(!state.workspace_trust_roots().claude_json.exists());

    // 4. Resolved inherited YOLO on a clean directory produces YoloCleanDirectory, skips the
    //    untrusted-folder disclosure in Ask cards, and auto-grants through grant_workspace_trust.
    let resolved = resolve_spawn_permission(
        &cfg.agent_collaboration,
        AgentKind::Claude,
        SpawnPermission::AgentDefault,
        true,
        || state.agents.session_yolo(AgentKind::Claude, "parent"),
    );
    assert_eq!(resolved, SpawnPermission::Yolo);
    let assessment = assess_spawn_trust(
        &state,
        &cfg,
        AgentKind::Claude,
        clean_canon.to_str().unwrap(),
        None,
        resolved,
    )
    .await
    .unwrap();
    assert_eq!(assessment, TrustAssessment::YoloCleanDirectory);
    assert!(assessment.should_auto_grant());
    assert!(!assessment.needs_approval());

    let ask_spec = build_approval_spec(
        Lang::En,
        &ApprovalContext {
            from_kind: AgentKind::Claude,
            from_session_id: "parent",
            from_title: None,
            to_kind: AgentKind::Claude,
            cwd: clean_canon.to_str().unwrap(),
            action: ApprovalAction::Spawn {
                trust: &assessment,
                permission: resolved,
                inherited_yolo: true,
                label: None,
                title: None,
                model: None,
                effort: None,
                detached: false,
                task: "review",
            },
        },
    );
    assert!(!ask_spec.title.contains("trust folder"));
    assert!(!ask_spec.detail.body_md.contains("**Workspace trust**"));

    let outcome = state
        .grant_workspace_trust(AgentKind::Claude, &clean_canon, &cfg, &assessment)
        .unwrap();
    assert!(outcome.wrote_config);
    assert!(workspace_trust::is_trusted_with_roots(
        AgentKind::Claude,
        &clean_canon,
        &state.workspace_trust_roots(),
    ));
}

#[tokio::test]
async fn spawn_denial_is_audited_for_every_target() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Pi,
        session_id: "parent".into(),
        title: None,
    };
    for &agent in AgentKind::ALL.iter() {
        let action = CollabAction::Spawn {
            agent,
            task: "review".into(),
            cwd: Some(dir.path().to_string_lossy().into_owned()),
            title: None,
            label: None,
            model: None,
            effort: None,
            permission: SpawnPermission::AgentDefault,
            permission_omitted: false,
            placement: None,
            keep_open: false,
            detached: false,
        };
        assert_eq!(
            spawn(&state, &cfg, &caller, std::process::id(), action)
                .await
                .unwrap()["code"],
            "policyDenied"
        );
    }
    let entries = state.collab_audit.query(Some("parent"), 20).unwrap();
    assert_eq!(entries.len(), AgentKind::ALL.len());
    assert!(entries
        .iter()
        .all(|e| e.action == "spawn" && e.outcome == "denied"));
}

#[tokio::test]
async fn wait_any_ignores_self_and_already_idle_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let kind = AgentKind::Dsh;
    let caller = VerifiedCaller::Agent {
        kind,
        session_id: "self".into(),
        title: None,
    };
    for id in ["self", "idle", "other"] {
        state.agents.upsert_working(kind, id, None, None);
    }
    state.agents.force_idle("idle");
    let waiting = wait(&state, &caller, None, true, 60);
    tokio::pin!(waiting);
    tokio::select! {biased; r=&mut waiting=>panic!("unexpected {r:?}"),_=tokio::task::yield_now()=>{}}
    state.agents.force_idle("other");
    state
        .activity_timeline
        .record(kind, "other", LifecycleEvent::TurnEnd, None, false, 20);
    let result = waiting.await.unwrap();
    assert_eq!(result["timedOut"], false);
    assert_eq!(result["session"]["status"]["sessionId"], "other");
    assert_eq!(result["session"]["activity"][0]["name"], "TurnEnd");
    let immediate = wait(&state, &caller, Some("dsh:oth".into()), false, 60)
        .await
        .unwrap();
    assert_eq!(immediate["session"]["status"]["quiescence"], "idle");
}

#[tokio::test]
async fn disconnect_during_pi_steer_still_settles_and_audits_delivery() {
    use crate::pi_host::{self, Down, Outcome};
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let manager = pi_host::manager();
    let mut info = pi_host::fixtures::check_in("host");
    info.session_id = uuid::Uuid::new_v4().to_string();
    info.idle = false;
    let sid = &info.session_id;
    let mut outbound = manager.register(&info).unwrap();
    let kind = AgentKind::Pi;
    state.agents.upsert_working(kind, sid, None, None);
    let snapshot = state.agents.snapshot();
    let cfg = AppConfig::default();
    let action = CollabAction::Send {
        target: sid.clone(),
        message: "hello".into(),
        attachments: vec![],
        no_wake: false,
        idle_only: false,
        dry_run: false,
    };
    // Receiving the command drops the losing send future, just like CLI EOF.
    let command = tokio::select! {
        result = send(&state, &cfg, &VerifiedCaller::HumanScript, &snapshot[0], action) => panic!("early send result: {result:?}"),
        command = outbound.recv() => command.unwrap(),
    };
    let Down::Run {
        command_id,
        command: pi_host::Command::Send { operation_id, .. },
    } = command.frame
    else {
        panic!("expected a Pi send");
    };
    assert!(state.agent_controls.pending(kind, sid));
    command.written.send(true).unwrap();
    assert!(manager.complete(
        sid,
        &info.id,
        &command_id,
        Outcome::Ok {
            data: json!({"accepted": true})
        }
    ));
    tokio::time::timeout(Duration::from_secs(2), state.watch.notify.notified())
        .await
        .expect("detached delivery should settle and notify watch");
    manager.unregister(sid, &info.id);
    assert!(!state.agent_controls.pending(kind, sid));
    let audit = state.collab_audit.query(Some(sid), 2).unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].id, operation_id);
    assert_eq!(audit[0].outcome, "accepted");
    assert_eq!(
        state.activity_timeline.recent(kind, sid, 1)[0].name,
        "received"
    );
}

#[tokio::test]
async fn disconnect_during_rejected_pi_wake_clears_pending_and_writes_audit() {
    use crate::pi_host::{self, Down, Outcome};
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let manager = pi_host::manager();
    let mut info = pi_host::fixtures::check_in("host");
    info.session_id = uuid::Uuid::new_v4().to_string();
    info.idle = true;
    let sid = &info.session_id;
    let mut outbound = manager.register(&info).unwrap();
    let kind = AgentKind::Pi;
    state.agents.upsert_working(kind, sid, None, None);
    state.agents.force_idle(sid);
    let snapshot = state.agents.snapshot();
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration
        .pairs
        .insert("claude->pi".into(), CollabPolicy::Allow);
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Claude,
        session_id: "sender".into(),
        title: None,
    };
    let action = CollabAction::Send {
        target: sid.clone(),
        message: "wake up".into(),
        attachments: vec![],
        no_wake: false,
        idle_only: false,
        dry_run: false,
    };
    let command = tokio::select! {
        result = send(&state, &cfg, &caller, &snapshot[0], action) => panic!("early send result: {result:?}"),
        command = outbound.recv() => command.unwrap(),
    };
    let Down::Run {
        command_id,
        command: pi_host::Command::Send { operation_id, .. },
    } = command.frame
    else {
        panic!("expected a Pi wake");
    };
    assert!(state.agent_controls.pending(kind, sid));
    command.written.send(true).unwrap();
    assert!(manager.complete(
        sid,
        &info.id,
        &command_id,
        Outcome::Err {
            code: "sessionNotFound".into(),
            message: "gone".into(),
        }
    ));
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.agent_controls.pending(kind, sid)
        || state.collab_audit.query(Some(sid), 2).unwrap().is_empty()
    {
        assert!(Instant::now() < deadline, "detached rejection timed out");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    manager.unregister(sid, &info.id);
    assert!(!state.agent_controls.pending(kind, sid));
    let audit = state.collab_audit.query(Some(sid), 2).unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].id, operation_id);
    assert_eq!(audit[0].outcome, "rejected");
}

#[tokio::test]
async fn dry_run_does_not_consume_budget_or_audit_and_wake_denial_is_audited() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    let kind = AgentKind::Dsh;
    state.agents.upsert_working(kind, "receiver", None, None);
    state.agents.force_idle("receiver");
    let mut cfg = AppConfig::default();
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Pi,
        session_id: "sender".into(),
        title: None,
    };
    let action = |dry_run| CollabAction::Send {
        target: "receiver".into(),
        message: "hello".into(),
        attachments: vec![],
        no_wake: false,
        idle_only: false,
        dry_run,
    };
    let snapshot = state.agents.snapshot();
    cfg.agent_collaboration
        .pairs
        .insert("pi->dsh".into(), CollabPolicy::Ask);
    let plan = send(&state, &cfg, &caller, &snapshot[0], action(true))
        .await
        .unwrap();
    assert_eq!(plan["policy"], "ask");
    assert_eq!(plan["reason"], "idleUnsupported");
    assert_eq!(plan["wouldWake"], false);
    assert_eq!(plan["requiresApproval"], false);
    let result = send(&state, &cfg, &caller, &snapshot[0], action(false))
        .await
        .unwrap();
    assert_eq!(result["code"], "idleUnsupported");
    assert_eq!(state.registry.active_count(), 0);
    cfg.agent_collaboration
        .pairs
        .insert("pi->dsh".into(), CollabPolicy::Deny);
    for _ in 0..7 {
        let plan = send(&state, &cfg, &caller, &snapshot[0], action(true))
            .await
            .unwrap();
        assert_eq!(plan["policy"], "deny");
    }
    assert!(state.collab_audit.query(None, 30).unwrap().is_empty());
    let result = send(&state, &cfg, &caller, &snapshot[0], action(false))
        .await
        .unwrap();
    assert_eq!(result["code"], "policyDenied");
    assert_eq!(
        state.collab_audit.query(Some("sender"), 30).unwrap()[0].outcome,
        "denied"
    );
    let mut limiter = state.collab_rate_limiter.lock().unwrap();
    for _ in 0..6 {
        limiter
            .check("pi:sender", "dsh:receiver", Instant::now())
            .unwrap();
    }
}

type SentLog = Arc<std::sync::Mutex<Vec<(&'static str, String, String)>>>;

#[derive(Clone, Default)]
struct FakeEndedChats {
    state: Option<Arc<ServerState>>,
    cursor_ready: bool,
    cursor_reject: Option<&'static str>,
    ag_ls_ready: bool,
    dsh_ready: bool,
    pi_ready: bool,
    sent: SentLog,
}

impl agent_control::NativeChat for FakeEndedChats {
    fn available(&self, kind: AgentKind, _session_id: &str) -> bool {
        (kind == AgentKind::Cursor && self.cursor_ready)
            || (kind == AgentKind::Dsh && self.dsh_ready)
    }

    fn pi_host_available(&self, _sid: &str) -> bool {
        self.pi_ready
    }

    async fn send_pi_host(&self, command: crate::pi_host::Command) -> crate::pi_host::Delivery {
        if let crate::pi_host::Command::Send {
            session_id, text, ..
        } = command
        {
            self.sent.lock().unwrap().push(("piHost", session_id, text));
            crate::agents::messenger::NativeDelivery::Delivered
        } else {
            crate::agents::messenger::NativeDelivery::NotSent("nativeUnavailable")
        }
    }

    fn antigravity_ls_available(
        &self,
        _surface: crate::antigravity_desktop::SurfaceHint,
        _sid: &str,
        _owner_pid: Option<u32>,
    ) -> bool {
        self.ag_ls_ready
    }

    async fn send_antigravity_ls(
        &self,
        request: crate::antigravity_desktop::LsSendRequest<'_>,
    ) -> crate::agents::messenger::NativeDelivery {
        self.sent.lock().unwrap().push((
            "antigravityLs",
            request.session_id.to_owned(),
            request.text.to_owned(),
        ));
        crate::agents::messenger::NativeDelivery::Delivered
    }

    async fn send_cursor(
        &self,
        session_id: &str,
        _id: &str,
        text: &str,
    ) -> crate::cursor_desktop::MessageResult {
        self.sent
            .lock()
            .unwrap()
            .push(("cursorDesktop", session_id.to_owned(), text.to_owned()));
        if let Some(code) = self.cursor_reject {
            crate::cursor_desktop::MessageResult::Rejected(code.into())
        } else {
            crate::cursor_desktop::MessageResult::Started("turn-cursor-1".into())
        }
    }

    async fn send_antigravity(
        &self,
        _session_id: &str,
        _text: &str,
        _directory: Option<&str>,
    ) -> agent_control::AntigravitySend {
        agent_control::AntigravitySend::NotSent
    }

    async fn send_dsh(
        &self,
        session_id: &str,
        operation_id: &str,
        text: &str,
        _owner_pid: Option<u32>,
    ) -> crate::dsh_host::Delivery {
        self.sent
            .lock()
            .unwrap()
            .push(("dshHost", session_id.to_owned(), text.to_owned()));
        if let Some(state) = &self.state {
            // DSH proves wake delivery via its own TurnStart carrying control_operation_id.
            agent_control::apply(
                state,
                AgentKind::Dsh,
                session_id,
                LifecycleEvent::TurnStart,
                crate::agents::result::Observation {
                    control_operation_id: Some(operation_id.to_owned()),
                    ..Default::default()
                },
                None,
            );
        }
        crate::agents::messenger::NativeDelivery::Delivered
    }
}

fn end_session(state: &ServerState, kind: AgentKind, sid: &str, pid: Option<u32>) {
    state.agents.upsert_working(kind, sid, pid, None);
    state
        .agents
        .apply_event(kind, LifecycleEvent::SessionEnd, sid, pid, None, 100);
}

#[tokio::test]
async fn issue45_read_list_wait_project_native_wake_independently_of_policy() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    state
        .config
        .lock()
        .unwrap()
        .agent_collaboration
        .default_policy = CollabPolicy::Deny;
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Claude,
        session_id: "lead".into(),
        title: None,
    };
    let desktop = "desktop-wake-123";
    let bridge = crate::codex_desktop::shared();
    bridge.sessions.lock().unwrap().insert(
        desktop.into(),
        crate::codex_desktop::Session {
            connected: true,
            ..Default::default()
        },
    );
    let cases = [
        (AgentKind::Codex, desktop, true),
        (AgentKind::Claude, "ended-claude-123", false),
        (AgentKind::Codex, "unloaded-cli-123", false),
    ];
    for (kind, sid, _) in cases {
        end_session(&state, kind, sid, None);
    }
    state.agents.set_terminal_for_test(desktop, "codex-app");
    let snapshot = state.agents.snapshot();
    let rows = snapshot.as_array().unwrap();
    let all = list(&state, &caller, rows, true, false, None, 50);
    let mut actual = Vec::new();
    for (_, sid, _) in cases {
        let row = resolve_target(rows, sid).unwrap();
        assert_eq!(row["state"], "ended");
        let read = read(&state, rows, row, None, None, false).await.unwrap();
        let wait = wait(&state, &caller, Some(sid.into()), false, 1)
            .await
            .unwrap();
        let item = all["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sessionId"] == sid)
            .unwrap();
        actual.push(json!([
            read["status"]["canWake"],
            item["canWake"],
            wait["session"]["status"]["canWake"]
        ]));
        assert!(
            item["ref"]
                .as_str()
                .is_some_and(|r| r.contains("askhuman://agent/")),
            "list item missing ref: {item}"
        );
        assert_eq!(read["ref"], item["ref"]);
        assert_eq!(read["status"]["ref"], item["ref"]);
        assert_eq!(
            resolve_target(rows, item["ref"].as_str().unwrap()).unwrap()["sessionId"],
            sid
        );
    }
    bridge.sessions.lock().unwrap().remove(desktop);
    assert_eq!(
        actual,
        cases.map(|(_, _, wake)| json!([wake, wake, wake])),
        "read, list --all, wait"
    );
}

#[test]
fn list_omits_ref_for_invalid_session_ids_and_history_session_fails_closed_on_ambiguity() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    // Session ID containing ':' cannot form a valid `askhuman://agent/<kind>:<id>` link.
    state.agents.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "dev-relay:12345678",
        None,
        None,
        100,
    );
    // Two live sessions sharing prefix "ambig" trigger fail-closed ambiguity.
    state.agents.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "ambig-1111-first",
        None,
        None,
        100,
    );
    state.agents.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "ambig-2222-second",
        None,
        None,
        100,
    );
    let caller = VerifiedCaller::HumanScript;
    let snapshot = state.agents.snapshot();
    let rows = snapshot.as_array().unwrap();
    let listed = list(&state, &caller, rows, true, false, None, 50);
    let invalid_row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["sessionId"] == "dev-relay:12345678")
        .expect("dev-relay session row");
    assert!(
        invalid_row.get("ref").is_none(),
        "invalid sessionId must not emit a broken ref: {invalid_row}"
    );

    // Live ambiguous prefix fails closed in history resolution.
    let ambig_err = resolve_history_session(&state, "claude:ambig").unwrap_err();
    assert_eq!(ambig_err["ok"], false);
    assert_eq!(ambig_err["code"], "ambiguousTarget");

    // Evicted session only present in collab_audit resolves via ref link prefix.
    let evicted_id = "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";
    let audit_row: crate::agents::collab::PeerAuditEntry = serde_json::from_value(json!({
        "id": "aud-1",
        "at": 100,
        "fromLabel": "parent",
        "fromKind": "codex",
        "fromSessionId": "parent-0001",
        "toKind": "codex",
        "toSessionId": evicted_id,
        "action": "send",
        "summary": "run tests",
        "outcome": "delivered"
    }))
    .unwrap();
    state.collab_audit.append(audit_row).unwrap();
    let ref_link = "[Worker](askhuman://agent/codex:0195a1b2-3c4d-7e8f)";
    assert_eq!(
        resolve_history_session(&state, ref_link).unwrap(),
        evicted_id
    );

    // Second evicted audit session with colliding prefix causes fail-closed ambiguity.
    let audit_row2: crate::agents::collab::PeerAuditEntry = serde_json::from_value(json!({
        "id": "aud-2",
        "at": 101,
        "fromLabel": "parent",
        "fromKind": "codex",
        "fromSessionId": "parent-0001",
        "toKind": "codex",
        "toSessionId": "0195a1b2-3c4d-7e8f-9999-ffffffffffff",
        "action": "send",
        "summary": "run tests 2",
        "outcome": "delivered"
    }))
    .unwrap();
    state.collab_audit.append(audit_row2).unwrap();
    let evicted_ambig = resolve_history_session(&state, ref_link).unwrap_err();
    assert_eq!(evicted_ambig["ok"], false);
    assert_eq!(evicted_ambig["code"], "ambiguousTarget");
}

#[tokio::test]
async fn ended_send_resolves_ended_records_and_wakes_native_channels() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    end_session(&state, AgentKind::Cursor, "ended-cursor-001", None);
    end_session(&state, AgentKind::Antigravity, "ended-ag-app-001", None);
    end_session(&state, AgentKind::Dsh, "ended-dsh-001", None);
    end_session(&state, AgentKind::Pi, "ended-pi-001", None);
    for (kind, sid) in [
        (AgentKind::Cursor, "ended-cursor-001"),
        (AgentKind::Antigravity, "ended-ag-app-001"),
        (AgentKind::Dsh, "ended-dsh-001"),
        (AgentKind::Pi, "ended-pi-001"),
    ] {
        assert!(!state.agents.has_active_session(kind, sid));
        assert!(state.agents.ended_session_ids().iter().any(|id| id == sid));
    }

    let snapshot = state.agents.snapshot();
    let rows = snapshot.as_array().unwrap();
    let by_kind_id = resolve_target(rows, "cursor:ended-cursor-001").unwrap();
    let by_prefix = resolve_target(rows, "ended-cur").unwrap();
    assert_eq!(by_kind_id["sessionId"], "ended-cursor-001");
    assert_eq!(by_kind_id["state"], "ended");
    assert_eq!(by_prefix["sessionId"], "ended-cursor-001");

    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Claude,
        session_id: "lead-1".into(),
        title: Some("Lead".into()),
    };
    let chats = FakeEndedChats {
        state: Some(state.clone()),
        cursor_ready: true,
        ag_ls_ready: true,
        dsh_ready: true,
        pi_ready: true,
        ..Default::default()
    };

    // --no-wake still rejects resumable ended sessions with notWorking.
    let no_wake = send_with(
        &state,
        &cfg,
        &caller,
        by_prefix,
        CollabAction::Send {
            target: "ended-cur".into(),
            message: "do not wake".into(),
            attachments: vec![],
            no_wake: true,
            idle_only: false,
            dry_run: false,
        },
        chats.clone(),
    )
    .await
    .unwrap();
    assert_eq!(no_wake["ok"], false);
    assert_eq!(no_wake["code"], "notWorking");
    assert!(chats.sent.lock().unwrap().is_empty());

    for (target, expected_transport, idle_only) in [
        ("ended-cur", "cursorDesktop", true),
        ("antigravity:ended-ag-app-001", "antigravityLs", false),
        ("dsh:ended-dsh-001", "dshHost", false),
        ("pi:ended-pi-001", "piControl", false),
    ] {
        let row = resolve_target(rows, target).unwrap();
        let plan = send_with(
            &state,
            &cfg,
            &caller,
            row,
            CollabAction::Send {
                target: target.into(),
                message: format!("wake {target}"),
                attachments: vec![],
                no_wake: false,
                idle_only,
                dry_run: true,
            },
            chats.clone(),
        )
        .await
        .unwrap();
        assert_eq!(plan["ok"], true, "{target}");
        assert_eq!(plan["quiescence"], "ended", "{target}");
        assert_eq!(plan["reason"], Value::Null, "{target}");
        assert_eq!(plan["transport"], expected_transport, "{target}");
        assert_eq!(plan["wouldWake"], true, "{target}");
        assert_eq!(plan["requiresApproval"], false, "{target}");

        let sent = send_with(
            &state,
            &cfg,
            &caller,
            row,
            CollabAction::Send {
                target: target.into(),
                message: format!("wake {target}"),
                attachments: vec![],
                no_wake: false,
                idle_only,
                dry_run: false,
            },
            chats.clone(),
        )
        .await
        .unwrap();
        assert_eq!(sent["ok"], true, "{target}: {sent}");
        assert_eq!(sent["status"], "accepted", "{target}: {sent}");
        assert_eq!(
            sent["delivery"]["transport"], expected_transport,
            "{target}"
        );
    }
    assert_eq!(chats.sent.lock().unwrap().len(), 4);
    // Both Cursor (via Started) and DSH (via TurnStart) revived cleanly back into active sessions.
    assert!(state
        .agents
        .has_active_session(AgentKind::Cursor, "ended-cursor-001"));
    assert!(state
        .agents
        .has_active_session(AgentKind::Dsh, "ended-dsh-001"));
}

#[tokio::test]
async fn ended_send_rejects_unresumable_sessions_as_session_ended_without_approval_or_budget() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    end_session(&state, AgentKind::Claude, "claude-dead", Some(1111));
    // Antigravity CLI (owner pid present, no App transcript) is never resumable after end.
    end_session(&state, AgentKind::Antigravity, "ag-cli-dead", Some(2222));
    state
        .agents
        .upsert_working(AgentKind::Codex, "codex-desk-dead", None, None);
    state
        .agents
        .set_terminal_for_test("codex-desk-dead", "codex-app");
    state.agents.apply_event(
        AgentKind::Codex,
        LifecycleEvent::SessionEnd,
        "codex-desk-dead",
        None,
        None,
        100,
    );
    end_session(&state, AgentKind::Cursor, "cursor-dead", None);
    end_session(&state, AgentKind::Dsh, "dsh-dead", None);

    let snapshot = state.agents.snapshot();
    let rows = snapshot.as_array().unwrap();
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Pi,
        session_id: "sender-1".into(),
        title: None,
    };
    let chats = FakeEndedChats {
        cursor_ready: false,
        ag_ls_ready: true, // Still blocked for CLI ended sessions.
        dsh_ready: false,
        pi_ready: false,
        ..Default::default()
    };

    for policy in [CollabPolicy::Ask, CollabPolicy::Allow] {
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = policy;
        for (target, idle_only) in [
            ("claude:claude-dead", false),
            ("antigravity:ag-cli-dead", false),
            ("codex:codex-desk-dead", true),
            ("cursor:cursor-dead", false),
            ("dsh:dsh-dead", false),
        ] {
            let row = resolve_target(rows, target).unwrap();
            let plan = send_with(
                &state,
                &cfg,
                &caller,
                row,
                CollabAction::Send {
                    target: target.into(),
                    message: "ping".into(),
                    attachments: vec![],
                    no_wake: false,
                    idle_only,
                    dry_run: true,
                },
                chats.clone(),
            )
            .await
            .unwrap();
            assert_eq!(plan["ok"], true, "{policy:?} {target}");
            assert_eq!(plan["quiescence"], "ended", "{policy:?} {target}");
            assert_eq!(plan["reason"], "sessionEnded", "{policy:?} {target}");
            assert_eq!(plan["wouldWake"], false, "{policy:?} {target}");
            assert_eq!(plan["requiresApproval"], false, "{policy:?} {target}");

            let result = send_with(
                &state,
                &cfg,
                &caller,
                row,
                CollabAction::Send {
                    target: target.into(),
                    message: "ping".into(),
                    attachments: vec![],
                    no_wake: false,
                    idle_only,
                    dry_run: false,
                },
                chats.clone(),
            )
            .await
            .unwrap();
            assert_eq!(result["ok"], false, "{policy:?} {target}");
            assert_eq!(result["code"], "sessionEnded", "{policy:?} {target}");
            assert_eq!(state.registry.active_count(), 0);
        }
    }
    assert!(chats.sent.lock().unwrap().is_empty());
    // None of the unavailable sends consumed rate-limit quota.
    {
        let mut limiter = state.collab_rate_limiter.lock().unwrap();
        for _ in 0..6 {
            limiter
                .check("pi:sender-1", "claude:claude-dead", Instant::now())
                .unwrap();
        }
    }

    // If the native channel disappears between pre-flight and delivery, normalize code & reason.
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
    let race_chats = FakeEndedChats {
        cursor_ready: true,
        cursor_reject: Some("desktopDisconnected"),
        ..Default::default()
    };
    let cursor_row = resolve_target(rows, "cursor:cursor-dead").unwrap();
    let race = send_with(
        &state,
        &cfg,
        &caller,
        cursor_row,
        CollabAction::Send {
            target: "cursor:cursor-dead".into(),
            message: "late disconnect".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: false,
        },
        race_chats,
    )
    .await
    .unwrap();
    assert_eq!(race["ok"], false);
    assert_eq!(race["code"], "sessionEnded");
    assert_eq!(race["reason"], "sessionEnded");
}

#[tokio::test]
async fn ended_send_respects_policy_and_preserves_control_starting() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::super::test_state(dir.path());
    end_session(&state, AgentKind::Cursor, "ended-policy-1", None);
    let snapshot = state.agents.snapshot();
    let row = resolve_target(snapshot.as_array().unwrap(), "cursor:ended-policy-1").unwrap();
    let caller = VerifiedCaller::Agent {
        kind: AgentKind::Claude,
        session_id: "caller-policy".into(),
        title: Some("Lead".into()),
    };
    let chats = FakeEndedChats {
        cursor_ready: true,
        ..Default::default()
    };

    // 1. Deny blocks wake and writes a denied audit entry without sending.
    let mut cfg = AppConfig::default();
    cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
    let denied = send_with(
        &state,
        &cfg,
        &caller,
        row,
        CollabAction::Send {
            target: "cursor:ended-policy-1".into(),
            message: "blocked".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: false,
        },
        chats.clone(),
    )
    .await
    .unwrap();
    assert_eq!(denied["ok"], false);
    assert_eq!(denied["code"], "policyDenied");
    assert!(chats.sent.lock().unwrap().is_empty());
    assert_eq!(
        state.collab_audit.query(Some("caller-policy"), 10).unwrap()[0].outcome,
        "denied"
    );

    // 2. Ask reports requiresApproval=true on dry-run, and runs interactive approval when a host is connected.
    cfg.agent_collaboration.default_policy = CollabPolicy::Ask;
    let plan = send_with(
        &state,
        &cfg,
        &caller,
        row,
        CollabAction::Send {
            target: "cursor:ended-policy-1".into(),
            message: "ask first".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: true,
        },
        chats.clone(),
    )
    .await
    .unwrap();
    assert_eq!(plan["policy"], "ask");
    assert_eq!(plan["reason"], Value::Null);
    assert_eq!(plan["wouldWake"], true);
    assert_eq!(plan["requiresApproval"], true);

    if super::super::has_display() {
        state.draining.store(false, Ordering::SeqCst);
        state.config.lock().unwrap().channels.popup.enabled = true;
        let lease = state.popup_inbox.lock().unwrap().start().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        state
            .popup_inbox
            .lock()
            .unwrap()
            .connect(&lease.token, tx)
            .unwrap();

        for (approve, comment) in [(false, Some("not now")), (true, None)] {
            let send_fut = send_with(
                &state,
                &cfg,
                &caller,
                row,
                CollabAction::Send {
                    target: "cursor:ended-policy-1".into(),
                    message: "please resume".into(),
                    attachments: vec![],
                    no_wake: false,
                    idle_only: false,
                    dry_run: false,
                },
                chats.clone(),
            );
            let answer_fut = async {
                let mut found = None;
                for _ in 0..400 {
                    if let Some(entry) = state
                        .registry
                        .in_flight_confirm_entries()
                        .into_iter()
                        .next()
                    {
                        found = Some(entry);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let entry = found.expect("expected in-flight collab confirm entry");
                assert!(
                    entry.request.title.contains("ended") || entry.request.title.contains("已结束"),
                    "unexpected confirm title: {}",
                    entry.request.title
                );
                let idx = entry
                    .request
                    .choices
                    .iter()
                    .position(|c| {
                        c.id == if approve {
                            Approval::AllowOnce.action_id()
                        } else {
                            Approval::Deny.action_id()
                        }
                    })
                    .unwrap();
                assert!(entry
                    .coordinator
                    .submit_wire(idx, comment.map(str::to_owned), "popup")
                    .unwrap());
            };
            let (res, ()) = tokio::join!(send_fut, answer_fut);
            let res = res.unwrap();
            if approve {
                assert_eq!(res["ok"], true, "{res}");
                assert_eq!(res["delivery"]["transport"], "cursorDesktop");
            } else {
                assert_eq!(res["ok"], false, "{res}");
                assert_eq!(res["code"], "policyDenied");
                assert_eq!(res["reason"], "not now");
            }
        }
        assert_eq!(chats.sent.lock().unwrap().len(), 1);
    }

    // 3. An in-flight wake on an ended session preserves controlStarting instead of sessionEnded.
    end_session(&state, AgentKind::Cursor, "ended-policy-busy", None);
    let busy_snap = state.agents.snapshot();
    let busy_row =
        resolve_target(busy_snap.as_array().unwrap(), "cursor:ended-policy-busy").unwrap();
    state
        .agent_controls
        .begin(crate::agents::control::Operation {
            id: "00000000-0000-0000-0000-000000000001".into(),
            kind: AgentKind::Cursor,
            session_id: "ended-policy-busy".into(),
            phone_id: "console".into(),
            generation: None,
            text: "in flight".into(),
            files: vec![],
            expected_result_id: None,
            status: "queued".into(),
            reason: None,
            turn_id: None,
            transport: Some(crate::agents::messenger::Transport::CursorDesktop),
            wakes: true,
        })
        .unwrap();
    cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
    let busy_plan = send_with(
        &state,
        &cfg,
        &caller,
        busy_row,
        CollabAction::Send {
            target: "cursor:ended-policy-busy".into(),
            message: "second wake".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: true,
        },
        chats.clone(),
    )
    .await
    .unwrap();
    assert_eq!(busy_plan["reason"], "controlStarting");
    assert_eq!(busy_plan["wouldWake"], false);

    let busy_send = send_with(
        &state,
        &cfg,
        &caller,
        busy_row,
        CollabAction::Send {
            target: "cursor:ended-policy-busy".into(),
            message: "second wake".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: false,
        },
        chats,
    )
    .await
    .unwrap();
    assert_eq!(busy_send["ok"], false);
    assert_eq!(busy_send["code"], "controlStarting");
}
