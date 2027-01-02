use super::*;

fn reg() -> AgentRegistry {
    AgentRegistry::new()
}

fn observed(turn: &str, outcome: Option<super::super::result::TurnOutcome>) -> Observation {
    Observation {
        turn_id: Some(turn.into()),
        result: outcome.map(|outcome| TurnResult {
            notify: None,
            source: None,
            id: String::new(),
            outcome,
            turn_id: Some(turn.into()),
            reason: None,
            summary: None,
            at: 0,
        }),
        ..Observation::default()
    }
}

fn bind_spawn(r: &AgentRegistry, kind: AgentKind, sid: &str, generation: u64) -> bool {
    let parent = (AgentKind::Claude, "parent".to_owned());
    r.bind_collab_spawn(
        kind,
        sid,
        Some(generation),
        Some(parent.clone()),
        Some("worker".into()),
        1,
        Some(parent),
        Some("split".into()),
        Some("rex".into()),
        false,
        crate::agents::collab::SpawnPermission::AgentDefault,
        Some(LaunchProcessOwnership {
            launch_id: "launch".into(),
            has_wrapper: true,
            ctrl_socket_path: Some("wrapper.sock".into()),
        }),
        Some(OwnedRexBlock {
            server: None,
            session_id: "rex".into(),
            window_id: "window".into(),
            block_id: sid.into(),
            parent_window_id: Some("window".into()),
            parent_block_id: Some("main".into()),
            dedicated_window: false,
            launch_id: "launch".into(),
        }),
    )
}

fn approved_child(kind: AgentKind) -> AgentRegistry {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionStart,
        "parent",
        None,
        None,
        90,
    );
    r.apply_observed(
        kind,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        100,
        Some(&observed("t", None)),
    );
    assert!(bind_spawn(&r, kind, "s", 0));
    let approval = r.approve_end(kind, "s", 101, None).unwrap();
    assert_eq!(approval.turn_gen, 1);
    assert_eq!(approval.turn_id.as_deref(), Some("t"));
    assert_eq!(approval.approved_at, 101);
    r
}

#[test]
fn anonymous_activity_preserves_approval_until_an_actual_turn_boundary() {
    use LifecycleEvent::*;
    let kind = AgentKind::Codex;
    let r = reg();
    assert!(r.upsert_working(kind, "s", None, None));
    let first = r.approve_end(kind, "s", 101, None).unwrap();
    assert_eq!(first.turn_gen, 1);
    assert!(first.turn_id.is_none());
    for tool_finished in [false, true] {
        let poll = Observation {
            tool_finished,
            ..Observation::default()
        };
        let applied = r.apply_observed(kind, Activity, "s", None, None, 102, Some(&poll));
        assert!(applied.accepted && !applied.changed);
    }
    r.set_current_tool(kind, "s", None, "Read".into(), None);
    assert!(!r.upsert_working(kind, "s", None, None));
    assert_eq!(
        r.active_record(kind, "s").unwrap().approved_end,
        Some(first)
    );
    assert!(r.apply_event(kind, TurnStart, "s", None, None, 103));
    assert!(!r.is_approved_end(kind, "s"));
    assert_eq!(r.approve_end(kind, "s", 104, None).unwrap().turn_gen, 2);
    for use_tool in [true, false] {
        r.apply_event(kind, TurnEnd, "s", None, None, 105);
        let before = r.approve_end(kind, "s", 106, None).unwrap();
        if use_tool {
            r.set_current_tool(kind, "s", None, "Read".into(), None);
        } else {
            assert!(r.upsert_working(kind, "s", None, None));
        }
        let rec = r.active_record(kind, "s").unwrap();
        assert_eq!(rec.turn_gen, before.turn_gen + 1);
        assert!(rec.approved_end.is_none());
    }
}

#[test]
fn inferred_idle_and_non_completed_results_cannot_arm_approval() {
    use super::super::result::TurnOutcome::*;
    let kind = AgentKind::Codex;
    for outcome in [Failed, Incomplete, Interrupted, Unknown] {
        let r = approved_child(kind);
        if outcome == Failed {
            assert!(r.force_idle("s"));
        } else {
            assert!(r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
        }
        let approval = r.active_record(kind, "s").unwrap().approved_end.unwrap();
        assert_eq!((approval.completed_at, approval.due_at), (None, None));
        assert!(!r.arm_due_at_if_eligible(kind, "s", true, 30, 110));
        assert!(!r.reconcile_auto_close_schedules(true, 30, false, 110));
        let result = observed("t", Some(outcome));
        assert!(
            r.apply_observed(
                kind,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                120,
                Some(&result)
            )
            .accepted
        );
        assert!(!r.is_approved_end(kind, "s"));
        assert!(!r.arm_due_at_if_eligible(kind, "s", true, 30, 120));
        assert!(!r.has_pending_auto_close_deadline(true, 30));
    }
}

#[test]
fn enriched_completion_preserves_the_deadline_but_outcome_upgrade_revokes_it() {
    use super::super::result::TurnOutcome;
    let kind = AgentKind::Codex;
    let r = approved_child(kind);
    let apply = |obs: &Observation, ts| {
        assert!(
            r.apply_observed(
                kind,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                ts,
                Some(obs)
            )
            .accepted
        );
    };
    let mut completed = observed("t", Some(TurnOutcome::Completed));
    apply(&completed, 110);
    assert!(r.arm_due_at_if_eligible(kind, "s", true, 30, 110));
    let before = r.active_record(kind, "s").unwrap().approved_end.unwrap();
    assert_eq!((before.completed_at, before.due_at), (Some(110), Some(140)));
    assert_eq!(
        before.completed_result_id,
        Some(r.last_turn_result(kind, "s").unwrap().id)
    );
    completed.result.as_mut().unwrap().notify = Some(true);
    apply(&completed, 115);
    assert!(!r.arm_due_at_if_eligible(kind, "s", true, 30, 115));
    assert_eq!(
        r.active_record(kind, "s").unwrap().approved_end,
        Some(before)
    );
    apply(&observed("t", Some(TurnOutcome::Interrupted)), 120);
    assert!(!r.is_approved_end(kind, "s"));
    assert!(!r.has_pending_auto_close_deadline(true, 30));
}

#[test]
fn scheduling_recomputes_from_completion_and_excludes_degraded_wrappers() {
    use super::super::result::TurnOutcome;
    let kind = AgentKind::Codex;
    let r = approved_child(kind);
    let completed = observed("t", Some(TurnOutcome::Completed));
    r.apply_observed(
        kind,
        LifecycleEvent::TurnEnd,
        "s",
        None,
        None,
        120,
        Some(&completed),
    );
    let approval = || r.active_record(kind, "s").unwrap().approved_end.unwrap();
    assert!(!r.arm_due_at_if_eligible(kind, "s", false, 30, 120));
    assert!(!r.arm_due_at_if_eligible(kind, "s", true, 0, 120));
    assert!(r.reconcile_auto_close_schedules(true, 30, false, 125));
    assert_eq!(approval().due_at, Some(150));
    assert!(r.has_pending_auto_close_deadline(true, 30));
    assert!(!r.has_pending_auto_close_deadline(false, 30));
    assert!(!r.has_pending_auto_close_deadline(true, 0));
    assert!(r.reconcile_auto_close_schedules(false, 30, false, 130));
    assert_eq!(approval().due_at, None);
    assert!(r.reconcile_auto_close_schedules(true, 600, true, 1000));
    assert_eq!(approval().due_at, Some(1060));
    assert!(r.reconcile_auto_close_schedules(true, 0, false, 1010));
    assert_eq!(approval().due_at, None);
    assert!(r.reconcile_auto_close_schedules(true, 15, true, 1020));
    assert_eq!(approval().due_at, Some(1035));
    assert!(!r.set_auto_close_due_at(kind, "s", 1, Some(1200)));
    assert_eq!(approval().due_at, Some(1035));
    r.inner
        .lock()
        .unwrap()
        .active_record_mut(kind, "s")
        .unwrap()
        .process_ownership
        .as_mut()
        .unwrap()
        .ctrl_socket_path = None;
    assert!(!r.has_pending_auto_close_deadline(true, 15));
    assert!(r.due_auto_close_candidates(true, 15, 2000).is_empty());
    assert!(r.reconcile_auto_close_schedules(true, 15, false, 1100));
    assert!(!r.arm_due_at_if_eligible(kind, "s", true, 15, 1100));
    assert_eq!(
        (approval().completed_at, approval().due_at),
        (Some(120), None)
    );
}

#[test]
fn only_due_active_children_are_returned_in_deadline_order() {
    use super::super::result::TurnOutcome;
    let kind = AgentKind::Codex;
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionStart,
        "parent",
        None,
        None,
        90,
    );
    for (sid, due) in [
        ("last", 150),
        ("first", 130),
        ("later", 200),
        ("cleared", 120),
    ] {
        r.apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 100);
        assert!(bind_spawn(&r, kind, sid, 0));
        r.approve_end(kind, sid, 101, None).unwrap();
        let end = observed("t", Some(TurnOutcome::Completed));
        r.apply_observed(
            kind,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            110,
            Some(&end),
        );
        assert!(r.set_auto_close_due_at(kind, sid, 0, Some(due)));
    }
    assert!(r.clear_approved_end(kind, "cleared"));
    assert!(!r.clear_approved_end(kind, "cleared"));
    let due = r.due_auto_close_candidates(true, 30, 150);
    assert_eq!(
        due.iter()
            .map(|r| r.session_id.as_str())
            .collect::<Vec<_>>(),
        ["first", "last"]
    );
    assert!(r.due_auto_close_candidates(false, 30, 150).is_empty());
    r.apply_event(kind, LifecycleEvent::SessionEnd, "first", None, None, 140);
    assert!(r.is_approved_end(kind, "first"));
    assert!(r.due_auto_close_candidates(true, 30, 140).is_empty());
}

#[test]
fn snapshot_exposes_spawn_and_approval_but_only_persistence_carries_wrapper_paths() {
    let kind = AgentKind::Codex;
    let r = approved_child(kind);
    let snapshot = r.snapshot();
    let child = &snapshot[1];
    assert_eq!(child["spawnedByCollab"], true);
    assert_eq!(child["keepOpen"], false);
    assert_eq!(child["supervisionSource"], "spawn");
    assert_eq!(child["processGen"], 0);
    assert_eq!(child["approvedEnd"]["turnId"], "t");
    assert!(child.get("processOwnership").is_none());
    assert!(child.get("ownedRexBlock").is_none());
    let rec = r.active_record(kind, "s").unwrap();
    let restored: AgentRecord =
        serde_json::from_value(serde_json::to_value(&rec).unwrap()).unwrap();
    assert_eq!(restored.process_ownership, rec.process_ownership);
    assert_eq!(restored.owned_rex_block, rec.owned_rex_block);
    assert_eq!(restored.approved_end, rec.approved_end);
    assert_eq!(
        r.owned_rex_blocks_in_window(None, "rex", "window"),
        [(kind, "s".into(), rec.owned_rex_block.unwrap())]
    );
    assert!(r
        .owned_rex_blocks_in_window(Some("other"), "rex", "window")
        .is_empty());
}

#[test]
fn heartbeat_intent_enriches_the_same_result_without_a_new_receipt() {
    use super::super::result::TurnOutcome;
    let r = reg();
    r.apply_observed(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        100,
        Some(&observed("t", None)),
    );
    let mut end = observed("t", Some(TurnOutcome::Completed));
    r.apply_observed(
        AgentKind::Codex,
        LifecycleEvent::TurnEnd,
        "s",
        None,
        None,
        101,
        Some(&end),
    );
    let before = r.last_turn_result(AgentKind::Codex, "s").unwrap();
    end.result.as_mut().unwrap().notify = Some(false);
    assert!(
        r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            102,
            Some(&end)
        )
        .accepted
    );
    let after = r.last_turn_result(AgentKind::Codex, "s").unwrap();
    assert_eq!(after.id, before.id);
    assert_eq!(after.at, before.at);
    assert_eq!(after.notify, Some(false));
    end.result.as_mut().unwrap().notify = None;
    assert!(
        !r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            103,
            Some(&end)
        )
        .accepted
    );
    assert_eq!(
        r.last_turn_result(AgentKind::Codex, "s").unwrap().notify,
        Some(false)
    );
    r.apply_observed(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        104,
        Some(&observed("next", None)),
    );
    assert!(r.last_turn_result(AgentKind::Codex, "s").is_none());
}

#[test]
fn late_end_cannot_stop_a_new_turn_or_replace_its_result() {
    use super::super::result::TurnOutcome;
    let r = reg();
    for (id, at) in [("first", 100), ("second", 200)] {
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            at,
            Some(&observed(id, None)),
        );
    }
    let late = r.apply_observed(
        AgentKind::Grok,
        LifecycleEvent::TurnEnd,
        "s",
        None,
        None,
        210,
        Some(&observed("first", Some(TurnOutcome::Interrupted))),
    );
    assert!(!late.accepted);
    assert_eq!(r.working_count(), 1);
    assert!(r.last_turn_result(AgentKind::Grok, "s").is_none());
}

#[test]
fn antigravity_activity_opens_a_turn_after_a_missed_start() {
    use super::super::result::{observation, TurnOutcome};
    use LifecycleEvent::*;
    let r = reg();
    let kind = AgentKind::Antigravity;
    let apply = |event, input| {
        let obs = observation(kind, event, Some(&input));
        assert!(obs.turn_id.is_none() && !obs.tool_started);
        assert!(
            r.apply_observed(kind, event, "s", None, None, 0, Some(&obs))
                .accepted
        );
    };
    apply(TurnEnd, serde_json::json!({"terminationReason":"ERROR"}));
    assert_eq!(
        r.last_turn_result(kind, "s").unwrap().outcome,
        TurnOutcome::Failed
    );
    let previous = r.approve_end(kind, "s", 100, None).unwrap();
    apply(Activity, serde_json::json!({"invocationNum": 2}));
    assert!(!r.is_approved_end(kind, "s"));
    assert_eq!(
        r.active_record(kind, "s").unwrap().turn_gen,
        previous.turn_gen + 1
    );
    assert!(r.last_turn_result(kind, "s").is_none());
    let id = r.inner.lock().unwrap().active[0]
        .active_turn_id
        .clone()
        .unwrap();
    apply(
        TurnEnd,
        serde_json::json!({"terminationReason":"NO_TOOL_CALL"}),
    );
    let result = r.last_turn_result(kind, "s").unwrap();
    assert_eq!(result.outcome, TurnOutcome::Completed);
    assert_eq!(result.turn_id, Some(id));
    assert_eq!(r.idle_count(), 1);
}

fn after_failure(kind: AgentKind) -> AgentRegistry {
    let r = reg();
    let failure = observed("previous", Some(super::super::result::TurnOutcome::Failed));
    assert!(
        r.apply_observed(
            kind,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            0,
            Some(&failure)
        )
        .accepted
    );
    r
}

#[test]
fn desktop_activity_retires_failure_and_desktop_end_closes_a_native_turn() {
    let kind = AgentKind::Codex;
    let r = after_failure(kind);
    r.update_desktop("s", "Task", "/repo", true);
    assert!(r.last_turn_result(kind, "s").is_none());
    assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
    r.apply_observed(
        kind,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        0,
        Some(&observed("next", None)),
    );
    assert_eq!(
        r.inner.lock().unwrap().active[0].active_turn_id.as_deref(),
        Some("next")
    );
    r.update_desktop("s", "Task", "/repo", false);
    assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
    assert_eq!(r.idle_count(), 1);
}

#[test]
fn unobserved_start_and_end_manage_local_turn_identity() {
    let kind = AgentKind::Claude;
    let r = after_failure(kind);
    assert!(r.apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 0));
    assert!(r.last_turn_result(kind, "s").is_none());
    assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_some());
    assert!(r.apply_event(kind, LifecycleEvent::TurnEnd, "s", None, None, 0));
    assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
}

#[test]
fn inferred_post_tool_activity_cannot_reopen_a_failed_turn() {
    use super::super::result::observation;
    let kind = AgentKind::Claude;
    let r = after_failure(kind);
    let failure = r.last_turn_result(kind, "s").unwrap();
    let event = LifecycleEvent::Activity;
    let post = observation(
        kind,
        event,
        Some(&serde_json::json!({"tool_name":"Bash","tool_response":"ok"})),
    );
    assert!(post.tool_finished);
    assert!(
        !r.apply_observed(kind, event, "s", None, None, 0, Some(&post))
            .accepted
    );
    assert_eq!(r.last_turn_result(kind, "s"), Some(failure));
    assert_eq!(r.idle_count(), 1);

    let named = observation(
        kind,
        event,
        Some(&serde_json::json!({"hook_event_name":"Notification","output":"ok"})),
    );
    assert!(!named.tool_finished);
}

#[test]
fn first_tool_after_idle_retires_the_previous_failure() {
    let kind = AgentKind::Claude;
    let r = after_failure(kind);
    r.set_current_tool(kind, "s", None, "Read".into(), None);
    assert!(r.last_turn_result(kind, "s").is_none());
    assert_eq!(r.working_count(), 1);
}

#[test]
fn a_failed_idle_turn_survives_session_end_and_serialization() {
    use super::super::result::TurnOutcome;
    let r = reg();
    let result = observed("t", Some(TurnOutcome::Failed));
    r.apply_observed(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        "s",
        None,
        None,
        120,
        Some(&result),
    );
    assert_eq!(r.idle_count(), 1);
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionEnd,
        "s",
        None,
        None,
        125,
    );
    let inner = r.inner.lock().unwrap();
    let saved = serde_json::to_vec(&inner.ended[0]).unwrap();
    let restored: AgentRecord = serde_json::from_slice(&saved).unwrap();
    assert_eq!(restored.state, AgentState::Ended);
    assert_eq!(
        restored.last_turn_result.unwrap().outcome,
        TurnOutcome::Failed
    );
}

#[test]
fn silent_lineage_is_immutable_cycle_checked_and_unsupervised() {
    let r = reg();
    let kind = AgentKind::Codex;
    for id in ["parent", "child", "leaf"] {
        r.apply_event(kind, LifecycleEvent::SessionStart, id, None, None, 100);
    }
    assert!(r.set_silent(kind, "child", true));
    assert!(!r.set_silent(kind, "child", true));
    assert!(r.is_silent(kind, "child"));
    assert!(!r.attach_silent_parent(kind, "child", "missing", None));
    assert!(r.attach_silent_parent(kind, "child", "parent", Some("job")));
    assert!(!r.active_record(kind, "child").unwrap().spawned_by_collab);
    assert!(!r.attach_silent_parent(kind, "child", "leaf", None));
    assert!(!r.attach_silent_parent(kind, "parent", "child", None));
    assert_eq!(r.supervisor_of(kind, "child"), None);
    r.apply_event(kind, LifecycleEvent::SessionEnd, "child", None, None, 110);
    assert!(r.is_silent(kind, "child"));
    assert!(r.attach_silent_parent(kind, "leaf", "child", None));
    assert_eq!(r.spawn_depth_of("leaf"), 2);
    assert!(r.set_silent(kind, "child", false));
    assert!(!r.is_silent(kind, "child"));
}

#[test]
fn knowing_a_session_covers_ended_records_and_never_creates_one() {
    let r = reg();
    assert!(!r.knows_session(AgentKind::Cursor, "s"));
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionStart,
        "s",
        None,
        None,
        100,
    );
    assert!(r.knows_session(AgentKind::Cursor, "s"));
    assert!(!r.knows_session(AgentKind::Claude, "s"));
    assert!(!r.knows_session(AgentKind::Cursor, "other"));
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionEnd,
        "s",
        None,
        None,
        110,
    );
    assert!(r.knows_session(AgentKind::Cursor, "s"));
    assert!(!r.knows_session(AgentKind::Cursor, "other"));
    assert_eq!(r.inner.lock().unwrap().active.len(), 0);
    assert_eq!(r.inner.lock().unwrap().ended.len(), 1);
}

#[test]
fn only_a_session_seen_to_end_is_listed_as_ended() {
    let r = reg();
    let event = |event, session: &str, at| {
        r.apply_event(AgentKind::Cursor, event, session, None, None, at);
    };
    // Never tracked, running, and ended: only the last is "ended"; an unknown one is not.
    event(LifecycleEvent::SessionStart, "running", 100);
    event(LifecycleEvent::SessionStart, "gone", 101);
    event(LifecycleEvent::SessionEnd, "gone", 110);
    assert_eq!(r.ended_session_ids(), vec!["gone".to_string()]);
    // Resumed under the same id: it is running again, so it is not over.
    event(LifecycleEvent::SessionStart, "gone", 120);
    assert!(r.ended_session_ids().is_empty());
    event(LifecycleEvent::SessionEnd, "gone", 130);
    assert_eq!(r.ended_session_ids(), vec!["gone".to_string()]);
}

#[test]
fn terminal_before_start_and_duplicate_terminal_do_not_revive_a_turn() {
    use super::super::result::TurnOutcome;
    let r = reg();
    let result = observed("t", Some(TurnOutcome::Interrupted));
    assert!(
        r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            100,
            Some(&result)
        )
        .accepted
    );
    assert!(
        !r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            101,
            Some(&observed("t", None))
        )
        .accepted
    );
    assert!(
        !r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            102,
            Some(&result)
        )
        .accepted
    );
    assert_eq!(r.idle_count(), 1);
    assert!(
        r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            103,
            Some(&observed("next", None))
        )
        .accepted
    );
    assert!(r.last_turn_result(AgentKind::Codex, "s").is_none());
}

#[test]
fn a_stop_candidate_does_not_finish_until_the_idle_backstop_confirms_it() {
    use super::super::result::TurnOutcome;
    let r = approved_child(AgentKind::Grok);
    let mut candidate = observed("t", Some(TurnOutcome::Completed));
    candidate.provisional = true;
    assert!(
        !r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            101,
            Some(&candidate)
        )
        .accepted
    );
    assert_eq!(r.working_count(), 1);
    assert!(r.last_turn_result(AgentKind::Grok, "s").is_none());
    assert!(r.is_approved_end(AgentKind::Grok, "s"));
    assert!(!r.arm_due_at_if_eligible(AgentKind::Grok, "s", true, 30, 101));
    let input = serde_json::json!({"hook_event_name":"Notification"});
    let idle =
        super::super::result::observation(AgentKind::Grok, LifecycleEvent::TurnEnd, Some(&input));
    assert!(
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            160,
            Some(&idle)
        )
        .accepted
    );
    assert_eq!(
        r.last_turn_result(AgentKind::Grok, "s").unwrap().outcome,
        TurnOutcome::Completed
    );
    let approval = r
        .active_record(AgentKind::Grok, "s")
        .unwrap()
        .approved_end
        .unwrap();
    assert_eq!(approval.completed_at, Some(160));
    assert!(r.arm_due_at_if_eligible(AgentKind::Grok, "s", true, 30, 160));
    assert_eq!(r.idle_count(), 2);
}

#[test]
fn a_blocked_stop_candidate_is_invalidated_by_new_tool_work() {
    use super::super::result::TurnOutcome;
    let r = reg();
    r.apply_observed(
        AgentKind::Grok,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        100,
        Some(&observed("t", None)),
    );
    let mut candidate = observed("t", Some(TurnOutcome::Completed));
    candidate.provisional = true;
    r.apply_observed(
        AgentKind::Grok,
        LifecycleEvent::TurnEnd,
        "s",
        None,
        None,
        101,
        Some(&candidate),
    );
    let mut work = observed("t", None);
    work.tool_started = true;
    r.apply_observed(
        AgentKind::Grok,
        LifecycleEvent::Activity,
        "s",
        None,
        None,
        102,
        Some(&work),
    );
    let idle = super::super::result::observation(
        AgentKind::Grok,
        LifecycleEvent::TurnEnd,
        Some(&serde_json::json!({"hook_event_name":"Notification"})),
    );
    r.apply_observed(
        AgentKind::Grok,
        LifecycleEvent::TurnEnd,
        "s",
        None,
        None,
        160,
        Some(&idle),
    );
    assert_eq!(
        r.last_turn_result(AgentKind::Grok, "s").unwrap().outcome,
        TurnOutcome::Unknown
    );
}

#[test]
fn a_very_old_terminal_cannot_replace_the_latest_idle_result() {
    use super::super::result::TurnOutcome;
    let r = reg();
    for index in 0..20 {
        let id = format!("turn-{index}");
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            100 + index * 2,
            Some(&observed(&id, None)),
        );
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            101 + index * 2,
            Some(&observed(&id, Some(TurnOutcome::Completed))),
        );
    }
    assert!(
        !r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            200,
            Some(&observed("turn-0", Some(TurnOutcome::Interrupted)))
        )
        .accepted
    );
    assert_eq!(
        r.last_turn_result(AgentKind::Grok, "s")
            .unwrap()
            .turn_id
            .as_deref(),
        Some("turn-19")
    );
}

#[test]
fn turn_events_toggle_working_idle() {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionStart,
        "s1",
        Some(111),
        None,
        100,
    );
    assert_eq!(r.working_count(), 0);
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "s1",
        Some(111),
        None,
        110,
    );
    assert_eq!(r.working_count(), 1);
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnEnd,
        "s1",
        Some(111),
        None,
        120,
    );
    assert_eq!(r.working_count(), 0);
}

#[test]
fn has_working_is_per_kind_and_ignores_idle_and_ended_sessions() {
    let r = reg();
    assert!(!r.has_working(AgentKind::Cursor));
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "claude",
        Some(111),
        None,
        100,
    );
    assert!(r.has_working(AgentKind::Claude));
    assert!(
        !r.has_working(AgentKind::Cursor),
        "another kind's work does not count"
    );
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionStart,
        "cursor",
        Some(222),
        None,
        100,
    );
    assert!(
        !r.has_working(AgentKind::Cursor),
        "an idle session is not working"
    );
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "cursor",
        Some(222),
        None,
        110,
    );
    assert!(r.has_working(AgentKind::Cursor));
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        "cursor",
        Some(222),
        None,
        120,
    );
    assert!(!r.has_working(AgentKind::Cursor));
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "cursor",
        Some(222),
        None,
        130,
    );
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionEnd,
        "cursor",
        Some(222),
        None,
        140,
    );
    assert!(
        !r.has_working(AgentKind::Cursor),
        "an ended session is not working"
    );
}

#[test]
fn desktop_snapshot_can_interrupt_only_when_the_native_session_is_connected() {
    let r = reg();
    let sid = "desktop-interrupt-snapshot";
    r.update_desktop(sid, "Task", "/repo", true);
    let bridge = crate::codex_desktop::shared();
    for connected in [false, true] {
        bridge.sessions.lock().unwrap().insert(
            sid.into(),
            crate::codex_desktop::Session {
                connected,
                ..Default::default()
            },
        );
        let snapshot = r.snapshot();
        assert_eq!(snapshot[0]["desktop"]["connected"], connected);
        assert_eq!(snapshot[0]["desktop"]["canInterrupt"], connected);
    }
    bridge.sessions.lock().unwrap().remove(sid);
}

#[test]
fn cached_title_preserves_desktop_task_name_and_requires_exact_identity() {
    let r = reg();
    r.update_desktop("desktop-session", "Task name from Codex App", "/repo", true);
    assert_eq!(
        r.cached_session_title(AgentKind::Codex, "desktop-session")
            .as_deref(),
        Some("Task name from Codex App")
    );
    assert!(r
        .cached_session_title(AgentKind::Claude, "desktop-session")
        .is_none());
    assert!(r
        .cached_session_title(AgentKind::Codex, "another-session")
        .is_none());
    r.update_desktop("desktop-session", "  ", "/repo", true);
    assert!(r
        .cached_session_title(AgentKind::Codex, "desktop-session")
        .is_none());
}
#[test]
fn active_session_match_requires_exact_kind_for_every_agent_family() {
    let r = reg();
    for (index, kind) in [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Cursor,
        AgentKind::Grok,
        AgentKind::Pi,
    ]
    .into_iter()
    .enumerate()
    {
        let session_id = format!("session-{index}");
        r.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            &session_id,
            None,
            None,
            100 + index as u64,
        );
        assert!(r.has_active_session(kind, &session_id));
        assert!(!r.has_active_session(AgentKind::Codex, "missing"));
        let other_kind = if kind == AgentKind::Claude {
            AgentKind::Codex
        } else {
            AgentKind::Claude
        };
        assert!(!r.has_active_session(other_kind, &session_id));
    }
    assert!(!r.has_active_session(AgentKind::Codex, ""));
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::SessionEnd,
        "session-1",
        None,
        None,
        200,
    );
    assert!(!r.has_active_session(AgentKind::Codex, "session-1"));
}

#[test]
fn active_time_accumulates_across_turns_without_idle_gaps() {
    let r = reg();
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        100,
    );
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnEnd,
        "s1",
        None,
        None,
        160,
    );
    let idle = r.snapshot();
    let idle = idle
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["sessionId"] == "s1")
        .unwrap();
    assert_eq!(idle["activeElapsedSecs"].as_u64(), Some(60));

    // A one-day Idle gap contributes nothing; the second active interval resumes the total.
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        86_560,
    );
    {
        let inner = r.inner.lock().unwrap();
        let rec = inner
            .active
            .iter()
            .find(|item| item.session_id == "s1")
            .unwrap();
        assert_eq!(rec.active_elapsed_secs, 60);
        assert_eq!(rec.active_since, Some(86_560));
        assert_eq!(active_elapsed_at(rec, 86_590), 90);
    }
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnEnd,
        "s1",
        None,
        None,
        86_590,
    );
    let idle = r.snapshot();
    let idle = idle
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["sessionId"] == "s1")
        .unwrap();
    assert_eq!(idle["activeElapsedSecs"].as_u64(), Some(90));
}

#[test]
fn session_end_freezes_active_time_for_ended_snapshots() {
    let _env = crate::development::testkit::process_env_lock();
    let r = reg();
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        10,
    );
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionEnd,
        "s1",
        None,
        None,
        70,
    );
    let snapshot = r.snapshot();
    let ended = snapshot
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["sessionId"] == "s1")
        .unwrap();
    assert_eq!(ended["state"], "ended");
    assert_eq!(ended["activeElapsedSecs"].as_u64(), Some(60));
    assert!(ended["activeSince"].is_null());
    let watched = r.watch_record("s1").unwrap();
    assert_eq!(watched["state"], "ended");
    assert_eq!(watched["activeElapsedSecs"], 60);
}

#[test]
fn legacy_records_default_active_time_to_zero() {
    let rec: AgentRecord = serde_json::from_value(serde_json::json!({
        "kind": "codex",
        "sessionId": "legacy",
        "startedAt": 10,
        "lastActivity": 20,
        "state": "idle"
    }))
    .unwrap();
    assert_eq!(rec.active_elapsed_secs, 0);
    assert_eq!(rec.active_since, None);
    assert_eq!((rec.process_gen, rec.turn_gen), (0, 0));
    assert!(!rec.spawned_by_collab && !rec.keep_open);
    assert!(rec.supervision_source.is_none() && rec.approved_end.is_none());
    assert!(rec.process_ownership.is_none() && rec.owned_rex_block.is_none());
}

#[test]
fn active_time_fields_round_trip_for_daemon_restore() {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        50,
    );
    let rec = r.inner.lock().unwrap().active[0].clone();
    let restored: AgentRecord = serde_json::from_value(serde_json::to_value(rec).unwrap()).unwrap();
    assert_eq!(restored.active_elapsed_secs, 0);
    assert_eq!(restored.active_since, Some(50));
}

#[test]
fn activity_keeps_working_and_refreshes() {
    // Pre/PostToolUse -> Activity: marks working and refreshes activity without ending the turn.
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "s1",
        Some(111),
        None,
        100,
    );
    assert_eq!(r.working_count(), 1);
    // Later Activity after time advances: stays working and refreshes last_activity.
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::Activity,
        "s1",
        Some(111),
        None,
        500,
    );
    assert_eq!(r.working_count(), 1);
}

#[test]
fn working_backstop_demotes_stale_working() {
    let r = reg();
    // Working with last_activity frozen at t=1.
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "stuck",
        Some(std::process::id()),
        None,
        1,
    );
    assert_eq!(r.working_count(), 1);
    // Small backstop threshold -> demoted to idle.
    assert!(r.working_backstop_sweep(10));
    assert_eq!(r.working_count(), 0);
    assert_eq!(r.idle_count(), 1);
    let snapshot = r.snapshot();
    let stuck = snapshot
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["sessionId"] == "stuck")
        .unwrap();
    // The backstop grace period is not counted as active work.
    assert_eq!(stuck["activeElapsedSecs"].as_u64(), Some(0));
    // Second sweep makes no changes (already idle).
    assert!(!r.working_backstop_sweep(10));
}

fn subagent_activity() -> Observation {
    Observation {
        subagent: true,
        tool_started: true,
        ..Observation::default()
    }
}

#[test]
fn codex_subagent_activity_refreshes_working_backstop_without_touching_tool_or_waking_idle() {
    use LifecycleEvent::{Activity, SessionEnd, TurnEnd, TurnStart};
    let r = reg();
    let kind = AgentKind::Codex;
    let sid = "00000000-0000-4000-8000-000000000001";
    let unknown = "00000000-0000-4000-8000-000000000002";
    r.apply_event(kind, TurnStart, sid, None, None, 1);
    r.set_current_tool(kind, sid, None, "Shell".into(), Some("ls".into()));
    let tool = r.snapshot()[0]["currentTool"].clone();
    assert_eq!(tool["name"], "Shell");
    let now = now_secs();
    r.inner.lock().unwrap().active[0].last_activity = now - WORKING_BACKSTOP_SECS - 1;

    let applied = r.apply_observed(
        kind,
        Activity,
        sid,
        None,
        None,
        now,
        Some(&subagent_activity()),
    );
    assert!(!applied.accepted && !applied.changed);
    assert_eq!(r.snapshot()[0]["lastActivity"], now);
    assert_eq!(r.snapshot()[0]["currentTool"], tool);
    assert!(!r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
    assert_eq!(r.working_count(), 1);

    for event in [TurnEnd, SessionEnd] {
        let applied = r.apply_observed(
            kind,
            event,
            sid,
            None,
            None,
            now,
            Some(&subagent_activity()),
        );
        assert!(!applied.accepted && !applied.changed);
        assert_eq!(r.working_count(), 1);
        assert_eq!(r.snapshot()[0]["currentTool"], tool);
    }

    r.apply_event(kind, TurnEnd, sid, None, None, now + 1);
    assert_eq!(r.idle_count(), 1);
    subagent_event(&r, kind, sid, now + 2);
    subagent_event(&r, kind, unknown, now + 2);
    assert_eq!(r.working_count(), 0);
    assert_eq!(r.idle_count(), 1);
    let snapshot = r.snapshot();
    assert_eq!(snapshot.as_array().unwrap().len(), 1);
    assert_eq!(snapshot[0]["sessionId"], sid);
    assert_eq!(snapshot[0]["lastActivity"], now + 1);
}

#[test]
fn claude_subagent_activity_keeps_a_working_session_from_the_backstop() {
    let r = reg();
    // Working since t=1; the main agent stopped reporting when its Stop left a sub-agent running.
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        1,
    );
    let applied = r.apply_observed(
        AgentKind::Claude,
        LifecycleEvent::Activity,
        "s",
        None,
        None,
        now_secs(),
        Some(&subagent_activity()),
    );
    // The event is still not the session's own: nothing taken, nothing to broadcast.
    assert!(!applied.accepted && !applied.changed);
    assert!(!r.working_backstop_sweep(10));
    assert_eq!(r.working_count(), 1);
}

fn subagent_event(r: &AgentRegistry, kind: AgentKind, session: &str, ts: u64) {
    r.apply_observed(
        kind,
        LifecycleEvent::Activity,
        session,
        None,
        None,
        ts,
        Some(&subagent_activity()),
    );
}

#[test]
fn a_straggling_claude_subagent_event_neither_wakes_nor_creates_a_session() {
    let r = reg();
    // A session that went idle is not woken by a straggling sub-agent event, and a session
    // nobody has heard of is not created by one.
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "idle",
        None,
        None,
        1,
    );
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnEnd,
        "idle",
        None,
        None,
        2,
    );
    subagent_event(&r, AgentKind::Claude, "idle", now_secs());
    subagent_event(&r, AgentKind::Claude, "unknown", now_secs());
    assert_eq!(r.working_count(), 0);
    assert_eq!(r.idle_count(), 1);
    let snapshot = r.snapshot();
    let sessions = snapshot.as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    // The idle session's own clock (it orders the list and ages the record) is left alone too.
    assert_eq!(sessions[0]["lastActivity"], 2);
}

#[test]
fn grok_subagent_events_stay_out_of_the_session_entirely() {
    // Agent-lifecycle spec: a Grok sub-agent's events do not even refresh the working backstop.
    let r = reg();
    r.apply_event(
        AgentKind::Grok,
        LifecycleEvent::TurnStart,
        "grok",
        None,
        None,
        1,
    );
    subagent_event(&r, AgentKind::Grok, "grok", now_secs());
    assert!(r.working_backstop_sweep(10));
    assert_eq!(r.working_count(), 0);
}

#[test]
fn a_claude_session_stays_working_while_its_background_subagent_runs() {
    use super::super::result::{observation, stop_leaves_subagents_running, TurnOutcome};
    use serde_json::json;
    let r = reg();
    let hook = |event: LifecycleEvent, input: serde_json::Value, ts: u64| {
        let observation = observation(AgentKind::Claude, event, Some(&input));
        r.apply_observed(
            AgentKind::Claude,
            event,
            "s",
            None,
            None,
            ts,
            Some(&observation),
        )
    };
    let stop = |tasks: serde_json::Value| json!({"hook_event_name": "Stop", "session_id": "s", "background_tasks": tasks});
    let now = now_secs();

    // The order Claude Code 2.1.321 sent the hooks in (issue #30).
    hook(
        LifecycleEvent::TurnStart,
        json!({"hook_event_name": "UserPromptSubmit", "session_id": "s"}),
        1,
    );
    hook(
        LifecycleEvent::Activity,
        json!({"hook_event_name": "PreToolUse", "session_id": "s", "tool_name": "Agent"}),
        2,
    );
    // The main agent stops while its sub-agent runs. The Stop hook reports that as activity.
    let first_stop = stop(json!([{"id": "ab68", "type": "subagent", "status": "running"}]));
    assert!(stop_leaves_subagents_running(
        AgentKind::Claude,
        &first_stop
    ));
    hook(LifecycleEvent::Activity, first_stop, 3);
    assert_eq!(r.working_count(), 1);

    // From here only the sub-agent reports. Its tool calls neither end the turn nor become the
    // session's tool, and they keep a long-running sub-agent from being timed out.
    let applied = hook(
        LifecycleEvent::Activity,
        json!({"hook_event_name": "PreToolUse", "session_id": "s", "agent_id": "ab68",
            "tool_name": "Bash"}),
        now,
    );
    assert!(!applied.accepted);
    assert!(!r.working_backstop_sweep(10));
    assert_eq!(r.working_count(), 1);

    // The sub-agent hands its result back. That starts a new turn, and the Stop that ends it,
    // with nothing left running, ends the session's work.
    hook(
        LifecycleEvent::TurnStart,
        json!({"hook_event_name": "UserPromptSubmit", "session_id": "s"}),
        now + 1,
    );
    let last_stop = stop(json!([]));
    assert!(!stop_leaves_subagents_running(
        AgentKind::Claude,
        &last_stop
    ));
    hook(LifecycleEvent::TurnEnd, last_stop, now + 2);
    assert_eq!(r.working_count(), 0);
    assert_eq!(
        r.last_turn_result(AgentKind::Claude, "s").unwrap().outcome,
        TurnOutcome::Completed
    );
}

#[test]
fn force_idle_demotes_only_working() {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "s1",
        Some(111),
        None,
        1,
    );
    assert_eq!(r.working_count(), 1);
    // Matches working session -> marks idle.
    assert!(r.force_idle("s1"));
    assert_eq!(r.working_count(), 0);
    assert_eq!(r.idle_count(), 1);
    // Marking an already-idle or unknown session is a no-op.
    assert!(!r.force_idle("s1"));
    assert!(!r.force_idle("nope"));
}

#[test]
fn refresh_by_pids_exempts_inflight_from_backstop() {
    // Case 1: in-flight ask matching pid refreshes activity and prevents backstop demotion.
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "asking",
        Some(4242),
        None,
        1, // Stale last_activity timestamp
    );
    assert!(r.refresh_by_pids(&[4242])); // Refresh to now
    assert!(!r.working_backstop_sweep(10)); // Fresh -> not demoted
    assert_eq!(r.working_count(), 1);

    // Case 2: pid not in the in-flight set -> not refreshed -> stale -> demoted.
    let r2 = reg();
    r2.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "stale",
        Some(4242),
        None,
        1,
    );
    assert!(!r2.refresh_by_pids(&[9999])); // Non-matching pid, not refreshed
    assert!(r2.working_backstop_sweep(10)); // Stale -> demoted
    assert_eq!(r2.working_count(), 0);
}

#[test]
fn refresh_by_session_ids_exempts_pidless_from_backstop() {
    // PID-less agents (Codex app-server / scrubbed Claude) stay exempt via session_id while waiting for a human answer.
    let r = reg();
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "asking",
        None, // No pid (normalized shared app-server)
        None,
        1, // Stale last_activity timestamp
    );
    assert_eq!(r.working_count(), 1);
    // Matches in-flight session -> refreshes to now -> not demoted.
    assert!(r.refresh_by_session_ids(&["asking".to_string()]));
    assert!(!r.working_backstop_sweep(10));
    assert_eq!(r.working_count(), 1);

    // Not in the in-flight set -> not refreshed -> stale -> demoted.
    let r2 = reg();
    r2.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "stale",
        None,
        None,
        1,
    );
    assert!(!r2.refresh_by_session_ids(&["other".to_string()]));
    assert!(r2.working_backstop_sweep(10));
    assert_eq!(r2.working_count(), 0);
    // Empty set -> no match.
    assert!(!r2.refresh_by_session_ids(&[]));
}

#[test]
fn turn_start_without_session_start_registers() {
    // Spec D6: registers even without an initial session-start.
    let r = reg();
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "s1",
        Some(7),
        None,
        100,
    );
    assert_eq!(r.working_count(), 1);
}

const AGY: AgentKind = AgentKind::Antigravity;

fn agy_start(r: &AgentRegistry, sid: &str, pid: u32) {
    r.apply_event(AGY, LifecycleEvent::SessionStart, sid, Some(pid), None, 100);
}

fn agy_other(session_locked_elsewhere: bool) -> Ownership {
    Ownership::PidOwnsOther {
        others: vec!["7bab4aea".into()],
        session_locked_elsewhere,
    }
}

fn agy_turn(
    r: &AgentRegistry,
    sid: &str,
    pid: u32,
    ownership: Ownership,
    live: Option<u32>,
) -> AppliedObservation {
    r.apply_observed_with_presence(
        AGY,
        LifecycleEvent::TurnStart,
        sid,
        Some(pid),
        None,
        200,
        None,
        |p, id| {
            assert_eq!((p, id), (pid, sid));
            assert!(r.inner.try_lock().is_ok());
            ownership.clone()
        },
        |prev| {
            assert!(r.inner.try_lock().is_ok());
            assert_eq!(Some(prev), live);
            true
        },
    )
}

fn assert_agy_active(r: &AgentRegistry, sid: &str, pid: Option<u32>, state: AgentState, ts: u64) {
    let inner = r.inner.lock().unwrap();
    let record = inner.active.iter().find(|r| r.session_id == sid).unwrap();
    assert_eq!(
        (record.pid, record.state, record.last_activity),
        (pid, state, ts)
    );
}

#[test]
fn revival_strip_rebind_and_rotation_revoke_launch_authority() {
    use LifecycleEvent::*;
    let assert_revoked = |rec: &AgentRecord| {
        assert_eq!(rec.process_gen, 1);
        assert!(rec.process_ownership.is_none() && rec.owned_rex_block.is_none());
        assert!(rec.approved_end.is_none());
        assert!(rec.spawned_by_collab);
        assert_eq!(rec.parent_session_id.as_deref(), Some("parent"));
    };
    let kind = AgentKind::Codex;
    let r = approved_child(kind);
    r.apply_event(kind, SessionEnd, "s", None, None, 105);
    assert!(!bind_spawn(&r, kind, "s", 0));
    assert!(r.is_approved_end(kind, "s"));
    r.apply_event(kind, SessionStart, "s", None, None, 110);
    assert_revoked(&r.active_record(kind, "s").unwrap());
    assert!(!bind_spawn(&r, kind, "s", 0));
    assert!(r
        .owned_rex_blocks_in_window(None, "rex", "window")
        .is_empty());

    for has_pid in [true, false] {
        let r = approved_child(AGY);
        if has_pid {
            agy_start(&r, "s", 111);
        }
        assert_eq!(r.process_gen_of(AGY, "s"), Some(0));
        let stripped = r.apply_observed_with_presence(
            AGY,
            SessionStart,
            "s",
            Some(222),
            None,
            110,
            None,
            |_, _| agy_other(false),
            |_| false,
        );
        assert!(stripped.changed);
        let rec = r.active_record(AGY, "s").unwrap();
        assert_eq!(rec.pid, None);
        assert_revoked(&rec);
    }

    let r = approved_child(kind);
    for _ in 0..2 {
        r.apply_event(kind, SessionStart, "s", Some(111), None, 105);
        assert!(r.is_approved_end(kind, "s"));
        assert_eq!(r.process_gen_of(kind, "s"), Some(0));
    }
    assert!(r.apply_event(kind, SessionStart, "s", Some(222), None, 110));
    assert_revoked(&r.active_record(kind, "s").unwrap());

    let r = approved_child(kind);
    r.apply_event(kind, SessionStart, "s", Some(111), None, 105);
    r.apply_event(kind, SessionStart, "other", Some(111), None, 110);
    assert_revoked(r.inner.lock().unwrap().ended.back().unwrap());
}

#[test]
fn late_spawn_binding_checks_generation_supervisor_liveness_and_adoption() {
    let r = reg();
    let kind = AgentKind::Codex;
    let parent = AgentKind::Claude;
    assert!(!bind_spawn(&r, kind, "missing", 0));
    r.apply_event(
        kind,
        LifecycleEvent::SessionStart,
        "s",
        Some(111),
        None,
        100,
    );
    let generation = r.process_gen_of(kind, "s").unwrap();
    r.apply_event(
        kind,
        LifecycleEvent::SessionStart,
        "s",
        Some(222),
        None,
        105,
    );
    assert!(!bind_spawn(&r, kind, "s", generation));
    let rec = r.active_record(kind, "s").unwrap();
    assert!(rec.process_ownership.is_none() && rec.owned_rex_block.is_none());

    r.apply_event(
        parent,
        LifecycleEvent::SessionStart,
        "parent",
        None,
        None,
        110,
    );
    r.apply_event(
        parent,
        LifecycleEvent::SessionEnd,
        "parent",
        None,
        None,
        115,
    );
    assert!(bind_spawn(&r, kind, "s", rec.process_gen));
    let orphan = r.active_record(kind, "s").unwrap();
    assert_eq!(orphan.parent_session_id.as_deref(), Some("parent"));
    assert_eq!(orphan.supervision_source, None);
    assert!(r.supervisor_of(kind, "s").is_none());

    r.apply_event(
        parent,
        LifecycleEvent::SessionStart,
        "parent",
        None,
        None,
        120,
    );
    r.apply_event(
        parent,
        LifecycleEvent::SessionStart,
        "adopter",
        None,
        None,
        120,
    );
    r.apply_event(
        kind,
        LifecycleEvent::SessionStart,
        "adopted",
        None,
        None,
        120,
    );
    assert_eq!(
        r.set_supervisor(kind, "adopted", parent, "adopter"),
        Ok(true)
    );
    assert!(bind_spawn(&r, kind, "adopted", 0));
    let rec = r.active_record(kind, "adopted").unwrap();
    assert_eq!(rec.parent_session_id.as_deref(), Some("parent"));
    assert_eq!(rec.supervisor_session_id.as_deref(), Some("adopter"));
    assert_eq!(rec.supervision_source, Some(SupervisionSource::Adopt));
    assert!(!AgentRegistry::static_auto_close_eligible(&rec, true, 30));
}

#[test]
fn detach_requires_the_observed_supervisor_source_and_process() {
    let kind = AgentKind::Codex;
    let r = approved_child(kind);
    let detach = || r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 0);
    assert!(!r.compare_and_detach(kind, "s", "other", SupervisionSource::Spawn, 0));
    assert!(!r.compare_and_detach(kind, "s", "parent", SupervisionSource::Adopt, 0));
    assert!(r.is_approved_end(kind, "s"));
    assert!(detach());
    assert!(!detach());
    let rec = r.active_record(kind, "s").unwrap();
    assert!(rec.approved_end.is_none() && rec.supervision_source.is_none());
    assert!(rec.supervisor_kind.is_none() && rec.supervisor_session_id.is_none());

    let r = approved_child(kind);
    let parent = AgentKind::Claude;
    r.apply_event(
        parent,
        LifecycleEvent::SessionStart,
        "other",
        None,
        None,
        110,
    );
    assert_eq!(r.set_supervisor(kind, "s", parent, "other"), Ok(true));
    assert!(!r.is_approved_end(kind, "s"));
    assert!(!r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 0));
    assert_eq!(r.supervisor_of(kind, "s"), Some((parent, "other".into())));
    r.approve_end(kind, "s", 111, None).unwrap();
    assert_eq!(
        r.clear_supervisor(kind, "s"),
        Some((parent, "other".into()))
    );
    assert!(!r.is_approved_end(kind, "s"));
    assert_eq!(r.active_record(kind, "s").unwrap().supervision_source, None);

    let r = approved_child(kind);
    for pid in [111, 222] {
        r.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            "s",
            Some(pid),
            None,
            110,
        );
    }
    assert!(!r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 0));
    assert!(r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 1));
}

#[test]
fn parent_exit_can_preserve_a_scheduled_child_for_startup_reconciliation() {
    let kind = AgentKind::Codex;
    let r = approved_child(kind);
    r.apply_event(kind, LifecycleEvent::SessionStart, "other", None, None, 100);
    assert!(bind_spawn(&r, kind, "other", 0));
    assert_eq!(r.active_children_supervised_by("parent").len(), 2);
    assert!(r.reconcile_dead_supervisors().is_empty());
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionEnd,
        "parent",
        None,
        None,
        120,
    );
    assert_eq!(
        r.detach_children_except("parent", &[(kind, "s".into())]),
        [(kind, "other".into())]
    );
    assert_eq!(
        r.reconcile_dead_supervisors(),
        [(kind, "s".into(), "parent".into())]
    );
    assert!(r.is_approved_end(kind, "s"));
    assert_eq!(
        r.detach_children_of_supervisor("parent"),
        [(kind, "s".into())]
    );
    assert!(!r.is_approved_end(kind, "s"));
}

#[test]
fn antigravity_ghost_cannot_rotate_foreground_or_change_live_session() {
    for (ownership, live) in [
        (agy_other(true), None),
        (agy_other(false), Some(15229)),
        (Ownership::LockedByOther, None),
    ] {
        let r = reg();
        agy_start(&r, "7bab4aea", 16184);
        agy_start(&r, "8d6b04cd", 15229);
        let applied = agy_turn(&r, "8d6b04cd", 16184, ownership, live);
        assert_eq!(applied, AppliedObservation::default());
        assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
        assert_agy_active(&r, "8d6b04cd", Some(15229), AgentState::Idle, 100);
    }
}

#[test]
fn antigravity_rechecks_new_foreground_binding_before_rotation() {
    let r = reg();
    let calls = std::cell::Cell::new(0);
    let applied = r.apply_observed_with_presence(
        AGY,
        LifecycleEvent::TurnStart,
        "4872d752",
        Some(16184),
        None,
        200,
        None,
        |pid, _| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                agy_start(&r, "7bab4aea", pid);
                Ownership::OwnedByPid
            } else {
                agy_other(false)
            }
        },
        |_| panic!("no previous owner"),
    );
    assert_eq!(calls.get(), 2);
    assert!(applied.accepted && applied.rotated.is_empty());
    assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
    assert_agy_active(&r, "4872d752", None, AgentState::Working, 200);
}

#[test]
fn antigravity_drops_stale_event_after_repeated_session_handoffs() {
    let r = reg();
    let calls = std::cell::Cell::new(0);
    let applied = r.apply_observed_with_presence(
        AGY,
        LifecycleEvent::TurnStart,
        "8d6b04cd",
        Some(16184),
        None,
        200,
        None,
        |_, sid| {
            calls.set(calls.get() + 1);
            agy_start(&r, sid, 20000 + calls.get());
            Ownership::OwnedByPid
        },
        |_| panic!("confirmed ownership needs no liveness check"),
    );
    assert_eq!(calls.get(), 4);
    assert_eq!(applied, AppliedObservation::default());
    assert_agy_active(&r, "8d6b04cd", Some(20004), AgentState::Idle, 100);
}

#[test]
fn antigravity_headless_turn_clears_dead_active_pid() {
    let r = reg();
    agy_start(&r, "7bab4aea", 16184);
    agy_start(&r, "8d6b04cd", 15229);
    let applied = r.apply_observed_with_presence(
        AGY,
        LifecycleEvent::TurnStart,
        "8d6b04cd",
        Some(16184),
        None,
        200,
        None,
        |_, _| agy_other(false),
        |prev| {
            assert_eq!(prev, 15229);
            false
        },
    );
    assert!(applied.accepted && applied.changed && applied.rotated.is_empty());
    assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
    assert_agy_active(&r, "8d6b04cd", None, AgentState::Working, 200);
}

#[test]
fn antigravity_shared_server_binds_thin_client_pid_without_hijacking_other_sessions() {
    let r = reg();
    let applied = agy_turn(
        &r,
        "8d6b04cd",
        15229,
        Ownership::OwnedBySharedServer(300),
        None,
    );
    assert!(applied.accepted && applied.rotated.is_empty());
    assert_agy_active(&r, "8d6b04cd", Some(15229), AgentState::Working, 200);

    // An unrelated thin client hosting another session must neither rotate that foreground
    // session nor steal 8d6b04cd's live PID.
    agy_start(&r, "7bab4aea", 16184);
    let ignored = agy_turn(
        &r,
        "8d6b04cd",
        16184,
        Ownership::OwnedBySharedServer(300),
        Some(15229),
    );
    assert_eq!(ignored, AppliedObservation::default());
    assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
    assert_agy_active(&r, "8d6b04cd", Some(15229), AgentState::Working, 200);

    // Even when a session has no prior PID, OwnedBySharedServer must not rotate an active
    // session already bound to event_pid; it strips the process binding instead.
    let stripped = agy_turn(
        &r,
        "4872d752",
        16184,
        Ownership::OwnedBySharedServer(300),
        None,
    );
    assert!(stripped.accepted && stripped.rotated.is_empty());
    assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
    assert_agy_active(&r, "4872d752", None, AgentState::Working, 200);
}

#[test]
fn antigravity_headless_turn_has_no_process_binding_even_on_revival() {
    for ended in [false, true] {
        let r = reg();
        agy_start(&r, "7bab4aea", 16184);
        if ended {
            agy_start(&r, "4872d752", 15229);
            r.apply_event(
                AGY,
                LifecycleEvent::SessionEnd,
                "4872d752",
                Some(15229),
                None,
                110,
            );
        }
        let applied = agy_turn(&r, "4872d752", 16184, agy_other(false), None);
        assert!(applied.accepted && applied.rotated.is_empty());
        assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
        assert_agy_active(&r, "4872d752", None, AgentState::Working, 200);
    }
}

#[test]
fn antigravity_fork_rotates_with_confirmed_or_unknown_presence() {
    for ownership in [Ownership::OwnedByPid, Ownership::Unknown] {
        let r = reg();
        agy_start(&r, "4872d752", 16184);
        let applied = agy_turn(&r, "7bab4aea", 16184, ownership, None);
        assert_eq!(applied.rotated, [(AGY, "4872d752".into(), false)]);
        assert_eq!(
            r.inner.lock().unwrap().ended.back().unwrap().state,
            AgentState::Ended
        );
        assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Working, 200);
    }
}

#[test]
fn antigravity_resume_transfers_pid_and_subsequent_hooks_skip_inspection() {
    let r = reg();
    agy_start(&r, "8d6b04cd", 15229);
    let applied = agy_turn(&r, "8d6b04cd", 20000, Ownership::OwnedByPid, None);
    assert!(applied.accepted && applied.rotated.is_empty());
    assert_agy_active(&r, "8d6b04cd", Some(20000), AgentState::Working, 200);
    r.apply_observed_with_presence(
        AGY,
        LifecycleEvent::Activity,
        "8d6b04cd",
        Some(20000),
        None,
        210,
        None,
        |_, _| panic!("stable binding should skip inspection"),
        |_| panic!("stable binding should skip liveness check"),
    );
    assert_agy_active(&r, "8d6b04cd", Some(20000), AgentState::Working, 210);
}

#[test]
fn pid_rotation_ends_previous_session() {
    // Spec D7: a new session on the same pid ends the previous one.
    let r = reg();
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::SessionStart,
        "old",
        Some(42),
        None,
        100,
    );
    let applied = r.apply_observed(
        AgentKind::Codex,
        LifecycleEvent::SessionStart,
        "new",
        Some(42),
        None,
        200,
        None,
    );
    assert_eq!(applied.rotated, [(AgentKind::Codex, "old".into(), false)]);
    let snap = r.snapshot();
    let arr = snap.as_array().unwrap();
    let old = arr.iter().find(|x| x["sessionId"] == "old").unwrap();
    let new = arr.iter().find(|x| x["sessionId"] == "new").unwrap();
    assert_eq!(old["state"], "ended");
    assert_eq!(new["state"], "idle");
}

#[test]
fn session_end_moves_to_ended() {
    let r = reg();
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionStart,
        "s1",
        Some(1),
        None,
        100,
    );
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionEnd,
        "s1",
        Some(1),
        None,
        110,
    );
    let arr = r.snapshot();
    let arr = arr.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["state"], "ended");
}

#[test]
fn ttl_only_affects_pidless_records() {
    let r = reg();
    // Records with a live pid are unaffected by TTL (current test process pid stays alive).
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "withpid",
        Some(std::process::id()),
        None,
        1,
    );
    // PID-less record with stale activity expires via TTL.
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "nopid",
        None,
        None,
        1,
    );
    let mut ended = Vec::new();
    let changed = r.ttl_sweep(&mut ended);
    assert_eq!(
        ended,
        vec![(AgentKind::Claude, "nopid".into(), EndReason::InactivityTtl)]
    );
    assert!(changed);
    let arr = r.snapshot();
    let arr = arr.as_array().unwrap();
    let nopid = arr.iter().find(|x| x["sessionId"] == "nopid").unwrap();
    assert_eq!(nopid["state"], "ended");
    let withpid = arr.iter().find(|x| x["sessionId"] == "withpid").unwrap();
    assert_ne!(withpid["state"], "ended");
}

/// Resume inheritance (spec agent-lifecycle-tracking 2026-07-25): when an event arrives for an ended session,
/// revive the original record preserving accumulated active duration and start time without creating an ended twin.
#[test]
fn resumed_session_inherits_active_total() {
    let r = reg();
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        100,
    );
    // Ended: freezes 100..400 = 300s.
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionEnd,
        "s",
        None,
        None,
        400,
    );
    // Subsequent event (resume): revives the original record.
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "s",
        None,
        None,
        1000,
    );
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        "s",
        None,
        None,
        1600,
    );
    let arr = r.snapshot();
    let arr = arr.as_array().unwrap();
    assert_eq!(arr.len(), 1, "复活而非孪生");
    assert_eq!(arr[0]["state"], "idle");
    assert_eq!(arr[0]["startedAt"], 100);
    assert_eq!(arr[0]["activeElapsedSecs"], 900); // 300 + 600
}

/// Ended-twin consolidation: active records absorb all twins; ended-only twins merge into the newest entry.
#[test]
fn merge_ended_twins_folds_totals() {
    let mk = |sid: &str, elapsed: u64, started: u64, ended_at: u64| AgentRecord {
        failure_retention: None,
        seq: 0,
        kind: AgentKind::Cursor,
        session_id: sid.into(),
        pid: None,
        title: None,
        explicit_title: None,
        explicit_title_baseline: None,
        cwd: None,
        transcript_path: None,
        forked_from_session_id: None,
        silent: false,
        spawned_by_collab: false,
        keep_open: false,
        parent_session_id: None,
        parent_kind: None,
        spawn_label: None,
        spawn_depth: None,
        supervisor_session_id: None,
        supervisor_kind: None,
        supervision_source: None,
        placement_label: None,
        launch_id: None,
        process_gen: 0,
        session_yolo: None,
        process_ownership: None,
        owned_rex_block: None,
        started_at: started,
        last_activity: ended_at,
        codex_host: None,
        active_elapsed_secs: elapsed,
        active_since: None,
        state: AgentState::Ended,
        ended_at: Some(ended_at),
        terminal: None,
        current_tool: None,
        turn_steps: 0,
        turn_started_at: None,
        active_turn_id: None,
        synthetic_turn_id: false,
        turn_gen: 0,
        approved_end: None,
        last_turn_result: None,
        pending_turn_result: None,
        closed_turn_ids: VecDeque::new(),
        last_prompt_sha256: None,
    };
    let mut active = vec![AgentRecord {
        state: AgentState::Working,
        ended_at: None,
        active_elapsed_secs: 500,
        started_at: 5_000,
        ..mk("a", 0, 5_000, 0)
    }];
    let mut ended: VecDeque<AgentRecord> = VecDeque::from(vec![
        mk("a", 1_000, 1_000, 2_000),
        mk("a", 2_000, 2_500, 4_000),
        mk("b", 700, 100, 900),
        mk("b", 300, 1_000, 2_000),
    ]);
    merge_ended_twins(&mut active, &mut ended);
    // Active record absorbs both 'a' twins: 500+1000+2000 with earliest start.
    assert_eq!(active[0].active_elapsed_secs, 3_500);
    assert_eq!(active[0].started_at, 1_000);
    // Both 'b' records merge into one: summed duration and latest ended_at.
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].active_elapsed_secs, 1_000);
    assert_eq!(ended[0].started_at, 100);
    assert_eq!(ended[0].ended_at, Some(2_000));
}

#[test]
fn ended_capped_at_ten() {
    let r = reg();
    for i in 0..15 {
        let s = format!("s{i}");
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionStart,
            &s,
            None,
            None,
            1,
        );
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionEnd,
            &s,
            None,
            None,
            2,
        );
    }
    let arr = r.snapshot();
    let ended: Vec<_> = arr
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["state"] == "ended")
        .collect();
    assert_eq!(ended.len(), MAX_ENDED);
    // Oldest entries are evicted, retaining the latest 10 (s5..s14).
    assert!(ended.iter().any(|x| x["sessionId"] == "s14"));
    assert!(!ended.iter().any(|x| x["sessionId"] == "s0"));
}

#[test]
fn touch_activity_only_existing() {
    let r = reg();
    assert!(!r.touch_activity(AgentKind::Claude, "missing", None));
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionStart,
        "s1",
        None,
        None,
        1,
    );
    assert!(r.touch_activity(AgentKind::Claude, "s1", Some(9)));
}

#[test]
fn fork_parent_is_persisted_in_child_snapshot() {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "child-session",
        None,
        None,
        1,
    );
    assert!(r.set_fork_parent("child-session", "parent-session"));
    assert!(!r.set_fork_parent("child-session", "parent-session"));
    assert!(!r.set_fork_parent("child-session", "child-session"));
    let snapshot = r.snapshot();
    assert_eq!(
        snapshot[0]["forkedFromSessionId"],
        serde_json::json!("parent-session")
    );
}

#[test]
fn launch_identity_is_validated_stable_and_exposed_for_focus() {
    let r = reg();
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "launched-session",
        Some(42),
        None,
        1,
    );
    assert!(!r.set_launch_id("launched-session", "not-a-uuid"));
    let launch_id = "123e4567-e89b-12d3-a456-426614174000";
    assert!(r.set_launch_id("launched-session", launch_id));
    assert!(!r.set_launch_id("launched-session", launch_id));
    assert!(!r.set_launch_id("launched-session", "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"));
    assert_eq!(
        r.focus_identity("launched-session"),
        Some((AgentKind::Codex, Some(42), Some(launch_id.to_string())))
    );
    let snapshot = r.snapshot();
    assert_eq!(snapshot[0]["launchId"], serde_json::json!(launch_id));

    // A one-shot launch UUID already owned by one session cannot be stamped onto another.
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "later-session",
        None,
        None,
        2,
    );
    assert!(!r.set_launch_id("later-session", launch_id));
    assert_eq!(
        r.focus_identity("later-session"),
        Some((AgentKind::Codex, None, None))
    );
}

#[test]
fn pidless_collab_spawn_records_terminal_and_focusable_honestly() {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionStart,
        "parent",
        None,
        None,
        1,
    );
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "rex-child",
        None,
        None,
        2,
    );
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "term-child",
        None,
        None,
        3,
    );
    let rex_launch = "33333333-3333-4333-8333-333333333333";
    let term_launch = "44444444-4444-4444-8444-444444444444";
    assert!(r.bind_collab_spawn(
        AgentKind::Codex,
        "rex-child",
        Some(0),
        Some((AgentKind::Claude, "parent".into())),
        Some("rex".into()),
        1,
        Some((AgentKind::Claude, "parent".into())),
        Some("Rex · split".into()),
        Some("rex".into()),
        false,
        crate::agents::collab::SpawnPermission::AgentDefault,
        None,
        Some(OwnedRexBlock {
            server: None,
            session_id: "rex".into(),
            window_id: "win".into(),
            block_id: "blk".into(),
            parent_window_id: Some("win".into()),
            parent_block_id: Some("master".into()),
            dedicated_window: false,
            launch_id: rex_launch.into(),
        }),
    ));
    assert!(r.set_launch_id("rex-child", rex_launch));

    assert!(r.bind_collab_spawn(
        AgentKind::Codex,
        "term-child",
        Some(0),
        Some((AgentKind::Claude, "parent".into())),
        Some("term".into()),
        1,
        Some((AgentKind::Claude, "parent".into())),
        Some("Terminal.app · tab".into()),
        Some("apple-terminal".into()),
        false,
        crate::agents::collab::SpawnPermission::AgentDefault,
        None,
        None,
    ));
    assert!(r.set_launch_id("term-child", term_launch));

    let rex_rec = r.active_record(AgentKind::Codex, "rex-child").unwrap();
    assert_eq!(rex_rec.terminal.as_deref(), Some("rex"));
    let term_rec = r.active_record(AgentKind::Codex, "term-child").unwrap();
    assert_eq!(term_rec.terminal.as_deref(), Some("apple-terminal"));

    let tray = r.tray_agent_infos();
    let rex_tray = tray.iter().find(|i| i.session_id == "rex-child").unwrap();
    let term_tray = tray.iter().find(|i| i.session_id == "term-child").unwrap();
    assert!(rex_tray.focusable);
    assert!(!term_tray.focusable);
}

#[test]
fn touch_activity_by_pid_matches_existing_only() {
    // MCP fallback without session_id: refresh an existing session matching (kind, pid).
    let r = reg();
    // No record -> miss.
    assert!(!r.touch_activity_by_pid(AgentKind::Codex, 4242));
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "s1",
        Some(4242),
        None,
        1,
    );
    // Match refreshes last_activity.
    assert!(r.touch_activity_by_pid(AgentKind::Codex, 4242));
    // Different agent family -> miss (no cross-family leak).
    assert!(!r.touch_activity_by_pid(AgentKind::Claude, 4242));
    // pid=0 or nonexistent pid -> miss.
    assert!(!r.touch_activity_by_pid(AgentKind::Codex, 0));
    assert!(!r.touch_activity_by_pid(AgentKind::Codex, 9999));
    // Refreshes only; never creates a new session.
    let arr = r.snapshot();
    assert_eq!(arr.as_array().unwrap().len(), 1);
}

#[test]
fn seq_is_monotonic_and_exposed_in_snapshot() {
    let r = reg();
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        1,
    );
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "s2",
        None,
        None,
        2,
    );
    let arr = r.snapshot();
    let arr = arr.as_array().unwrap();
    let s1 = arr.iter().find(|x| x["sessionId"] == "s1").unwrap();
    let s2 = arr.iter().find(|x| x["sessionId"] == "s2").unwrap();
    assert_eq!(s1["seq"], 1);
    assert_eq!(s2["seq"], 2);
    // Ending one and creating another does not reuse numbers (monotonic).
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::SessionEnd,
        "s1",
        None,
        None,
        3,
    );
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "s3",
        None,
        None,
        4,
    );
    let arr = r.snapshot();
    let arr = arr.as_array().unwrap();
    let s3 = arr.iter().find(|x| x["sessionId"] == "s3").unwrap();
    assert_eq!(s3["seq"], 3);
}

#[test]
fn current_tool_set_clear_and_snapshot_injection() {
    let r = reg();
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        1,
    );
    // set: snapshot exposes currentTool.
    r.set_current_tool(
        AgentKind::Cursor,
        "s1",
        None,
        "Shell".into(),
        Some("cargo test".into()),
    );
    let snap = r.snapshot();
    let s1 = snap
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["sessionId"] == "s1")
        .unwrap()
        .clone();
    assert_eq!(s1["currentTool"]["name"], "Shell");
    assert_eq!(s1["currentTool"]["object"], "cargo test");
    assert!(s1["currentTool"]["at"].as_u64().is_some());
    // clear: currentTool is omitted.
    r.clear_current_tool(AgentKind::Cursor, "s1");
    let snap = r.snapshot();
    let s1 = snap
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["sessionId"] == "s1")
        .unwrap()
        .clone();
    assert!(s1.get("currentTool").is_none());
}

#[test]
fn turn_steps_count_and_reset() {
    let r = reg();
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        10,
    );
    // Two PreToolUse events -> step 2; turnStartedAt stays at turn-start time.
    r.set_current_tool(AgentKind::Cursor, "s1", None, "Read".into(), None);
    r.set_current_tool(AgentKind::Cursor, "s1", None, "Shell".into(), None);
    let snap = r.snapshot();
    let s1 = snap
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["sessionId"] == "s1")
        .unwrap()
        .clone();
    assert_eq!(s1["turnSteps"].as_u64(), Some(2));
    assert_eq!(s1["turnStartedAt"].as_u64(), Some(10));
    // turn-end resets counters; next turn-start counts from scratch.
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        "s1",
        None,
        None,
        20,
    );
    let snap = r.snapshot();
    let s1 = snap
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["sessionId"] == "s1")
        .unwrap()
        .clone();
    assert!(s1.get("turnSteps").is_none());
    assert!(s1.get("turnStartedAt").is_none());
    r.apply_event(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        30,
    );
    r.set_current_tool(AgentKind::Cursor, "s1", None, "Write".into(), None);
    let snap = r.snapshot();
    let s1 = snap
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["sessionId"] == "s1")
        .unwrap()
        .clone();
    assert_eq!(s1["turnSteps"].as_u64(), Some(1));
    assert_eq!(s1["turnStartedAt"].as_u64(), Some(30));
}

#[test]
fn current_tool_cleared_on_turn_end_and_not_persisted() {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        "s1",
        None,
        None,
        1,
    );
    r.set_current_tool(
        AgentKind::Claude,
        "s1",
        None,
        "Read".into(),
        Some("a.rs".into()),
    );
    // Cleared on turn end.
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::TurnEnd,
        "s1",
        None,
        None,
        2,
    );
    let snap = r.snapshot();
    let s1 = snap
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["sessionId"] == "s1")
        .unwrap()
        .clone();
    assert!(s1.get("currentTool").is_none());
    // Transient only: Persisted serialization omits current_tool.
    r.set_current_tool(AgentKind::Claude, "s1", None, "Write".into(), None);
    let inner = r.inner.lock().unwrap();
    let data = Persisted {
        active: inner.active.clone(),
        ended: inner.ended.iter().cloned().collect(),
    };
    drop(inner);
    let json = serde_json::to_string(&data).unwrap();
    assert!(!json.contains("currentTool"));
    assert!(!json.contains("current_tool"));
}

fn failed_record(sid: &str) -> AgentRecord {
    serde_json::from_value(serde_json::json!({
        "kind":"cursor", "sessionId":sid, "startedAt":1, "lastActivity":1,
        "state":"idle", "endedAt":null,
        "lastTurnResult":{"id":"result", "outcome":"failed", "at":1}
    }))
    .unwrap()
}

fn history_child(sid: &str, parent: AgentKind, id: &str, at: u64) -> AgentRecord {
    let mut rec = failed_record(sid);
    rec.parent_kind = Some(parent);
    rec.parent_session_id = Some(id.into());
    rec.last_activity = at;
    rec.state = AgentState::Ended;
    rec.ended_at = Some(at);
    rec
}

#[test]
fn restore_reserves_connecting_ancestors_per_active_identity_across_reloads() {
    use AgentKind::{Claude, Codex, Cursor, Pi};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("agents.json");
    let mut data = Persisted::default();
    for kind in [Claude, Codex] {
        let mut root = failed_record("root");
        root.kind = kind;
        data.active.push(root);
    }
    // Newest leaves arrive first. The oldest record is their only link to the live root.
    for i in (0..70).rev() {
        data.ended.push(history_child(
            &format!("leaf-{i}"),
            Cursor,
            "bridge",
            100 + i,
        ));
        data.ended.push(history_child(
            &format!("direct-{i}"),
            Codex,
            "root",
            200 + i,
        ));
    }
    for i in 0..15 {
        data.ended
            .push(history_child(&format!("ordinary-{i}"), Pi, "root", 300 + i));
    }
    data.ended.push(history_child("pinned", Claude, "root", 2));
    data.ended.push(history_child("bridge", Claude, "root", 1));
    std::fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
    let lease = (Cursor, "pinned".to_owned(), "result".to_owned(), u64::MAX);
    let mut r = AgentRegistry::load_file(&file, &[lease]);
    let total = 2 * MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED;
    assert_eq!(r.ended_session_ids().len(), total + 1);
    assert!(r.knows_session(Cursor, "pinned"));
    r.release_failure(Cursor, "pinned", "result");
    assert!(!r.knows_session(Cursor, "pinned"));
    let expected = r.ended_session_ids();
    assert_eq!(expected.len(), total);
    for id in ["bridge", "leaf-7", "direct-6", "ordinary-5"] {
        assert!(r.knows_session(Cursor, id), "{id}");
    }
    for id in ["leaf-6", "direct-5", "ordinary-4"] {
        assert!(!r.knows_session(Cursor, id), "{id}");
    }
    for _ in 0..3 {
        r.persist_with(|json| crate::integrations::hook_edit::atomic_write(&file, json))
            .unwrap();
        r = AgentRegistry::load_file(&file, &[]);
        assert_eq!(r.ended_session_ids(), expected);
        let inner = r.inner.lock().unwrap();
        assert!(inner.ended.iter().map(|rec| rec.ended_at).is_sorted());
    }
    r.apply_event(Claude, LifecycleEvent::SessionEnd, "root", None, None, 400);
    assert_eq!(
        r.inner.lock().unwrap().ended.len(),
        MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED
    );
    r.apply_event(Codex, LifecycleEvent::SessionEnd, "root", None, None, 401);
    assert_eq!(r.inner.lock().unwrap().ended.len(), MAX_ENDED);
    assert!(!r.knows_session(Cursor, "bridge"));
}

#[cfg(unix)]
#[test]
fn issue45_review_cold_start_detaches_dead_pid_with_live_supervisor() {
    use AgentKind::{Claude, Codex};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("agents.json");
    let r = reg();
    let child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = child.id();
    child.wait_with_output().unwrap();
    r.upsert_working(Claude, "lead", Some(std::process::id()), None);
    r.upsert_working(Codex, "dead", Some(pid), None);
    r.set_supervisor(Codex, "dead", Claude, "lead").unwrap();
    r.persist_with(|json| crate::integrations::hook_edit::atomic_write(&file, json))
        .unwrap();

    let restored = AgentRegistry::load_file(&file, &[]);
    assert!(restored.has_active_session(Claude, "lead"));
    assert!(restored.knows_session(Codex, "dead"));
    assert!(!restored.has_active_session(Codex, "dead"));
    assert_eq!(restored.supervisor_of(Codex, "dead"), None);
    restored.upsert_working(Codex, "dead", None, None);
    assert_eq!(
        restored
            .active_record(Codex, "dead")
            .unwrap()
            .supervision_source,
        None
    );
}

#[test]
fn issue45_adoptions_share_the_active_supervisors_bounded_history_budget() {
    let root = failed_record("supervisor");
    let mut ended = VecDeque::new();
    for i in 0..=MAX_ENDED_PER_ACTIVE_PARENT {
        let mut rec = history_child(
            &format!("adopted-{i}"),
            AgentKind::Claude,
            "previous",
            i as u64,
        );
        rec.kind = AgentKind::Codex;
        rec.supervisor_kind = Some(root.kind);
        rec.supervisor_session_id = Some(root.session_id.clone());
        rec.supervision_source = Some(SupervisionSource::Adopt);
        ended.push_back(rec);
    }
    for i in 0..12 {
        ended.push_back(history_child(
            &format!("other-{i}"),
            AgentKind::Claude,
            "unrelated",
            100 + i,
        ));
    }
    trim_ended(&[root], &mut ended, 0);
    assert_eq!(ended.len(), MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED);
    assert_eq!(ended[0].session_id, "adopted-1");
    trim_ended(&[], &mut ended, 0);
    assert_eq!(ended.len(), MAX_ENDED);
}

#[test]
fn batch_sweeps_wait_for_the_last_connecting_parent_before_trimming() {
    for by_pid in [true, false] {
        let r = reg();
        {
            let mut inner = r.inner.lock().unwrap();
            let mut root = failed_record("root");
            root.last_activity = now_secs();
            inner.active.push(root);
            for i in 0..20 {
                inner.active.push(history_child(
                    &format!("leaf-{i}"),
                    AgentKind::Cursor,
                    "bridge",
                    1,
                ));
            }
            inner
                .active
                .push(history_child("bridge", AgentKind::Cursor, "root", 1));
            for child in &mut inner.active[1..] {
                child.state = AgentState::Idle;
                child.ended_at = None;
                child.pid = by_pid.then_some(0);
            }
        }
        let mut ended = Vec::new();
        if by_pid {
            assert!(r.poll_liveness(&mut ended));
        } else {
            assert!(r.ttl_sweep(&mut ended));
        }
        assert_eq!(ended.len(), 21);
        assert_eq!(r.ended_session_ids().len(), 21);
        assert!(!r.ttl_sweep(&mut Vec::new()));
    }
}

#[test]
fn retained_failures_have_an_independent_cap_and_cycles_use_ordinary_history() {
    let mut ended = VecDeque::new();
    for i in 0..260 {
        let mut rec = history_child(&format!("failure-{i}"), AgentKind::Cursor, "root", i);
        rec.failure_retention = Some(FailureRetention {
            result_id: "result".into(),
            expires_ms: 1000,
        });
        ended.push_back(rec);
    }
    for i in 0..15 {
        let parent = format!("loop-{}", (i + 1) % 15);
        ended.push_back(history_child(
            &format!("loop-{i}"),
            AgentKind::Cursor,
            &parent,
            300 + i,
        ));
    }
    trim_ended(&[failed_record("root")], &mut ended, 500);
    assert_eq!(ended.len(), 256 + MAX_ENDED);
    assert_eq!(ended.front().unwrap().session_id, "failure-4");
    trim_ended(&[failed_record("root")], &mut ended, 1000);
    assert_eq!(ended.len(), MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED);
}

#[test]
fn concurrent_persistence_orders_snapshots_and_releases_the_registry_during_io() {
    use crate::integrations::hook_edit::atomic_write;
    let r = reg();
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("agents.json");
    let barrier = std::sync::Barrier::new(2);
    let kind = AgentKind::Codex;
    r.apply_event(kind, LifecycleEvent::SessionStart, "s", None, None, 100);
    std::thread::scope(|scope| {
        r.persist_with(|first| {
            assert!(r.persist_lock.try_lock().is_err());
            assert!(r.inner.try_lock().is_ok());
            r.apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 110);
            scope.spawn(|| {
                barrier.wait();
                r.persist_with(|second| {
                    let saved: Persisted = serde_json::from_slice(&std::fs::read(&file)?)?;
                    assert_eq!(saved.active[0].turn_gen, 0);
                    atomic_write(&file, second)
                })
                .unwrap();
            });
            barrier.wait();
            atomic_write(&file, first)
        })
        .unwrap();
    });
    let saved: Persisted = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved.active[0].turn_gen, 1);
    let error = r
        .persist_with(|_| anyhow::bail!("write failed"))
        .unwrap_err();
    assert_eq!(error, "write failed");
}

#[test]
fn unhandled_failure_survives_ttl_history_eviction_and_persistence() {
    let registry = AgentRegistry::new();
    registry
        .inner
        .lock()
        .unwrap()
        .active
        .push(failed_record("failed"));
    let deadline = now_secs().saturating_mul(1000) + 86_400_000;
    registry.retain_failure(AgentKind::Cursor, "failed", "result", deadline);
    assert!(registry.ttl_sweep(&mut Vec::new()));
    let mut inner = registry.inner.lock().unwrap();
    assert_eq!(inner.ended.front().unwrap().state, AgentState::Ended);
    for i in 0..30 {
        let mut record = failed_record(&format!("ordinary-{i}"));
        record.state = AgentState::Ended;
        record.ended_at = Some(now_secs());
        inner.push_ended(record);
    }
    assert_eq!(inner.ended.len(), MAX_ENDED + 1);
    let saved = serde_json::to_vec(&Persisted {
        active: inner.active.clone(),
        ended: inner.ended.iter().cloned().collect(),
    })
    .unwrap();
    let restored: Persisted = serde_json::from_slice(&saved).unwrap();
    assert!(restored
        .ended
        .iter()
        .any(|r| r.session_id == "failed" && failure_retained(r, deadline - 1)));
    assert!(!failure_retained(
        restored
            .ended
            .iter()
            .find(|r| r.session_id == "failed")
            .unwrap(),
        deadline
    ));
    drop(inner);
    registry.release_failure(AgentKind::Cursor, "failed", "result");
    assert!(!registry.knows_session(AgentKind::Cursor, "failed"));
}

#[test]
fn cold_load_applies_the_card_journal_before_trimming_unpinned_history() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("agents.json");
    let mut failed = failed_record("failed-before-lease-was-written");
    failed.state = AgentState::Ended;
    let mut ended = vec![failed];
    for i in 0..25 {
        let mut newer = failed_record(&format!("newer-{i}"));
        newer.state = AgentState::Ended;
        ended.push(newer);
    }
    std::fs::write(
        &file,
        serde_json::to_vec(&Persisted {
            active: vec![],
            ended,
        })
        .unwrap(),
    )
    .unwrap();
    let lease = (
        AgentKind::Cursor,
        "failed-before-lease-was-written".into(),
        "result".into(),
        now_secs().saturating_mul(1000) + 86_400_000,
    );
    let restored = AgentRegistry::load_file(&file, &[lease]);
    assert!(restored.knows_session(AgentKind::Cursor, "failed-before-lease-was-written"));
    assert_eq!(restored.inner.lock().unwrap().ended.len(), MAX_ENDED + 1);
    assert!(!AgentRegistry::load_file(&file, &[])
        .knows_session(AgentKind::Cursor, "failed-before-lease-was-written"));
}

#[test]
fn cold_load_drops_the_draft_composers_older_versions_registered() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("agents.json");
    let real = "123e4567-e89b-12d3-a456-426614174000";
    let mut ended_draft = failed_record("empty-state-draft");
    ended_draft.state = AgentState::Ended;
    let mut ended_real = failed_record(real);
    ended_real.state = AgentState::Ended;
    std::fs::write(
        &file,
        serde_json::to_vec(&Persisted {
            active: vec![failed_record("tile-draft-1")],
            ended: vec![ended_draft, ended_real],
        })
        .unwrap(),
    )
    .unwrap();
    let restored = AgentRegistry::load_file(&file, &[]);
    assert!(!restored.knows_session(AgentKind::Cursor, "empty-state-draft"));
    assert!(!restored.knows_session(AgentKind::Cursor, "tile-draft-1"));
    assert!(restored.knows_session(AgentKind::Cursor, real));
}

#[test]
fn stale_result_or_removed_card_does_not_pin_history() {
    let registry = AgentRegistry::new();
    registry
        .inner
        .lock()
        .unwrap()
        .active
        .push(failed_record("failed"));
    let deadline = now_secs().saturating_mul(1000) + 86_400_000;
    registry.retain_failure(AgentKind::Cursor, "failed", "old", deadline);
    assert!(registry.inner.lock().unwrap().active[0]
        .failure_retention
        .is_none());
    registry.retain_failure(AgentKind::Cursor, "failed", "result", deadline);
    registry.reconcile_failure_retention(&[]);
    assert!(registry.inner.lock().unwrap().active[0]
        .failure_retention
        .is_none());
}

// ── Title refresh: the native session name is re-read on a TTL ──

/// A name source the test can change, counting how often it is asked and what the registry
/// held at that moment.
struct FakeNames {
    name: std::cell::RefCell<Option<String>>,
    reads: std::cell::Cell<usize>,
    held: std::cell::RefCell<Vec<Option<String>>>,
}

impl FakeNames {
    fn new(name: Option<&str>) -> Self {
        Self {
            name: std::cell::RefCell::new(name.map(str::to_string)),
            reads: std::cell::Cell::new(0),
            held: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn set(&self, name: Option<&str>) {
        *self.name.borrow_mut() = name.map(str::to_string);
    }

    fn read(&self, _: AgentKind, _: &str, held: Option<String>) -> Option<String> {
        self.reads.set(self.reads.get() + 1);
        self.held.borrow_mut().push(held);
        self.name.borrow().clone()
    }
}

fn start(r: &AgentRegistry, kind: AgentKind, session_id: &str) {
    r.apply_event(
        kind,
        LifecycleEvent::SessionStart,
        session_id,
        Some(111),
        None,
        100,
    );
}

fn secs(base: Instant, n: u64) -> Instant {
    base + Duration::from_secs(n)
}

#[test]
fn a_session_made_ahead_of_its_first_hook_has_no_transcript_until_one_reports() {
    let r = reg();
    // An app created the conversation: registered under its id before any hook ran.
    r.apply_event(
        AgentKind::Antigravity,
        LifecycleEvent::TurnStart,
        "conv-1",
        None,
        Some("/work/app".into()),
        0,
    );
    assert!(!r.has_transcript(AgentKind::Antigravity, "conv-1"));
    assert!(r.set_transcript_path(AgentKind::Antigravity, "conv-1", "/t/transcript".into()));
    assert!(r.has_transcript(AgentKind::Antigravity, "conv-1"));
    // Another family's session of the same id, and an unknown one, have none.
    assert!(!r.has_transcript(AgentKind::Codex, "conv-1"));
    assert!(!r.has_transcript(AgentKind::Antigravity, "other"));
}

fn title_of(r: &AgentRegistry, kind: AgentKind, session_id: &str) -> Option<String> {
    r.cached_session_title(kind, session_id)
}

#[test]
fn title_refresh_reads_the_native_name_again_only_after_the_ttl() {
    let r = reg();
    start(&r, AgentKind::Grok, "g1");
    let names = FakeNames::new(Some("first prompt"));
    let read = |kind, id: &str, held| names.read(kind, id, held);
    let t0 = Instant::now();
    r.refresh_titles_with(None, t0, read);
    assert_eq!(
        title_of(&r, AgentKind::Grok, "g1").as_deref(),
        Some("first prompt")
    );
    assert_eq!(names.reads.get(), 1);

    // A name the agent generated (or the user typed) later is picked up once the throttle
    // has expired, and not before.
    names.set(Some("Generated name"));
    r.refresh_titles_with(None, secs(t0, 9), read);
    assert_eq!(names.reads.get(), 1);
    assert_eq!(
        title_of(&r, AgentKind::Grok, "g1").as_deref(),
        Some("first prompt")
    );
    r.refresh_titles_with(None, secs(t0, 10), read);
    assert_eq!(names.reads.get(), 2);
    assert_eq!(
        title_of(&r, AgentKind::Grok, "g1").as_deref(),
        Some("Generated name")
    );
    // The reader is told which title the record holds.
    assert_eq!(
        names.held.borrow().as_slice(),
        [None, Some("first prompt".to_string())]
    );
}

#[test]
fn title_refresh_keeps_the_held_title_when_the_read_finds_nothing() {
    let r = reg();
    start(&r, AgentKind::Claude, "c1");
    let names = FakeNames::new(Some("Held name"));
    let read = |kind, id: &str, held| names.read(kind, id, held);
    let t0 = Instant::now();
    r.refresh_titles_with(None, t0, read);
    names.set(None);
    r.refresh_titles_with(None, secs(t0, 10), read);
    assert_eq!(names.reads.get(), 2);
    assert_eq!(
        title_of(&r, AgentKind::Claude, "c1").as_deref(),
        Some("Held name")
    );
}

#[test]
fn title_refresh_looks_for_a_missing_title_sooner() {
    let r = reg();
    start(&r, AgentKind::Cursor, "u1");
    let names = FakeNames::new(None);
    let read = |kind, id: &str, held| names.read(kind, id, held);
    let t0 = Instant::now();
    r.refresh_titles_with(None, t0, read);
    assert_eq!(names.reads.get(), 1);
    assert!(title_of(&r, AgentKind::Cursor, "u1").is_none());

    // An untitled session is not re-read on every snapshot either.
    r.refresh_titles_with(None, secs(t0, 2), read);
    assert_eq!(names.reads.get(), 1);
    names.set(Some("Late name"));
    r.refresh_titles_with(None, secs(t0, 3), read);
    assert_eq!(names.reads.get(), 2);
    assert_eq!(
        title_of(&r, AgentKind::Cursor, "u1").as_deref(),
        Some("Late name")
    );

    // Once it has a title the longer throttle applies.
    r.refresh_titles_with(None, secs(t0, 12), read);
    assert_eq!(names.reads.get(), 2);
    r.refresh_titles_with(None, secs(t0, 13), read);
    assert_eq!(names.reads.get(), 3);
}

#[test]
fn title_refresh_covers_ended_records_and_leaves_codex_app_titles_alone() {
    let r = reg();
    start(&r, AgentKind::Claude, "done");
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionEnd,
        "done",
        Some(111),
        None,
        110,
    );
    r.update_desktop("desktop", "Name from Codex App", "/repo", true);
    let names = FakeNames::new(Some("Name on disk"));
    r.refresh_titles_with(None, Instant::now(), |kind, id, held| {
        names.read(kind, id, held)
    });
    // The finished session is still on disk, so it follows renames too; the desktop bridge
    // owns the title of a Codex App session.
    assert_eq!(names.reads.get(), 1);
    assert_eq!(
        title_of(&r, AgentKind::Claude, "done").as_deref(),
        Some("Name on disk")
    );
    assert_eq!(
        title_of(&r, AgentKind::Codex, "desktop").as_deref(),
        Some("Name from Codex App")
    );
}

#[test]
fn title_refresh_forgets_sessions_the_registry_dropped() {
    let r = reg();
    let names = FakeNames::new(Some("name"));
    let read = |kind, id: &str, held| names.read(kind, id, held);
    let t0 = Instant::now();
    start(&r, AgentKind::Claude, "gone");
    r.refresh_titles_with(None, t0, read);
    r.inner.lock().unwrap().active.clear();
    start(&r, AgentKind::Claude, "kept");
    r.refresh_titles_with(None, secs(t0, 1), read);
    let checked: Vec<_> = r
        .inner
        .lock()
        .unwrap()
        .title_checks
        .keys()
        .cloned()
        .collect();
    assert_eq!(checked, [(AgentKind::Claude, "kept".to_string())]);
}

#[test]
fn title_refresh_reads_outside_the_lock_and_yields_to_a_newer_title() {
    let r = reg();
    start(&r, AgentKind::Cursor, "u1");
    r.refresh_titles_with(None, Instant::now(), |_, _, _| {
        // Another thread can take the registry while the files are read; what it stores
        // meanwhile (a desktop push, a new transcript path) is not overwritten.
        let mut inner = r
            .inner
            .try_lock()
            .expect("the registry lock must be free while the names are read");
        inner.active[0].title = Some("Stored meanwhile".into());
        Some("Read from disk".into())
    });
    assert_eq!(
        title_of(&r, AgentKind::Cursor, "u1").as_deref(),
        Some("Stored meanwhile")
    );
}

/// Writes a Pi session file whose name can be changed afterwards, registered like Pi's hook.
fn pi_session(dir: &std::path::Path, session_id: &str) -> std::path::PathBuf {
    let path = dir.join(format!("{session_id}.jsonl"));
    let lines = [
        serde_json::json!({"type":"session","version":3,"id":session_id,"cwd":dir}),
        serde_json::json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"first prompt"}]}}),
    ];
    std::fs::write(
        &path,
        lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    crate::agents::session_paths::register(
        AgentKind::Pi,
        session_id,
        &path.to_string_lossy(),
        Some(&dir.to_string_lossy()),
    )
    .unwrap();
    path
}

fn name_pi_session(path: &std::path::Path, name: &str) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(
        file,
        "\n{}",
        serde_json::json!({"type":"session_info","name":name})
    )
    .unwrap();
}

#[test]
fn title_refresh_follows_a_renamed_session_through_the_real_reader() {
    let dir = tempfile::tempdir().unwrap();
    let sid = "registry-title-refresh-pi";
    let path = pi_session(dir.path(), sid);
    let r = reg();
    start(&r, AgentKind::Pi, sid);
    let read =
        |kind, id: &str, held| super::resolve_list_title(kind, id, held, &Default::default());
    let t0 = Instant::now();
    r.refresh_titles_with(None, t0, read);
    assert_eq!(
        title_of(&r, AgentKind::Pi, sid).as_deref(),
        Some("first prompt")
    );

    name_pi_session(&path, "Renamed Pi session");
    r.refresh_titles_with(None, secs(t0, 10), read);
    assert_eq!(
        title_of(&r, AgentKind::Pi, sid).as_deref(),
        Some("Renamed Pi session")
    );

    // Clearing the name drops it again instead of keeping the stale one.
    name_pi_session(&path, "");
    r.refresh_titles_with(None, secs(t0, 20), read);
    assert_eq!(
        title_of(&r, AgentKind::Pi, sid).as_deref(),
        Some("first prompt")
    );
}

#[test]
fn watch_record_only_refreshes_the_selected_session() {
    let _env = crate::development::testkit::process_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let sid = "registry-watch-pi";
    name_pi_session(&pi_session(dir.path(), sid), "Watched session");
    let r = reg();
    r.upsert_working(AgentKind::Dsh, "other", None, None);
    start(&r, AgentKind::Pi, sid);
    let record = r.watch_record(sid).unwrap();
    assert_eq!(record["title"], "Watched session");
    assert_eq!(record["lastActivity"], 100);
    assert!(record.get("forkReady").is_none());
    let inner = r.inner.lock().unwrap();
    assert_eq!(inner.title_checks.len(), 1);
    assert!(inner
        .title_checks
        .contains_key(&(AgentKind::Pi, sid.into())));
}

#[test]
fn every_list_builder_resolves_the_title_of_a_new_record() {
    let dir = tempfile::tempdir().unwrap();
    let sid = "registry-title-refresh-lists";
    let path = pi_session(dir.path(), sid);
    name_pi_session(&path, "Named Pi session");
    let r = reg();
    start(&r, AgentKind::Pi, sid);
    assert_eq!(
        r.session_display(sid).map(|(title, _)| title).as_deref(),
        Some("Named Pi session")
    );

    let r = reg();
    start(&r, AgentKind::Pi, sid);
    let snap = r.snapshot();
    let entry = snap
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["sessionId"] == sid)
        .unwrap();
    assert_eq!(entry["title"], "Named Pi session");

    let r = reg();
    start(&r, AgentKind::Pi, sid);
    let tray = r.tray_agent_infos();
    assert_eq!(tray.len(), 1);
    assert_eq!(tray[0].title, "Named Pi session");
}

#[test]
fn explicit_title_wins_over_native_refresh_desktop_and_transcript_reset_until_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("session-titles.json");
    super::super::session_titles::with_test_file(&store, || {
        let r = reg();
        r.update_desktop("codex-1", "Desktop Name", "/repo", true);
        assert!(r.set_explicit_title(AgentKind::Codex, "codex-1", Some("Explicit Task 1"), None,));
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
            Some("Explicit Task 1")
        );

        // Desktop auto-title updates, transcript path updates, and native refreshes must not overwrite it.
        r.annotate_desktop("codex-1", "New Desktop Auto Name", "/repo");
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
            Some("Explicit Task 1")
        );
        r.set_transcript_path(AgentKind::Codex, "codex-1", "/tmp/rollout.jsonl".into());
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
            Some("Explicit Task 1")
        );
        let names = FakeNames::new(Some("Native Name"));
        let t0 = Instant::now();
        r.refresh_titles_with(None, t0, |kind, id, held| names.read(kind, id, held));
        assert_eq!(names.reads.get(), 0);
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
            Some("Explicit Task 1")
        );

        // Clearing restores refresh eligibility immediately.
        assert!(r.set_explicit_title(AgentKind::Codex, "codex-1", None, None));
        assert_eq!(title_of(&r, AgentKind::Codex, "codex-1"), None);
        r.refresh_titles_with(None, t0, |kind, id, held| names.read(kind, id, held));
        assert_eq!(names.reads.get(), 1);
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
            Some("Native Name")
        );
    });
}

#[test]
fn manual_rename_supersedes_explicit_title_in_registry_and_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("session-titles.json");
    super::super::session_titles::with_test_file(&store, || {
        let r = reg();
        r.update_desktop("codex-d", "Auto Desktop", "/repo", true);
        super::super::session_titles::set_with_baseline(
            AgentKind::Codex,
            "codex-d",
            "Agent Task 1",
            None,
        )
        .unwrap();
        assert!(r.set_explicit_title(AgentKind::Codex, "codex-d", Some("Agent Task 1"), None));

        // Desktop push without a manual name (threads.name IS NULL) keeps explicit title.
        assert_eq!(
            r.annotate_desktop_manual("codex-d", "Async Auto Title", None, "/repo"),
            None
        );
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
            Some("Agent Task 1")
        );

        // Desktop push with a new manual name supersedes explicit title.
        assert_eq!(
            r.annotate_desktop_manual("codex-d", "User Renamed", Some("User Renamed"), "/repo"),
            Some("User Renamed".into())
        );
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
            Some("User Renamed")
        );

        // Re-applying explicit title with refreshed baseline wins again; same manual name
        // does NOT supersede, while a second manual rename DOES supersede via reconcile.
        super::super::session_titles::set_with_baseline(
            AgentKind::Codex,
            "codex-d",
            "Agent Task 2",
            Some("User Renamed"),
        )
        .unwrap();
        assert!(r.set_explicit_title(
            AgentKind::Codex,
            "codex-d",
            Some("Agent Task 2"),
            Some("User Renamed"),
        ));
        assert!(r
            .reconcile_explicit_titles_with(None, None, |_, _| Some("User Renamed".into()))
            .is_empty());
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
            Some("Agent Task 2")
        );

        let superseded =
            r.reconcile_explicit_titles_with(None, None, |_, _| Some("User Second Rename".into()));
        assert_eq!(
            superseded,
            vec![(
                AgentKind::Codex,
                "codex-d".into(),
                "User Second Rename".into()
            )]
        );
        assert_eq!(
            title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
            Some("User Second Rename")
        );
        assert_eq!(
            super::super::session_titles::get_entry(AgentKind::Codex, "codex-d"),
            None
        );
    });
}

#[test]
fn a_rename_by_hand_over_an_explicit_title_is_filed_in_the_title_history() {
    let dir = tempfile::tempdir().unwrap();
    let history = dir.path().join("history");
    let r = reg();
    // Before the history is watching: the App's own first name is not what is under test.
    r.update_desktop("codex-h", "Auto Desktop", "/repo", true);
    super::super::session_titles::with_test_file(&dir.path().join("titles.json"), || {
        super::super::session_titles::set_with_baseline(
            AgentKind::Codex,
            "codex-h",
            "Agent Task",
            None,
        )
        .unwrap();
        assert!(r.set_explicit_title(AgentKind::Codex, "codex-h", Some("Agent Task"), None));
        super::super::title_history::with_test_store(&history, true, || {
            // A rename in the Codex App takes the title over from the Agent's.
            assert_eq!(
                r.annotate_desktop_manual(
                    "codex-h",
                    "Auto Desktop",
                    Some("Renamed in the app"),
                    "/repo"
                ),
                Some("Renamed in the app".into())
            );
            // The Agent titles the session again; a second rename is noticed on a refresh.
            super::super::session_titles::set_with_baseline(
                AgentKind::Codex,
                "codex-h",
                "Agent Task 2",
                Some("Renamed in the app"),
            )
            .unwrap();
            assert!(r.set_explicit_title(
                AgentKind::Codex,
                "codex-h",
                Some("Agent Task 2"),
                Some("Renamed in the app"),
            ));
            assert_eq!(
                r.reconcile_explicit_titles_with(None, None, |_, _| Some("Renamed again".into()))
                    .len(),
                1
            );
        });
    });
    let filed: Vec<_> = super::super::title_history::recorded_events(&history, "codex", "codex-h")
        .into_iter()
        .map(|event| (event.title, event.src, event.p))
        .collect();
    let by_hand = |title: &str| {
        (
            title.to_string(),
            super::super::title_history::TitleSource::Manual,
            Some("/repo".to_string()),
        )
    };
    assert_eq!(
        filed,
        vec![by_hand("Renamed in the app"), by_hand("Renamed again")]
    );
}

#[test]
fn active_session_by_pid_matches_only_unique_active_owner() {
    let r = reg();
    r.apply_event(
        AgentKind::Claude,
        LifecycleEvent::SessionStart,
        "c1",
        Some(5001),
        None,
        100,
    );
    assert_eq!(
        r.active_session_by_pid(Some(AgentKind::Claude), 5001),
        Some((AgentKind::Claude, "c1".into()))
    );
    assert_eq!(
        r.active_session_by_pid(None, 5001),
        Some((AgentKind::Claude, "c1".into()))
    );
    assert_eq!(r.active_session_by_pid(Some(AgentKind::Codex), 5001), None);
    assert_eq!(r.active_session_by_pid(None, 0), None);
    assert_eq!(r.active_session_by_pid(None, 9999), None);
}

#[test]
fn cursor_molten_tool_hooks_with_session_or_retry_generation_sustain_working_and_close() {
    use super::super::result::{observation, TurnOutcome};
    let r = reg();
    let sid = "4c45aa68-df3e-46b5-916d-427475f1c037";
    let turn_a = "326186bf-12d6-4db8-8d45-473296f1599b";
    let retry_req = "cf9aa5e3-abde-4371-8790-ae196d8c0952";

    let submit = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        Some(&serde_json::json!({
            "hook_event_name": "beforeSubmitPrompt",
            "conversation_id": sid,
            "generation_id": turn_a,
            "model": "claude-sonnet-5-5"
        })),
    );
    assert!(
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            100,
            Some(&submit),
        )
        .accepted
    );

    // Molten headless tool hooks carry `rootSessionId` as `generation_id`, and retried
    // window-hook streams carry a fresh `requestId`. Both must refresh activity without
    // displacing the authoritative turn ID.
    for (gen_id, pre_ts, post_ts) in [(sid, 200, 210), (retry_req, 300, 310)] {
        let pre = observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "preToolUse",
                "conversation_id": sid,
                "generation_id": gen_id,
                "model": "headless",
                "tool_name": "Shell"
            })),
        );
        assert!(
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                pre_ts,
                Some(&pre),
            )
            .accepted
        );
        let post = observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "postToolUse",
                "conversation_id": sid,
                "generation_id": gen_id,
                "model": "headless",
                "tool_name": "Shell"
            })),
        );
        assert!(
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                post_ts,
                Some(&post),
            )
            .accepted
        );
    }

    {
        let inner = r.inner.lock().unwrap();
        assert_eq!(inner.active.len(), 1);
        assert_eq!(inner.active[0].last_activity, 310);
        assert_eq!(inner.active[0].active_turn_id.as_deref(), Some(turn_a));
    }

    let stop = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        Some(&serde_json::json!({
            "hook_event_name": "stop",
            "conversation_id": sid,
            "generation_id": turn_a,
            "status": "completed"
        })),
    );
    assert!(
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            400,
            Some(&stop),
        )
        .accepted
    );
    assert_eq!(r.idle_count(), 1);
    assert_eq!(
        r.last_turn_result(AgentKind::Cursor, sid).unwrap().outcome,
        TurnOutcome::Completed
    );

    // Late IDE preToolUse carrying the closed native turn ID is still rejected.
    let late_pre_closed = observation(
        AgentKind::Cursor,
        LifecycleEvent::Activity,
        Some(&serde_json::json!({
            "hook_event_name": "preToolUse",
            "conversation_id": sid,
            "generation_id": turn_a,
            "tool_name": "Shell"
        })),
    );
    assert!(
        !r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            405,
            Some(&late_pre_closed),
        )
        .accepted
    );

    // Late Molten postToolUse carrying rootSessionId or retry requestId is also rejected.
    for gen_id in [sid, retry_req] {
        let late_post = observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "postToolUse",
                "conversation_id": sid,
                "generation_id": gen_id,
                "tool_name": "Shell"
            })),
        );
        assert!(
            !r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                410,
                Some(&late_post),
            )
            .accepted
        );
    }
    assert_eq!(r.idle_count(), 1);
    assert_eq!(
        r.last_turn_result(AgentKind::Cursor, sid)
            .unwrap()
            .turn_id
            .as_deref(),
        Some(turn_a)
    );
}

#[test]
fn cursor_anonymous_round_without_turn_start_runs_tools_and_closes_under_real_stop() {
    use super::super::result::{observation, TurnOutcome};
    let r = reg();
    let sid = "cursor-anon";
    let pre = |ts| {
        let obs = observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "preToolUse",
                "conversation_id": sid,
                "generation_id": sid,
                "tool_name": "Shell"
            })),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            ts,
            Some(&obs),
        )
    };
    let post = |ts| {
        let obs = observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "postToolUse",
                "conversation_id": sid,
                "generation_id": sid,
                "tool_name": "Shell"
            })),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            ts,
            Some(&obs),
        )
    };
    let stop = |turn_id: &str, status: &str, ts| {
        let obs = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            Some(&serde_json::json!({
                "hook_event_name": "stop",
                "conversation_id": sid,
                "generation_id": turn_id,
                "status": status
            })),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            ts,
            Some(&obs),
        )
    };

    // Round 1 starts without beforeSubmitPrompt: pre must not poison active_turn_id.
    assert!(pre(100).accepted);
    assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
    assert!(post(110).accepted);
    assert!(stop("turn-a", "completed", 120).accepted);
    assert_eq!(r.idle_count(), 1);

    // Round 2 starts via anonymous pre after End(A): retires A's result so post passes,
    // while closed turn-a (even upgraded to error) cannot terminate the new working round.
    assert!(pre(200).accepted);
    assert!(r.last_turn_result(AgentKind::Cursor, sid).is_none());
    assert!(post(210).accepted);
    assert!(!stop("turn-a", "completed", 215).accepted);
    assert!(!stop("turn-a", "error", 216).accepted);
    assert_eq!(r.working_count(), 1);
    assert!(stop("turn-b", "completed", 220).accepted);
    assert_eq!(r.idle_count(), 1);
    assert_eq!(
        r.last_turn_result(AgentKind::Cursor, sid)
            .unwrap()
            .turn_id
            .as_deref(),
        Some("turn-b")
    );
    assert_eq!(
        r.last_turn_result(AgentKind::Cursor, sid).unwrap().outcome,
        TurnOutcome::Completed
    );

    // Late TurnStart binding an already-working anonymous round marks changed for persistence.
    assert!(pre(300).accepted);
    let start_c = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        Some(&serde_json::json!({
            "hook_event_name": "beforeSubmitPrompt",
            "conversation_id": sid,
            "generation_id": "turn-c"
        })),
    );
    let applied = r.apply_observed(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        sid,
        None,
        None,
        305,
        Some(&start_c),
    );
    assert!(applied.accepted && applied.changed);
    assert_eq!(
        r.inner.lock().unwrap().active[0].active_turn_id.as_deref(),
        Some("turn-c")
    );
}

#[test]
fn anonymous_post_never_creates_or_revives_finished_session_but_revives_timed_out_turn() {
    use super::super::result::observation;
    let r = reg();
    let make_post = |sid: &str| {
        observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "postToolUse",
                "conversation_id": sid,
                "generation_id": sid,
                "tool_name": "Shell"
            })),
        )
    };

    // Unknown session: anonymous post must not create a record.
    assert!(
        !r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            "ghost",
            None,
            None,
            100,
            Some(&make_post("ghost")),
        )
        .accepted
    );
    assert!(!r.knows_session(AgentKind::Cursor, "ghost"));

    // Finished session with no last_turn_result: anonymous post must still be rejected.
    let sid = "cursor-timed";
    let start = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        Some(&serde_json::json!({
            "hook_event_name": "beforeSubmitPrompt",
            "conversation_id": sid,
            "generation_id": "turn-1"
        })),
    );
    r.apply_observed(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        sid,
        None,
        None,
        100,
        Some(&start),
    );
    r.apply_observed(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        sid,
        None,
        None,
        110,
        Some(&Observation::default()),
    );
    assert!(r.last_turn_result(AgentKind::Cursor, sid).is_none());
    assert!(
        !r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            115,
            Some(&make_post(sid)),
        )
        .accepted
    );
    assert_eq!(r.idle_count(), 1);

    // Open turn demoted by working_backstop_sweep preserves active_turn_id so a long tool's
    // postToolUse revives it cleanly, and TTL expiry followed by preToolUse revives without
    // dropping the active turn ID.
    let start2 = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        Some(&serde_json::json!({
            "hook_event_name": "beforeSubmitPrompt",
            "conversation_id": sid,
            "generation_id": "turn-2"
        })),
    );
    r.apply_observed(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        sid,
        None,
        None,
        120,
        Some(&start2),
    );
    r.set_current_tool(AgentKind::Cursor, sid, None, "Shell".into(), None);
    {
        let mut inner = r.inner.lock().unwrap();
        inner.active[0].last_activity = now_secs().saturating_sub(WORKING_BACKSTOP_SECS + 10);
    }
    assert!(r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
    {
        let inner = r.inner.lock().unwrap();
        assert_eq!(inner.active[0].state, AgentState::Idle);
        assert!(inner.active[0].current_tool.is_none());
        assert_eq!(inner.active[0].turn_steps, 0);
        assert_eq!(inner.active[0].active_turn_id.as_deref(), Some("turn-2"));
    }
    assert!(
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            now_secs(),
            Some(&make_post(sid)),
        )
        .accepted
    );
    assert_eq!(r.working_count(), 1);

    // After TTL expiry, Molten preToolUse revives the ended record and keeps active_turn_id.
    {
        let mut inner = r.inner.lock().unwrap();
        inner.active[0].last_activity = now_secs().saturating_sub(TTL_SECS + 10);
    }
    assert!(r.ttl_sweep(&mut Vec::new()));
    assert_eq!(r.ended_session_ids(), vec![sid.to_string()]);
    let pre = observation(
        AgentKind::Cursor,
        LifecycleEvent::Activity,
        Some(&serde_json::json!({
            "hook_event_name": "preToolUse",
            "conversation_id": sid,
            "generation_id": sid,
            "tool_name": "Shell"
        })),
    );
    assert!(
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            now_secs(),
            Some(&pre),
        )
        .accepted
    );
    assert_eq!(r.working_count(), 1);
    assert!(r.ended_session_ids().is_empty());
    assert_eq!(
        r.inner.lock().unwrap().active[0].active_turn_id.as_deref(),
        Some("turn-2")
    );
}

#[test]
fn pidless_lifecycle_revival_keeps_only_live_process_bindings() {
    let live = std::process::id();
    for (pid, expected_pid, terminal) in [
        (i32::MAX as u32, None, None),
        (live, Some(live), Some("iterm2")),
    ] {
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "shared-server";
        r.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            sid,
            Some(pid),
            None,
            100,
        );
        r.set_terminal_for_test(sid, "iterm2");
        r.apply_event(kind, LifecycleEvent::SessionEnd, sid, Some(pid), None, 110);
        let seq = {
            let inner = r.inner.lock().unwrap();
            let ended = inner.ended.back().unwrap();
            assert_eq!(ended.pid, Some(pid));
            assert_eq!(ended.terminal.as_deref(), Some("iterm2"));
            ended.seq
        };
        r.apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 120);
        let inner = r.inner.lock().unwrap();
        let revived = &inner.active[0];
        assert_eq!(revived.seq, seq);
        assert_eq!(revived.pid, expected_pid);
        assert_eq!(revived.terminal.as_deref(), terminal);
    }
}

#[test]
fn upsert_working_revives_ended_session_retires_result_and_sanitizes_pid() {
    use super::super::result::observation;
    let r = reg();
    let sid = "cursor-upsert";
    let start = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        Some(&serde_json::json!({
            "hook_event_name": "beforeSubmitPrompt",
            "conversation_id": sid,
            "generation_id": "turn-1"
        })),
    );
    let end = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        Some(&serde_json::json!({
            "hook_event_name": "stop",
            "conversation_id": sid,
            "generation_id": "turn-1",
            "status": "completed"
        })),
    );
    r.apply_observed(
        AgentKind::Cursor,
        LifecycleEvent::TurnStart,
        sid,
        None,
        Some("/repo".into()),
        100,
        Some(&start),
    );
    r.apply_observed(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        sid,
        None,
        None,
        160,
        Some(&end),
    );
    let original_seq = r.inner.lock().unwrap().active[0].seq;
    {
        let mut inner = r.inner.lock().unwrap();
        inner.active[0].last_activity = now_secs().saturating_sub(TTL_SECS + 10);
    }
    assert!(r.ttl_sweep(&mut Vec::new()));
    assert_eq!(r.ended_session_ids(), vec![sid.to_string()]);

    // Upsert revives the ended record in place instead of spawning a twin, and retires the
    // completed turn-1 result so turn-2's Stop is accepted cleanly.
    assert!(r.upsert_working(AgentKind::Cursor, sid, None, None));
    {
        let inner = r.inner.lock().unwrap();
        assert_eq!(inner.active.len(), 1);
        assert!(inner.ended.is_empty());
        assert_eq!(inner.active[0].seq, original_seq);
        assert_eq!(inner.active[0].active_elapsed_secs, 60);
        assert_eq!(inner.active[0].state, AgentState::Working);
        assert!(inner.active[0].last_turn_result.is_none());
    }
    let end2 = observation(
        AgentKind::Cursor,
        LifecycleEvent::TurnEnd,
        Some(&serde_json::json!({
            "hook_event_name": "stop",
            "conversation_id": sid,
            "generation_id": "turn-2",
            "status": "completed"
        })),
    );
    assert!(
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            now_secs(),
            Some(&end2),
        )
        .accepted
    );

    // Revival without an incoming PID drops a dead or rotated PID, while preserving a shared
    // DeepSeek Harness host PID and non-process terminal identities.
    let own_pid = std::process::id();
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::SessionStart,
        "rot-old",
        Some(own_pid),
        None,
        100,
    );
    r.set_terminal_for_test("rot-old", "iterm2");
    r.apply_event(
        AgentKind::Codex,
        LifecycleEvent::SessionStart,
        "rot-new",
        Some(own_pid),
        None,
        110,
    );
    assert!(r.upsert_working(AgentKind::Codex, "rot-old", None, None));
    {
        let inner = r.inner.lock().unwrap();
        let old = inner
            .active
            .iter()
            .find(|rec| rec.session_id == "rot-old")
            .unwrap();
        assert_eq!(old.pid, None);
        assert_eq!(old.terminal, None);
    }

    // Shared Dsh host PID stays intact across revival.
    r.apply_event(
        AgentKind::Dsh,
        LifecycleEvent::SessionStart,
        "dsh-a",
        Some(own_pid),
        None,
        100,
    );
    r.apply_event(
        AgentKind::Dsh,
        LifecycleEvent::SessionStart,
        "dsh-b",
        Some(own_pid),
        None,
        105,
    );
    r.apply_event(
        AgentKind::Dsh,
        LifecycleEvent::SessionEnd,
        "dsh-a",
        Some(own_pid),
        None,
        110,
    );
    assert!(r.upsert_working(AgentKind::Dsh, "dsh-a", None, None));
    {
        let inner = r.inner.lock().unwrap();
        let dsh_a = inner
            .active
            .iter()
            .find(|rec| rec.session_id == "dsh-a")
            .unwrap();
        assert_eq!(dsh_a.pid, Some(own_pid));
    }
}

#[test]
fn force_idle_and_backstop_preserve_turn_identity_and_provisional_stop() {
    use super::super::result::TurnOutcome;
    let r = reg();

    // Codex Desktop force_idle clears display fields but keeps active_turn_id so the 2-second
    // refresh observing the same in-progress turn stays deduplicated.
    r.apply_observed(
        AgentKind::Codex,
        LifecycleEvent::TurnStart,
        "codex-1",
        None,
        None,
        100,
        Some(&observed("t-codex", None)),
    );
    r.set_current_tool(AgentKind::Codex, "codex-1", None, "Shell".into(), None);
    assert!(r.force_idle("codex-1"));
    {
        let inner = r.inner.lock().unwrap();
        let rec = &inner.active[0];
        assert_eq!(rec.state, AgentState::Idle);
        assert!(rec.current_tool.is_none());
        assert_eq!(rec.turn_steps, 0);
        assert_eq!(rec.active_turn_id.as_deref(), Some("t-codex"));
    }
    assert!(
        !r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "codex-1",
            None,
            None,
            102,
            Some(&observed("t-codex", None)),
        )
        .accepted
    );
    assert_eq!(r.working_count(), 0);

    // Grok provisional Stop survives working_backstop_sweep until idle_observed settles it.
    r.apply_observed(
        AgentKind::Grok,
        LifecycleEvent::TurnStart,
        "grok-1",
        None,
        None,
        100,
        Some(&observed("t-grok", None)),
    );
    let mut provisional = observed("t-grok", Some(TurnOutcome::Completed));
    provisional.provisional = true;
    r.apply_observed(
        AgentKind::Grok,
        LifecycleEvent::TurnEnd,
        "grok-1",
        None,
        None,
        101,
        Some(&provisional),
    );
    {
        let mut inner = r.inner.lock().unwrap();
        let rec = inner
            .active
            .iter_mut()
            .find(|rec| rec.session_id == "grok-1")
            .unwrap();
        rec.last_activity = now_secs().saturating_sub(WORKING_BACKSTOP_SECS + 10);
    }
    assert!(r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
    let idle = super::super::result::observation(
        AgentKind::Grok,
        LifecycleEvent::TurnEnd,
        Some(&serde_json::json!({"hook_event_name": "Notification"})),
    );
    assert!(
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "grok-1",
            None,
            None,
            now_secs(),
            Some(&idle),
        )
        .accepted
    );
    let result = r.last_turn_result(AgentKind::Grok, "grok-1").unwrap();
    assert_eq!(result.outcome, TurnOutcome::Completed);
    assert_eq!(result.turn_id.as_deref(), Some("t-grok"));
}

#[test]
fn claude_anonymous_pre_after_end_synthesizes_fresh_turn_id() {
    use super::super::result::observation;
    let r = reg();
    let sid = "claude-anon";
    let start = observation(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        Some(&serde_json::json!({"hook_event_name": "UserPromptSubmit"})),
    );
    let stop = observation(
        AgentKind::Claude,
        LifecycleEvent::TurnEnd,
        Some(&serde_json::json!({"hook_event_name": "Stop"})),
    );
    let pre = observation(
        AgentKind::Claude,
        LifecycleEvent::Activity,
        Some(&serde_json::json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"})),
    );
    let post = observation(
        AgentKind::Claude,
        LifecycleEvent::Activity,
        Some(&serde_json::json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"})),
    );
    r.apply_observed(
        AgentKind::Claude,
        LifecycleEvent::TurnStart,
        sid,
        None,
        None,
        100,
        Some(&start),
    );
    r.apply_observed(
        AgentKind::Claude,
        LifecycleEvent::TurnEnd,
        sid,
        None,
        None,
        110,
        Some(&stop),
    );
    let first_turn = r
        .last_turn_result(AgentKind::Claude, sid)
        .unwrap()
        .turn_id
        .unwrap();

    assert!(
        r.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            200,
            Some(&pre),
        )
        .accepted
    );
    assert!(
        r.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            205,
            Some(&post),
        )
        .accepted
    );
    assert!(
        r.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            210,
            Some(&stop),
        )
        .accepted
    );
    let second_turn = r
        .last_turn_result(AgentKind::Claude, sid)
        .unwrap()
        .turn_id
        .unwrap();
    assert_ne!(first_turn, second_turn);
}

#[test]
fn allows_antigravity_event_checks_presence_without_mutating_state() {
    let r = AgentRegistry::new();
    r.upsert_working(AgentKind::Antigravity, "s1", Some(100), None);
    assert!(r.force_idle("s1"));
    assert!(r.allows_antigravity_event_with("s1", Some(100), |_, _| Ownership::Unknown, |_| true));
    assert!(!r.allows_antigravity_event_with(
        "s1",
        Some(200),
        |_, _| Ownership::LockedByOther,
        |_| true,
    ));
    assert!(r.allows_antigravity_event_with(
        "s1",
        Some(200),
        |_, _| Ownership::OwnedByPid,
        |_| true,
    ));
    assert!(!r.session_working(AgentKind::Antigravity, "s1"));
    assert_eq!(r.pid_of(AgentKind::Antigravity, "s1"), Some(100));
}
