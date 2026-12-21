//! One push connection per Pi session. The extension owns reconnects.
use super::*;
use crate::pi_host::{self as host, Down, Manager, Up};

pub(super) async fn handle_host(
    reader: Reader,
    writer: Writer,
    state: &Arc<ServerState>,
    info: host::CheckIn,
) {
    let enabled = host::enabled(&info.session_id);
    handle_host_with(host::manager(), reader, writer, state, info, enabled).await;
}

async fn handle_host_with(
    manager: &Manager,
    reader: Reader,
    mut writer: Writer,
    state: &Arc<ServerState>,
    info: host::CheckIn,
    enabled: bool,
) {
    let registration = if enabled {
        manager.register(&info)
    } else {
        Err(host::Refusal {
            reason: "The Pi integration is not enabled for this session".into(),
            restart: false,
        })
    };
    let mut outbound = match registration {
        Ok(receiver) => receiver,
        Err(refusal) => {
            let _ = ipc::write_msg(
                &mut writer,
                &ServerMsg::PiHost {
                    frame: refusal.into(),
                },
            )
            .await;
            return;
        }
    };
    // A resident extension must not keep an otherwise idle daemon running.
    state.active.fetch_sub(1, Ordering::SeqCst);
    let sid = &info.session_id;
    if ipc::write_msg(
        &mut writer,
        &ServerMsg::PiHost {
            frame: Down::Welcome,
        },
    )
    .await
    .is_ok()
    {
        if let Some(rename) = take_pi_title(state, sid) {
            start_native_write(state, AgentKind::Pi, sid, &rename.title, false);
        }
        broadcast_agents_state(state);
        let mut reader = ipc::MessageReader::new(reader);
        loop {
            tokio::select! {
                command = outbound.recv() => {
                    let Some(command) = command else { break };
                    let message = ServerMsg::PiHost { frame: command.frame };
                    let written = ipc::write_msg(&mut writer, &message).await.is_ok();
                    let _ = command.written.send(written);
                    if !written { break; }
                }
                incoming = reader.read::<ClientMsg>() => match incoming {
                    Ok(Some(ClientMsg::PiHost { frame })) => match frame {
                        Up::Done { command_id, outcome } => {
                            manager.complete(sid, &info.id, &command_id, outcome);
                        }
                        Up::State { session_id, idle } if session_id == *sid => {
                            manager.update_idle(sid, &info.id, idle);
                        }
                        Up::Event { session_id, operation_id, status } if session_id == *sid => {
                            agent_control::host_event(state, AgentKind::Pi, sid, &operation_id, &status);
                        }
                        _ => {}
                    },
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
        }
    }
    manager.unregister(sid, &info.id);
    state.active.fetch_add(1, Ordering::SeqCst);
    broadcast_agents_state(state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::messenger::{DeliveryOutcome, MessageRequest, Sender};
    use crate::agents::{native_title, session_titles};
    use host::fixtures::check_in;
    use tokio::io::{duplex, split, AsyncWriteExt};

    #[tokio::test]
    async fn pi_host_checks_in_without_hello_and_confirms_only_its_own_commands() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let manager = host::manager();
        let mut info = check_in("host");
        info.session_id = uuid::Uuid::new_v4().to_string();
        let sid = info.session_id.clone();
        let (bridge, daemon) = duplex(4096);
        let (reader, writer) = split(daemon);
        let mut reader: Reader = Box::new(BufReader::new(reader));
        let mut writer: Writer = Box::new(writer);
        let (input, mut output) = split(bridge);
        let mut input = ipc::MessageReader::new(BufReader::new(input));
        let wrap = |frame| ClientMsg::PiHost { frame };
        ipc::write_msg(&mut output, &wrap(Up::CheckIn(info)))
            .await
            .unwrap();
        let Control::PiHost(info) = control_loop(&mut reader, &mut writer, &state).await else {
            panic!("expected Pi check-in")
        };
        let serving = {
            let state = state.clone();
            tokio::spawn(async move {
                handle_host_with(manager, reader, writer, &state, info, true).await
            })
        };
        assert!(matches!(
            input.read::<ServerMsg>().await.unwrap(),
            Some(ServerMsg::PiHost {
                frame: Down::Welcome
            })
        ));
        assert!(manager.has_live(&sid));
        assert_eq!(state.active.load(Ordering::SeqCst), 0);

        state.agents.apply_event(
            AgentKind::Pi,
            LifecycleEvent::TurnStart,
            &sid,
            None,
            None,
            0,
        );
        let request = MessageRequest::new(
            AgentKind::Pi,
            &sid,
            Sender::human("console"),
            "next",
            vec![],
        );
        let id = &request.operation_id;
        let send = agent_control::deliver(&state, &request, &agent_control::LiveChats);
        let event = |session: &str, status: &str| {
            wrap(Up::Event {
                session_id: session.into(),
                operation_id: id.clone(),
                status: status.into(),
            })
        };
        let (answer, ()) = tokio::join!(send, async {
            let Some(ServerMsg::PiHost {
                frame:
                    Down::Run {
                        command_id,
                        command: actual,
                    },
            }) = input.read().await.unwrap()
            else {
                panic!("expected Pi command")
            };
            assert!(matches!(actual, host::Command::Send {
                operation_id, session_id, mode: host::PiSendMode::Steer, ..
            } if operation_id == *id && session_id == sid));
            for message in [
                event("another", "started"),
                event(&sid, "delivered"),
                wrap(Up::State {
                    session_id: sid.clone(),
                    idle: false,
                }),
                wrap(Up::Done {
                    command_id,
                    outcome: host::Outcome::Ok {
                        data: serde_json::json!({"accepted":true}),
                    },
                }),
            ] {
                ipc::write_msg(&mut output, &message).await.unwrap();
            }
        });
        assert!(matches!(
            answer,
            DeliveryOutcome::Delivered {
                transport: "piControl",
                started_control: None,
                ..
            }
        ));
        let receipt = || state.agent_controls.existing(id).unwrap().unwrap();
        assert_eq!(receipt().status, "confirmed");
        ipc::write_msg(&mut output, &event(&sid, "started"))
            .await
            .unwrap();
        output.shutdown().await.unwrap();
        serving.await.unwrap();
        assert_eq!(receipt().status, "started");
        state
            .agent_controls
            .started(AgentKind::Pi, &sid, Some(id), Some("hook-turn"));
        assert_eq!(receipt().started_control().unwrap().turn_id, "hook-turn");
        assert!(!manager.has_live(&sid));
        assert_eq!(state.active.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn pi_host_renames_use_the_confirmed_baseline_and_respect_manual_names() {
        use native_title::{SystemWriter, Writer};
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let manager = host::manager();
        let mut info = check_in("title-host");
        info.session_id = uuid::Uuid::new_v4().to_string();
        let sid = &info.session_id;
        let kind = AgentKind::Pi;
        let mut commands = manager.register(&info).unwrap();
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            runtime.block_on(async {
                for (title, previous, data) in [
                    ("First", None, serde_json::json!({"status":"applied"})),
                    (
                        "Next",
                        Some("First"),
                        serde_json::json!({"status":"protected","name":"Personal"}),
                    ),
                ] {
                    session_titles::set_with_baseline(kind, sid, title, previous).unwrap();
                    let request = native_title::Request {
                        kind,
                        session_id: sid.clone(),
                        title: title.into(),
                        codex: Default::default(),
                        host_pid: None,
                    };
                    let (outcome, ()) = tokio::join!(SystemWriter.write(request.clone()), async {
                        let outbound = commands.recv().await.unwrap();
                        outbound.written.send(true).unwrap();
                        let Down::Run {
                            command_id,
                            command,
                        } = outbound.frame
                        else {
                            panic!()
                        };
                        assert_eq!(
                            command,
                            host::Command::Rename {
                                session_id: sid.clone(),
                                title: title.into(),
                                previous: previous.map(str::to_owned),
                            }
                        );
                        assert!(manager.complete(
                            sid,
                            &info.id,
                            &command_id,
                            host::Outcome::Ok { data }
                        ));
                    });
                    finish_native_write(&state, &request, &outcome).await;
                    if previous.is_none() {
                        assert_eq!(
                            session_titles::get_entry(kind, sid)
                                .unwrap()
                                .native_synced_title
                                .as_deref(),
                            Some(title)
                        );
                    } else {
                        assert!(session_titles::get_entry(kind, sid).is_none());
                    }
                }
            })
        });
        manager.unregister(sid, &info.id);
    }

    #[tokio::test]
    async fn disabled_pi_host_is_refused_without_registering() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let manager = Manager::new();
        let (bridge, daemon) = duplex(4096);
        let (reader, writer) = split(daemon);
        let info = check_in("host");
        handle_host_with(
            &manager,
            Box::new(BufReader::new(reader)),
            Box::new(writer),
            &state,
            info.clone(),
            false,
        )
        .await;
        let mut input = ipc::MessageReader::new(BufReader::new(bridge));
        assert!(matches!(
            input.read::<ServerMsg>().await.unwrap(),
            Some(ServerMsg::PiHost {
                frame: Down::Refused { restart: false, .. }
            })
        ));
        assert!(!manager.has_live(&info.session_id));
        assert_eq!(state.active.load(Ordering::SeqCst), 1);
    }
}
