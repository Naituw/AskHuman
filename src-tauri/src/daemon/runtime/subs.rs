//! GUI, tray, and Agent subscriptions plus Interject composer and hold connections.

use super::*;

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
    let pending = state.interject.pending_sessions();
    let waiting = state.registry.in_flight_agent_requests();
    if !pending.is_empty() || !waiting.is_empty() {
        if let Some(arr) = snap.as_array_mut() {
            for rec in arr.iter_mut() {
                let sid = rec
                    .get("sessionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if sid.is_empty() {
                    continue;
                }
                if pending.iter().any(|p| p == &sid) {
                    if let Some(obj) = rec.as_object_mut() {
                        obj.insert("pendingInterject".to_string(), serde_json::json!(true));
                    }
                }
                if let Some((_, rid, preview)) = waiting.iter().find(|(s, _, _)| s == &sid) {
                    if let Some(obj) = rec.as_object_mut() {
                        obj.insert("waitingRequestId".to_string(), serde_json::json!(rid));
                        if !preview.is_empty() {
                            obj.insert("waitingPreview".to_string(), serde_json::json!(preview));
                        }
                    }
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
    let mut agents = state.agents.tray_agent_infos();
    let pending_ij = state.interject.pending_sessions();
    // Away mode and mute: the picture for the icon, the menu group and each Agent's two toggles.
    let away_picture = away_snapshot(state);
    for a in agents.iter_mut() {
        if pending_ij.iter().any(|p| p == &a.session_id) {
            a.pending_interject = true;
        }
        a.mode = away_picture
            .session_mode(&crate::daemon::away::sid_key(&a.session_id))
            .map(|mode| mode.as_str().to_string());
    }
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

/// 插话提交的统一处理：覆盖队列（有等待 hook 时立即交付）→ 落盘 → 刷新徽标。
pub(super) fn interject_submit(
    state: &Arc<ServerState>,
    session_id: &str,
    text: &str,
    attachments: Vec<crate::models::FileAttachment>,
) {
    state.interject.submit(session_id, text, attachments);
    state.interject.persist();
    broadcast_agents_state(state);
}

/// 插话追加的统一处理：保留既有队列，追加一条消息；若有等待 hook 则立即交付。
pub(super) fn interject_append(
    state: &Arc<ServerState>,
    session_id: &str,
    text: &str,
    attachments: Vec<crate::models::FileAttachment>,
) {
    state.interject.append(session_id, text, attachments, None);
    state.interject.persist();
    broadcast_agents_state(state);
}

/// 插话 composer 窗口连接（spec agent-interject D7）：登记「composer 打开」（此后到来的
/// PreToolUse poll 挂起等待），同连接上处理提交/查询；**连接断开＝关闭**（放行所有等待 hook）。
///
/// **非保活**（同 `handle_tray_sub` 抵消法）：composer 可能开着放几个小时，不能借此续命 daemon。
pub(super) async fn handle_interject_composer(
    mut reader: Reader,
    mut w: Writer,
    state: &Arc<ServerState>,
    session_id: String,
) {
    state.active.fetch_sub(1, Ordering::SeqCst);
    state.interject.composer_opened(&session_id);

    loop {
        match ipc::read_msg::<_, ClientMsg>(&mut reader).await {
            Ok(Some(ClientMsg::InterjectSubmit {
                session_id: sid,
                text,
                attachments,
            })) => {
                interject_submit(state, &sid, &text, attachments);
            }
            Ok(Some(ClientMsg::InterjectClear { session_id: sid })) => {
                if state.interject.clear(&sid) {
                    state.interject.persist();
                    broadcast_agents_state(state);
                }
            }
            Ok(Some(ClientMsg::InterjectQuery { session_id: sid })) => {
                let _ = ipc::write_msg(
                    &mut w,
                    &ServerMsg::InterjectState {
                        text: state.interject.full_text(&sid),
                        entries: state.interject.ordinary_count(&sid),
                        attachments: state.interject.attachments(&sid),
                    },
                )
                .await;
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break, // 关窗 / 取消 / 宿主崩溃：连接断开即关闭。
        }
    }

    state.interject.composer_closed(&session_id);
    state.active.fetch_add(1, Ordering::SeqCst);
}

/// 插话 Hold：hook 连接已收到首帧 `hold`，在此等待 composer 提交/取消后回二帧
/// `message`/`release`（spec agent-interject D3/D4）。hook 断开（自身超时/被杀）则放弃；
/// 若消息已交付到本连接但写回失败，重新入队（不丢消息）。
///
/// **非保活**（同 `handle_tray_sub` 抵消法）：等待可长达数小时，不能借此续命 daemon。
pub(super) async fn handle_interject_hold(
    mut reader: Reader,
    mut w: Writer,
    state: &Arc<ServerState>,
    session_id: String,
    rx: tokio::sync::oneshot::Receiver<crate::agents::interject::WaitOutcome>,
) {
    use crate::agents::interject::WaitOutcome;
    use crate::ipc::InterjectAction;

    state.active.fetch_sub(1, Ordering::SeqCst);
    tokio::select! {
        outcome = rx => {
            let (action, delivery) = match outcome {
                Ok(WaitOutcome::Message(delivery)) => (InterjectAction::Message, Some(delivery)),
                Ok(WaitOutcome::Skip) => (InterjectAction::Skip, None),
                // Release / 发送端消失（会话清理）→ 放行。
                _ => (InterjectAction::Release, None),
            };
            let text = delivery.as_ref().map(|value| value.text.clone()).unwrap_or_default();
            let attachments = delivery
                .as_ref()
                .map(|value| value.attachments.clone())
                .unwrap_or_default();
            let interjections = delivery
                .as_ref()
                .map(|value| value.interjections())
                .unwrap_or_default();
            let delivered = ipc::write_msg(
                &mut w,
                &ServerMsg::InterjectDecision { control: None, action, text, attachments, interjections },
            )
            .await
            .is_ok();
            if !delivered {
                if let Some(delivery) = delivery {
                // 极端竞态：交付瞬间 hook 恰好断开 → 消息回队，等下一次工具调用送达。
                    state.interject.requeue_front(&session_id, delivery, Vec::new());
                    state.interject.persist();
                    broadcast_agents_state(state);
                }
            } else if delivery.is_some_and(|delivery| delivery.has_note_reply()) {
                state.interject.persist();
            }
        }
        _ = wait_cli_eof(&mut reader) => {
            // hook 侧放弃（超时 fail-open / 进程被杀）：丢弃接收端即可——
            // 交付时发送端 send 失败会自动跳过本等待者（消息不丢）。
        }
    }
    state.active.fetch_add(1, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::remote_tray_preview;
    use crate::daemon::request::TRAY_PREVIEW_MAX_CHARS;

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
