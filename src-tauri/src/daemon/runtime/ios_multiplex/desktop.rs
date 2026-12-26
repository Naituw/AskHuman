//! Host-addressed console, task, transcript, and away operations.
use super::*;

pub(crate) async fn desktop_connection(
    state: &Arc<ServerState>,
    first: DesktopOp,
    reader: Reader,
    mut writer: Writer,
) {
    let mut events = state.remote.events.subscribe();
    let mut reader = ipc::MessageReader::new(reader);
    let mut focus = None;
    let (local_tx, mut local_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut next = Some(first);
    loop {
        if let Some(op) = next.take() {
            let (target, op_id) = control_identity(&op);
            let (target, op_id) = (target.to_owned(), op_id.to_owned());
            if let Err(error) = desktop_op(state, op, &mut focus, &local_tx, &mut writer).await {
                let event = DesktopEvent::OperationError {
                    host_id: target,
                    op_id,
                    error,
                };
                if write_event(&mut writer, event).await.is_err() {
                    break;
                }
            }
        }
        tokio::select! {
            message = reader.read::<ClientMsg>() => match message {
                Ok(Some(ClientMsg::DesktopV7(op))) => next = Some(*op),
                _ => break,
            },
            Some(ServerMsg::DesktopV7(event)) = local_rx.recv() => {
                if matches_focus(&event, &focus) && write_event(&mut writer, *event).await.is_err() { break; }
            }
            message = events.recv() => match message {
                Ok(event) => {
                    if matches_focus(&event, &focus) && write_event(&mut writer, event).await.is_err() { break; }
                }
                Err(_) => break,
            },
        }
    }
    subs::set_gui_focus(state, &local_tx, None, None);
    close_focus(state, focus.take()).await;
}
fn matches_focus(event: &DesktopEvent, focus: &Option<Focus>) -> bool {
    match event {
        DesktopEvent::ConsoleDetail {
            host_id,
            agent_key,
            generation,
            ..
        } => focus.as_ref().is_some_and(|(host, key, gen)| {
            host == host_id && key == agent_key && gen == generation
        }),
        _ => true,
    }
}

fn control_identity(op: &DesktopOp) -> (&str, &str) {
    match op {
        DesktopOp::ConsoleFocus {
            target_host,
            agent_key,
            ..
        } => (target_host, agent_key.as_deref().unwrap_or("")),
        DesktopOp::TranscriptGet {
            target_host, get, ..
        } => (target_host, &get.op_id),
        DesktopOp::ConsoleInterject {
            target_host, op_id, ..
        }
        | DesktopOp::TargetTask {
            target_host, op_id, ..
        } => (target_host, op_id),
        DesktopOp::TargetUploadBegin {
            target_host,
            upload,
        } => (target_host, &upload.upload_id),
        DesktopOp::TargetUploadChunk {
            target_host,
            upload_id,
            ..
        }
        | DesktopOp::TargetUploadCancel {
            target_host,
            upload_id,
        } => (target_host, upload_id),
        DesktopOp::TargetAway { scope, op_id, .. } => (
            match scope {
                ipc::AwayScope::Local => "local",
                ipc::AwayScope::AllOnline => "allOnline",
                ipc::AwayScope::AllAway => "allAway",
                ipc::AwayScope::Host(host) => host,
            },
            op_id,
        ),
        _ => op
            .request()
            .map_or(("local", ""), |r| (&r.target_host, &r.ui_key)),
    }
}
async fn write_event(writer: &mut Writer, event: DesktopEvent) -> Result<(), String> {
    ipc::write_msg(writer, &ServerMsg::DesktopV7(Box::new(event)))
        .await
        .map_err(|e| e.to_string())
}
struct ControlWrite<'a>(&'a RemoteBridge);
impl Drop for ControlWrite<'_> {
    fn drop(&mut self) {
        self.0.inner.lock().unwrap().active_control_writes -= 1;
    }
}
type Focus = (String, String, u64);
async fn close_focus(state: &ServerState, focus: Option<Focus>) {
    if let Some((host, agent_key, _)) = focus.filter(|f| f.0 != "local") {
        if let Some(g) = ios_gateway(state) {
            let _ = g.remote_send(&host, &wire::WatchClose { agent_key }).await;
        }
    }
}
async fn desktop_op(
    state: &Arc<ServerState>,
    op: DesktopOp,
    focus: &mut Option<Focus>,
    local_tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    writer: &mut Writer,
) -> Result<(), String> {
    let writing = matches!(
        &op,
        DesktopOp::TargetTask {
            operation: ipc::TaskOp::Create { .. },
            ..
        } | DesktopOp::ConsoleInterject {
            operation: ipc::InterjectOp::Clear
                | ipc::InterjectOp::Append { .. }
                | ipc::InterjectOp::Replace { .. }
                | ipc::InterjectOp::Send { .. },
            ..
        } | DesktopOp::TargetAway {
            operation: crate::daemon::away::AwayOp::SetGlobal { .. }
                | crate::daemon::away::AwayOp::Start { .. }
                | crate::daemon::away::AwayOp::End
                | crate::daemon::away::AwayOp::Session { .. },
            ..
        }
    );
    let _admission = if writing {
        let guard = match &state.recovery {
            Some(r) => Some(r.admit().await),
            None => None,
        };
        let intent = state.exit_intent.lock().unwrap();
        if !accepts_writes(state, *intent) {
            return Err("daemon is draining".into());
        }
        state.remote.inner.lock().unwrap().active_control_writes += 1;
        Some((guard, ControlWrite(&state.remote)))
    } else {
        None
    };
    if !matches!(
        op,
        DesktopOp::TargetAway { .. }
            | DesktopOp::ConsoleFocus {
                agent_key: None,
                ..
            }
    ) {
        let (target, _) = control_identity(&op);
        if target != "local"
            && !state
                .remote
                .inner
                .lock()
                .unwrap()
                .hosts
                .get(target)
                .is_some_and(|h| h.online)
        {
            return Err("Origin is offline".into());
        }
    }
    let gateway = || ios_gateway(state).ok_or_else(|| "gateway unavailable".to_string());
    match op {
        DesktopOp::TargetUploadBegin {
            target_host,
            upload,
        } => {
            if upload.scope.request_id.is_some()
                || upload.scope.agent_key.is_some() == upload.scope.task_id.is_some()
            {
                return Err("select one composer upload scope".into());
            }
            gateway()?.remote_send(&target_host, &upload).await
        }
        DesktopOp::TargetUploadChunk {
            target_host,
            upload_id,
            index,
            data,
        } => {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|e| e.to_string())?;
            gateway()?
                .remote_upload_chunk(&target_host, &upload_id, index, bytes)
                .await
        }
        DesktopOp::TargetUploadCancel {
            target_host,
            upload_id,
        } => {
            gateway()?
                .remote_send(&target_host, &wire::UploadCancel { upload_id })
                .await
        }
        DesktopOp::ConsoleSubscribeV7 => {
            if let Some(gs) = match ios_gateway(state) {
                Some(g) => g.state().await,
                None => None,
            } {
                let mut inner = state.remote.inner.lock().unwrap();
                for peer in gs.mac_peers {
                    let h = inner.hosts.entry(peer.peer.host_id.clone()).or_default();
                    h.online = peer.hello_ready;
                    h.name = peer.alias.clone().unwrap_or_else(|| peer.name.clone());
                    h.paused = peer.receive_paused;
                }
            }
            write_event(writer, RemoteBridge::console_state(state)).await
        }
        DesktopOp::ConsoleFocus {
            target_host,
            agent_key,
            generation,
        } => {
            subs::set_gui_focus(state, local_tx, None, None);
            close_focus(state, focus.take()).await;
            if let Some(key) = agent_key {
                if target_host == "local" {
                    let (_, session) =
                        ios_agents::split_key(&key).ok_or("unknown local session")?;
                    if ios_agents::watch_frame(state, &key).is_none() {
                        return Err("unknown local session".into());
                    }
                    subs::set_gui_focus(
                        state,
                        local_tx,
                        Some(session.to_owned()),
                        Some((key.clone(), generation)),
                    );
                    state.watch.notify.notify_one();
                } else {
                    gateway()?
                        .remote_watch(&target_host, &key, generation)
                        .await?;
                }
                *focus = Some((target_host, key, generation));
            }
            Ok(())
        }
        DesktopOp::TranscriptGet {
            target_host,
            generation,
            get,
        } => {
            if target_host == "local" {
                return write_event(
                    writer,
                    DesktopEvent::TranscriptPage {
                        host_id: target_host,
                        generation,
                        page: transcript_page(Some(state), get).await,
                    },
                )
                .await;
            }
            state
                .remote
                .inner
                .lock()
                .unwrap()
                .transcript
                .insert((target_host.clone(), get.op_id.clone()), generation);
            gateway()?.remote_send(&target_host, &get).await
        }
        DesktopOp::ConsoleInterject {
            target_host,
            agent_key,
            op_id,
            operation,
        } => {
            if target_host == "local" {
                return local_interject(state, writer, agent_key, op_id, operation).await;
            }
            let g = gateway()?;
            match operation {
                ipc::InterjectOp::Query { .. } | ipc::InterjectOp::Clear => {
                    let key = (target_host.clone(), agent_key.clone());
                    state.remote.inner.lock().unwrap().push_interject(
                        key.clone(),
                        op_id.clone(),
                        std::time::Instant::now(),
                    );
                    let result = if let ipc::InterjectOp::Query { editable } = operation {
                        g.remote_send(
                            &target_host,
                            &wire::InterjectQuery {
                                client_msg_id: Some(op_id.clone()),
                                agent_key,
                                editable,
                                take: false,
                            },
                        )
                        .await
                    } else {
                        g.remote_send(
                            &target_host,
                            &wire::InterjectClear {
                                client_msg_id: op_id.clone(),
                                agent_key,
                            },
                        )
                        .await
                    };
                    if result.is_err() {
                        state
                            .remote
                            .inner
                            .lock()
                            .unwrap()
                            .finish_interject(key, op_id);
                    }
                    result
                }
                ipc::InterjectOp::Append { text, files } => {
                    g.remote_queue_edit(
                        &target_host,
                        crate::ios::gateway::QueueEdit::Append,
                        wire::InterjectSend {
                            expected_revision: None,
                            agent_key,
                            client_msg_id: op_id,
                            text,
                            files,
                        },
                    )
                    .await
                }
                ipc::InterjectOp::Send { text, files } => {
                    g.remote_send(
                        &target_host,
                        &wire::InterjectSend {
                            expected_revision: None,
                            agent_key,
                            client_msg_id: op_id,
                            text,
                            files,
                        },
                    )
                    .await
                }
                ipc::InterjectOp::Replace {
                    text,
                    files,
                    expected_revision,
                } => {
                    g.remote_queue_edit(
                        &target_host,
                        crate::ios::gateway::QueueEdit::Replace,
                        wire::InterjectSend {
                            agent_key,
                            client_msg_id: op_id,
                            text,
                            files,
                            expected_revision,
                        },
                    )
                    .await
                }
            }
        }
        DesktopOp::TargetTask {
            target_host,
            op_id,
            generation,
            operation,
        } => {
            if target_host == "local" {
                return local_task(state, writer, op_id, generation, operation).await;
            }
            let g = gateway()?;
            let key = match &operation {
                ipc::TaskOp::Options(req) => options_key(req.req_id.as_deref()),
                ipc::TaskOp::Todos { body: t } => {
                    format!("{}/{}", wire::t::TASK_TODOS, t.workspace_id)
                }
                ipc::TaskOp::Skills { body: t } => t.req_id.clone(),
                ipc::TaskOp::Create { body: t } => t.client_msg_id.clone(),
            };
            // A create that asks again under a `clientMsgId` that is still waiting is the retry of
            // one whose answer never came: the peer outbox holds that create once, and answers it
            // to whoever asks now.
            state.remote.inner.lock().unwrap().expect_task(
                &target_host,
                &key,
                op_id.clone(),
                generation,
            );
            let sent = match operation {
                ipc::TaskOp::Options(req) => g.remote_send(&target_host, &req).await,
                ipc::TaskOp::Todos { body: t } => g.remote_send(&target_host, &t).await,
                ipc::TaskOp::Skills { body: t } => g.remote_send(&target_host, &t).await,
                ipc::TaskOp::Create { body: t } => g.remote_send(&target_host, &*t).await,
            };
            if sent.is_err() {
                state
                    .remote
                    .inner
                    .lock()
                    .unwrap()
                    .forget_task(&target_host, &key, &op_id);
            }
            sent
        }
        DesktopOp::TargetAway {
            scope,
            op_id,
            operation,
        } => {
            let results_by_host = away_ops::target_away(state, scope, &op_id, operation).await;
            write_event(
                writer,
                DesktopEvent::TargetAwayResult {
                    op_id,
                    results_by_host,
                },
            )
            .await
        }
        _ => Err("popup operation requires the authenticated popup host".into()),
    }
}

pub(crate) async fn apply_remote_away(
    state: &Arc<ServerState>,
    hosts: Vec<String>,
    g: Option<Arc<crate::ios::gateway::IosGateway>>,
    id: &str,
    op: &crate::daemon::away::AwayOp,
) -> Vec<(String, ipc::AwayResult)> {
    use crate::daemon::away::{AwayOp, GlobalMode};
    futures_util::future::join_all(hosts.into_iter().map(|host| {
        let g = g.clone();
        async move {
            let result = async {
                let Some(g) = g.filter(|_| {
                    state
                        .remote
                        .inner
                        .lock()
                        .unwrap()
                        .hosts
                        .get(&host)
                        .is_some_and(|h| h.online)
                }) else {
                    return Ok(ipc::AwayResult::Offline);
                };
                let (mode, note) = match op {
                    AwayOp::SetGlobal { mode, note } => (*mode, note.clone()),
                    AwayOp::Start { note } => (GlobalMode::Away, note.clone()),
                    AwayOp::End => (GlobalMode::Off, None),
                    AwayOp::State => {
                        return state
                            .remote
                            .inner
                            .lock()
                            .unwrap()
                            .hosts
                            .get(&host)
                            .and_then(|h| h.away.as_ref())
                            .map(|a| ipc::AwayResult::Applied(json!(a)))
                            .ok_or("away state unavailable".into())
                    }
                    AwayOp::Session { .. } => return Err("global operation required".into()),
                };
                let (tx, rx) = tokio::sync::oneshot::channel();
                let key = (host.clone(), id.to_owned());
                state
                    .remote
                    .inner
                    .lock()
                    .unwrap()
                    .away_replies
                    .insert(key.clone(), tx);
                let sent = g
                    .remote_send(
                        &host,
                        &wire::AwaySet {
                            on: mode == GlobalMode::Away,
                            mute_all: Some(mode == GlobalMode::Mute),
                            note,
                            client_msg_id: id.into(),
                        },
                    )
                    .await;
                let result = match sent {
                    Ok(()) => tokio::time::timeout(Duration::from_secs(10), rx)
                        .await
                        .map_err(|_| "Origin did not acknowledge the change".to_owned())
                        .and_then(|r| r.map_err(|e| e.to_string())),
                    Err(e) => Err(e),
                };
                state.remote.inner.lock().unwrap().away_replies.remove(&key);
                result
            }
            .await
            .unwrap_or_else(ipc::AwayResult::Failed);
            (host, result)
        }
    }))
    .await
}

async fn local_files(paths: Vec<String>) -> Result<Vec<crate::ios::gateway::StagedFile>, String> {
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let path = std::path::PathBuf::from(path);
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| e.to_string())?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid file name")?
            .to_owned();
        if !meta.is_file() {
            return Err("a file is required".into());
        }
        let mime = crate::ios::views::mime_for(&name);
        files.push(crate::ios::gateway::StagedFile {
            name,
            path,
            size: meta.len(),
            is_image: mime.starts_with("image/"),
            mime: mime.into(),
        });
    }
    Ok(files)
}

async fn local_interject(
    state: &Arc<ServerState>,
    writer: &mut Writer,
    key: String,
    op_id: String,
    op: ipc::InterjectOp,
) -> Result<(), String> {
    let (kind, sid) = ios_agents::split_key(&key).ok_or("unknown agent key")?;
    let editable = matches!(op, ipc::InterjectOp::Query { editable: true });
    let status = match op {
        ipc::InterjectOp::Query { .. } => "ok",
        ipc::InterjectOp::Replace {
            text,
            files,
            expected_revision,
        } => {
            let result = ios_agents::edit_queue(
                state,
                crate::ios::gateway::QueueEdit::Replace,
                &key,
                &text,
                local_files(files).await?,
                &op_id,
                expected_revision,
            )
            .await;
            if let Some(reason) = result.reason {
                return Err(reason);
            }
            result.status
        }
        ipc::InterjectOp::Append { text, files } => {
            let result = ios_agents::edit_queue(
                state,
                crate::ios::gateway::QueueEdit::Append,
                &key,
                &text,
                local_files(files).await?,
                &op_id,
                None,
            )
            .await;
            if let Some(reason) = result.reason {
                return Err(reason);
            }
            result.status
        }
        ipc::InterjectOp::Clear => {
            subs::clear_interjections(state, sid, kind.into())?;
            "cleared"
        }
        ipc::InterjectOp::Send { text, files } => {
            let result = ios_agents::interject(
                state,
                "local",
                &op_id,
                &key,
                &text,
                local_files(files).await?,
            )
            .await;
            if let Some(reason) = result.reason {
                return Err(reason);
            }
            result.status
        }
    };
    let mut body = json!(ios_agents::interject_query(state, &key, editable, false));
    body["status"] = json!(status);
    write_event(
        writer,
        DesktopEvent::InterjectResult {
            host_id: "local".into(),
            op_id,
            body,
        },
    )
    .await
}

#[cfg(test)]
#[tokio::test]
async fn failed_withdrawal_sends_an_operation_error_and_preserves_the_phone_view() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    let key = ios_agents::agent_key(AgentKind::Claude, "s");
    state.interject.append("s", "pending", vec![], None);
    let before = ios_agents::interject_query(&state, &key, false, false);
    let path = dir.path().join("interject.json");
    std::fs::rename(&path, dir.path().join("saved.json")).unwrap();
    std::fs::create_dir(&path).unwrap();

    state.draining.store(false, Ordering::SeqCst);
    *state.exit_intent.lock().unwrap() = crate::daemon::handoff::Intent::Exit;
    let (client, writer) = tokio::io::duplex(4096);
    desktop_connection(
        &state,
        DesktopOp::ConsoleInterject {
            target_host: "local".into(),
            agent_key: key.clone(),
            op_id: "clear".into(),
            operation: ipc::InterjectOp::Clear,
        },
        Box::new(tokio::io::BufReader::new(tokio::io::empty())),
        Box::new(writer),
    )
    .await;
    let mut reader = tokio::io::BufReader::new(client);
    let Some(ServerMsg::DesktopV7(event)) = ipc::read_msg(&mut reader).await.unwrap() else {
        panic!("expected a desktop operation error");
    };
    assert!(matches!(
        *event,
        DesktopEvent::OperationError { op_id, error, .. }
            if op_id == "clear" && error.starts_with("queue: ")
    ));
    assert!(!ios_agents::interject_clear(&state, &key));
    assert_eq!(
        ios_agents::interject_query(&state, &key, false, false),
        before
    );
}

async fn local_task(
    state: &Arc<ServerState>,
    writer: &mut Writer,
    op_id: String,
    generation: u64,
    op: ipc::TaskOp,
) -> Result<(), String> {
    let choices = match &op {
        ipc::TaskOp::Options(req) => {
            let mut choices = ios_tasks::choices_with(state, req.clone()).await;
            choices.options.req_id = req.req_id.clone();
            choices
        }
        _ => ios_tasks::choices(state).await,
    };
    let workspace = |id: &str| {
        choices
            .workspaces
            .get(id)
            .cloned()
            .ok_or("unknown task workspace".to_owned())
    };
    let body = match op {
        ipc::TaskOp::Options(_) => json!(choices.options),
        ipc::TaskOp::Todos { body: t } => {
            let project = workspace(&t.workspace_id)?;
            let todos = tokio::task::spawn_blocking(move || ios_tasks::todos(&project))
                .await
                .map_err(|e| e.to_string())?;
            json!(wire::TaskTodos {
                workspace_id: t.workspace_id,
                todos: todos.todos,
                overflow: todos.overflow
            })
        }
        ipc::TaskOp::Skills { body: t } => {
            let skills = ios_tasks::skills(
                &workspace(&t.workspace_id)?,
                &t.agent_kind,
                t.force_reload.unwrap_or(false),
            )
            .await;
            json!(wire::TaskSkills {
                req_id: t.req_id,
                workspace_id: t.workspace_id,
                agent_kind: t.agent_kind,
                status: skills.status,
                delivery_mode: skills.delivery_mode,
                truncated: Some(skills.truncated),
                skills: skills.skills
            })
        }
        ipc::TaskOp::Create { body: t } => {
            let files = local_files(t.files).await?;
            ios_tasks::create(
                state,
                crate::ios::gateway::TaskLaunch {
                    workspace: workspace(&t.workspace_id)?,
                    phone_id: "local".into(),
                    files,
                    speed: t.speed,
                    allow_max: t.allow_max,
                    client_msg_id: t.client_msg_id,
                    agent_kind: t.agent_kind,
                    permission: t.permission,
                    todo_id: t.todo_id,
                    text: t.text,
                    skills: t.skills,
                    model: t.model,
                    effort: t.effort,
                    mark: t.mark,
                },
            )
            .await?;
            json!({"stage":"started"})
        }
    };
    write_event(
        writer,
        DesktopEvent::TargetTaskResult {
            host_id: "local".into(),
            op_id,
            generation,
            body,
        },
    )
    .await
}
