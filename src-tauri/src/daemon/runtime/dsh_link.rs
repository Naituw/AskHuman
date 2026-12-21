//! The daemon's end of a DeepSeek Harness host's connection
//! (docs/specs/deepseek-harness-integration.md §6.8).
//!
//! Every host that runs AskHuman's plugin keeps a resident AskHuman child (`__dsh-host`) connected
//! here. While it is connected, the daemon can have the host message a session, create a task or
//! list what it offers, and the host answers each command on the same connection.

use super::*;
use crate::dsh_host::{self as host, Down, Manager, Refusal, Up};

/// A host's connection, from the check-in to its end.
///
/// **It does not keep the daemon running.** `handle_conn` counted this connection as active; that
/// is taken back for as long as it lasts (the same offset as a sidecar's), because a host stays
/// open for days and its bridge must not stop the daemon from exiting when it is idle. The bridge
/// reconnects when the daemon comes back.
pub(super) async fn handle_host(
    reader: Reader,
    w: Writer,
    state: &Arc<ServerState>,
    check_in: host::CheckIn,
) {
    start_staged(state, &check_in);
    handle_host_with(host::manager(), reader, w, state, check_in, host::admit).await;
}

/// How long a host that has just connected is given to be admitted and come online before the
/// task staged for it is left alone (it expires on its own).
const ONLINE_WAIT: Duration = Duration::from_secs(15);

/// A host AskHuman started in a terminal for one task carries the id of that launch. As soon as it
/// is online it is given the task, the one thing `dsh web` cannot take on its command line.
fn start_staged(state: &Arc<ServerState>, check_in: &host::CheckIn) {
    let Some(launch_id) = check_in.launch_id.clone() else {
        return;
    };
    let (state, host_id) = (state.clone(), check_in.id.clone());
    tokio::spawn(async move {
        let manager = host::manager();
        // Claimed only once the host is online: a host the daemon refuses must not use it up.
        let Some(link) = manager
            .wait_for(|link| link.id == host_id, ONLINE_WAIT)
            .await
        else {
            return;
        };
        let Some(staged) = host::claim(&launch_id) else {
            return;
        };
        deliver_staged(&state, manager, &link, staged).await;
    });
}

async fn deliver_staged(
    state: &Arc<ServerState>,
    manager: &Manager,
    link: &host::LinkInfo,
    staged: host::Staged,
) {
    let host::Staged {
        launch_id,
        source,
        task,
        ..
    } = staged;
    match host::create_on(manager, link, task).await {
        // The session registers itself: its first report carries the launch id, which is what
        // starts the watch the asker is waiting for.
        Ok(created) => log(&format!(
            "dsh task created launch={launch_id} session={}",
            created.session_id
        )),
        Err(reason) => {
            log(&format!(
                "dsh task not created launch={launch_id}: {reason}"
            ));
            // Only an IM channel can be told: the phone has no place for a failure after the
            // request was accepted.
            if matches!(
                source.channel.as_str(),
                "feishu" | "dingding" | "telegram" | "slack"
            ) {
                let _ =
                    reply_channel_text(&source.channel, &state.config_snapshot(), &reason).await;
            }
        }
    }
}

async fn handle_host_with(
    manager: &Manager,
    reader: Reader,
    mut w: Writer,
    state: &Arc<ServerState>,
    check_in: host::CheckIn,
    admit: impl Fn(&host::CheckIn) -> Result<(), Refusal>,
) {
    state.active.fetch_sub(1, Ordering::SeqCst);
    serve(manager, reader, &mut w, check_in, admit, |sid, id| {
        agent_control::host_event(state, AgentKind::Dsh, sid, id, "delivered");
    })
    .await;
    state.active.fetch_add(1, Ordering::SeqCst);
}

async fn serve(
    manager: &Manager,
    reader: Reader,
    w: &mut Writer,
    check_in: host::CheckIn,
    admit: impl Fn(&host::CheckIn) -> Result<(), Refusal>,
    confirmed: impl Fn(&str, &str),
) {
    if let Err(refusal) = admit(&check_in) {
        log(&format!(
            "dsh host refused id={} restart={}: {}",
            check_in.id, refusal.restart, refusal.reason
        ));
        let _ = ipc::write_msg(
            w,
            &ServerMsg::DshHost {
                frame: refusal.into(),
            },
        )
        .await;
        return;
    }
    let Some((generation, mut outbound)) = manager.attach(&check_in, now_ms()) else {
        let _ = ipc::write_msg(
            w,
            &ServerMsg::DshHost {
                frame: Down::Refused {
                    reason: "This host is already connected".into(),
                    restart: false,
                },
            },
        )
        .await;
        return;
    };
    // Online from here: the table shows it, and commands queue up behind the welcome.
    let welcomed = ipc::write_msg(
        w,
        &ServerMsg::DshHost {
            frame: Down::Welcome,
        },
    )
    .await
    .is_ok();
    if welcomed {
        log(&format!(
            "dsh host online id={} pid={} profile={} dsh={} version={} send={} steer={} create={} catalog={} title={}",
            check_in.id,
            check_in.pid,
            check_in.profile.as_deref().unwrap_or("-"),
            check_in.dsh_version.as_deref().unwrap_or("-"),
            check_in.version,
            check_in.abilities.send,
            check_in.abilities.steer,
            check_in.abilities.create,
            check_in.abilities.catalog,
            check_in.abilities.title,
        ));
        talk(
            manager,
            reader,
            w,
            &check_in.id,
            generation,
            &mut outbound,
            confirmed,
        )
        .await;
    }
    manager.detach(&check_in.id, generation);
    log(&format!("dsh host offline id={}", check_in.id));
}

/// Writes what the daemon queues for the host and takes in its results, until either side ends.
/// What was queued and not written is dropped with `outbound`, which tells whoever queued it that
/// it was not sent.
async fn talk(
    manager: &Manager,
    reader: Reader,
    w: &mut Writer,
    id: &str,
    generation: u64,
    outbound: &mut tokio::sync::mpsc::UnboundedReceiver<host::Outbound>,
    confirmed: impl Fn(&str, &str),
) {
    let mut reader = ipc::MessageReader::new(reader);
    loop {
        tokio::select! {
            queued = outbound.recv() => {
                let Some(queued) = queued else { break };
                let written = ipc::write_msg(w, &ServerMsg::DshHost { frame: queued.frame })
                    .await
                    .is_ok();
                if let Some(acknowledge) = queued.written {
                    let _ = acknowledge.send(written);
                }
                if !written {
                    break;
                }
            }
            frame = reader.read::<ClientMsg>() => match frame {
                Ok(Some(ClientMsg::DshHost { frame: Up::Done { command_id, outcome } })) => {
                    manager.complete(id, generation, &command_id, outcome);
                }
                Ok(Some(ClientMsg::DshHost { frame: Up::SteerConfirmed { session_id, operation_id } })) => {
                    confirmed(&session_id, &operation_id);
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh_host::{Abilities, CheckIn, Command, Outcome, RunError, LINK_VERSION};
    use std::time::Duration;
    use tokio::io::{AsyncWriteExt, BufReader, DuplexStream};

    fn check_in(id: &str) -> CheckIn {
        CheckIn {
            id: id.to_string(),
            link_version: LINK_VERSION,
            version: "1.0.0".into(),
            pid: 7,
            bridge_pid: 8,
            profile: Some("web".into()),
            dsh_version: Some("0.2.2-rc.5".into()),
            home: None,
            launch_id: None,
            abilities: Abilities {
                send: true,
                steer: true,
                create: true,
                catalog: true,
                title: true,
                missing: Vec::new(),
            },
        }
    }

    /// The bridge's end of a connection the daemon serves.
    struct Bridge {
        reader: ipc::MessageReader<BufReader<DuplexStream>>,
        writer: DuplexStream,
    }

    impl Bridge {
        async fn frame(&mut self) -> Down {
            match tokio::time::timeout(Duration::from_secs(5), self.reader.read::<ServerMsg>())
                .await
                .expect("the daemon sent nothing")
                .unwrap()
                .expect("the daemon closed the connection")
            {
                ServerMsg::DshHost { frame } => frame,
                other => panic!("not a host frame: {other:?}"),
            }
        }

        async fn send(&mut self, frame: Up) {
            ipc::write_msg(&mut self.writer, &ClientMsg::DshHost { frame })
                .await
                .unwrap();
        }
    }

    fn connection() -> (Reader, Writer, Bridge) {
        let (bridge_out, daemon_in) = tokio::io::duplex(1 << 20);
        let (daemon_out, bridge_in) = tokio::io::duplex(1 << 20);
        (
            Box::new(BufReader::new(daemon_in)),
            Box::new(daemon_out),
            Bridge {
                reader: ipc::MessageReader::new(BufReader::new(bridge_in)),
                writer: bridge_out,
            },
        )
    }

    fn admit_all(_: &CheckIn) -> Result<(), Refusal> {
        Ok(())
    }

    async fn online(manager: &Manager, id: &str) {
        let id = id.to_string();
        assert!(
            manager
                .wait_for(move |host| host.id == id, Duration::from_secs(5))
                .await
                .is_some(),
            "the host did not come online"
        );
    }

    #[tokio::test]
    async fn an_admitted_host_is_welcomed_runs_a_command_and_goes_offline_when_it_ends() {
        let manager = Arc::new(Manager::new());
        let (reader, mut writer, mut bridge) = connection();
        let serving = {
            let manager = manager.clone();
            tokio::spawn(async move {
                serve(
                    &manager,
                    reader,
                    &mut writer,
                    check_in("host-1"),
                    admit_all,
                    |_, _| {},
                )
                .await
            })
        };
        assert_eq!(bridge.frame().await, Down::Welcome);
        online(&manager, "host-1").await;
        assert_eq!(manager.online()[0].pid, 7);

        let asking = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .run("host-1", Command::Catalog, Duration::from_secs(5))
                    .await
            })
        };
        let Down::Run {
            command_id,
            command,
        } = bridge.frame().await
        else {
            panic!("the daemon did not send the command")
        };
        assert_eq!(command, Command::Catalog);
        bridge
            .send(Up::Done {
                command_id,
                outcome: Outcome::success(serde_json::json!({"models": []})),
            })
            .await;
        assert!(asking.await.unwrap().unwrap().ok);

        // The bridge ends: the host is no longer online and the handler returns.
        drop(bridge);
        tokio::time::timeout(Duration::from_secs(5), serving)
            .await
            .expect("the handler did not end with the connection")
            .unwrap();
        assert!(!manager.is_online("host-1"));
    }

    #[tokio::test]
    async fn a_host_the_daemon_does_not_admit_is_told_so_and_is_never_online() {
        let manager = Manager::new();
        let (reader, mut writer, mut bridge) = connection();
        serve(
            &manager,
            reader,
            &mut writer,
            check_in("host-1"),
            |_| {
                Err(Refusal {
                    reason: "no".into(),
                    restart: true,
                })
            },
            |_, _| {},
        )
        .await;
        assert_eq!(
            bridge.frame().await,
            Down::Refused {
                reason: "no".into(),
                restart: true
            }
        );
        assert!(!manager.is_online("host-1"));
    }

    #[tokio::test]
    async fn a_second_connection_for_a_connected_host_is_refused_and_the_first_goes_on() {
        let manager = Arc::new(Manager::new());
        let (reader, mut writer, mut first) = connection();
        let first_serving = {
            let manager = manager.clone();
            tokio::spawn(async move {
                serve(
                    &manager,
                    reader,
                    &mut writer,
                    check_in("host-1"),
                    admit_all,
                    |_, _| {},
                )
                .await
            })
        };
        assert_eq!(first.frame().await, Down::Welcome);
        online(&manager, "host-1").await;

        let (reader, mut writer, mut second) = connection();
        serve(
            &manager,
            reader,
            &mut writer,
            check_in("host-1"),
            admit_all,
            |_, _| {},
        )
        .await;
        assert!(matches!(
            second.frame().await,
            Down::Refused { restart: false, .. }
        ));
        // The first one is still the one that is online and can take a command.
        assert!(manager.is_online("host-1"));
        let asking = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .run("host-1", Command::Catalog, Duration::from_secs(5))
                    .await
            })
        };
        let Down::Run { command_id, .. } = first.frame().await else {
            panic!("the command did not reach the first connection")
        };
        first
            .send(Up::Done {
                command_id,
                outcome: Outcome::default(),
            })
            .await;
        assert!(asking.await.unwrap().is_ok());
        drop(first);
        let _ = first_serving.await;
    }

    #[tokio::test]
    async fn a_command_the_connection_cannot_carry_was_not_sent() {
        let manager = Arc::new(Manager::new());
        let (reader, mut writer, bridge) = connection();
        let Bridge {
            reader: bridge_reader,
            writer: bridge_writer,
        } = bridge;
        let serving = {
            let manager = manager.clone();
            tokio::spawn(async move {
                serve(
                    &manager,
                    reader,
                    &mut writer,
                    check_in("host-1"),
                    admit_all,
                    |_, _| {},
                )
                .await
            })
        };
        online(&manager, "host-1").await;
        // The bridge's reading end is gone, so nothing written to it arrives (and the write
        // fails), while its writing end is still open: the daemon has not noticed it is gone.
        drop(bridge_reader);
        let error = manager
            .run("host-1", Command::Catalog, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::NotSent(_)), "{error:?}");
        drop(bridge_writer);
        let _ = tokio::time::timeout(Duration::from_secs(5), serving).await;
        assert!(!manager.is_online("host-1"));
    }

    #[tokio::test]
    async fn a_command_that_was_written_and_never_answered_is_unknown_when_the_host_leaves() {
        let manager = Arc::new(Manager::new());
        let (reader, mut writer, mut bridge) = connection();
        let serving = {
            let manager = manager.clone();
            tokio::spawn(async move {
                serve(
                    &manager,
                    reader,
                    &mut writer,
                    check_in("host-1"),
                    admit_all,
                    |_, _| {},
                )
                .await
            })
        };
        assert_eq!(bridge.frame().await, Down::Welcome);
        let asking = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .run("host-1", Command::Catalog, Duration::from_secs(30))
                    .await
            })
        };
        let Down::Run { .. } = bridge.frame().await else {
            panic!("the command did not arrive")
        };
        // It left without a word: the command may have run.
        let _ = bridge.writer.shutdown().await;
        drop(bridge);
        let error = asking.await.unwrap().unwrap_err();
        assert!(matches!(error, RunError::Unknown(_)), "{error:?}");
        let _ = serving.await;
    }

    /// A host's connection is not a reason for the daemon to stay: the count of active
    /// connections is one lower for as long as the host is connected, and back after.
    #[tokio::test]
    async fn a_host_connection_does_not_keep_the_daemon_running() {
        let directory = tempfile::tempdir().unwrap();
        let state = test_state(directory.path());
        let manager = Arc::new(Manager::new());
        // `handle_conn` has counted the connection before it hands it over.
        state.active.fetch_add(1, Ordering::SeqCst);
        let counted = state.active.load(Ordering::SeqCst);
        let (reader, writer, mut bridge) = connection();
        let serving = {
            let (state, manager) = (state.clone(), manager.clone());
            tokio::spawn(async move {
                handle_host_with(
                    &manager,
                    reader,
                    writer,
                    &state,
                    check_in("host-1"),
                    admit_all,
                )
                .await
            })
        };
        assert_eq!(bridge.frame().await, Down::Welcome);
        online(&manager, "host-1").await;
        assert_eq!(state.active.load(Ordering::SeqCst), counted - 1);
        drop(bridge);
        serving.await.unwrap();
        assert_eq!(state.active.load(Ordering::SeqCst), counted);

        // A host that is refused leaves the count as it found it, too.
        let (reader, writer, mut bridge) = connection();
        handle_host_with(&manager, reader, writer, &state, check_in("host-2"), |_| {
            Err(Refusal {
                reason: "no".into(),
                restart: false,
            })
        })
        .await;
        assert!(matches!(bridge.frame().await, Down::Refused { .. }));
        assert_eq!(state.active.load(Ordering::SeqCst), counted);
    }

    /// A bridge sends no `Hello`, so a bridge of any build is served by the control loop as it
    /// stands and cannot make the daemon give way.
    #[tokio::test]
    async fn the_control_loop_hands_a_check_in_on_without_a_hello() {
        let directory = tempfile::tempdir().unwrap();
        let state = test_state(directory.path());
        let (mut reader, mut writer, mut bridge) = connection();
        bridge.send(Up::CheckIn(check_in("host-1"))).await;
        let control = control_loop(&mut reader, &mut writer, &state).await;
        match control {
            Control::DshHost(received) => assert_eq!(received, check_in("host-1")),
            _ => panic!("the check-in was not handed on"),
        }
    }
}
