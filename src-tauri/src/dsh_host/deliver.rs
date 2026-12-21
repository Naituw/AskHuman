//! Putting a person's message into a DeepSeek Harness session by way of a connected host
//! (docs/specs/deepseek-harness-integration.md §6.8).
//!
//! A session is stored in its host's `DSH_HOME`, and any host that runs with that home can resume
//! it. The daemon does not know which home a session belongs to, so it asks the host that reported
//! the session first and then the others: a host that does not hold the session says so, and
//! nothing has been sent.

use super::{Command, LinkInfo, Manager, RunError, SteerAgentSender, SteerFile};
use crate::models::FileAttachment;
use std::time::Duration;

pub(crate) use crate::agents::messenger::NativeDelivery as Delivery;

/// The connected hosts that can put a message into a session: the host that reported the session
/// first, then the others, the oldest connection first.
fn carriers(
    manager: &Manager,
    owner_pid: Option<u32>,
    capable: impl Fn(&LinkInfo) -> bool,
) -> Vec<LinkInfo> {
    let mut hosts: Vec<LinkInfo> = manager.online().into_iter().filter(capable).collect();
    // `false` sorts before `true` and the sort keeps the order it was given.
    hosts.sort_by_key(|host| Some(host.pid) != owner_pid);
    hosts
}

/// Whether any connected host can put a message into a session.
pub fn can_deliver(manager: &Manager) -> bool {
    manager.online().iter().any(|host| host.abilities.send)
}

pub fn can_steer(manager: &Manager) -> bool {
    manager.online().iter().any(|host| host.abilities.steer)
}

#[allow(clippy::too_many_arguments)]
pub async fn steer(
    manager: &Manager,
    session_id: &str,
    operation_id: &str,
    text: &str,
    files: &[FileAttachment],
    sender_agent: Option<SteerAgentSender>,
    owner_pid: Option<u32>,
    timeout: Duration,
) -> Delivery {
    let hosts = carriers(manager, owner_pid, |host| host.abilities.steer);
    let command = Command::Steer {
        session_id: session_id.into(),
        operation_id: operation_id.into(),
        text: text.into(),
        files: files
            .iter()
            .map(|file| SteerFile {
                path: file.path.clone(),
                name: file.name.clone(),
                is_image: file.is_image,
            })
            .collect(),
        sender_agent,
    };
    dispatch(manager, hosts, command, timeout).await
}

/// Puts `text` into the session `session_id` (an idle one answers it, one that is not live is
/// resumed first). The turn it starts is announced with `operation_id`.
pub async fn deliver(
    manager: &Manager,
    session_id: &str,
    operation_id: &str,
    text: &str,
    owner_pid: Option<u32>,
    timeout: Duration,
) -> Delivery {
    let hosts = carriers(manager, owner_pid, |host| host.abilities.send);
    let command = Command::Send {
        session_id: session_id.into(),
        operation_id: operation_id.into(),
        text: text.into(),
    };
    dispatch(manager, hosts, command, timeout).await
}

async fn dispatch(
    manager: &Manager,
    hosts: Vec<LinkInfo>,
    command: Command,
    timeout: Duration,
) -> Delivery {
    for host in hosts {
        match manager.run(&host.id, command.clone(), timeout).await {
            Ok(reply)
                if reply.ok
                    && matches!(command, Command::Steer { .. })
                    && reply.data["accepted"] == true =>
            {
                return Delivery::Accepted
            }
            Ok(reply) if reply.ok => return Delivery::Delivered,
            Ok(reply) => match reply.code.as_deref() {
                // This host does not hold the session; a host of another home may.
                Some("sessionNotFound") => {}
                // The session started a turn of its own: it is not idle any more.
                Some("busy") => return Delivery::NotSent("stateChanged"),
                Some("unknown") => return Delivery::Unknown,
                _ => return Delivery::NotSent("nativeUnavailable"),
            },
            // The host went away before it was told, so the next one may still take it.
            Err(RunError::NotSent(_)) => {}
            // It was sent and not answered: a second send could say it twice.
            Err(RunError::Unknown(_)) => return Delivery::Unknown,
        }
    }
    Delivery::NotSent("nativeUnavailable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh_host::{Abilities, CheckIn, Down, Outcome, LINK_VERSION};
    use std::sync::{Arc, Mutex};

    fn check_in(id: &str, pid: u32, send: bool) -> CheckIn {
        CheckIn {
            id: id.into(),
            link_version: LINK_VERSION,
            version: "1.0.0".into(),
            pid,
            bridge_pid: pid + 1,
            profile: None,
            dsh_version: None,
            home: None,
            launch_id: None,
            abilities: Abilities {
                send,
                steer: !send,
                ..Abilities::default()
            },
        }
    }

    /// A connected host that answers every command with `outcome` and remembers what it was asked.
    fn host(
        manager: &Arc<Manager>,
        id: &str,
        pid: u32,
        send: bool,
        outcome: Outcome,
        at: u64,
    ) -> Arc<Mutex<Vec<Command>>> {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (generation, mut receiver) = manager.attach(&check_in(id, pid, send), at).unwrap();
        let (manager, id, log) = (manager.clone(), id.to_string(), asked.clone());
        tokio::spawn(async move {
            while let Some(outbound) = receiver.recv().await {
                if let Some(written) = outbound.written {
                    let _ = written.send(true);
                }
                if let Down::Run {
                    command_id,
                    command,
                } = outbound.frame
                {
                    log.lock().unwrap().push(command);
                    manager.complete(&id, generation, &command_id, outcome.clone());
                }
            }
        });
        asked
    }

    async fn deliver_to(manager: &Manager, owner: Option<u32>) -> Delivery {
        deliver(
            manager,
            "session-1",
            "op-1",
            "keep going",
            owner,
            Duration::from_secs(5),
        )
        .await
    }

    fn ok() -> Outcome {
        Outcome::success(serde_json::Value::Null)
    }

    #[tokio::test]
    async fn steer_prefers_the_live_headless_owner_and_skips_send_only_hosts() {
        let manager = Arc::new(Manager::new());
        let older = host(&manager, "older", 100, false, ok(), 1);
        assert!(can_steer(&manager) && !can_deliver(&manager));
        let owner = host(&manager, "owner", 200, false, ok(), 2);
        let legacy = host(&manager, "legacy", 300, true, ok(), 3);
        assert_eq!(steer_to(&manager, 200).await, Delivery::Delivered);
        assert!(older.lock().unwrap().is_empty());
        assert!(matches!(
            owner.lock().unwrap().as_slice(),
            [Command::Steer { .. }]
        ));
        let missing = host(
            &manager,
            "missing",
            400,
            false,
            Outcome::failure("sessionNotFound", "not here"),
            4,
        );
        assert_eq!(steer_to(&manager, 400).await, Delivery::Delivered);
        assert_eq!(missing.lock().unwrap().len(), 1);
        assert_eq!(older.lock().unwrap().len(), 1);
        assert_eq!(steer_to(&manager, 300).await, Delivery::Delivered);
        assert!(legacy.lock().unwrap().is_empty());
    }

    async fn steer_to(manager: &Manager, pid: u32) -> Delivery {
        steer(
            manager,
            "s1",
            "op1",
            "continue",
            &[],
            None,
            Some(pid),
            Duration::from_secs(5),
        )
        .await
    }

    #[tokio::test]
    async fn a_steer_admission_or_uncertain_reply_never_moves_on() {
        for (reply, expected) in [
            (
                Outcome::success(serde_json::json!({"accepted":true})),
                Delivery::Accepted,
            ),
            (
                Outcome::failure("unknown", "prompt timed out"),
                Delivery::Unknown,
            ),
        ] {
            let manager = Arc::new(Manager::new());
            let _owner = host(&manager, "owner", 100, false, reply, 1);
            let other = host(&manager, "other", 200, false, ok(), 2);
            assert_eq!(steer_to(&manager, 100).await, expected);
            assert!(other.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn steer_moves_on_if_the_owner_disconnected_before_write() {
        let manager = Arc::new(Manager::new());
        let (_, receiver) = manager.attach(&check_in("owner", 100, false), 1).unwrap();
        drop(receiver);
        let other = host(&manager, "other", 200, false, ok(), 2);
        assert_eq!(steer_to(&manager, 100).await, Delivery::Delivered);
        assert_eq!(other.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn steer_never_retries_a_written_command_without_an_answer() {
        let manager = Arc::new(Manager::new());
        let (generation, mut receiver) = manager.attach(&check_in("owner", 100, false), 1).unwrap();
        let connection = manager.clone();
        tokio::spawn(async move {
            receiver
                .recv()
                .await
                .unwrap()
                .written
                .unwrap()
                .send(true)
                .unwrap();
            connection.detach("owner", generation);
        });
        let other = host(&manager, "other", 200, false, ok(), 2);
        assert_eq!(steer_to(&manager, 100).await, Delivery::Unknown);
        assert!(other.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_message_goes_to_the_host_that_reported_the_session() {
        let manager = Arc::new(Manager::new());
        let older = host(&manager, "host-1", 100, true, ok(), 1);
        let owner = host(&manager, "host-2", 200, true, ok(), 2);
        assert_eq!(deliver_to(&manager, Some(200)).await, Delivery::Delivered);
        assert!(older.lock().unwrap().is_empty());
        assert_eq!(
            owner.lock().unwrap().as_slice(),
            [Command::Send {
                session_id: "session-1".into(),
                operation_id: "op-1".into(),
                text: "keep going".into(),
            }]
        );
    }

    #[tokio::test]
    async fn a_session_whose_host_is_gone_is_resumed_by_another_host_that_holds_it() {
        let manager = Arc::new(Manager::new());
        // The host of another home does not hold the session; the next one does.
        let elsewhere = host(
            &manager,
            "host-1",
            100,
            true,
            Outcome::failure("sessionNotFound", "no such session"),
            1,
        );
        let holder = host(&manager, "host-2", 200, true, ok(), 2);
        assert_eq!(deliver_to(&manager, Some(999)).await, Delivery::Delivered);
        assert_eq!(elsewhere.lock().unwrap().len(), 1);
        assert_eq!(holder.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_session_no_host_holds_is_not_sent_anywhere() {
        let manager = Arc::new(Manager::new());
        let a = host(
            &manager,
            "host-1",
            100,
            true,
            Outcome::failure("sessionNotFound", "no such session"),
            1,
        );
        let b = host(
            &manager,
            "host-2",
            200,
            true,
            Outcome::failure("sessionNotFound", "no such session"),
            2,
        );
        assert_eq!(
            deliver_to(&manager, Some(100)).await,
            Delivery::NotSent("nativeUnavailable")
        );
        assert_eq!(a.lock().unwrap().len(), 1);
        assert_eq!(b.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_session_that_started_a_turn_of_its_own_is_not_idle_any_more() {
        let manager = Arc::new(Manager::new());
        let first = host(
            &manager,
            "host-1",
            100,
            true,
            Outcome::failure("busy", "the session is running"),
            1,
        );
        let second = host(&manager, "host-2", 200, true, ok(), 2);
        assert_eq!(
            deliver_to(&manager, Some(100)).await,
            Delivery::NotSent("stateChanged")
        );
        // Nobody else is asked: the answer is about the session, not about the host.
        assert_eq!(first.lock().unwrap().len(), 1);
        assert!(second.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn any_other_failure_stops_at_the_first_host_that_gave_it() {
        for code in ["unsupported", "invalid", "failed"] {
            let manager = Arc::new(Manager::new());
            let first = host(
                &manager,
                "host-1",
                100,
                true,
                Outcome::failure(code, "no"),
                1,
            );
            let second = host(&manager, "host-2", 200, true, ok(), 2);
            assert_eq!(
                deliver_to(&manager, Some(100)).await,
                Delivery::NotSent("nativeUnavailable"),
                "{code}"
            );
            assert_eq!(first.lock().unwrap().len(), 1);
            assert!(second.lock().unwrap().is_empty(), "{code}");
        }
    }

    #[tokio::test]
    async fn a_host_that_may_have_run_the_command_is_the_last_one_asked() {
        let manager = Arc::new(Manager::new());
        let (generation, mut receiver) = manager.attach(&check_in("host-1", 100, true), 1).unwrap();
        let connection = manager.clone();
        tokio::spawn(async move {
            let outbound = receiver.recv().await.unwrap();
            let _ = outbound.written.unwrap().send(true);
            // The connection ends without a result.
            connection.detach("host-1", generation);
        });
        let second = host(&manager, "host-2", 200, true, ok(), 2);
        assert_eq!(deliver_to(&manager, Some(100)).await, Delivery::Unknown);
        assert!(second.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn hosts_that_cannot_send_are_never_asked() {
        let manager = Arc::new(Manager::new());
        let mute = host(&manager, "host-1", 100, false, ok(), 1);
        assert!(!can_deliver(&manager));
        assert_eq!(
            deliver_to(&manager, Some(100)).await,
            Delivery::NotSent("nativeUnavailable")
        );
        assert!(mute.lock().unwrap().is_empty());
        let _capable = host(&manager, "host-2", 200, true, ok(), 2);
        assert!(can_deliver(&manager));
    }

    #[tokio::test]
    async fn without_a_host_there_is_nowhere_to_send() {
        let manager = Manager::new();
        assert!(!can_deliver(&manager));
        assert_eq!(
            deliver_to(&manager, None).await,
            Delivery::NotSent("nativeUnavailable")
        );
    }

    #[tokio::test]
    async fn a_message_that_cannot_travel_is_not_sent() {
        let manager = Arc::new(Manager::new());
        let only = host(&manager, "host-1", 100, true, ok(), 1);
        let reply = deliver(
            &manager,
            "session-1",
            "op-1",
            "   ",
            Some(100),
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(reply, Delivery::NotSent("nativeUnavailable"));
        assert!(only.lock().unwrap().is_empty());
    }
}
