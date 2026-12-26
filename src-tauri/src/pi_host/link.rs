//! A Pi extension owns one session. Its bridge id changes on reconnect, while the session
//! generation stays the same until Pi reloads or switches sessions.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub const LINK_VERSION: u32 = 1;
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckIn {
    pub id: String,
    pub link_version: u32,
    pub version: String,
    pub pid: u32,
    pub bridge_pid: u32,
    pub session_id: String,
    pub generation: String,
    pub idle: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strict_steer: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PiSendMode {
    Steer,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiFile {
    pub path: String,
    pub name: String,
    pub is_image: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiAgentSender {
    pub kind: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    Send {
        session_id: String,
        operation_id: String,
        text: String,
        #[serde(default)]
        files: Vec<PiFile>,
        mode: PiSendMode,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_wake: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        sender_agent: Option<PiAgentSender>,
    },
    Rename {
        session_id: String,
        title: String,
        previous: Option<String>,
    },
}

fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
}

fn valid_title(title: &str) -> bool {
    !title.trim().is_empty() && title.chars().count() <= 200 && !title.chars().any(char::is_control)
}

impl Command {
    fn session_id(&self) -> &str {
        match self {
            Self::Send { session_id, .. } | Self::Rename { session_id, .. } => session_id,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if !valid_id(self.session_id()) {
            return Err("Invalid Pi session id".into());
        }
        match self {
            Self::Send {
                operation_id,
                text,
                files,
                sender_agent,
                ..
            } => {
                if !valid_id(operation_id) {
                    return Err("Invalid Pi operation id".into());
                }
                if (text.trim().is_empty() && files.is_empty())
                    || text.len() > 200_000
                    || text.contains('\0')
                {
                    return Err("The message is empty, too long or contains a NUL".into());
                }
                if files.iter().any(|file| {
                    file.path.trim().is_empty()
                        || file.path.contains('\0')
                        || file.name.contains('\0')
                }) {
                    return Err("Invalid Pi attachment".into());
                }
                if let Some(sender) = sender_agent {
                    if !valid_id(&sender.kind)
                        || !valid_id(&sender.session_id)
                        || sender
                            .title
                            .as_deref()
                            .is_some_and(|title| !valid_title(title))
                    {
                        return Err("Invalid Pi sender".into());
                    }
                }
            }
            Self::Rename {
                title, previous, ..
            } => {
                if !valid_title(title) || previous.as_ref().is_some_and(|s| s.contains('\0')) {
                    return Err("Invalid Pi title".into());
                }
            }
        }
        Ok(())
    }
}

/// The plugin uses a boolean discriminator, shared with the DSH plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok { data: Value },
    Err { code: String, message: String },
}

impl Serialize for Outcome {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Ok { data } => serde_json::json!({"ok":true, "data":data}),
            Self::Err { code, message } => {
                serde_json::json!({"ok":false, "code":code, "message":message})
            }
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Outcome {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Reply {
            ok: bool,
            #[serde(default)]
            data: Value,
            code: Option<String>,
            message: Option<String>,
        }
        let reply = Reply::deserialize(deserializer)?;
        if reply.ok {
            Ok(Self::Ok { data: reply.data })
        } else {
            Ok(Self::Err {
                code: reply
                    .code
                    .ok_or_else(|| serde::de::Error::missing_field("code"))?,
                message: reply
                    .message
                    .ok_or_else(|| serde::de::Error::missing_field("message"))?,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Up {
    CheckIn(CheckIn),
    Done {
        command_id: String,
        outcome: Outcome,
    },
    State {
        session_id: String,
        idle: bool,
    },
    Event {
        session_id: String,
        operation_id: String,
        status: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Down {
    Welcome,
    Refused {
        reason: String,
        restart: bool,
    },
    Run {
        command_id: String,
        command: Command,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: String,
    pub restart: bool,
}

impl From<Refusal> for Down {
    fn from(refusal: Refusal) -> Self {
        Self::Refused {
            reason: refusal.reason,
            restart: refusal.restart,
        }
    }
}

/// The daemon writer acknowledges the socket write separately from Pi's reply.
pub struct Outbound {
    pub frame: Down,
    pub written: oneshot::Sender<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    Invalid(String),
    NotSent,
    Unknown,
}

struct Link {
    info: CheckIn,
    outbound: mpsc::UnboundedSender<Outbound>,
    waiting: HashMap<String, oneshot::Sender<Outcome>>,
}

#[derive(Default)]
pub struct Manager {
    links: Mutex<HashMap<String, Link>>,
}

pub fn shared() -> &'static Arc<Manager> {
    static SHARED: OnceLock<Arc<Manager>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(Manager::new()))
}

impl Manager {
    pub fn new() -> Self {
        Self::default()
    }

    fn links(&self) -> std::sync::MutexGuard<'_, HashMap<String, Link>> {
        self.links.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One live bridge per session. A second Pi process cannot take over a live session.
    pub fn register(&self, info: &CheckIn) -> Result<mpsc::UnboundedReceiver<Outbound>, Refusal> {
        let refuse = |reason: &str| Refusal {
            reason: reason.into(),
            restart: info.link_version < LINK_VERSION,
        };
        if info.link_version != LINK_VERSION {
            return Err(refuse("Incompatible Pi bridge version"));
        }
        if !valid_id(&info.session_id) || !valid_id(&info.id) || !valid_id(&info.generation) {
            return Err(refuse("Invalid Pi bridge identity"));
        }
        let mut links = self.links();
        if links
            .get(&info.session_id)
            .is_some_and(|link| !link.outbound.is_closed())
        {
            return Err(refuse("This Pi session already has a bridge"));
        }
        let (outbound, receiver) = mpsc::unbounded_channel();
        links.insert(
            info.session_id.clone(),
            Link {
                info: info.clone(),
                outbound,
                waiting: HashMap::new(),
            },
        );
        Ok(receiver)
    }

    pub fn unregister(&self, session_id: &str, id: &str) {
        let mut links = self.links();
        if links.get(session_id).is_some_and(|link| link.info.id == id) {
            links.remove(session_id);
        }
    }

    pub fn update_idle(&self, session_id: &str, id: &str, idle: bool) {
        if let Some(link) = self
            .links()
            .get_mut(session_id)
            .filter(|link| link.info.id == id)
        {
            link.info.idle = idle;
        }
    }

    pub fn has_live(&self, session_id: &str) -> bool {
        self.links()
            .get(session_id)
            .is_some_and(|link| !link.outbound.is_closed())
    }

    pub fn complete(&self, session_id: &str, id: &str, command_id: &str, outcome: Outcome) -> bool {
        let waiting = self
            .links()
            .get_mut(session_id)
            .filter(|link| link.info.id == id)
            .and_then(|link| link.waiting.remove(command_id));
        waiting.is_some_and(|sender| sender.send(outcome).is_ok())
    }

    pub async fn send_command(
        &self,
        session_id: &str,
        command: Command,
        timeout: Duration,
    ) -> Result<Outcome, RunError> {
        command.check().map_err(RunError::Invalid)?;
        if session_id != command.session_id() {
            return Err(RunError::NotSent);
        }
        let command_id = uuid::Uuid::new_v4().to_string();
        let (result, answer) = oneshot::channel();
        let (written, was_written) = oneshot::channel();
        {
            let mut links = self.links();
            let link = links.get_mut(session_id).ok_or(RunError::NotSent)?;
            if matches!(
                command,
                Command::Send {
                    mode: PiSendMode::Steer,
                    no_wake: true,
                    ..
                }
            ) && !link.info.strict_steer
            {
                return Err(RunError::NotSent);
            }
            link.outbound
                .send(Outbound {
                    frame: Down::Run {
                        command_id: command_id.clone(),
                        command,
                    },
                    written,
                })
                .map_err(|_| RunError::NotSent)?;
            link.waiting.insert(command_id.clone(), result);
        }
        let outcome = tokio::time::timeout(timeout, async {
            if !matches!(was_written.await, Ok(true)) {
                return Err(RunError::NotSent);
            }
            answer.await.map_err(|_| RunError::Unknown)
        })
        .await
        .unwrap_or(Err(RunError::Unknown));
        if outcome.is_err() {
            if let Some(link) = self.links().get_mut(session_id) {
                link.waiting.remove(&command_id);
            }
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_host::fixtures::{check_in, send};
    use serde_json::json;

    #[test]
    fn attachments_allow_blank_messages_but_not_invalid_text() {
        let file = PiFile {
            path: "/tmp/a.png".into(),
            name: "a.png".into(),
            is_image: true,
        };
        let command = |mode, text: &str, files| Command::Send {
            session_id: "session".into(),
            operation_id: "op".into(),
            text: text.into(),
            files,
            mode,
            no_wake: false,
            sender_agent: None,
        };
        for mode in [PiSendMode::Idle, PiSendMode::Steer] {
            for text in ["", "  "] {
                assert!(command(mode, text, vec![file.clone()]).check().is_ok());
                assert!(command(mode, text, vec![]).check().is_err());
            }
            for text in ["a\0b", &"x".repeat(200_001)] {
                assert!(command(mode, text, vec![file.clone()]).check().is_err());
            }
        }
    }

    #[test]
    fn checks_ids_message_bytes_and_titles() {
        assert!(send(&"é".repeat(100_000)).check().is_ok());
        for text in [" ", "nul\0", &"é".repeat(100_001)] {
            assert!(send(text).check().is_err());
        }
        for id in ["", "../x", "a b", "-flag", &"x".repeat(129)] {
            let mut command = send("hello");
            if let Command::Send { operation_id, .. } = &mut command {
                *operation_id = id.into();
            }
            assert!(command.check().is_err());
        }
        let rename = |session: &str, title: &str| Command::Rename {
            session_id: session.into(),
            title: title.into(),
            previous: None,
        };
        assert!(rename("session-1", &"界".repeat(200)).check().is_ok());
        assert!(rename("../other", "Title").check().is_err());
        for title in [" ", "a\nb", "nul\0", &"界".repeat(201)] {
            assert!(rename("session-1", title).check().is_err());
        }
    }

    #[test]
    fn frames_keep_pi_field_names_and_boolean_outcomes() {
        let wire = json!({
            "kind":"send", "sessionId":"session-1", "operationId":"op-1",
            "text":"hello", "mode":"steer",
            "files":[{"path":"/tmp/a.png","name":"a.png","isImage":true}],
            "senderAgent":{"kind":"codex","sessionId":"origin"}
        });
        let command: Command = serde_json::from_value(wire.clone()).unwrap();
        assert!(command.check().is_ok());
        assert_eq!(serde_json::to_value(command).unwrap(), wire);
        for outcome in [
            json!({"ok":true,"data":{"accepted":true}}),
            json!({"ok":false,"code":"failed","message":"Oops"}),
        ] {
            let done = json!({"type":"done","commandId":"c1","outcome":outcome});
            let frame: Up = serde_json::from_value(done.clone()).unwrap();
            assert_eq!(serde_json::to_value(frame).unwrap(), done);
        }
    }

    #[tokio::test]
    async fn only_the_live_session_and_bridge_can_take_a_command_or_change_state() {
        let manager = Manager::new();
        let mut old = check_in("old");
        old.link_version = 0;
        assert!(matches!(
            manager.register(&old),
            Err(Refusal { restart: true, .. })
        ));
        let receiver = manager.register(&check_in("old")).unwrap();
        assert!(manager.has_live("session-1"));
        assert!(!manager.has_live("other"));
        assert!(manager.register(&check_in("other")).is_err());
        drop(receiver);
        assert!(!manager.has_live("session-1"));
        let mut receiver = manager.register(&check_in("current")).unwrap();
        manager.update_idle("session-1", "current", false);
        manager.update_idle("session-1", "old", true);
        manager.unregister("session-1", "old");
        assert!(!manager.links()["session-1"].info.idle);
        assert_eq!(
            manager
                .send_command(
                    "session-1",
                    Command::Rename {
                        session_id: "other".into(),
                        title: "Title".into(),
                        previous: None,
                    },
                    COMMAND_TIMEOUT
                )
                .await,
            Err(RunError::NotSent)
        );
        assert!(receiver.try_recv().is_err());
        manager.unregister("session-1", "current");
        assert!(receiver.recv().await.is_none());
        assert!(!manager.has_live("session-1"));
    }

    #[tokio::test]
    async fn legacy_pi_bridge_without_strict_steer_refuses_no_wake_steers() {
        let manager = Manager::new();
        let mut legacy = check_in("legacy");
        legacy.strict_steer = false;
        let mut legacy_rx = manager.register(&legacy).unwrap();
        let mut no_wake_steer = send("keep going");
        if let Command::Send { no_wake, .. } = &mut no_wake_steer {
            *no_wake = true;
        }
        assert_eq!(
            manager
                .send_command("session-1", no_wake_steer.clone(), COMMAND_TIMEOUT)
                .await,
            Err(RunError::NotSent)
        );
        assert!(legacy_rx.try_recv().is_err());

        manager.unregister("session-1", "legacy");
        let mut upgraded_rx = manager.register(&check_in("upgraded")).unwrap();
        let (result, ()) = tokio::join!(
            manager.send_command("session-1", no_wake_steer.clone(), COMMAND_TIMEOUT),
            async {
                let outbound = upgraded_rx.recv().await.unwrap();
                let Down::Run {
                    command_id,
                    command,
                } = outbound.frame
                else {
                    panic!()
                };
                assert_eq!(command, no_wake_steer);
                outbound.written.send(true).unwrap();
                assert!(manager.complete(
                    "session-1",
                    "upgraded",
                    &command_id,
                    Outcome::Ok {
                        data: json!({"accepted":true}),
                    },
                ));
            }
        );
        assert!(matches!(result, Ok(Outcome::Ok { .. })));
    }
}
