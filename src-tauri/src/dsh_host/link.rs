//! The private link between the daemon and the DeepSeek Harness hosts that run AskHuman's plugin
//! (docs/specs/deepseek-harness-integration.md §6.8, D7).
//!
//! A host (`dsh web`, the Desktop App, `dsh headless`) is one process that owns many sessions, and
//! only code inside it can drive them. The plugin therefore keeps **one** resident AskHuman
//! child (`AskHuman __dsh-host`) connected to the daemon for the whole life of the host; the
//! daemon pushes typed commands over that connection and the plugin answers each with its outcome.
//! Nothing is polled: the connection itself is the subscription.
//!
//! This module has the frames on the wire, the validation every command goes through before it is
//! sent, and the daemon's table of connected hosts. The process on the host's side is `bridge`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, Notify};

/// Changes whenever a host's bridge and a daemon could misread each other's frames. A bridge of
/// another version is told to restart (the plugin starts it again from the file on disk) or waits.
pub const LINK_VERSION: u32 = 1;

/// How long the daemon waits for one command's result.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest message or first prompt that travels in one command.
pub const MAX_TEXT_BYTES: usize = 200_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_ID_CHARS: usize = 128;

// MARK: - Frames

/// What the plugin says first, and the daemon decides from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckIn {
    /// A random id the plugin chose for this host process.
    pub id: String,
    pub link_version: u32,
    /// The AskHuman build of the bridge process.
    #[serde(default)]
    pub version: String,
    /// The host process, the one that runs the plugin. Its sessions are registered under this pid.
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub bridge_pid: u32,
    /// `web`, `desktop`, `headless`, … as the host reports its profile.
    #[serde(default)]
    pub profile: Option<String>,
    /// The host's own version. Shown, never compared (spec D11).
    #[serde(default)]
    pub dsh_version: Option<String>,
    /// `DSH_HOME` of this host: its sessions live there.
    #[serde(default)]
    pub home: Option<String>,
    /// Set when AskHuman started this host in a terminal for one task: ties the host to it.
    #[serde(default)]
    pub launch_id: Option<String>,
    /// What the plugin found this host can do. Probed from the host itself, never read from a
    /// version number.
    #[serde(default)]
    pub abilities: Abilities,
}

/// The commands a host is able to run, as its plugin probed them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Abilities {
    /// Put a message into a session (resuming one that is not live).
    pub send: bool,
    /// Put a message into a running session.
    #[serde(default)]
    pub steer: bool,
    /// Create a session in a project and give it its first prompt.
    pub create: bool,
    /// List projects, models, permission presets and skills.
    pub catalog: bool,
    /// Give an existing session a title (what a rename in the host's own screen does).
    pub title: bool,
    /// What is missing and why, for Settings and `doctor`; empty when nothing is.
    pub missing: Vec<String>,
}

/// Host → daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Up {
    CheckIn(CheckIn),
    /// The result of the command `command_id`.
    Done {
        command_id: String,
        outcome: Outcome,
    },
    SteerConfirmed {
        session_id: String,
        operation_id: String,
    },
    /// A frame of a kind this side does not know.
    #[serde(other)]
    Unknown,
}

/// Daemon → host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Down {
    /// The check-in was accepted; commands may follow.
    Welcome,
    /// The daemon does not want this bridge. With `restart` the bridge should exit so the plugin
    /// starts it again from the file on disk (it is an older build); otherwise it waits and tries
    /// again later.
    Refused {
        reason: String,
        #[serde(default)]
        restart: bool,
    },
    Run {
        command_id: String,
        command: Command,
    },
    #[serde(other)]
    Unknown,
}

/// Why the daemon does not take a bridge, before it is put on the wire as `Down::Refused`. A type
/// of its own because `Down` is large and a refusal is all that can come out of a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub reason: String,
    /// The bridge is an older build: it should exit so the plugin starts it again from disk.
    pub restart: bool,
}

impl From<Refusal> for Down {
    fn from(refusal: Refusal) -> Self {
        Down::Refused {
            reason: refusal.reason,
            restart: refusal.restart,
        }
    }
}

/// What the daemon can have a host do. Each one is a call the plugin makes on the host's own
/// session controller; none is a shell command and none carries anything the daemon did not build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    /// Put a message into an existing session. An idle one answers it; one that is not live is
    /// resumed first. The next turn of that session announces itself with `operation_id`.
    Send {
        session_id: String,
        operation_id: String,
        text: String,
    },
    Steer {
        session_id: String,
        operation_id: String,
        text: String,
        #[serde(default)]
        files: Vec<SteerFile>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender_agent: Option<SteerAgentSender>,
    },
    /// Create a session in a project and give it its first prompt: a task the host's own screen
    /// shows. The first turn announces itself with `operation_id`.
    Create(NewTask),
    /// List what the host offers a new task: projects, models, permission presets, skills.
    Catalog,
    /// Give an existing session a title, as a rename in the host's own screen does: the host
    /// takes it for the person's own name for the session and stops naming it automatically.
    Title { session_id: String, title: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerFile {
    pub path: String,
    pub name: String,
    pub is_image: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerAgentSender {
    pub kind: String,
    pub session_id: String,
    pub title: Option<String>,
}

/// One task for a host to create.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTask {
    pub operation_id: String,
    /// The project directory (an absolute path of a directory that exists).
    pub directory: String,
    pub prompt: String,
    #[serde(default)]
    pub title: Option<String>,
    /// `provider/model`, the id the catalog listed.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// A permission preset id the catalog listed.
    #[serde(default)]
    pub permission: Option<String>,
}

/// How a command ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub ok: bool,
    /// Why it did not work, as a word a caller can act on: `sessionNotFound`, `unsupported`,
    /// `invalid`, `busy`, `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// What the host said, for a log or a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The command's result: `{sessionId}` of a created task, the catalog.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

impl Outcome {
    #[cfg(test)]
    pub fn success(data: Value) -> Self {
        Self {
            ok: true,
            code: None,
            message: None,
            data,
        }
    }

    #[cfg(test)]
    pub fn failure(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            code: Some(code.into()),
            message: Some(message.into()),
            data: Value::Null,
        }
    }

    /// A short account of a failure for a log or a reply.
    pub fn failure_text(&self) -> String {
        match (&self.code, &self.message) {
            (Some(code), Some(message)) => format!("{code}: {message}"),
            (Some(code), None) => code.clone(),
            (None, Some(message)) => message.clone(),
            (None, None) => "the host did not say why".into(),
        }
    }
}

// MARK: - What may be sent

impl Command {
    /// Whether the command is fit to send: ids are ids, text is text of a size one frame can carry.
    /// The plugin checks again; this keeps the daemon from ever sending what it would refuse.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Command::Send {
                session_id,
                operation_id,
                text,
            } => check_message(session_id, operation_id, text, false),
            Command::Steer {
                session_id,
                operation_id,
                text,
                files,
                sender_agent,
            } => {
                check_message(session_id, operation_id, text, !files.is_empty())?;
                for file in files {
                    check_text("file path", &file.path)?;
                    check_text("file name", &file.name)?;
                }
                if let Some(sender) = sender_agent {
                    check_id("sender kind", &sender.kind)?;
                    check_id("sender session id", &sender.session_id)?;
                    if let Some(title) = &sender.title {
                        check_title(title)?;
                    }
                }
                Ok(())
            }
            Command::Create(task) => {
                check_id("operation id", &task.operation_id)?;
                check_text("task text", &task.prompt)?;
                if !std::path::Path::new(&task.directory).is_absolute()
                    || task.directory.contains('\0')
                {
                    return Err(format!("{:?} is not an absolute directory", task.directory));
                }
                if let Some(title) = &task.title {
                    if title.chars().count() > MAX_TITLE_CHARS
                        || title.chars().any(|c| c.is_control())
                    {
                        return Err("The title is too long or has control characters".into());
                    }
                }
                if let Some(model) = &task.model {
                    if !crate::agents::model_catalog::valid_model_id(model) {
                        return Err(format!("{model:?} is not a model id"));
                    }
                }
                if let Some(effort) = &task.reasoning_effort {
                    if !crate::agents::model_catalog::valid_effort(effort) {
                        return Err(format!("{effort:?} is not a reasoning effort"));
                    }
                }
                if let Some(permission) = &task.permission {
                    check_id("permission", permission)?;
                }
                Ok(())
            }
            Command::Catalog => Ok(()),
            Command::Title { session_id, title } => {
                check_id("session id", session_id)?;
                check_title(title)
            }
        }
    }
}

fn check_message(
    session_id: &str,
    operation_id: &str,
    text: &str,
    has_files: bool,
) -> Result<(), String> {
    check_id("session id", session_id)?;
    check_id("operation id", operation_id)?;
    if has_files {
        check_optional_text("message", text)
    } else {
        check_text("message", text)
    }
}

fn check_title(title: &str) -> Result<(), String> {
    if title.trim().is_empty()
        || title.chars().count() > MAX_TITLE_CHARS
        || title.chars().any(|c| c.is_control())
    {
        return Err("The title is empty, too long or has control characters".into());
    }
    Ok(())
}

/// An id is a short run of letters, digits and a few separators that starts with a letter or a
/// digit: it can never be read as an option, a path or two values.
fn check_id(what: &str, id: &str) -> Result<(), String> {
    let acceptable = id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id.chars().count() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    if acceptable {
        Ok(())
    } else {
        Err(format!("{id:?} is not a valid {what}"))
    }
}

fn check_text(what: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(format!("The {what} is empty"));
    }
    check_optional_text(what, text)
}

fn check_optional_text(what: &str, text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(format!(
            "The {what} is {} bytes; at most {MAX_TEXT_BYTES} fit in one command",
            text.len()
        ));
    }
    if text.contains('\0') {
        return Err(format!("The {what} contains a NUL character"));
    }
    Ok(())
}

/// Whether `id` can name a host: what the plugin generates (a UUID) and nothing longer or odder.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

// MARK: - The daemon's table of connected hosts

/// A frame for a host's connection and, optionally, how the write went.
pub struct Outbound {
    pub frame: Down,
    /// Told whether the frame was written. A command that was not written was not sent.
    pub written: Option<oneshot::Sender<bool>>,
}

/// What the daemon knows about a connected host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkInfo {
    pub id: String,
    pub pid: u32,
    pub profile: Option<String>,
    pub dsh_version: Option<String>,
    pub home: Option<String>,
    pub launch_id: Option<String>,
    pub version: String,
    pub abilities: Abilities,
    pub connected_at: u64,
}

/// A command that did not come back with a result, and whether it can have run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// It was not sent: the host is not connected, the command was refused, or the frame was not
    /// written. Trying again cannot do the work twice.
    NotSent(String),
    /// It was sent and no result came back. It may have run.
    Unknown(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::NotSent(text) | RunError::Unknown(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for RunError {}

struct Link {
    /// Tells a connection that was replaced from the one that replaced it.
    generation: u64,
    outbound: mpsc::UnboundedSender<Outbound>,
    info: LinkInfo,
    waiting: HashMap<String, oneshot::Sender<Outcome>>,
}

#[derive(Default)]
struct Table {
    links: HashMap<String, Link>,
    generations: u64,
}

type Observer = Box<dyn Fn(&Manager) + Send + Sync>;

/// The connected hosts. One process-wide instance serves the daemon; tests make their own.
pub struct Manager {
    table: Mutex<Table>,
    /// Wakes whoever waits for a host to check in.
    changed: Notify,
    /// Told after the table changed, so the daemon can publish it for the other processes.
    observer: OnceLock<Observer>,
}

/// The daemon's manager.
pub fn shared() -> &'static Arc<Manager> {
    static SHARED: OnceLock<Arc<Manager>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(Manager::new()))
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Manager {
    pub fn new() -> Self {
        Self {
            table: Mutex::new(Table::default()),
            changed: Notify::new(),
            observer: OnceLock::new(),
        }
    }

    /// `observer` runs after every check-in and every disconnect, with no lock held. Set once; a
    /// second observer is ignored.
    pub fn observe(&self, observer: impl Fn(&Manager) + Send + Sync + 'static) {
        let _ = self.observer.set(Box::new(observer));
    }

    /// The table changed: wake the waiters and tell the observer.
    fn announce(&self) {
        self.changed.notify_waiters();
        if let Some(observer) = self.observer.get() {
            observer(self);
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A host's connection was accepted. `None` when that host is connected already: the
    /// connection that was there first stays (a process that was stopped is noticed at once,
    /// because its connection ends), so two bridges of one host cannot take it from each other in
    /// turn.
    pub fn attach(
        &self,
        check_in: &CheckIn,
        now_ms: u64,
    ) -> Option<(u64, mpsc::UnboundedReceiver<Outbound>)> {
        let (outbound, receiver) = mpsc::unbounded_channel();
        let generation = {
            let mut table = self.table();
            if table.links.contains_key(&check_in.id) {
                return None;
            }
            table.generations += 1;
            let generation = table.generations;
            table.links.insert(
                check_in.id.clone(),
                Link {
                    generation,
                    outbound,
                    info: LinkInfo {
                        id: check_in.id.clone(),
                        pid: check_in.pid,
                        profile: check_in.profile.clone(),
                        dsh_version: check_in.dsh_version.clone(),
                        home: check_in.home.clone(),
                        launch_id: check_in.launch_id.clone(),
                        version: check_in.version.clone(),
                        abilities: check_in.abilities.clone(),
                        connected_at: now_ms,
                    },
                    waiting: HashMap::new(),
                },
            );
            generation
        };
        self.announce();
        Some((generation, receiver))
    }

    /// The connection `generation` of `id` ended. A connection that is not the current one leaves
    /// the current one alone.
    pub fn detach(&self, id: &str, generation: u64) {
        let mut table = self.table();
        let removed = table
            .links
            .get(id)
            .is_some_and(|link| link.generation == generation);
        if removed {
            // Dropping the link drops what its commands wait on, which ends them as unknown.
            table.links.remove(id);
        }
        drop(table);
        if removed {
            self.announce();
        }
    }

    /// A result arrived on the connection `generation` of `id`. `false` when nothing waited for
    /// it (it was given up on, or the connection had been replaced).
    pub fn complete(&self, id: &str, generation: u64, command_id: &str, outcome: Outcome) -> bool {
        let waiting = {
            let mut table = self.table();
            table
                .links
                .get_mut(id)
                .filter(|link| link.generation == generation)
                .and_then(|link| link.waiting.remove(command_id))
        };
        waiting.is_some_and(|sender| sender.send(outcome).is_ok())
    }

    #[cfg(test)]
    pub fn is_online(&self, id: &str) -> bool {
        self.table().links.contains_key(id)
    }

    /// Every connected host, the oldest connection first.
    pub fn online(&self) -> Vec<LinkInfo> {
        let mut hosts: Vec<LinkInfo> = self
            .table()
            .links
            .values()
            .map(|link| link.info.clone())
            .collect();
        hosts.sort_by(|a, b| a.connected_at.cmp(&b.connected_at).then(a.id.cmp(&b.id)));
        hosts
    }

    /// Waits until a host that `matches` is connected, for at most `budget`. It is woken by the
    /// check-in itself, not by looking again and again.
    pub async fn wait_for(
        &self,
        matches: impl Fn(&LinkInfo) -> bool,
        budget: Duration,
    ) -> Option<LinkInfo> {
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            // Listen before looking, so a check-in between the two is not missed.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(found) = self.online().into_iter().find(|host| matches(host)) {
                return Some(found);
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                return self.online().into_iter().find(|host| matches(host));
            }
        }
    }

    /// Has the host `id` run `command` and returns how it ended.
    pub async fn run(
        &self,
        id: &str,
        command: Command,
        timeout: Duration,
    ) -> Result<Outcome, RunError> {
        if let Err(refusal) = command.check() {
            return Err(RunError::NotSent(refusal));
        }
        let command_id = uuid::Uuid::new_v4().to_string();
        let (result, answer) = oneshot::channel();
        let (written, was_written) = oneshot::channel();
        let generation = {
            let mut table = self.table();
            let Some(link) = table.links.get_mut(id) else {
                return Err(RunError::NotSent(
                    "DeepSeek Harness is not connected to AskHuman".into(),
                ));
            };
            link.waiting.insert(command_id.clone(), result);
            let sent = link.outbound.send(Outbound {
                frame: Down::Run {
                    command_id: command_id.clone(),
                    command,
                },
                written: Some(written),
            });
            if sent.is_err() {
                link.waiting.remove(&command_id);
                return Err(RunError::NotSent(
                    "The connection to DeepSeek Harness is closing".into(),
                ));
            }
            link.generation
        };
        match was_written.await {
            Ok(true) => {}
            Ok(false) | Err(_) => {
                self.forget(id, generation, &command_id);
                return Err(RunError::NotSent(
                    "The command could not be written to DeepSeek Harness".into(),
                ));
            }
        }
        match tokio::time::timeout(timeout, answer).await {
            Ok(Ok(outcome)) => Ok(outcome),
            Ok(Err(_)) => Err(RunError::Unknown(
                "DeepSeek Harness disconnected before it answered".into(),
            )),
            Err(_) => {
                self.forget(id, generation, &command_id);
                Err(RunError::Unknown(format!(
                    "DeepSeek Harness did not answer within {} seconds",
                    timeout.as_secs()
                )))
            }
        }
    }

    fn forget(&self, id: &str, generation: u64, command_id: &str) {
        if let Some(link) = self
            .table()
            .links
            .get_mut(id)
            .filter(|link| link.generation == generation)
        {
            link.waiting.remove(command_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check_in(id: &str) -> CheckIn {
        CheckIn {
            id: id.to_string(),
            link_version: LINK_VERSION,
            version: "9.9.9".into(),
            pid: 42,
            bridge_pid: 43,
            profile: Some("web".into()),
            dsh_version: Some("0.2.2-rc.5".into()),
            home: Some("/home/u/.dsh".into()),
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

    fn send(text: &str) -> Command {
        Command::Send {
            session_id: "session-0b7f2c1e-aaaa-4bbb-8ccc-ddddeeeeffff".into(),
            operation_id: "op-1".into(),
            text: text.into(),
        }
    }

    fn title(session_id: &str, title: &str) -> Command {
        Command::Title {
            session_id: session_id.into(),
            title: title.into(),
        }
    }

    fn task(prompt: &str) -> NewTask {
        NewTask {
            operation_id: "op-2".into(),
            directory: crate::dsh_host::TEST_PROJECT_DIR.into(),
            prompt: prompt.into(),
            title: None,
            model: None,
            reasoning_effort: None,
            permission: None,
        }
    }

    // MARK: frames

    #[test]
    fn frames_have_a_stable_json_shape() {
        let done = Up::Done {
            command_id: "c1".into(),
            outcome: Outcome::success(json!({"sessionId": "s"})),
        };
        assert_eq!(
            serde_json::to_value(&done).unwrap(),
            json!({"type": "done", "commandId": "c1",
                   "outcome": {"ok": true, "data": {"sessionId": "s"}}})
        );
        let failed = Up::Done {
            command_id: "c2".into(),
            outcome: Outcome::failure("sessionNotFound", "no such session"),
        };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            json!({"type": "done", "commandId": "c2",
                   "outcome": {"ok": false, "code": "sessionNotFound", "message": "no such session"}})
        );
        let hello = serde_json::to_value(Up::CheckIn(check_in("host-1"))).unwrap();
        assert_eq!(hello["type"], "checkIn");
        assert_eq!(hello["linkVersion"], 1);
        assert_eq!(hello["dshVersion"], "0.2.2-rc.5");
        assert_eq!(hello["abilities"]["create"], true);
        assert_eq!(
            serde_json::to_value(Down::Welcome).unwrap(),
            json!({"type": "welcome"})
        );
        assert_eq!(
            serde_json::to_value(Down::Refused {
                reason: "x".into(),
                restart: true
            })
            .unwrap(),
            json!({"type": "refused", "reason": "x", "restart": true})
        );
        let run = Down::Run {
            command_id: "c3".into(),
            command: send("hi"),
        };
        assert_eq!(
            serde_json::to_value(&run).unwrap(),
            json!({"type": "run", "commandId": "c3",
                   "command": {"kind": "send",
                               "sessionId": "session-0b7f2c1e-aaaa-4bbb-8ccc-ddddeeeeffff",
                               "operationId": "op-1", "text": "hi"}})
        );
    }

    #[test]
    fn steer_validates_the_wire_fields_and_defaults() {
        let old: Abilities = serde_json::from_str(r#"{"send":true}"#).unwrap();
        assert!(old.send && !old.steer);
        let mut wire =
            serde_json::json!({"kind":"steer","sessionId":"s1","operationId":"op1","text":"hello"});
        let parse = |v| serde_json::from_value::<Command>(v).unwrap();
        assert!(parse(wire.clone()).check().is_ok());
        wire["files"] = serde_json::json!([{"path":"/tmp/a","name":"a","isImage":false}]);
        wire["senderAgent"] = serde_json::json!({"kind":"dsh","sessionId":"s2","title":"Build"});
        let command = parse(wire.clone());
        assert!(command.check().is_ok());
        assert_eq!(serde_json::to_value(command).unwrap(), wire);
        let mut file_only = wire.clone();
        file_only["text"] = " ".into();
        assert!(parse(file_only).check().is_ok());
        let mut blank = wire.clone();
        blank["text"] = " ".into();
        blank["files"] = serde_json::json!([]);
        assert!(parse(blank).check().is_err());
        for (field, bad) in [
            ("/sessionId", "bad id"),
            ("/operationId", "-op"),
            ("/text", "a\0b"),
            ("/files/0/path", "a\0b"),
            ("/files/0/name", ""),
            ("/senderAgent/kind", "bad kind"),
            ("/senderAgent/sessionId", "../a"),
            ("/senderAgent/title", "a\nb"),
        ] {
            let mut invalid = wire.clone();
            *invalid.pointer_mut(field).unwrap() = bad.into();
            assert!(parse(invalid).check().is_err(), "{field}");
        }
        wire["text"] = "a".repeat(MAX_TEXT_BYTES + 1).into();
        assert!(parse(wire).check().is_err());
    }

    #[test]
    fn every_command_travels_over_the_link_and_back() {
        let mut created = task("build it");
        created.title = Some("A title".into());
        created.model = Some("deepseek/deepseek-v4-pro".into());
        created.reasoning_effort = Some("high".into());
        created.permission = Some("workspace-write".into());
        for command in [
            send("hi"),
            Command::Create(created),
            Command::Catalog,
            title("session-1", "A title"),
        ] {
            let frame = Down::Run {
                command_id: "c1".into(),
                command,
            };
            let wire = serde_json::to_string(&frame).unwrap();
            assert_eq!(
                serde_json::from_str::<Down>(&wire).unwrap(),
                frame,
                "{wire}"
            );
        }
        let create = serde_json::to_value(Command::Create(task("x"))).unwrap();
        assert_eq!(create["kind"], "create");
        assert_eq!(create["directory"], crate::dsh_host::TEST_PROJECT_DIR);
        assert_eq!(
            serde_json::to_value(title("session-1", "A title")).unwrap(),
            json!({"kind": "title", "sessionId": "session-1", "title": "A title"})
        );
    }

    #[test]
    fn a_frame_of_a_kind_nobody_knows_is_not_an_error() {
        let up: Up = serde_json::from_value(json!({"type": "someLaterThing", "a": 1})).unwrap();
        assert_eq!(up, Up::Unknown);
        let down: Down = serde_json::from_value(json!({"type": "someLaterThing"})).unwrap();
        assert_eq!(down, Down::Unknown);
    }

    #[test]
    fn a_check_in_from_a_leaner_plugin_reads_with_defaults() {
        let up: Up =
            serde_json::from_value(json!({"type": "checkIn", "id": "host-1", "linkVersion": 1}))
                .unwrap();
        let Up::CheckIn(check_in) = up else {
            panic!("not a check-in")
        };
        assert_eq!(check_in.pid, 0);
        assert_eq!(check_in.profile, None);
        assert_eq!(check_in.launch_id, None);
        assert_eq!(check_in.abilities, Abilities::default());
        assert!(!check_in.abilities.send);
    }

    #[test]
    fn a_refusal_without_the_restart_flag_does_not_restart() {
        let down: Down =
            serde_json::from_value(json!({"type": "refused", "reason": "nope"})).unwrap();
        assert_eq!(
            down,
            Down::Refused {
                reason: "nope".into(),
                restart: false
            }
        );
    }

    // MARK: what may be sent

    #[test]
    fn a_message_names_a_session_and_an_operation_that_are_plain_ids() {
        assert!(send("hello").check().is_ok());
        for bad in [
            "",
            "-x",
            "--help",
            "a b",
            "x\ny",
            "../../etc",
            ".hidden",
            &"i".repeat(MAX_ID_CHARS + 1),
        ] {
            let command = Command::Send {
                session_id: bad.into(),
                operation_id: "op".into(),
                text: "hi".into(),
            };
            assert!(command.check().is_err(), "{bad:?}");
        }
        let command = Command::Send {
            session_id: "session-1".into(),
            operation_id: "bad id".into(),
            text: "hi".into(),
        };
        assert!(command.check().is_err());
    }

    #[test]
    fn attachments_allow_blank_messages_but_not_invalid_text() {
        let file = SteerFile {
            path: "/tmp/a.png".into(),
            name: "a.png".into(),
            is_image: true,
        };
        let command = |text: &str, files| Command::Steer {
            session_id: "session".into(),
            operation_id: "op".into(),
            text: text.into(),
            files,
            sender_agent: None,
        };
        for text in ["", "  "] {
            assert!(command(text, vec![file.clone()]).check().is_ok());
            assert!(command(text, vec![]).check().is_err());
        }
        for text in ["a\0b", &"x".repeat(MAX_TEXT_BYTES + 1)] {
            assert!(command(text, vec![file.clone()]).check().is_err());
        }
    }

    #[test]
    fn text_that_cannot_travel_is_refused() {
        assert!(send("").check().is_err());
        assert!(send("  \n ").check().is_err());
        assert!(send("a\0b").check().is_err());
        assert!(send(&"x".repeat(MAX_TEXT_BYTES + 1)).check().is_err());
        assert!(send(&"x".repeat(MAX_TEXT_BYTES)).check().is_ok());
        assert!(Command::Create(task("")).check().is_err());
        assert!(Command::Create(task("a\0b")).check().is_err());
    }

    #[test]
    fn a_new_task_needs_an_absolute_directory_and_clean_choices() {
        assert!(Command::Create(task("build")).check().is_ok());
        for directory in ["", "relative/dir", "./here", "~/project", "/with\0nul"] {
            let mut bad = task("build");
            bad.directory = directory.into();
            assert!(Command::Create(bad).check().is_err(), "{directory:?}");
        }
        for title in ["two\nlines", "tab\there", &"t".repeat(MAX_TITLE_CHARS + 1)] {
            let mut bad = task("build");
            bad.title = Some(title.to_string());
            assert!(Command::Create(bad).check().is_err(), "{title:?}");
        }
        for model in ["", "-flag", "a b", "--model=x", "a\nb"] {
            let mut bad = task("build");
            bad.model = Some(model.to_string());
            assert!(Command::Create(bad).check().is_err(), "{model:?}");
        }
        let mut bad = task("build");
        bad.permission = Some("two words".into());
        assert!(Command::Create(bad).check().is_err());
        let mut bad = task("build");
        bad.reasoning_effort = Some("".into());
        assert!(Command::Create(bad).check().is_err());
        assert!(Command::Catalog.check().is_ok());
    }

    #[test]
    fn a_title_is_one_clean_line_for_a_session_that_is_a_plain_id() {
        assert!(title("session-1", "Fix the login redirect").check().is_ok());
        assert!(title("session-1", &"t".repeat(MAX_TITLE_CHARS))
            .check()
            .is_ok());
        for bad in [
            "",
            "  ",
            "two\nlines",
            "tab\there",
            "nul\0",
            &"t".repeat(MAX_TITLE_CHARS + 1),
        ] {
            assert!(title("session-1", bad).check().is_err(), "{bad:?}");
        }
        for bad in ["", "-x", "a b", "../x", &"i".repeat(MAX_ID_CHARS + 1)] {
            assert!(title(bad, "A title").check().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_host_id_is_what_the_plugin_generates_and_nothing_odder() {
        assert!(valid_id("0b7f2c1e-aaaa-4bbb-8ccc-ddddeeeeffff"));
        assert!(valid_id("host_1"));
        for bad in ["", "a b", "../x", "x/y", &"x".repeat(65), "ü"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_failure_says_what_the_host_said() {
        assert_eq!(
            Outcome::failure("busy", "the session is running").failure_text(),
            "busy: the session is running"
        );
        assert_eq!(
            Outcome::default().failure_text(),
            "the host did not say why"
        );
        assert!(Outcome::success(Value::Null).ok);
    }

    // MARK: the table

    /// A connection as the daemon's handler runs it: every command that arrives is answered.
    fn answering(
        manager: &Arc<Manager>,
        id: &str,
        outcome: Outcome,
    ) -> (u64, tokio::task::JoinHandle<()>) {
        let (generation, mut receiver) = manager.attach(&check_in(id), 1).unwrap();
        let manager = manager.clone();
        let id = id.to_string();
        let task = tokio::spawn(async move {
            while let Some(outbound) = receiver.recv().await {
                if let Some(written) = outbound.written {
                    let _ = written.send(true);
                }
                if let Down::Run { command_id, .. } = outbound.frame {
                    manager.complete(&id, generation, &command_id, outcome.clone());
                }
            }
        });
        (generation, task)
    }

    #[tokio::test]
    async fn a_command_goes_to_the_host_and_its_result_comes_back() {
        let manager = Arc::new(Manager::new());
        let (_, _task) = answering(&manager, "host-1", Outcome::success(json!({"n": 1})));
        let outcome = manager
            .run("host-1", Command::Catalog, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(outcome.ok);
        assert_eq!(outcome.data["n"], 1);
    }

    #[tokio::test]
    async fn a_command_that_is_refused_before_sending_was_not_sent() {
        let manager = Arc::new(Manager::new());
        let (_, _task) = answering(&manager, "host-1", Outcome::success(Value::Null));
        let error = manager
            .run("host-1", send(""), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::NotSent(_)), "{error:?}");
    }

    #[tokio::test]
    async fn a_command_for_a_host_that_is_not_connected_was_not_sent() {
        let manager = Manager::new();
        let error = manager
            .run("host-1", Command::Catalog, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::NotSent(_)));
    }

    #[tokio::test]
    async fn a_frame_that_was_not_written_was_not_sent() {
        let manager = Manager::new();
        let (_, mut receiver) = manager.attach(&check_in("host-1"), 1).unwrap();
        let writer = tokio::spawn(async move {
            let outbound = receiver.recv().await.unwrap();
            let _ = outbound.written.unwrap().send(false);
            receiver
        });
        let error = manager
            .run("host-1", Command::Catalog, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::NotSent(_)), "{error:?}");
        let _ = writer.await;
        // Nothing is left waiting for it.
        assert!(manager.table().links["host-1"].waiting.is_empty());
    }

    #[tokio::test]
    async fn a_connection_that_closes_before_writing_leaves_the_command_unsent() {
        let manager = Manager::new();
        let (_, receiver) = manager.attach(&check_in("host-1"), 1).unwrap();
        drop(receiver);
        let error = manager
            .run("host-1", Command::Catalog, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::NotSent(_)), "{error:?}");
    }

    #[tokio::test]
    async fn a_command_that_was_written_and_never_answered_may_have_run() {
        let manager = Arc::new(Manager::new());
        let (generation, mut receiver) = manager.attach(&check_in("host-1"), 1).unwrap();
        let connection = manager.clone();
        let task = tokio::spawn(async move {
            let outbound = receiver.recv().await.unwrap();
            let _ = outbound.written.unwrap().send(true);
            // The connection ends without a result.
            connection.detach("host-1", generation);
        });
        let error = manager
            .run("host-1", send("hi"), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::Unknown(_)), "{error:?}");
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_that_gets_no_answer_in_time_is_unknown_and_forgotten() {
        let manager = Arc::new(Manager::new());
        let (_, mut receiver) = manager.attach(&check_in("host-1"), 1).unwrap();
        tokio::spawn(async move {
            while let Some(outbound) = receiver.recv().await {
                let _ = outbound.written.unwrap().send(true);
            }
        });
        let error = manager
            .run("host-1", Command::Catalog, Duration::from_secs(60))
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::Unknown(_)), "{error:?}");
        assert!(manager.table().links["host-1"].waiting.is_empty());
    }

    #[tokio::test]
    async fn a_host_that_is_connected_is_not_taken_over_by_a_second_connection() {
        let manager = Manager::new();
        let (first, mut receiver) = manager.attach(&check_in("host-1"), 1).unwrap();
        assert!(manager.attach(&check_in("host-1"), 2).is_none());
        // The refused one changed nothing: the first connection is still the one.
        assert!(manager.is_online("host-1"));
        assert_eq!(manager.online()[0].connected_at, 1);
        assert!(receiver.try_recv().is_err());
        // Another host is no obstacle.
        assert!(manager.attach(&check_in("host-2"), 3).is_some());
        // A connection that is not the current one cannot end the current one.
        manager.detach("host-1", first + 100);
        assert!(manager.is_online("host-1"));
        assert!(!manager.complete("host-1", first + 100, "c", Outcome::default()));
        // Once the first one has ended, the host can connect again.
        manager.detach("host-1", first);
        assert!(!manager.is_online("host-1"));
        assert!(manager.attach(&check_in("host-1"), 4).is_some());
    }

    #[tokio::test]
    async fn a_result_nobody_waits_for_is_ignored() {
        let manager = Manager::new();
        let (generation, _receiver) = manager.attach(&check_in("host-1"), 1).unwrap();
        assert!(!manager.complete("host-1", generation, "unknown", Outcome::default()));
        assert!(!manager.complete("host-2", 1, "unknown", Outcome::default()));
    }

    #[tokio::test]
    async fn the_connected_hosts_are_listed_with_what_they_checked_in_with() {
        let manager = Manager::new();
        let mut first = check_in("host-1");
        first.pid = 100;
        let mut second = check_in("host-2");
        second.pid = 200;
        second.launch_id = Some("launch-9".into());
        let (_a, _ra) = manager.attach(&first, 10).unwrap();
        let (_b, _rb) = manager.attach(&second, 20).unwrap();
        // The launch that started a host travels with it.
        assert_eq!(manager.online()[1].launch_id.as_deref(), Some("launch-9"));
        assert_eq!(manager.online()[0].pid, 100);
        // Oldest connection first.
        let ids: Vec<String> = manager.online().into_iter().map(|host| host.id).collect();
        assert_eq!(ids, ["host-1", "host-2"]);
        let info = &manager.online()[0];
        assert_eq!(info.version, "9.9.9");
        assert_eq!(info.profile.as_deref(), Some("web"));
        assert_eq!(info.home.as_deref(), Some("/home/u/.dsh"));
        assert!(info.abilities.create);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_for_a_host_ends_the_moment_it_checks_in() {
        let manager = Arc::new(Manager::new());
        let waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                let started = tokio::time::Instant::now();
                let found = manager
                    .wait_for(
                        |host| host.launch_id.as_deref() == Some("launch-9"),
                        Duration::from_secs(30),
                    )
                    .await;
                (found, started.elapsed())
            })
        };
        tokio::time::sleep(Duration::from_secs(7)).await;
        // A host that does not match does not end the wait.
        let (_other, _r1) = manager.attach(&check_in("host-1"), 1).unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut wanted = check_in("host-2");
        wanted.launch_id = Some("launch-9".into());
        let (_generation, _r2) = manager.attach(&wanted, 2).unwrap();
        let (found, waited) = waiter.await.unwrap();
        assert_eq!(found.unwrap().id, "host-2");
        // Woken by the check-in, not by a poll that came round later.
        assert_eq!(waited, Duration::from_secs(9));
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_gives_up_when_the_budget_is_spent() {
        let manager = Manager::new();
        let started = tokio::time::Instant::now();
        assert!(manager
            .wait_for(|_| true, Duration::from_secs(30))
            .await
            .is_none());
        assert_eq!(started.elapsed(), Duration::from_secs(30));
    }

    #[tokio::test]
    async fn a_host_that_is_online_needs_no_waiting() {
        let manager = Manager::new();
        let (_generation, _receiver) = manager.attach(&check_in("host-1"), 1).unwrap();
        assert!(manager
            .wait_for(|_| true, Duration::from_secs(0))
            .await
            .is_some());
    }

    #[test]
    fn the_observer_sees_the_table_after_every_check_in_and_disconnect() {
        let manager = Manager::new();
        let seen = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        {
            let seen = seen.clone();
            manager.observe(move |manager| {
                seen.lock()
                    .unwrap()
                    .push(manager.online().into_iter().map(|host| host.id).collect());
            });
        }
        let (first, _r1) = manager.attach(&check_in("host-1"), 1).unwrap();
        let (second, _r2) = manager.attach(&check_in("host-2"), 2).unwrap();
        // A second connection for a host that is connected changes nothing and says nothing.
        assert!(manager.attach(&check_in("host-1"), 3).is_none());
        // Neither does the end of a connection that is not the current one.
        manager.detach("host-1", first + 100);
        manager.detach("host-1", first);
        manager.detach("host-2", second);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                vec!["host-1".to_string()],
                vec!["host-1".to_string(), "host-2".to_string()],
                vec!["host-2".to_string()],
                Vec::<String>::new(),
            ]
        );
    }
}
