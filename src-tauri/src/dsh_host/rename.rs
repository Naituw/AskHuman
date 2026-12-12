//! Giving a DeepSeek Harness session a title by way of a connected host
//! (docs/specs/deepseek-harness-integration.md §6.8, docs/specs/session-title-sync.md §5.2).
//!
//! The title goes in the way a rename in the host's own screen does: the host appends it to the
//! session as the person's own name for it, shows it at once, and stops naming the session by
//! itself. As with a message, the daemon does not know which host holds a session, so it asks the
//! host that reported the session first and then the others; a host that does not hold the
//! session says so, and nothing has been changed.

use super::{Command, LinkInfo, Manager, RunError};
use std::time::Duration;

/// How long a host gets to take a title. A rename only appends to the session's log.
pub const RENAME_TIMEOUT: Duration = Duration::from_secs(10);

/// How a title written into a session went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rename {
    /// A host put the title into the session.
    Written,
    /// No connected host is able to rename a session.
    NoHost,
    /// The hosts that are able to rename do not hold the session.
    NotHeld,
    /// A host holds the session and did not take the title, or did not answer.
    Failed(String),
}

/// The connected hosts that can rename a session: the host that reported the session first, then
/// the others, the oldest connection first.
fn carriers(manager: &Manager, owner_pid: Option<u32>) -> Vec<LinkInfo> {
    let mut hosts: Vec<LinkInfo> = manager
        .online()
        .into_iter()
        .filter(|host| host.abilities.title)
        .collect();
    // `false` sorts before `true` and the sort keeps the order it was given.
    hosts.sort_by_key(|host| Some(host.pid) != owner_pid);
    hosts
}

/// Names the session `session_id` `title`. A session that is not live in its host is renamed
/// all the same: the host keeps the title with the session, not with the process that runs it.
pub async fn rename(
    manager: &Manager,
    session_id: &str,
    title: &str,
    owner_pid: Option<u32>,
    timeout: Duration,
) -> Rename {
    let command = Command::Title {
        session_id: session_id.into(),
        title: title.into(),
    };
    // The same check every command goes through, made here so that a title no host would take is
    // reported as that and not as a session nobody holds.
    if let Err(reason) = command.check() {
        return Rename::Failed(reason);
    }
    let hosts = carriers(manager, owner_pid);
    if hosts.is_empty() {
        return Rename::NoHost;
    }
    for host in hosts {
        match manager.run(&host.id, command.clone(), timeout).await {
            Ok(reply) if reply.ok => return Rename::Written,
            Ok(reply) => match reply.code.as_deref() {
                // This host does not hold the session; a host of another home may.
                Some("sessionNotFound") => {}
                _ => return Rename::Failed(reply.failure_text()),
            },
            // The host went away before it was told, so the next one may still take it.
            Err(RunError::NotSent(_)) => {}
            // Sent and not answered: the title may be in, and a second write is not needed.
            Err(RunError::Unknown(reason)) => return Rename::Failed(reason),
        }
    }
    Rename::NotHeld
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh_host::{Abilities, CheckIn, Down, Outcome, LINK_VERSION};
    use std::sync::{Arc, Mutex};

    fn check_in(id: &str, pid: u32, title: bool) -> CheckIn {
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
                title,
                ..Abilities::default()
            },
        }
    }

    /// A connected host that answers every command with `outcome` and remembers what it was asked.
    fn host(
        manager: &Arc<Manager>,
        id: &str,
        pid: u32,
        title: bool,
        outcome: Outcome,
        at: u64,
    ) -> Arc<Mutex<Vec<Command>>> {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (generation, mut receiver) = manager.attach(&check_in(id, pid, title), at).unwrap();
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

    fn ok() -> Outcome {
        Outcome::success(serde_json::Value::Null)
    }

    async fn rename_with(manager: &Manager, owner: Option<u32>) -> Rename {
        rename(
            manager,
            "session-1",
            "Fix the login",
            owner,
            Duration::from_secs(5),
        )
        .await
    }

    fn title_command() -> Command {
        Command::Title {
            session_id: "session-1".into(),
            title: "Fix the login".into(),
        }
    }

    #[tokio::test]
    async fn a_title_goes_to_the_host_that_reported_the_session() {
        let manager = Arc::new(Manager::new());
        let older = host(&manager, "host-1", 100, true, ok(), 1);
        let owner = host(&manager, "host-2", 200, true, ok(), 2);
        assert_eq!(rename_with(&manager, Some(200)).await, Rename::Written);
        assert!(older.lock().unwrap().is_empty());
        assert_eq!(owner.lock().unwrap().as_slice(), [title_command()]);
    }

    #[tokio::test]
    async fn a_host_that_does_not_hold_the_session_hands_it_to_the_next() {
        let manager = Arc::new(Manager::new());
        let elsewhere = host(
            &manager,
            "host-1",
            100,
            true,
            Outcome::failure("sessionNotFound", "no such session"),
            1,
        );
        let holder = host(&manager, "host-2", 200, true, ok(), 2);
        assert_eq!(rename_with(&manager, Some(999)).await, Rename::Written);
        assert_eq!(elsewhere.lock().unwrap().len(), 1);
        assert_eq!(holder.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_session_no_host_holds_is_named_nowhere() {
        let manager = Arc::new(Manager::new());
        let only = host(
            &manager,
            "host-1",
            100,
            true,
            Outcome::failure("sessionNotFound", "no such session"),
            1,
        );
        assert_eq!(rename_with(&manager, Some(100)).await, Rename::NotHeld);
        assert_eq!(only.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn any_other_refusal_stops_at_the_first_host_that_gave_it() {
        let manager = Arc::new(Manager::new());
        let first = host(
            &manager,
            "host-1",
            100,
            true,
            Outcome::failure("failed", "the log is read-only"),
            1,
        );
        let second = host(&manager, "host-2", 200, true, ok(), 2);
        assert_eq!(
            rename_with(&manager, Some(100)).await,
            Rename::Failed("failed: the log is read-only".into())
        );
        assert_eq!(first.lock().unwrap().len(), 1);
        assert!(second.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn hosts_that_cannot_rename_are_never_asked() {
        let manager = Arc::new(Manager::new());
        let mute = host(&manager, "host-1", 100, false, ok(), 1);
        assert_eq!(rename_with(&manager, Some(100)).await, Rename::NoHost);
        assert!(mute.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn without_a_host_there_is_nobody_to_rename() {
        let manager = Manager::new();
        assert_eq!(rename_with(&manager, None).await, Rename::NoHost);
    }

    #[tokio::test]
    async fn a_title_no_host_would_take_is_not_sent() {
        let manager = Arc::new(Manager::new());
        let only = host(&manager, "host-1", 100, true, ok(), 1);
        for title in ["   ", "two\nlines", &"x".repeat(500)] {
            let reply = rename(
                &manager,
                "session-1",
                title,
                Some(100),
                Duration::from_secs(5),
            )
            .await;
            assert!(matches!(reply, Rename::Failed(_)), "{title:?}: {reply:?}");
        }
        assert!(only.lock().unwrap().is_empty());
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
        assert!(matches!(
            rename_with(&manager, Some(100)).await,
            Rename::Failed(_)
        ));
        assert!(second.lock().unwrap().is_empty());
    }
}
