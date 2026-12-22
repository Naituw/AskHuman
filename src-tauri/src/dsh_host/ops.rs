//! What the rest of AskHuman has a connected DeepSeek Harness host do: create a task, list what it
//! offers (docs/specs/deepseek-harness-integration.md §6.8).
//!
//! The hosts are connected to the daemon, so these run there. A caller in another process (the New
//! Task window) asks the daemon through `Operation`; a caller inside the daemon calls the
//! functions directly.

use super::launch::UnavailableReason;
use super::presence::HostRow;
use super::{manager, Command, LinkInfo, Manager, NewTask, RunError, COMMAND_TIMEOUT};
use crate::i18n::Lang;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long a caller that only wants the lists waits for the host.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(8);

/// What another process may ask the daemon to do with the hosts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Operation {
    /// The hosts that are connected and what each can do.
    Status,
    /// What the host a task would be created on offers: projects, models, permission presets.
    Catalog {
        #[serde(rename = "timeoutMs", default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
    /// Create a task on a host and give it its first prompt.
    Create(NewTask),
}

/// A task a host created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub session_id: String,
    /// The host process: the session is registered under this pid.
    pub host_pid: u32,
}

/// Marks this process as the one the hosts are connected to.
static SERVING: AtomicBool = AtomicBool::new(false);

/// Called when the daemon starts: from here on `Operation`s run in this process.
pub fn serve_here() {
    SERVING.store(true, Ordering::SeqCst);
}

fn say(zh: &str, en: &str) -> String {
    match Lang::current() {
        Lang::Zh => zh.to_string(),
        Lang::En => en.to_string(),
    }
}

/// Why no host can take a task, in the user's language.
fn no_creator(hosts: &[LinkInfo]) -> String {
    let lang = Lang::current();
    let Some(first) = hosts.first() else {
        return UnavailableReason::NoHost.text(lang).to_string();
    };
    let why = first
        .abilities
        .missing
        .first()
        .cloned()
        .unwrap_or_else(|| UnavailableReason::HostCannotCreate.text(lang).to_string());
    format!("{}: {why}", UnavailableReason::HostCannotCreate.text(lang))
}

/// The host a new task goes to: the oldest connection that can create one.
fn creator(manager: &Manager) -> Result<LinkInfo, String> {
    let hosts = manager.online();
    hosts
        .iter()
        .find(|host| host.abilities.create)
        .cloned()
        .ok_or_else(|| no_creator(&hosts))
}

/// Creates `task` on the host `host`.
pub async fn create_on(
    manager: &Manager,
    host: &LinkInfo,
    task: NewTask,
) -> Result<Created, String> {
    if !host.abilities.create {
        return Err(no_creator(std::slice::from_ref(host)));
    }
    let outcome = manager
        .run(&host.id, Command::Create(task), COMMAND_TIMEOUT)
        .await
        .map_err(|error| match error {
            RunError::NotSent(reason) => reason,
            RunError::Unknown(reason) => format!(
                "{reason}. {}",
                say(
                    "任务可能已经创建，请先在 DeepSeek Harness 里确认；没有的话可以再试一次，只要这个 DeepSeek Harness 还在运行，同一个请求不会重复创建。",
                    "The task may have been created: check DeepSeek Harness first. If it is not there, try again; while that DeepSeek Harness keeps running, the same request is not created twice."
                )
            ),
        })?;
    if !outcome.ok {
        return Err(format!(
            "{}: {}",
            say(
                "DeepSeek Harness 未能创建任务",
                "DeepSeek Harness could not create the task"
            ),
            outcome
                .message
                .clone()
                .unwrap_or_else(|| outcome.failure_text())
        ));
    }
    let session_id = outcome
        .data
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            say(
                "DeepSeek Harness 没有说明新任务是哪个会话",
                "DeepSeek Harness did not say which session it created",
            )
        })?;
    Ok(Created {
        session_id: session_id.to_string(),
        host_pid: host.pid,
    })
}

/// Creates `task` on a host that can.
pub async fn create(manager: &Manager, task: NewTask) -> Result<Created, String> {
    let host = creator(manager)?;
    create_on(manager, &host, task).await
}

/// What the host a task would be created on offers: `{workspaces, models, permissions}`, each one
/// only when the host listed it.
async fn catalog_with_timeout(manager: &Manager, timeout: Duration) -> Result<Value, String> {
    let hosts = manager.online();
    let Some(host) = hosts.iter().find(|host| host.abilities.catalog) else {
        return Err(if hosts.is_empty() {
            UnavailableReason::NoHost.text(Lang::current()).to_string()
        } else {
            say(
                "已连接的 DeepSeek Harness 不提供模型和项目列表",
                "The connected DeepSeek Harness does not list its models and projects",
            )
        });
    };
    let outcome = manager
        .run(&host.id, Command::Catalog, timeout)
        .await
        .map_err(|error| error.to_string())?;
    if outcome.ok {
        Ok(outcome.data)
    } else {
        Err(outcome.failure_text())
    }
}

/// Runs `operation` on this machine's hosts. Only the daemon has any.
pub async fn execute_with(manager: &Manager, operation: Operation) -> Result<Value, String> {
    match operation {
        Operation::Status => Ok(json!({
            "hosts": manager.online().iter().map(HostRow::from).collect::<Vec<_>>(),
        })),
        Operation::Catalog { timeout_ms } => {
            catalog_with_timeout(
                manager,
                timeout_ms
                    .map(Duration::from_millis)
                    .unwrap_or(CATALOG_TIMEOUT),
            )
            .await
        }
        Operation::Create(task) => {
            let created = create(manager, task).await?;
            Ok(json!({"sessionId": created.session_id, "hostPid": created.host_pid}))
        }
    }
}

/// [`execute_with`] on the daemon's own hosts.
pub async fn execute(operation: Operation) -> Result<Value, String> {
    execute_with(manager(), operation).await
}

/// The catalog of a connected host for a caller that cannot wait asynchronously (the model lists
/// are loaded on blocking threads). In the daemon the hosts are here; in another process the
/// daemon is asked.
pub fn catalog_blocking() -> Result<Value, String> {
    catalog_blocking_timeout(CATALOG_TIMEOUT)
}

pub fn catalog_blocking_timeout(timeout: Duration) -> Result<Value, String> {
    let handle = tokio::runtime::Handle::try_current()
        .map_err(|_| "No async runtime is available to ask DeepSeek Harness".to_string())?;
    handle.block_on(async {
        if SERVING.load(Ordering::SeqCst) {
            catalog_with_timeout(manager(), timeout).await
        } else {
            crate::client::dsh_operation(Operation::Catalog {
                timeout_ms: (timeout != CATALOG_TIMEOUT).then_some(timeout.as_millis() as u64),
            })
            .await
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh_host::{Abilities, CheckIn, Down, Outcome, LINK_VERSION};
    use std::sync::{Arc, Mutex};

    fn check_in(id: &str, pid: u32, abilities: Abilities) -> CheckIn {
        CheckIn {
            id: id.into(),
            link_version: LINK_VERSION,
            version: "1.0.0".into(),
            pid,
            bridge_pid: pid + 1,
            profile: Some("web".into()),
            dsh_version: None,
            home: None,
            launch_id: None,
            abilities,
        }
    }

    fn able() -> Abilities {
        Abilities {
            send: true,
            steer: true,
            create: true,
            catalog: true,
            title: true,
            missing: Vec::new(),
        }
    }

    /// A connected host that answers every command with `outcome` and remembers what it was asked.
    fn host(
        manager: &Arc<Manager>,
        id: &str,
        pid: u32,
        abilities: Abilities,
        outcome: Outcome,
        at: u64,
    ) -> Arc<Mutex<Vec<Command>>> {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (generation, mut receiver) = manager.attach(&check_in(id, pid, abilities), at).unwrap();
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

    fn task() -> NewTask {
        NewTask {
            operation_id: "op-1".into(),
            directory: crate::dsh_host::TEST_PROJECT_DIR.into(),
            prompt: "Fix the build".into(),
            title: None,
            model: Some("deepseek/chat".into()),
            reasoning_effort: None,
            permission: None,
        }
    }

    #[tokio::test]
    async fn a_task_goes_to_the_oldest_host_that_can_create_one() {
        let manager = Arc::new(Manager::new());
        let cannot = Abilities {
            create: false,
            ..able()
        };
        let first = host(
            &manager,
            "host-a",
            10,
            cannot,
            Outcome::success(Value::Null),
            1,
        );
        let second = host(
            &manager,
            "host-b",
            20,
            able(),
            Outcome::success(json!({"sessionId": "session-1"})),
            2,
        );
        let third = host(
            &manager,
            "host-c",
            30,
            able(),
            Outcome::success(json!({"sessionId": "session-3"})),
            3,
        );
        let created = create(&manager, task()).await.unwrap();
        assert_eq!(
            created,
            Created {
                session_id: "session-1".into(),
                host_pid: 20,
            }
        );
        assert!(first.lock().unwrap().is_empty());
        assert_eq!(second.lock().unwrap().len(), 1);
        assert!(third.lock().unwrap().is_empty());
        assert!(matches!(
            &second.lock().unwrap()[0],
            Command::Create(sent) if sent.prompt == "Fix the build"
        ));
    }

    #[tokio::test]
    async fn no_host_that_can_create_says_why() {
        let manager = Arc::new(Manager::new());
        let none = create(&manager, task()).await.unwrap_err();
        assert!(none.contains("DeepSeek Harness"), "{none}");
        let limited = Abilities {
            create: false,
            missing: vec!["create: the host cannot create a session in a project".into()],
            ..able()
        };
        host(
            &manager,
            "host-a",
            10,
            limited,
            Outcome::success(Value::Null),
            1,
        );
        let error = create(&manager, task()).await.unwrap_err();
        assert!(
            error.contains("cannot create a session in a project"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_refusal_of_the_host_is_reported_with_its_own_words() {
        let manager = Arc::new(Manager::new());
        host(
            &manager,
            "host-a",
            10,
            able(),
            Outcome::failure("invalid", "/work/project is not a directory that exists"),
            1,
        );
        let error = create(&manager, task()).await.unwrap_err();
        assert!(
            error.contains("/work/project is not a directory that exists"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn an_answer_without_a_session_is_not_a_created_task() {
        let manager = Arc::new(Manager::new());
        host(
            &manager,
            "host-a",
            10,
            able(),
            Outcome::success(json!({})),
            1,
        );
        assert!(create(&manager, task()).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn relaxed_catalog_timeout_survives_ipc_and_a_slow_host() {
        #[derive(Deserialize)]
        #[serde(tag = "op", rename_all = "camelCase")]
        enum LegacyOperation {
            Catalog,
        }
        let encoded = serde_json::to_value(Operation::Catalog {
            timeout_ms: Some(20_000),
        })
        .unwrap();
        assert_eq!(encoded, json!({"op":"catalog","timeoutMs":20000}));
        assert!(matches!(
            serde_json::from_value(encoded.clone()).unwrap(),
            LegacyOperation::Catalog
        ));
        let manager = Manager::new();
        let (generation, mut receiver) = manager.attach(&check_in("host", 10, able()), 1).unwrap();
        let respond = async {
            let outbound = receiver.recv().await.unwrap();
            outbound.written.unwrap().send(true).unwrap();
            let Down::Run {
                command_id,
                command: Command::Catalog,
            } = outbound.frame
            else {
                panic!("expected catalog");
            };
            tokio::time::sleep(Duration::from_secs(12)).await;
            manager.complete(
                "host",
                generation,
                &command_id,
                Outcome::success(json!({"models": []})),
            );
        };
        let operation = serde_json::from_value(encoded).unwrap();
        let (result, ()) = tokio::join!(execute_with(&manager, operation), respond);
        assert_eq!(result.unwrap(), json!({"models": []}));
    }

    #[tokio::test]
    async fn the_catalog_comes_from_a_host_that_lists() {
        let manager = Arc::new(Manager::new());
        let silent = Abilities {
            catalog: false,
            ..able()
        };
        host(
            &manager,
            "host-a",
            10,
            silent,
            Outcome::success(json!({"models": "no"})),
            1,
        );
        let listing = json!({"models": {"default": "deepseek/chat", "groups": []}});
        host(
            &manager,
            "host-b",
            20,
            able(),
            Outcome::success(listing.clone()),
            2,
        );
        assert_eq!(
            execute_with(&manager, Operation::Catalog { timeout_ms: None })
                .await
                .unwrap(),
            listing
        );
    }

    #[tokio::test]
    async fn the_operations_other_processes_ask_for_run_on_the_hosts() {
        let manager = Arc::new(Manager::new());
        host(
            &manager,
            "host-a",
            10,
            able(),
            Outcome::success(json!({"sessionId": "session-1"})),
            1,
        );
        let status = execute_with(&manager, Operation::Status).await.unwrap();
        assert_eq!(status["hosts"][0]["id"], "host-a");
        assert_eq!(status["hosts"][0]["create"], true);
        let created = execute_with(&manager, Operation::Create(task()))
            .await
            .unwrap();
        assert_eq!(created, json!({"sessionId": "session-1", "hostPid": 10}));
    }

    #[test]
    fn operations_have_a_stable_wire_form() {
        let create = serde_json::to_value(Operation::Create(task())).unwrap();
        assert_eq!(create["op"], "create");
        assert_eq!(create["directory"], crate::dsh_host::TEST_PROJECT_DIR);
        assert_eq!(
            serde_json::from_value::<Operation>(json!({"op": "catalog"})).unwrap(),
            Operation::Catalog { timeout_ms: None }
        );
        assert_eq!(
            serde_json::from_value::<Operation>(json!({"op": "status"})).unwrap(),
            Operation::Status
        );
    }
}
