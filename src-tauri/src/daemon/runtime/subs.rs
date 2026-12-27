//! GUI, tray and agent subscriptions, legacy composer streams and Antigravity Stop gates.

use super::*;
use crate::agents::messenger::{MessageRequest, QueueMode, Sender};

/// What the tray lists for a request held on another Mac: the preview that Mac made of it, else the title of its
/// session, cut as short as the preview of a request on this Mac, so one submenu does not mix two widths. A Mac that
/// predates the preview rule sends its first line with the Markdown marks still on, and the rule takes them off.
fn remote_tray_preview(preview: &str, session_title: Option<&str>) -> String {
    let max = crate::daemon::request::TRAY_PREVIEW_MAX_CHARS;
    if preview.trim().is_empty() {
        crate::preview_line::preview_line(session_title.unwrap_or(""), max)
    } else {
        crate::preview_line::clip_peer_line(preview, max)
    }
}

/// 是否有状态窗口在订阅。
pub(super) fn has_agent_subs(state: &Arc<ServerState>) -> bool {
    state
        .agent_subs
        .lock()
        .map(|s| !s.is_empty())
        .unwrap_or(false)
}

/// 构造给状态窗口的 agent 全量快照：注册表 snapshot + 注入插话「待送达」徽标
/// （`pendingInterject: true`，spec agent-interject D7）与在途提问的 `waitingRequestId`
/// （spec gui-agent-console C7/R2）；IM /status 等其它 snapshot 消费方不注入。
pub(super) fn agents_snapshot_for_gui(state: &Arc<ServerState>) -> serde_json::Value {
    let mut snap = state.agents.snapshot();
    let waiting = state.registry.in_flight_human_agent_requests();
    let supervised = state.registry.in_flight_supervised_agent_requests();
    let counts = state.registry.pending_inbox_counts();
    if let Some(arr) = snap.as_array_mut() {
        for rec in arr {
            let Some(sid) = rec["sessionId"].as_str() else {
                continue;
            };
            let scope = QueueScope::for_name(rec["kind"].as_str());
            let count = state.interject.pending_for(sid, scope);
            let request = waiting.iter().find(|(s, _, _)| s == sid);
            let pending = counts.get(sid).copied().unwrap_or_default();
            let child = supervised.iter().find(|(s, ..)| s == sid);
            rec["pendingInterjectRevision"] = state.interject.revision(sid).into();
            rec["pendingInterject"] = (count > 0).into();
            rec["pendingInterjectCount"] = count.into();
            if let Some((_, rid, preview, _, _)) = child {
                rec["waitingSupervisor"] = true.into();
                rec["waitingSupervisorRequestId"] = serde_json::json!(rid);
                rec["waitingSupervisorPreview"] = serde_json::json!(preview);
            }
            if pending > 0 {
                rec["pendingInboxCount"] = pending.into();
            }
            if let Some((_, rid, preview)) = request {
                rec["waitingRequestId"] = serde_json::json!(rid);
                if !preview.is_empty() {
                    rec["waitingPreview"] = serde_json::json!(preview);
                }
            }
        }
    }
    snap
}

/// Annotate the console snapshot with native continuation capabilities for idle and ended sessions.
/// The phone derives its canInterject field from the same capability check.
pub(super) fn agents_snapshot_for_console(state: &Arc<ServerState>) -> serde_json::Value {
    let mut snap = agents_snapshot_for_gui(state);
    super::agent_control::mark_messageable(state, &mut snap, &super::agent_control::cached_chat);
    snap
}

pub(super) fn console_state_v7(state: &Arc<ServerState>) -> ipc::DesktopEvent {
    console_state_with_local(
        state,
        agents_snapshot_for_console(state),
        away_for_frame(state),
    )
}

fn console_state_with_local(
    state: &Arc<ServerState>,
    agents: serde_json::Value,
    away: Option<crate::daemon::away::AwaySnapshot>,
) -> ipc::DesktopEvent {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let connected = ios_gateway(state).is_some_and(|g| g.broker_connected());
    let mut hosts = state.remote.hosts(connected);
    let local_cfg = state.config_snapshot();
    let local_name = {
        let configured = local_cfg.channels.ios.mac_name.trim();
        if configured.is_empty() {
            NAME.get_or_init(ios::computer_name).clone()
        } else {
            configured.to_string()
        }
    };
    let local_icon = Some(local_cfg.channels.ios.effective_mac_icon().to_string());
    hosts.insert(
        0,
        ipc::ConsoleHost {
            host_id: "local".into(),
            host_name: local_name,
            host_icon: local_icon,
            online: true,
            agents,
            away: away.map(|a| serde_json::json!(a)),
            receive_paused: false,
            broker_connected: connected,
            epoch: Some(state.started_at.to_string()),
            caps: Some(ios::desktop_caps()),
            recent_projects: state
                .registry
                .in_flight_projects()
                .into_iter()
                .map(|key| {
                    let name = crate::project::display_name(&key);
                    crate::ios::wire::ProjectRef {
                        key,
                        name,
                        repo: None,
                    }
                })
                .collect(),
        },
    );
    ipc::DesktopEvent::ConsoleState { hosts }
}

/// 向所有状态窗口推送一次 agent 全量快照（顺带剔除已断开的发送端）。
/// agent 忙闲变化也影响菜单栏状态，故顺带刷新 TrayState。
pub(super) fn broadcast_agents_state(state: &Arc<ServerState>) {
    if !has_agent_subs(state) {
        return ios_multiplex::RemoteBridge::publish_hosts(state);
    }
    // Share this broadcast's local picture only. New connections always get a fresh snapshot.
    let agents = agents_snapshot_for_console(state);
    let away = away_for_frame(state);
    if let Ok(mut subs) = state.agent_subs.lock() {
        subs.retain(|tx| {
            tx.send(ServerMsg::AgentsState {
                agents: agents.clone(),
                away: away.clone(),
            })
            .is_ok()
        });
    }
    ios_multiplex::RemoteBridge::publish_hosts_with(state, || {
        console_state_with_local(state, agents, away)
    });
}

/// 状态窗口订阅连接：注册发送端、立即推一次快照，随后专用写任务持续推送；读端接收
/// `AgentsFocus`（控制台焦点会话，spec gui-agent-console C8）并探测断开。
/// 该连接保持期间计入 `active`（连同「工作中」agent 一起阻止 daemon 闲退，spec D18）。
pub(super) async fn handle_agents_sub(mut reader: Reader, w: Writer, state: &Arc<ServerState>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ServerMsg>();
    let mut w = w;
    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if ipc::write_msg(&mut w, &msg).await.is_err() {
                break;
            }
        }
    });
    // 注册订阅端并立即推一次当前快照。
    if let Ok(mut subs) = state.agent_subs.lock() {
        subs.push(tx.clone());
    }
    let _ = tx.send(ServerMsg::AgentsState {
        agents: agents_snapshot_for_console(state),
        away: away_for_frame(state),
    });

    // 读循环：焦点会话更新 + 断开探测（其它消息忽略）。
    loop {
        match ipc::read_msg::<_, ClientMsg>(&mut reader).await {
            Ok(Some(ClientMsg::AgentsFocus { session_id })) => {
                set_gui_focus(state, &tx, session_id, None);
                // 引擎即醒：焦点帧首拍立即推（last_sig 为空必然与新帧不同）。
                state.watch.notify.notify_one();
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break, // 关窗 / 宿主崩溃：连接断开。
        }
    }

    // 收尾：从订阅表与焦点表移除本端（按指针标识），结束写任务。
    if let Ok(mut subs) = state.agent_subs.lock() {
        subs.retain(|s| !s.same_channel(&tx));
    }
    if let Ok(mut focus) = state.gui_focus.lock() {
        focus.retain(|f| !f.tx.same_channel(&tx));
    }
    drop(tx);
    let _ = writer.await;
}

/// 更新某订阅者的焦点会话（None＝取消）。同一订阅者重设焦点就地替换并重置签名
/// （切换会话后首帧必推）。
pub(super) fn set_gui_focus(
    state: &Arc<ServerState>,
    tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    session_id: Option<String>,
    desktop: Option<(String, u64)>,
) {
    let Ok(mut focus) = state.gui_focus.lock() else {
        return;
    };
    focus.retain(|f| !f.tx.same_channel(tx));
    if let Some(sid) = session_id.filter(|s| !s.is_empty()) {
        focus.push(GuiFocusEntry {
            desktop,
            tx: tx.clone(),
            session_id: sid,
            last_sig: String::new(),
            working: true, // 首拍前保守按工作中取 2s 节奏，首帧后校正。
        });
    }
}

/// 是否有菜单栏宿主在订阅 TrayState。
pub(super) fn has_tray_subs(state: &Arc<ServerState>) -> bool {
    state
        .tray_subs
        .lock()
        .map(|s| !s.is_empty())
        .unwrap_or(false)
}

/// Keep the position of the first pending member and the preview and focus target of the
/// displayed member. Until the popup provides a row with a live face, leave its entries alone.
fn fold_pending_rows(pending: &mut Vec<ipc::PendingRequestInfo>, rows: &[Vec<String>]) {
    if rows.is_empty() {
        return;
    }
    let by_id: std::collections::HashMap<_, _> = pending
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let mut faces = std::collections::HashMap::new();
    for row in rows {
        if let Some(face) = row.last().and_then(|id| by_id.get(id.as_str())) {
            for id in row {
                faces.insert(id.as_str(), *face);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    *pending = pending
        .iter()
        .filter_map(|entry| {
            let face = faces.get(entry.id.as_str()).copied().unwrap_or(entry);
            seen.insert(&face.id).then(|| face.clone())
        })
        .collect();
}

/// 构造一帧整合的 `TrayState`（含 IM 连接、agent 忙闲、更新态）。
pub(super) fn build_tray_state(state: &Arc<ServerState>) -> ServerMsg {
    let u = { state.update.lock().unwrap().clone() };
    // Agent 子菜单摘要（spec agent-interject D7）：注册表活动会话 + 插话「待送达」标记。
    // Away mode and mute: the picture for the icon, the menu group and each Agent's two toggles.
    let away_picture = away_snapshot(state);
    let agents = state
        .agents
        .tray_agent_entries()
        .into_iter()
        .map(|(mut a, rec)| {
            a.can_send = Some(super::agent_control::can_send(state, &rec).ok);
            let scope = QueueScope::for_name(Some(&a.kind));
            a.pending_interject = state.interject.pending_for(&a.session_id, scope) > 0;
            a.mode = away_picture
                .session_mode(&crate::daemon::away::sid_key(&a.session_id))
                .map(|mode| mode.as_str().to_string());
            a
        })
        .collect();
    let mut pending_requests = state.registry.pending_infos();
    let mut mirrors = state.registry.mirrors();
    mirrors.sort_by_key(|e| e.sequence);
    for entry in mirrors {
        if !entry.held.load(Ordering::SeqCst) {
            continue;
        }
        let mirror = entry.mirror.lock().unwrap();
        let preview = if let Some(line) = mirror
            .view
            .as_ref()
            .map(crate::ios::gateway::requests::preview_of)
            .filter(|s| !s.is_empty())
        {
            crate::preview_line::clip(&line, crate::daemon::request::TRAY_PREVIEW_MAX_CHARS)
        } else {
            remote_tray_preview(
                &mirror.summary.preview,
                mirror.summary.session_title.as_deref(),
            )
        };
        pending_requests.push(ipc::PendingRequestInfo {
            id: entry.request.ui_key.clone(),
            preview,
            escalated: mirror.summary.escalated,
            agent_kind: (!mirror.summary.agent.kind.is_empty())
                .then(|| mirror.summary.agent.kind.clone()),
            agent_ask: false,
            host_id: Some(entry.request.target_host.clone()),
            host_name: Some(mirror.host_name.clone()),
        });
    }
    let mut mac_peers = state.remote.tray_peers();
    mac_peers.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.host_id.cmp(&b.host_id))
    });
    let (popup_host_adopted, popup_host_reloadable, inbox_pinned) = {
        let host = state.popup_inbox.lock().unwrap();
        fold_pending_rows(&mut pending_requests, &host.folded_rows);
        (
            host.adopted(),
            host.reloadable(),
            host.inbox_pinned && host.sender().is_some(),
        )
    };
    ServerMsg::TrayState {
        running: true,
        version: version(),
        uptime_secs: now_secs().saturating_sub(state.started_at),
        // The icon and menu count the same local and remote rows, including held cards.
        active_requests: pending_requests.len(),
        im_connections: active_im_connections(state),
        draining: state.draining.load(Ordering::SeqCst),
        agents_working: state.agents.working_count(),
        agents_idle: state.agents.idle_count(),
        update_available: u.available,
        update_latest: u.latest_version,
        pending: u.pending,
        pending_requests,
        agents,
        channel_issues: channel_issue_infos(),
        away: (!away_picture.is_empty()).then_some(away_picture),
        mac_peers,
        popup_host_adopted,
        popup_host_reloadable,
        inbox_pinned,
    }
}

/// 渠道健康表快照 → IPC 摘要（R7）。
pub(super) fn channel_issue_infos() -> Vec<ipc::ChannelIssueInfo> {
    crate::channels::health::snapshot()
        .into_iter()
        .map(|i| ipc::ChannelIssueInfo {
            channel: i.channel,
            message: i.message,
            at_ms: i.at_ms,
        })
        .collect()
}

/// 向所有菜单栏宿主推送一帧 `TrayState`（顺带剔除已断开的发送端）。
/// 本函数被大量同步调用点引用，构造与发送放进一个 spawn 的任务里，不占用调用点的执行；
/// 无订阅者时早退（廉价）。
pub(super) fn broadcast_tray_state(state: &Arc<ServerState>) {
    if !has_tray_subs(state) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let msg = build_tray_state(&state);
        if let Ok(mut subs) = state.tray_subs.lock() {
            subs.retain(|tx| tx.send(msg.clone()).is_ok());
        }
    });
}

/// 菜单栏宿主订阅连接（spec D10/D13）：注册发送端、立即推一帧，随后持续推送；读端探测断开。
///
/// **关键：非保活。** `handle_conn` 在连接建立时对 `active` 自增了 1；这里立即 `fetch_sub(1)`
/// 抵消，连接存续期间净占用为 0，再于退出前 `fetch_add(1)` 让 `handle_conn` 末尾的 `fetch_sub(1)`
/// 归零。配合空闲判定不引用 `tray_subs`，从而图标订阅**不会**把 daemon 续命（spec D5 核心）。
pub(super) async fn handle_tray_sub(mut reader: Reader, w: Writer, state: &Arc<ServerState>) {
    state.active.fetch_sub(1, Ordering::SeqCst);

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ServerMsg>();
    let mut w = w;
    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if ipc::write_msg(&mut w, &msg).await.is_err() {
                break;
            }
        }
    });
    // 注册订阅端并立即推一帧当前状态。
    if let Ok(mut subs) = state.tray_subs.lock() {
        subs.push(tx.clone());
    }
    let _ = tx.send(build_tray_state(state));

    // 读端仅用于探测断开；宿主正常不发消息。
    wait_cli_eof(&mut reader).await;

    // 收尾：从订阅表移除本端，结束写任务，恢复 active 计数。
    if let Ok(mut subs) = state.tray_subs.lock() {
        subs.retain(|s| !s.same_channel(&tx));
    }
    drop(tx);
    let _ = writer.await;
    state.active.fetch_add(1, Ordering::SeqCst);
}

/// The legacy streams have no reply frame for a withdrawal. Log a failed
/// checkpoint here so those clients and the phone keep the original queue.
pub(super) fn clear_interjections(
    state: &Arc<ServerState>,
    sid: &str,
    scope: QueueScope,
) -> Result<bool, String> {
    let changed = state.interject.clear_for(sid, scope).map_err(|error| {
        log(&format!("interjection withdrawal failed: {error:#}"));
        format!("queue: {error:#}")
    })?;
    if changed {
        broadcast_agents_state(state);
    }
    Ok(changed)
}

pub(super) fn interject_state(state: &ServerState, sid: &str, editable: bool) -> ServerMsg {
    let scope = QueueScope::for_session_id(state, sid);
    let (text, entries, attachments, revision) =
        state.interject.view_with_revision_for(sid, scope, editable);
    ServerMsg::InterjectState {
        revision: Some(revision),
        text,
        entries,
        attachments,
    }
}

pub(super) async fn submit_interjection(
    state: &Arc<ServerState>,
    sid: &str,
    text: &str,
    attachments: Vec<crate::models::FileAttachment>,
    mode: QueueMode,
    operation_id: Option<String>,
    expected_revision: Option<u64>,
) -> Result<serde_json::Value, String> {
    let snapshot = state.agents.snapshot();
    let record = inbound::find_agent_by_session(&snapshot, sid).ok_or("notFound")?;
    let kind = record["kind"]
        .as_str()
        .and_then(AgentKind::parse)
        .ok_or("notFound")?;
    let surface = if mode == QueueMode::Append {
        "console"
    } else {
        "interject"
    };
    let mut request = MessageRequest::new(kind, sid, Sender::human(surface), text, attachments);
    request.queue_mode = mode;
    if let Some(id) = operation_id.filter(|id| !id.is_empty()) {
        request.operation_id = agent_control::operation_id(surface, &id);
    }
    if expected_revision.is_some() {
        request.expected_queue_revision = expected_revision;
        request.allow_wake = false;
    }
    let verdict = agent_control::deliver(state, &request, &agent_control::LiveChats).await;
    Ok(agent_control::console_receipt(verdict, Lang::current()))
}

/// Pre-upgrade clients keep a stream open. No hook state is attached to it.
pub(super) async fn handle_interject_composer(
    mut reader: Reader,
    mut w: Writer,
    state: &Arc<ServerState>,
) {
    state.active.fetch_sub(1, Ordering::SeqCst);
    while let Ok(Some(request)) = ipc::read_msg::<_, ClientMsg>(&mut reader).await {
        match request {
            ClientMsg::InterjectSubmit {
                session_id,
                text,
                attachments,
                operation_id,
                expected_revision,
            } => {
                match submit_interjection(
                    state,
                    &session_id,
                    &text,
                    attachments,
                    QueueMode::ReplaceOrdinary,
                    operation_id,
                    expected_revision,
                )
                .await
                {
                    Ok(receipt) if receipt["status"] == "accepted" => {}
                    Ok(receipt) => log(&format!("legacy composer: {}", receipt["message"])),
                    Err(error) => log(&format!("legacy composer: {error}")),
                }
            }
            ClientMsg::InterjectClear { session_id } => {
                let scope = QueueScope::for_session_id(state, &session_id);
                let _ = clear_interjections(state, &session_id, scope);
            }
            ClientMsg::InterjectQuery { session_id, .. } => {
                if let Err(error) =
                    ipc::write_msg(&mut w, &interject_state(state, &session_id, true)).await
                {
                    log(&format!("legacy composer query: {error}"));
                    break;
                }
            }
            _ => {}
        }
    }
    state.active.fetch_add(1, Ordering::SeqCst);
}

/// An Antigravity Stop waits only for its child tasks or the hook disconnecting.
pub(super) async fn handle_stop_gate_hold(
    mut reader: Reader,
    mut w: Writer,
    state: &Arc<ServerState>,
    rx: tokio::sync::oneshot::Receiver<antigravity_tree::StopGateOutcome>,
) {
    use crate::ipc::InterjectAction;
    state.active.fetch_sub(1, Ordering::SeqCst);
    tokio::select! {
        outcome = rx => {
            let action = match outcome {
                Ok(antigravity_tree::StopGateOutcome::Skip) => InterjectAction::Skip,
                _ => InterjectAction::Release,
            };
            let _ = ipc::write_msg(&mut w, &ServerMsg::InterjectDecision {
                control:None, action, text:String::new(), attachments:vec![], interjections:vec![]
            }).await;
        }
        _ = wait_cli_eof(&mut reader) => {}
    }
    state.active.fetch_add(1, Ordering::SeqCst);
}

#[cfg(all(test, target_os = "macos"))]
mod numbered_tests {
    use super::*;
    use crate::agents::interject::{InterjectStore, PollOutcome};
    use tokio::io::duplex;

    async fn write_batch(
        state: &Arc<ServerState>,
        writer: &mut Writer,
        sid: &str,
        batch: (PollOutcome, PendingReceipts),
    ) -> Option<Control> {
        let kind = AgentKind::Codex;
        let meta = HookConsumeMeta::from_poll(kind, None, sid, false, None);
        answer_interject_batch(state, writer, kind, sid, &meta, batch, None).await
    }

    #[test]
    fn numbered_queue_badges_follow_the_agent_kind_and_id_only_queries_require_a_unique_target() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "shared";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        state.interject.append_feishu(sid, "original", "owner");
        let inspect = |expected, expected_text: &str| {
            let ServerMsg::InterjectState {
                entries,
                text,
                attachments,
                revision,
            } = interject_state(&state, sid, false)
            else {
                panic!("expected queue state")
            };
            assert_eq!((entries, text.as_str()), (expected, expected_text));
            assert!(attachments.is_empty());
            assert!(revision.is_some());
        };
        inspect(1, "original");
        state
            .agents
            .upsert_working(AgentKind::Claude, sid, None, None);
        inspect(0, "");

        let ServerMsg::TrayState { agents, .. } = build_tray_state(&state) else {
            panic!("expected tray state")
        };
        assert_eq!(agents.len(), 2);
        for agent in agents {
            assert_eq!(agent.pending_interject, agent.kind == "codex");
        }
        let rows = agents_snapshot_for_gui(&state);
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(
                row["pendingInterjectCount"],
                usize::from(row["kind"] == "codex")
            );
        }
    }

    #[tokio::test]
    async fn evicted_numbered_input_survives_restart_before_the_first_tool_report() {
        use crate::agents::result::Observation;

        let sid = "evicted-cli";
        let poll = |state: &Arc<ServerState>| {
            let report = Observation {
                turn_id: Some("next-turn".into()),
                tool_started: true,
                ..Default::default()
            };
            state
                .agents
                .with_codex_poll_for(sid, &report, false, |turn, _| {
                    take_with_receipts(state, sid, || {
                        state.interject.poll_for_turn(sid, turn, false)
                    })
                })
                .unwrap()
        };
        for interrupted in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let agents = &state.agents;
            agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                sid,
                None,
                None,
                1,
            );
            agents
                .with_codex_work(sid, || {
                    state.interject.append_feishu(sid, "queued", "owner")
                })
                .unwrap();
            state.interject.persist();
            agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                2,
            );
            assert!(agents.ttl_sweep(&mut Vec::new()));
            for i in 0..10 {
                agents.apply_event(
                    AgentKind::Claude,
                    LifecycleEvent::SessionEnd,
                    &format!("later-{i}"),
                    None,
                    None,
                    0,
                );
            }
            assert!(!agents.knows_session(AgentKind::Codex, sid));
            assert!(agents.begin_codex_check(sid).is_some());
            assert!(!agents.prune_interjections(&state.interject));
            if interrupted {
                // Stop inside the first frame, before applying the activity to the registry.
                let (_hook, daemon) = duplex(1);
                let mut writer: Writer = Box::new(daemon);
                let mut answer =
                    std::pin::pin!(write_batch(&state, &mut writer, sid, poll(&state)));
                assert!(futures_util::poll!(answer.as_mut()).is_pending());
                assert_eq!(state.interject.pending_for(sid, QueueScope::Codex), 0);
                state.interject.persist();
            }
            drop(state);

            // The evicted CLI was absent from both persisted registry lists.
            let restarted = test_state(dir.path());
            let path = dir.path().join("interject.json");
            assert!(restarted.agents.begin_codex_check(sid).is_none());
            assert!(!restarted.agents.prune_interjections(&restarted.interject));
            restarted.interject.persist();
            let expected = restarted.interject.snapshot(sid);
            let batch = poll(&restarted);
            assert!(!restarted.agents.prune_interjections(&restarted.interject));
            restarted.interject.persist();
            assert_eq!(InterjectStore::load_from(&path).snapshot(sid), expected);
            assert!(restarted.agents.begin_codex_check(sid).is_none());
            let (hook, daemon) = duplex(4096);
            let mut writer: Writer = Box::new(daemon);
            let mut reader = BufReader::new(hook);
            let (_, frame) = tokio::join!(
                write_batch(&restarted, &mut writer, sid, batch),
                ipc::read_msg(&mut reader)
            );
            let Some(ServerMsg::InterjectDecision { action, text, .. }) = frame.unwrap() else {
                panic!("expected an interjection decision")
            };
            assert_eq!(action, ipc::InterjectAction::Message);
            if interrupted {
                assert!(text.starts_with("queued\n[AskHuman recovery]"));
                assert_eq!(text.matches("[AskHuman recovery]").count(), 1);
            } else {
                assert_eq!(text, "queued");
            }
            assert_eq!(
                InterjectStore::load_from(&path).pending_for(sid, QueueScope::Codex),
                0
            );
        }
    }

    #[tokio::test]
    async fn saving_another_session_after_hook_cancellation_preserves_one_numbered_retry() {
        const SID: &str = "interrupted";

        async fn cancel_write(state: Arc<ServerState>, other: &str) {
            let batch = take_with_receipts(&state, SID, || state.interject.poll_codex(SID));
            let PollOutcome::Message {
                delivery,
                receipt_channels,
            } = &batch.0
            else {
                panic!("expected the mixed batch")
            };
            assert_eq!(receipt_channels.as_slice(), ["slack", "feishu", "telegram"]);
            assert_eq!(
                delivery
                    .read_receipts(receipt_channels.clone())
                    .feishu_owners,
                std::collections::HashSet::from(["owner".to_owned()])
            );
            let (_hook, daemon) = duplex(1);
            let mut writer: Writer = Box::new(daemon);
            {
                let mut write = std::pin::pin!(write_batch(&state, &mut writer, SID, batch));
                assert!(futures_util::poll!(write.as_mut()).is_pending());
            }
            // The connection task is gone before another session saves the entire queue.
            state.interject.append("other", other, vec![], None);
            assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
        }

        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.interject.append(SID, "before", vec![], Some("slack"));
        state.interject.append_feishu(SID, "numbered", "owner");
        state
            .interject
            .append(SID, "after", vec![], Some("telegram"));
        let mut expected = state.interject.snapshot(SID);
        cancel_write(state, "first").await;

        let restarted = test_state(dir.path());
        assert_eq!(restarted.interject.queued_text("other"), "first");
        let recovered = restarted.interject.snapshot(SID);
        assert_eq!(recovered.len(), 3);
        assert_eq!(recovered[0], expected[0]);
        assert_eq!(recovered[1].0, expected[1].0);
        let message = &recovered[1].1.message;
        assert!(message.starts_with("numbered\n[AskHuman recovery]"));
        assert_eq!(message.matches("[AskHuman recovery]").count(), 1);
        assert_eq!(recovered[2], expected[2]);
        cancel_write(restarted, "second").await;

        let twice = test_state(dir.path());
        assert_eq!(twice.interject.pending_count("other"), 2);
        expected.remove(1);
        assert_eq!(twice.interject.snapshot(SID), expected);
        let PollOutcome::Message {
            receipt_channels, ..
        } = twice.interject.poll_codex(SID)
        else {
            panic!("expected only the ordinary messages")
        };
        assert_eq!(receipt_channels, ["slack", "telegram"]);
    }

    #[tokio::test]
    async fn failed_numbered_checkpoint_keeps_the_batch_without_acknowledging() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let path = dir.path().join("interject.json");
        std::fs::create_dir(&path).unwrap();
        state.interject.append_feishu("s", "first", "owner");
        let batch = take_with_receipts(&state, "s", || state.interject.poll_codex("s"));
        let (hook, daemon) = duplex(4096);
        let mut writer: Writer = Box::new(daemon);
        assert!(write_batch(&state, &mut writer, "s", batch).await.is_none());
        assert!(matches!(
            ipc::read_msg(&mut BufReader::new(hook)).await.unwrap(),
            Some(ServerMsg::InterjectDecision { action: ipc::InterjectAction::None, text, interjections, .. })
                if text.is_empty() && interjections.is_empty()
        ));
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
        std::fs::remove_dir(&path).unwrap();
        state.interject.persist();
        let batch = InterjectStore::load_from(&path)
            .take_idle_feishu("s", "owner")
            .unwrap()
            .unwrap();
        assert_eq!(batch.text, "first");
    }

    #[tokio::test]
    async fn failed_hook_write_restores_numbered_input_before_later_messages() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let path = dir.path().join("interject.json");
        state.interject.append_feishu("s", "first", "owner");
        state.interject.persist();
        let mut expected = state.interject.snapshot("s");
        let batch = take_with_receipts(&state, "s", || state.interject.poll_codex("s"));
        let (hook, daemon) = duplex(1);
        let mut writer: Writer = Box::new(daemon);
        let mut response = std::pin::pin!(write_batch(&state, &mut writer, "s", batch));
        assert!(futures_util::poll!(response.as_mut()).is_pending());
        assert!(InterjectStore::load_from(&path)
            .queued_text("s")
            .starts_with("first\n[AskHuman recovery]"));
        state.interject.append("s", "next", vec![], Some("slack"));
        expected.extend(state.interject.snapshot("s"));
        drop(hook);
        assert!(matches!(response.await, Some(Control::Closed)));
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
        assert_eq!(state.interject.snapshot("s"), expected);
        let disk = InterjectStore::load_from(&path);
        assert_eq!(disk.snapshot("s"), expected);
        let PollOutcome::Message {
            receipt_channels, ..
        } = disk.poll_codex("s")
        else {
            panic!("expected the next hook to receive both messages")
        };
        assert_eq!(receipt_channels, ["feishu", "slack"]);
    }
}

#[cfg(test)]
mod tests {
    use super::remote_tray_preview;
    use crate::daemon::request::TRAY_PREVIEW_MAX_CHARS;

    #[test]
    fn gui_interject_revision_changes_when_one_message_replaces_another() {
        let directory = tempfile::tempdir().unwrap();
        let state = super::super::test_state(directory.path());
        state
            .agents
            .upsert_working(crate::agents::AgentKind::Claude, "chat", None, None);
        let replace = |text| {
            state.interject.submit("chat", text, vec![]);
            let rows = super::agents_snapshot_for_gui(&state);
            assert_eq!(rows[0]["pendingInterjectCount"], 1);
            let revision = rows[0]["pendingInterjectRevision"].as_u64().unwrap();
            assert_eq!(revision, state.interject.revision("chat"));
            revision
        };
        let first = replace("first");
        assert!(replace("replacement") > first);
    }

    #[test]
    fn tray_and_gui_hide_notices_and_claimed_messages() {
        let directory = tempfile::tempdir().unwrap();
        let state = super::super::test_state(directory.path());
        state
            .agents
            .upsert_working(crate::agents::AgentKind::Claude, "chat", None, None);
        state
            .interject
            .upsert_tagged_notice("chat", "inbox", "notice");
        let check = |pending: bool| {
            let super::ServerMsg::TrayState { agents, .. } = super::build_tray_state(&state) else {
                panic!()
            };
            assert_eq!(agents[0].pending_interject, pending);
            let rows = super::agents_snapshot_for_gui(&state);
            assert_eq!(rows[0]["pendingInterject"], pending);
            assert_eq!(rows[0]["pendingInterjectCount"], usize::from(pending));
        };
        check(false);
        state.interject.append("chat", "hello", vec![], None);
        check(true);
        state.interject.claim_ids("chat", None);
        check(false);
    }

    #[test]
    fn tray_disables_sending_to_working_silent_cursor() {
        use crate::agents::AgentKind::Cursor;
        let directory = tempfile::tempdir().unwrap();
        let state = super::super::test_state(directory.path());
        state.agents.upsert_working(Cursor, "chat", None, None);
        state.agents.set_silent(Cursor, "chat", true);
        let super::ServerMsg::TrayState { agents, .. } = super::build_tray_state(&state) else {
            panic!("expected tray state");
        };
        assert_eq!(agents[0].state, "working");
        assert_eq!(agents[0].can_send, Some(false));
    }

    #[test]
    fn tray_reports_whether_idle_claude_can_receive_a_message() {
        use crate::agents::{AgentKind, LifecycleEvent};
        let directory = tempfile::tempdir().unwrap();
        let state = super::super::test_state(directory.path());
        let _rex = crate::integrations::rex_terminal::fake::install(None);
        for (sid, pid) in [("rex", 4242), ("other", 4243)] {
            state.agents.apply_event(
                AgentKind::Claude,
                LifecycleEvent::SessionStart,
                sid,
                Some(pid),
                None,
                0,
            );
            state.agents.set_terminal_for_test(sid, sid);
        }
        let super::ServerMsg::TrayState { agents, .. } = super::build_tray_state(&state) else {
            panic!("expected tray state");
        };
        assert_eq!(agents.len(), 2);
        for agent in agents {
            assert_eq!(agent.state, "idle");
            assert_eq!(agent.can_send, Some(agent.session_id == "rex"));
        }
    }

    #[test]
    fn a_request_on_another_mac_is_listed_as_short_as_one_on_this_mac() {
        let long = "abcdefghij ".repeat(10);
        let preview = remote_tray_preview(&long, None);
        assert_eq!(preview.chars().count(), TRAY_PREVIEW_MAX_CHARS + 1);
        assert!(preview.starts_with("abcdefghij abcdefghij "), "{preview}");
        assert!(preview.ends_with('…'), "{preview}");
        assert_eq!(remote_tray_preview("Deploy now?", None), "Deploy now?");
        assert_eq!(
            remote_tray_preview("甲 乙 甲<br>乙 List<T>", None),
            "甲 乙 甲<br>乙 List<T>"
        );
    }

    /// A Mac that predates the preview rule sends the first line of the message as it was written.
    #[test]
    fn a_preview_from_an_older_mac_loses_its_marks() {
        assert_eq!(
            remote_tray_preview("## **Done** with [the docs](http://x/y)", None),
            "Done with the docs"
        );
    }

    #[test]
    fn a_request_without_a_preview_is_listed_by_the_title_of_its_session() {
        assert_eq!(
            remote_tray_preview("  ", Some("Fix the login bug")),
            "Fix the login bug"
        );
        assert_eq!(remote_tray_preview("", None), "");
    }
}
