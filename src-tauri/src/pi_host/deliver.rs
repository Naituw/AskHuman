//! A Pi command goes to the live owner of exactly one session. Never replay a command
//! when the native call might already have run.

use super::{Command, Manager, Outcome, RunError};
use std::time::Duration;

pub(crate) use crate::agents::messenger::NativeDelivery as Delivery;

pub fn can_deliver(manager: &Manager, session_id: &str) -> bool {
    manager.has_live(session_id)
}

pub async fn deliver(manager: &Manager, cmd: Command, timeout: Duration) -> Delivery {
    let Command::Send { ref session_id, .. } = cmd else {
        return Delivery::NotSent("nativeUnavailable");
    };
    let session_id = session_id.clone();
    match manager.send_command(&session_id, cmd, timeout).await {
        Ok(Outcome::Ok { data }) if data["delivered"] == true => Delivery::Delivered,
        Ok(Outcome::Ok { data }) if data["accepted"] == true => Delivery::Accepted,
        Ok(Outcome::Err { code, .. }) if code == "notWorking" => Delivery::NotSent("notWorking"),
        Ok(Outcome::Err { code, .. }) if code == "unknown" => Delivery::Unknown,
        Ok(Outcome::Ok { .. }) | Err(RunError::Unknown) => Delivery::Unknown,
        Ok(Outcome::Err { .. }) | Err(RunError::NotSent | RunError::Invalid(_)) => {
            Delivery::NotSent("nativeUnavailable")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameOutcome {
    Applied,
    Protected(String),
    Skipped,
    Failed(String),
}

pub async fn rename(
    manager: &Manager,
    session_id: &str,
    title: &str,
    previous: Option<String>,
    timeout: Duration,
) -> RenameOutcome {
    let command = Command::Rename {
        session_id: session_id.into(),
        title: title.into(),
        previous,
    };
    match manager.send_command(session_id, command, timeout).await {
        Ok(Outcome::Ok { data }) => match (data["status"].as_str(), data["name"].as_str()) {
            (Some("applied"), _) => RenameOutcome::Applied,
            (Some("protected"), Some(name)) => RenameOutcome::Protected(name.into()),
            _ => RenameOutcome::Failed("Pi did not confirm the rename".into()),
        },
        Ok(Outcome::Err { message, .. }) | Err(RunError::Invalid(message)) => {
            RenameOutcome::Failed(message)
        }
        Err(RunError::NotSent) => RenameOutcome::Skipped,
        Err(RunError::Unknown) => RenameOutcome::Failed("Pi did not answer the rename".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_host::{
        fixtures::{check_in, send},
        Down, COMMAND_TIMEOUT,
    };
    use serde_json::json;
    use std::sync::Arc;

    fn responding(outcome: Outcome, expected: Command) -> Arc<Manager> {
        let manager = Arc::new(Manager::new());
        let mut queue = manager.register(&check_in("host")).unwrap();
        let link = manager.clone();
        tokio::spawn(async move {
            let outbound = queue.recv().await.unwrap();
            let Down::Run {
                command_id,
                command,
            } = outbound.frame
            else {
                panic!()
            };
            assert_eq!(command, expected);
            outbound.written.send(true).unwrap();
            assert!(!link.complete("session-1", "old", &command_id, outcome.clone()));
            assert!(link.complete("session-1", "host", &command_id, outcome));
        });
        manager
    }

    #[tokio::test]
    async fn acceptance_is_distinct_from_confirmed_delivery() {
        for (data, expected) in [
            (json!({"accepted":true}), Delivery::Accepted),
            (json!({"delivered":true}), Delivery::Delivered),
        ] {
            let manager = responding(Outcome::Ok { data }, send("hello"));
            assert!(can_deliver(&manager, "session-1"));
            assert!(!can_deliver(&manager, "other"));
            assert_eq!(
                deliver(&manager, send("hello"), COMMAND_TIMEOUT).await,
                expected
            );
        }
    }

    #[tokio::test]
    async fn native_errors_preserve_idle_refusals_and_uncertain_submissions() {
        for (code, expected) in [
            ("notWorking", Delivery::NotSent("notWorking")),
            ("unknown", Delivery::Unknown),
            ("sessionNotFound", Delivery::NotSent("nativeUnavailable")),
        ] {
            let manager = responding(
                Outcome::Err {
                    code: code.into(),
                    message: "Pi could not send".into(),
                },
                send("hello"),
            );
            assert_eq!(
                deliver(&manager, send("hello"), COMMAND_TIMEOUT).await,
                expected
            );
        }
    }

    #[tokio::test]
    async fn disconnect_before_and_after_write_have_different_outcomes_without_replay() {
        let manager = Manager::new();
        let unavailable = Delivery::NotSent("nativeUnavailable");
        assert_eq!(
            deliver(&manager, send("hello"), COMMAND_TIMEOUT).await,
            unavailable
        );
        for (written, expected) in [(false, unavailable), (true, Delivery::Unknown)] {
            let mut queue = manager.register(&check_in("host")).unwrap();
            let (actual, ()) =
                tokio::join!(deliver(&manager, send("hello"), COMMAND_TIMEOUT), async {
                    queue.recv().await.unwrap().written.send(written).unwrap();
                    manager.unregister("session-1", "host");
                });
            assert_eq!(actual, expected);
            assert!(queue.recv().await.is_none());
        }
    }

    #[tokio::test]
    async fn late_result_after_a_timeout_is_ignored() {
        let manager = Manager::new();
        let mut queue = manager.register(&check_in("host")).unwrap();
        let (actual, command_id) = tokio::join!(
            deliver(&manager, send("hello"), Duration::from_millis(5)),
            async {
                let outbound = queue.recv().await.unwrap();
                outbound.written.send(true).unwrap();
                let Down::Run { command_id, .. } = outbound.frame else {
                    panic!()
                };
                command_id
            }
        );
        assert_eq!(actual, Delivery::Unknown);
        assert!(!manager.complete(
            "session-1",
            "host",
            &command_id,
            Outcome::Ok {
                data: json!({"accepted":true})
            }
        ));
        assert!(queue.try_recv().is_err());
    }

    #[tokio::test]
    async fn rename_respects_the_current_name_and_requires_confirmation() {
        for (data, expected) in [
            (json!({"status":"applied"}), RenameOutcome::Applied),
            (
                json!({"status":"protected","name":"Manual"}),
                RenameOutcome::Protected("Manual".into()),
            ),
        ] {
            let manager = responding(
                Outcome::Ok { data },
                Command::Rename {
                    session_id: "session-1".into(),
                    title: "Next".into(),
                    previous: Some("First".into()),
                },
            );
            assert_eq!(
                rename(
                    &manager,
                    "session-1",
                    "Next",
                    Some("First".into()),
                    COMMAND_TIMEOUT
                )
                .await,
                expected
            );
        }
        let manager = Manager::new();
        assert_eq!(
            rename(&manager, "session-1", "Next", None, COMMAND_TIMEOUT).await,
            RenameOutcome::Skipped
        );
        assert!(matches!(
            rename(&manager, "session-1", "", None, COMMAND_TIMEOUT).await,
            RenameOutcome::Failed(_)
        ));
    }
}
