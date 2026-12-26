//! Durable, one-shot native messages. Observing an idle agent is not permission to replay a send.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use super::{messenger::Transport, AgentKind};
use crate::models::FileAttachment;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlSignal {
    pub generation: String,
    pub pid: u32,
    pub idle: bool,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rename: Option<PiTitleSignal>,
}

/// A title result is separate from delivery of a message and never starts a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum PiTitleSignal {
    Ready,
    Applied { title: String },
    Protected { title: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PiRename {
    pub title: String,
    pub previous: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlCommand {
    pub id: String,
    pub text: String,
    pub files: Vec<FileAttachment>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ControlReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<ControlCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rename: Option<PiRename>,
}

/// A native continuation typed in the Mac console for an idle or ended session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleMessage {
    /// The caller's operation id. A retry of the same message carries the same one; a new message
    /// gets a new one, because the journal answers a spent id with its first verdict.
    pub id: String,
    pub kind: AgentKind,
    pub session_id: String,
    pub text: String,
    #[serde(default)]
    pub files: Vec<FileAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedControl {
    pub phone_id: String,
    pub operation_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    #[serde(default = "default_wakes")]
    pub wakes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
    pub id: String,
    pub kind: AgentKind,
    pub session_id: String,
    pub phone_id: String,
    pub generation: Option<String>,
    pub text: String,
    pub files: Vec<FileAttachment>,
    pub expected_result_id: Option<String>,
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub turn_id: Option<String>,
}

fn default_wakes() -> bool {
    true
}

impl Operation {
    /// Legacy wakes need a TurnStart. Native queues acknowledge the message themselves.
    pub(crate) fn pending(&self) -> bool {
        match self.status.as_str() {
            "queued" | "dispatched" | "steering" => true,
            "accepted" => match self.transport {
                Some(Transport::PiControl) => self.generation.is_some(),
                Some(
                    Transport::DshHost
                    | Transport::AntigravityLs
                    | Transport::CodexCli
                    | Transport::GrokRpc
                    | Transport::Rex,
                ) => false,
                _ => true,
            },
            _ => false,
        }
    }

    pub fn started_control(&self) -> Option<StartedControl> {
        (self.status == "started")
            .then(|| self.turn_id.clone())
            .flatten()
            .map(|turn_id| StartedControl {
                phone_id: self.phone_id.clone(),
                operation_id: self.id.clone(),
                turn_id,
            })
    }
}

struct Peer {
    generation: String,
    pid: u32,
    idle: bool,
    seen: Instant,
}

#[derive(Default)]
struct Inner {
    operations: HashMap<String, Operation>,
    /// Rex prompt hashes are valid only while the submitting daemon is awaiting the hook.
    steering_prompts: HashMap<String, String>,
    peers: HashMap<String, Peer>,
    retired: HashSet<(String, String)>,
}

pub struct ControlStore {
    root: PathBuf,
    inner: Mutex<Inner>,
    changed: Notify,
    pub send_gate: tokio::sync::Mutex<()>,
}

impl ControlStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            inner: Mutex::new(Inner::default()),
            changed: Notify::new(),
            send_gate: tokio::sync::Mutex::new(()),
        }
    }

    pub fn load() -> Self {
        let store = Self::new(crate::paths::state_dir().join("agent-controls"));
        let mut files: Vec<_> = std::fs::read_dir(&store.root)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| {
                let path = entry.path();
                (path.extension().and_then(|s| s.to_str()) == Some("json"))
                    .then(|| (entry.metadata().and_then(|meta| meta.modified()).ok(), path))
            })
            .collect();
        files.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for (_, path) in files.into_iter().take(512) {
            if let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
                let _ = store.existing(id);
            }
        }
        store
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        uuid::Uuid::parse_str(id)?;
        Ok(self.root.join(format!("{id}.json")))
    }

    fn persist(&self, operation: &Operation) -> Result<()> {
        crate::integrations::hook_edit::atomic_write_private(
            &self.path(&operation.id)?,
            &serde_json::to_vec(operation)?,
        )
    }

    fn existing_locked(&self, inner: &mut Inner, id: &str) -> Result<Option<Operation>> {
        if let Some(operation) = inner.operations.get(id) {
            return Ok(Some(operation.clone()));
        }
        let path = self.path(id)?;
        if !path.exists() {
            return Ok(None);
        }
        if std::fs::metadata(&path)?.len() > 1024 * 1024 {
            bail!("control receipt is too large");
        }
        let mut operation: Operation = serde_json::from_slice(&std::fs::read(path)?)?;
        if operation.id != id {
            bail!("control receipt identity differs");
        }
        if operation.pending() || operation.status == "hookPending" {
            operation.status = "unknown".into();
            self.persist(&operation)?;
        }
        inner.operations.insert(id.into(), operation.clone());
        Ok(Some(operation))
    }

    pub fn existing(&self, id: &str) -> Result<Option<Operation>> {
        self.existing_locked(&mut self.inner.lock().unwrap(), id)
    }

    pub fn begin(&self, mut operation: Operation) -> Result<Operation> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(previous) = self.existing_locked(&mut inner, &operation.id)? {
            if previous.kind != operation.kind
                || previous.session_id != operation.session_id
                || previous.phone_id != operation.phone_id
                || previous.text != operation.text
                || previous.expected_result_id != operation.expected_result_id
                || serde_json::to_value(&previous.files)? != serde_json::to_value(&operation.files)?
            {
                bail!("control operation conflicts with its receipt");
            }
            return Ok(previous);
        }
        if !matches!(operation.status.as_str(), "hookPending" | "hookQueued") {
            if inner.operations.values().any(|other| {
                other.kind == operation.kind
                    && other.session_id == operation.session_id
                    && other.pending()
            }) {
                bail!("another message is waiting to start");
            }
            // A steer belongs to a running turn. Only idle submissions can be cancelled by a new turn.
            if operation.status != "steering" {
                operation.status = "queued".into();
            }
        }
        self.persist(&operation)?;
        inner
            .operations
            .insert(operation.id.clone(), operation.clone());
        Ok(operation)
    }

    /// A local start cancelled this command while it was still queued. Only
    /// the same numbered command may now reserve a hook on that running turn.
    #[cfg(target_os = "macos")]
    pub(crate) fn interject_cancelled_cli_wake(&self, hook: Operation) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let previous = inner
            .operations
            .get_mut(&hook.id)
            .ok_or_else(|| anyhow::anyhow!("missing cancelled wake"))?;
        anyhow::ensure!(
            previous.kind == AgentKind::Codex
                && hook.kind == previous.kind
                && previous.wakes
                && !hook.wakes
                && previous.status == "rejected"
                && previous.reason.as_deref() == Some("stateChanged")
                && previous.transport == Some(Transport::CodexCli)
                && hook.status == "hookPending"
                && hook.transport == Some(Transport::Lossless)
                && hook.session_id == previous.session_id
                && hook.phone_id == previous.phone_id
                && hook.text == previous.text
                && hook.files.is_empty()
                && previous.files.is_empty(),
            "cancelled wake does not match the interjection"
        );
        self.persist(&hook)?;
        *previous = hook;
        Ok(())
    }

    /// Continue the same operation only after a transport proved it did not submit.
    pub(crate) fn fallback(&self, id: &str, transport: Transport, status: &str) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let (kind, session_id) = {
            let operation = inner
                .operations
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("unknown operation"))?;
            anyhow::ensure!(
                operation.status == "rejected"
                    && operation.reason.as_deref() != Some("terminalLeftover"),
                "transport did not reject"
            );
            (operation.kind, operation.session_id.clone())
        };
        if inner.operations.values().any(|other| {
            other.id != id
                && other.kind == kind
                && other.session_id == session_id
                && other.pending()
        }) {
            bail!("another message is waiting to start");
        }
        let operation = inner
            .operations
            .get_mut(id)
            .ok_or_else(|| anyhow::anyhow!("unknown operation"))?;
        let mut next = operation.clone();
        next.transport = Some(transport);
        next.status = status.into();
        next.reason = None;
        next.turn_id = None;
        self.persist(&next)?;
        *operation = next;
        Ok(())
    }

    /// A native acknowledgement for the existing turn never manufactures a TurnStart.
    pub fn confirm_mid_turn(&self, id: &str) -> Result<()> {
        self.finish(id, "confirmed", None)
    }

    pub(crate) fn register_steering_prompt(
        &self,
        kind: AgentKind,
        session_id: &str,
        operation_id: &str,
        prompt_sha256: &str,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if !inner.operations.get(operation_id).is_some_and(|op| {
            op.kind == kind && op.session_id == session_id && op.status == "steering"
        }) {
            return false;
        }
        inner
            .steering_prompts
            .insert(operation_id.into(), prompt_sha256.into());
        true
    }

    pub(crate) fn clear_steering_prompt(&self, operation_id: &str) {
        self.inner
            .lock()
            .unwrap()
            .steering_prompts
            .remove(operation_id);
    }

    pub(crate) fn confirm_steering_prompt(
        &self,
        kind: AgentKind,
        session_id: &str,
        prompt_sha256: &str,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(id) = inner.steering_prompts.iter().find_map(|(id, hash)| {
            let op = inner.operations.get(id)?;
            (hash == prompt_sha256
                && op.kind == kind
                && op.session_id == session_id
                && op.status == "steering")
                .then(|| id.clone())
        }) else {
            return false;
        };
        inner.steering_prompts.remove(&id);
        self.finish_locked(&mut inner, &id, "confirmed", None)
            .is_ok()
    }

    pub fn finish(&self, id: &str, status: &str, turn_id: Option<String>) -> Result<()> {
        self.finish_locked(&mut self.inner.lock().unwrap(), id, status, turn_id)
    }

    fn finish_locked(
        &self,
        inner: &mut Inner,
        id: &str,
        status: &str,
        turn_id: Option<String>,
    ) -> Result<()> {
        let Some(operation) = inner.operations.get_mut(id) else {
            bail!("unknown control operation");
        };
        if matches!(operation.status.as_str(), "started" | "confirmed") {
            return Ok(());
        }
        if operation.status == "rejected"
            || operation.status == "unknown" && !matches!(status, "started" | "confirmed")
        {
            return Ok(());
        }
        let mut next = operation.clone();
        next.status = status.into();
        if turn_id.is_some() {
            next.turn_id = turn_id;
        }
        if let Err(err) = self.persist(&next) {
            operation.status = "unknown".into();
            self.changed.notify_waiters();
            return Err(err);
        }
        *operation = next;
        self.changed.notify_waiters();
        Ok(())
    }

    /// Moves a message that is still `queued` to `dispatched`, under the id of the turn it is about
    /// to start. `false` when it is not queued any more (a turn that started on its own cancelled
    /// it, see [`ControlStore::cancel_unsubmitted`]): such a message must not be sent.
    pub fn dispatch(&self, id: &str, turn_id: &str) -> bool {
        self.dispatch_optional(id, Some(turn_id)).unwrap_or(false)
    }

    /// Transitions a still-`queued` operation to `dispatched`. Returns `Ok(false)` when another
    /// event already moved it out of `queued`, and `Err` (retiring the in-memory reservation to
    /// `unknown` so the session cannot wedge on a permanently pending `queued` receipt) if
    /// persisting the transition fails.
    pub fn dispatch_optional(&self, id: &str, turn_id: Option<&str>) -> Result<bool> {
        let mut inner = self.inner.lock().unwrap();
        let Some(operation) = inner.operations.get_mut(id) else {
            return Ok(false);
        };
        if operation.status != "queued" {
            return Ok(false);
        }
        operation.status = "dispatched".into();
        operation.turn_id = turn_id.map(str::to_owned);
        if let Err(err) = self.persist(operation) {
            operation.status = "unknown".into();
            operation.turn_id = None;
            self.changed.notify_waiters();
            return Err(err);
        }
        self.changed.notify_waiters();
        Ok(true)
    }

    pub fn reject(&self, id: &str, reason: &str) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let operation = inner
            .operations
            .get_mut(id)
            .ok_or_else(|| anyhow::anyhow!("unknown control operation"))?;
        if matches!(operation.status.as_str(), "started" | "confirmed") {
            return Ok(());
        }
        let mut next = operation.clone();
        next.status = "rejected".into();
        next.reason = Some(reason.into());
        if let Err(err) = self.persist(&next) {
            operation.status = "unknown".into();
            operation.reason = None;
            self.changed.notify_waiters();
            return Err(err);
        }
        *operation = next;
        self.changed.notify_waiters();
        Ok(())
    }

    /// Rejects `id` only while it is still `queued` (never overwriting a `dispatched` or
    /// `started` operation). Returns `Ok(true)` if the operation transitioned to `rejected`.
    pub fn reject_if_queued(&self, id: &str, reason: &str) -> Result<bool> {
        let mut inner = self.inner.lock().unwrap();
        let Some(operation) = inner.operations.get_mut(id) else {
            return Ok(false);
        };
        if operation.status != "queued" {
            return Ok(false);
        }
        let mut next = operation.clone();
        next.status = "rejected".into();
        next.reason = Some(reason.into());
        self.persist(&next)?;
        *operation = next;
        self.changed.notify_waiters();
        Ok(true)
    }

    pub fn started(
        &self,
        kind: AgentKind,
        session_id: &str,
        id: Option<&str>,
        turn_id: Option<&str>,
    ) -> Option<Operation> {
        let mut inner = self.inner.lock().unwrap();
        let operation = inner.operations.values_mut().find(|operation| {
            if operation.kind != kind || operation.session_id != session_id {
                return false;
            }
            let exact = id == Some(operation.id.as_str());
            // Pi can report delivery, then start, then the hook's actual turn id.
            if exact && operation.transport == Some(Transport::PiControl) {
                match operation.status.as_str() {
                    "steering" | "confirmed" => return true,
                    "started" => return operation.turn_id.is_none() && turn_id.is_some(),
                    _ => {}
                }
            }
            matches!(
                operation.status.as_str(),
                "dispatched" | "accepted" | "unknown"
            ) && (exact || turn_id.is_some() && operation.turn_id.as_deref() == turn_id)
        })?;
        operation.status = "started".into();
        operation.turn_id = turn_id
            .map(str::to_owned)
            .or_else(|| operation.turn_id.clone());
        if self.persist(operation).is_err() {
            return None;
        }
        let operation = operation.clone();
        self.changed.notify_waiters();
        Some(operation)
    }

    /// The message sent to this session whose turn has not been seen to start yet. An Agent whose
    /// hook cannot carry the id of the message that woke it (Antigravity's) is matched to it by
    /// session: the turn that starts while one message is waiting answers that message. At most
    /// one message per session waits at a time ([`ControlStore::begin`] refuses a second).
    pub fn awaiting_start(&self, kind: AgentKind, session_id: &str) -> Option<Operation> {
        self.inner
            .lock()
            .unwrap()
            .operations
            .values()
            .find(|operation| {
                operation.kind == kind
                    && operation.session_id == session_id
                    && operation.pending()
                    && matches!(operation.status.as_str(), "dispatched" | "accepted")
            })
            .cloned()
    }

    pub fn cancel_unsubmitted(&self, kind: AgentKind, session_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        for operation in inner.operations.values_mut().filter(|operation| {
            operation.kind == kind
                && operation.session_id == session_id
                && operation.status == "queued"
        }) {
            operation.status = "rejected".into();
            operation.reason = Some("stateChanged".into());
            let _ = self.persist(operation);
        }
        self.changed.notify_waiters();
    }

    pub fn pi_generation(&self, session_id: &str) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .peers
            .get(session_id)
            .filter(|peer| peer.idle && peer.seen.elapsed() < Duration::from_secs(10))
            .map(|peer| peer.generation.clone())
    }

    pub fn pending(&self, kind: AgentKind, session_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .operations
            .values()
            .any(|operation| {
                operation.kind == kind && operation.session_id == session_id && operation.pending()
            })
    }

    pub fn message_operation(
        &self,
        kind: AgentKind,
        session_id: &str,
        message_ids: &[&str],
    ) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .operations
            .values()
            .find(|operation| {
                operation.kind == kind
                    && operation.session_id == session_id
                    && operation.status != "queued"
                    && operation.status != "rejected"
                    && message_ids.contains(&operation.id.as_str())
            })
            .map(|operation| operation.id.clone())
    }

    pub fn poll(&self, session_id: &str, signal: &ControlSignal) -> Result<ControlReply> {
        if session_id.is_empty()
            || signal.pid == 0
            || uuid::Uuid::parse_str(&signal.generation).is_err()
        {
            bail!("invalid native control peer");
        }
        let mut inner = self.inner.lock().unwrap();
        if inner
            .retired
            .contains(&(session_id.into(), signal.generation.clone()))
        {
            bail!("control peer was replaced");
        }
        if let Some(previous) = inner.peers.get(session_id) {
            if previous.generation != signal.generation {
                let retired = previous.generation.clone();
                inner.retired.insert((session_id.into(), retired.clone()));
                for operation in inner.operations.values_mut().filter(|operation| {
                    operation.session_id == session_id
                        && operation.generation.as_deref() == Some(retired.as_str())
                        && operation.pending()
                }) {
                    operation.status = if operation.status == "queued" {
                        "rejected"
                    } else {
                        "unknown"
                    }
                    .into();
                    if operation.status == "rejected" {
                        operation.reason = Some("nativeUnavailable".into());
                    }
                    self.persist(operation)?;
                }
                self.changed.notify_waiters();
            } else if previous.pid != signal.pid {
                bail!("control peer process differs");
            }
        }
        inner.peers.insert(
            session_id.into(),
            Peer {
                generation: signal.generation.clone(),
                pid: signal.pid,
                idle: signal.idle,
                seen: Instant::now(),
            },
        );
        // An acknowledgement can arrive while a phone message is queued.
        // Only the regular control request can receive that message.
        if matches!(
            signal.rename,
            Some(PiTitleSignal::Applied { .. } | PiTitleSignal::Protected { .. })
        ) {
            return Ok(ControlReply::default());
        }
        if let Some(id) = signal.operation_id.as_ref() {
            let Some(operation) = inner.operations.get_mut(id) else {
                bail!("unknown control acknowledgment");
            };
            if operation.session_id != session_id
                || operation.generation.as_deref() != Some(signal.generation.as_str())
            {
                bail!("control acknowledgment belongs to another session");
            }
            if operation.status != "started" && operation.status == "dispatched" {
                operation.status = match signal.status.as_deref() {
                    Some("accepted") => "accepted",
                    Some("rejected") => "rejected",
                    _ => "unknown",
                }
                .into();
                if operation.status == "rejected" {
                    operation.reason = Some("stateChanged".into());
                }
                operation.turn_id = signal.turn_id.clone();
                self.persist(operation)?;
                self.changed.notify_waiters();
            }
            return Ok(ControlReply::default());
        }
        if !signal.idle {
            for operation in inner.operations.values_mut().filter(|operation| {
                operation.kind == AgentKind::Pi
                    && operation.session_id == session_id
                    && operation.generation.is_some()
                    && operation.status == "queued"
            }) {
                operation.status = "rejected".into();
                operation.reason = Some("stateChanged".into());
                self.persist(operation)?;
            }
            self.changed.notify_waiters();
            return Ok(ControlReply::default());
        }
        let Some(operation) = inner.operations.values_mut().find(|operation| {
            operation.kind == AgentKind::Pi
                && operation.session_id == session_id
                && operation.status == "queued"
                && operation.generation.as_deref() == Some(signal.generation.as_str())
        }) else {
            return Ok(ControlReply::default());
        };
        operation.status = "dispatched".into();
        self.persist(operation)?;
        Ok(ControlReply {
            rename: None,
            operation: Some(ControlCommand {
                id: operation.id.clone(),
                text: operation.text.clone(),
                files: operation.files.clone(),
            }),
        })
    }

    /// The short hook window only distinguishes a confirmed steer from a native queue receipt.
    pub(crate) async fn wait_for_steering_confirm(
        &self,
        id: &str,
        window: Duration,
    ) -> Result<bool> {
        let until = tokio::time::Instant::now() + window;
        loop {
            let notified = self.changed.notified();
            let operation = self
                .existing(id)?
                .ok_or_else(|| anyhow::anyhow!("unknown control operation"))?;
            if operation.status != "steering" {
                return Ok(operation.status == "confirmed");
            }
            if tokio::time::timeout_at(until, notified).await.is_err() {
                return Ok(false);
            }
        }
    }

    /// Waits for a pending wake, at most the given window. A timeout is unknown unless still queued.
    pub async fn wait_for_submission(&self, id: &str, window: Duration) -> Result<Operation> {
        let until = tokio::time::Instant::now() + window;
        loop {
            let notified = self.changed.notified();
            let operation = self
                .existing(id)?
                .ok_or_else(|| anyhow::anyhow!("unknown control operation"))?;
            if !operation.pending() {
                return Ok(operation);
            }
            if tokio::time::timeout_at(until, notified).await.is_err() {
                {
                    let mut inner = self.inner.lock().unwrap();
                    if let Some(current) = inner.operations.get_mut(id) {
                        if current.pending() {
                            current.status = if current.status == "queued" {
                                "rejected"
                            } else {
                                "unknown"
                            }
                            .into();
                            if current.status == "rejected" {
                                current.reason = Some("nativeUnavailable".into());
                            }
                            self.persist(current)?;
                        }
                    }
                }
                return self
                    .existing(id)?
                    .ok_or_else(|| anyhow::anyhow!("control receipt disappeared"));
            }
        }
    }
}

pub fn run() {
    let Some(input) = super::report::read_stdin_json() else {
        println!("{{}}");
        return;
    };
    let session_id = input
        .get("session_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let output = serde_json::from_value::<ControlSignal>(input.clone())
        .ok()
        .and_then(|signal| crate::client::agent_control_request(session_id, signal))
        .unwrap_or_default();
    println!(
        "{}",
        serde_json::to_string(&output).unwrap_or_else(|_| "{}".into())
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation(id: String, generation: &str) -> Operation {
        Operation {
            wakes: true,
            transport: None,
            id,
            kind: AgentKind::Pi,
            session_id: "s".into(),
            phone_id: "phone".into(),
            generation: Some(generation.into()),
            text: "continue".into(),
            files: vec![],
            expected_result_id: Some("result-id".into()),
            status: "queued".into(),
            reason: None,
            turn_id: None,
        }
    }

    #[test]
    fn hook_receipts_can_coexist_with_a_pending_wake() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let wake = operation(uuid::Uuid::new_v4().to_string(), "g");
        store.begin(wake.clone()).unwrap();
        let hook = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            status: "hookQueued".into(),
            wakes: false,
            generation: None,
            transport: Some(Transport::hook(wake.kind)),
            ..wake
        };
        assert!(!store.begin(hook).unwrap().pending());
        assert!(store.pending(AgentKind::Pi, "s"));
    }

    #[test]
    fn legacy_operations_default_to_wakes() {
        let mut value = serde_json::to_value(operation("old".into(), "g")).unwrap();
        value.as_object_mut().unwrap().remove("wakes");
        assert!(serde_json::from_value::<Operation>(value).unwrap().wakes);
    }

    fn rex_steer(store: &ControlStore) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        store
            .begin(Operation {
                wakes: false,
                kind: AgentKind::Claude,
                transport: Some(Transport::Rex),
                status: "steering".into(),
                generation: None,
                ..operation(id.clone(), "g")
            })
            .unwrap();
        id
    }

    #[tokio::test(start_paused = true)]
    async fn a_steering_prompt_matches_one_live_session_and_is_never_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let id = rex_steer(&store);
        let kind = AgentKind::Claude;
        assert!(store.register_steering_prompt(kind, "s", &id, "prompt-hash"));
        assert!(!std::fs::read_to_string(store.path(&id).unwrap())
            .unwrap()
            .contains("prompt-hash"));
        assert!(!store.confirm_steering_prompt(AgentKind::Codex, "s", "prompt-hash"));
        assert!(!store.confirm_steering_prompt(kind, "other", "prompt-hash"));
        assert!(!store.confirm_steering_prompt(kind, "s", "different"));
        store.cancel_unsubmitted(kind, "s");
        let (confirmed, ()) = tokio::join!(
            store.wait_for_steering_confirm(&id, Duration::from_secs(1)),
            async {
                tokio::task::yield_now().await;
                assert!(store.confirm_steering_prompt(kind, "s", "prompt-hash"));
            }
        );
        assert!(confirmed.unwrap());
        assert!(!store.confirm_steering_prompt(kind, "s", "prompt-hash"));
        assert!(store.inner.lock().unwrap().steering_prompts.is_empty());
        let receipt = ControlStore::new(dir.path().into())
            .existing(&id)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.status, "confirmed");
        assert!(receipt.started_control().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn the_steer_window_leaves_an_unconfirmed_message_for_the_native_queue() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let id = rex_steer(&store);
        let kind = AgentKind::Claude;
        assert!(store.register_steering_prompt(kind, "s", &id, "hash"));
        assert!(!store
            .wait_for_steering_confirm(&id, Duration::from_millis(50))
            .await
            .unwrap());
        assert_eq!(store.existing(&id).unwrap().unwrap().status, "steering");
        store.clear_steering_prompt(&id);
        assert!(!store.confirm_steering_prompt(kind, "s", "hash"));
        store.finish(&id, "accepted", None).unwrap();
        assert!(!store
            .wait_for_steering_confirm(&id, Duration::ZERO)
            .await
            .unwrap());
        assert!(!store.pending(kind, "s"));
        assert!(store.awaiting_start(kind, "s").is_none());
        assert!(!store.register_steering_prompt(kind, "s", &id, "hash"));
        let recovered = ControlStore::new(dir.path().into());
        assert_eq!(recovered.existing(&id).unwrap().unwrap().status, "accepted");
        let next = rex_steer(&recovered);
        assert!(recovered.register_steering_prompt(kind, "s", &next, "hash"));
        recovered.finish(&next, "unknown", None).unwrap();
        assert!(!recovered.confirm_steering_prompt(kind, "s", "hash"));
    }

    #[test]
    fn mid_turn_confirmation_survives_a_turn_start_and_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let id = uuid::Uuid::new_v4().to_string();
        let mut op = operation(id.clone(), "g");
        op.status = "steering".into();
        store.begin(op).unwrap();
        store.cancel_unsubmitted(AgentKind::Pi, "s");
        assert!(store
            .started(AgentKind::Pi, "s", Some(&id), Some("other"))
            .is_none());
        store.confirm_mid_turn(&id).unwrap();
        let recovered = ControlStore::new(dir.path().into())
            .existing(&id)
            .unwrap()
            .unwrap();
        assert_eq!(recovered.status, "confirmed");
        assert!(recovered.started_control().is_none());
        assert!(!store.pending(AgentKind::Pi, "s"));
    }

    #[test]
    fn a_competing_turn_cancels_the_undispatched_message_instead_of_queuing_it_behind_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let generation = uuid::Uuid::new_v4().to_string();
        let mut signal = ControlSignal {
            generation: generation.clone(),
            pid: 123,
            idle: true,
            operation_id: None,
            status: None,
            turn_id: None,
            rename: None,
        };
        store.poll("s", &signal).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        store.begin(operation(id.clone(), &generation)).unwrap();
        store.cancel_unsubmitted(AgentKind::Pi, "s");
        assert_eq!(store.existing(&id).unwrap().unwrap().status, "rejected");
        assert!(store.poll("s", &signal).unwrap().operation.is_none());
        let id = uuid::Uuid::new_v4().to_string();
        store.begin(operation(id.clone(), &generation)).unwrap();
        signal.idle = false;
        store.poll("s", &signal).unwrap();
        signal.idle = true;
        assert!(store.poll("s", &signal).unwrap().operation.is_none());
        assert_eq!(
            store.existing(&id).unwrap().unwrap().reason.as_deref(),
            Some("stateChanged")
        );
    }

    #[test]
    fn a_command_is_dispatched_once_and_an_ack_cannot_regress_a_real_start() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let generation = uuid::Uuid::new_v4().to_string();
        let mut signal = ControlSignal {
            generation: generation.clone(),
            pid: 123,
            idle: true,
            operation_id: None,
            status: None,
            turn_id: None,
            rename: None,
        };
        store.poll("s", &signal).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        store.begin(operation(id.clone(), &generation)).unwrap();
        signal.rename = Some(PiTitleSignal::Applied {
            title: "Test".into(),
        });
        assert!(store.poll("s", &signal).unwrap().operation.is_none());
        signal.rename = Some(PiTitleSignal::Ready);
        assert_eq!(store.poll("s", &signal).unwrap().operation.unwrap().id, id);
        assert!(store.poll("s", &signal).unwrap().operation.is_none());
        store
            .started(AgentKind::Pi, "s", Some(&id), Some("turn"))
            .unwrap();
        signal.operation_id = Some(id.clone());
        signal.status = Some("accepted".into());
        store.poll("s", &signal).unwrap();
        assert_eq!(store.existing(&id).unwrap().unwrap().status, "started");
    }

    #[test]
    fn the_message_a_session_is_waiting_on_is_found_by_session_until_its_turn_starts() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let id = uuid::Uuid::new_v4().to_string();
        assert!(store.awaiting_start(AgentKind::Antigravity, "s").is_none());
        let mut message = operation(id.clone(), "g");
        message.kind = AgentKind::Antigravity;
        store.begin(message).unwrap();
        // Queued: nothing has been sent, so no turn can be its answer.
        assert!(store.awaiting_start(AgentKind::Antigravity, "s").is_none());
        store
            .finish(&id, "dispatched", Some("turn-1".into()))
            .unwrap();
        let waiting = store.awaiting_start(AgentKind::Antigravity, "s").unwrap();
        assert_eq!(
            (waiting.id.as_str(), waiting.turn_id.as_deref()),
            (id.as_str(), Some("turn-1"))
        );
        // Another session, or another Agent with the same id, is not waiting on it.
        assert!(store
            .awaiting_start(AgentKind::Antigravity, "elsewhere")
            .is_none());
        assert!(store.awaiting_start(AgentKind::Cursor, "s").is_none());
        store
            .started(AgentKind::Antigravity, "s", Some(&id), Some("turn-1"))
            .unwrap();
        assert!(store.awaiting_start(AgentKind::Antigravity, "s").is_none());
    }

    #[test]
    fn a_message_is_dispatched_only_while_nothing_has_cancelled_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let message = |kind: AgentKind| {
            let id = uuid::Uuid::new_v4().to_string();
            let mut op = operation(id.clone(), "g");
            op.kind = kind;
            store.begin(op).unwrap();
            id
        };
        // The terminal route types a message while it is queued, and only dispatches it right
        // before Enter: a turn that started meanwhile cancelled it, and it must not go out.
        let id = message(AgentKind::Claude);
        assert!(store.awaiting_start(AgentKind::Claude, "s").is_none());
        assert!(store.dispatch(&id, "turn-1"));
        let waiting = store.awaiting_start(AgentKind::Claude, "s").unwrap();
        assert_eq!(waiting.turn_id.as_deref(), Some("turn-1"));
        // Once only.
        assert!(!store.dispatch(&id, "turn-2"));
        store
            .started(AgentKind::Claude, "s", Some(&id), None)
            .unwrap();
        assert_eq!(
            store.existing(&id).unwrap().unwrap().turn_id.as_deref(),
            Some("turn-1")
        );

        let id = message(AgentKind::Grok);
        store.cancel_unsubmitted(AgentKind::Grok, "s");
        assert!(!store.dispatch(&id, "turn-3"));
        assert_eq!(store.existing(&id).unwrap().unwrap().status, "rejected");
        assert!(!store.dispatch("not-an-operation", "turn"));
    }

    #[test]
    fn failed_dispatch_write_releases_the_pending_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("receipts");
        let store = ControlStore::new(root.clone());
        let id = uuid::Uuid::new_v4().to_string();
        let op = store.begin(operation(id.clone(), "g")).unwrap();
        assert!(store.pending(op.kind, &op.session_id));
        std::fs::rename(&root, dir.path().join("saved")).unwrap();
        std::fs::write(&root, b"blocked").unwrap();

        assert!(store.dispatch_optional(&id, Some("turn")).is_err());
        let receipt = store.existing(&id).unwrap().unwrap();
        assert_eq!(receipt.status, "unknown");
        assert!(receipt.turn_id.is_none());
        assert!(!store.pending(op.kind, &op.session_id));

        // A failed fallback write must leave the prior rejected receipt intact (not pending).
        let dir2 = tempfile::tempdir().unwrap();
        let root2 = dir2.path().join("receipts");
        let store2 = ControlStore::new(root2.clone());
        let id2 = uuid::Uuid::new_v4().to_string();
        let op2 = store2.begin(operation(id2.clone(), "g")).unwrap();
        store2.reject(&id2, "nativeUnavailable").unwrap();
        std::fs::rename(&root2, dir2.path().join("saved")).unwrap();
        std::fs::write(&root2, b"blocked").unwrap();

        assert!(store2.fallback(&id2, Transport::Rex, "queued").is_err());
        let receipt2 = store2.existing(&id2).unwrap().unwrap();
        assert_eq!(receipt2.status, "rejected");
        assert_eq!(receipt2.reason.as_deref(), Some("nativeUnavailable"));
        assert!(!store2.pending(op2.kind, &op2.session_id));

        // Fallback must also refuse to re-arm while a competing operation is already pending.
        let dir3 = tempfile::tempdir().unwrap();
        let store3 = ControlStore::new(dir3.path().into());
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        store3.begin(operation(first.clone(), "g")).unwrap();
        store3.reject(&first, "nativeUnavailable").unwrap();
        store3.begin(operation(second.clone(), "g")).unwrap();
        assert!(store3.fallback(&first, Transport::Rex, "queued").is_err());
        assert_eq!(store3.existing(&first).unwrap().unwrap().status, "rejected");

        // `reject_if_queued` leaves an already-dispatched operation untouched.
        assert!(store3.dispatch(&second, "turn-1"));
        assert!(!store3.reject_if_queued(&second, "stateChanged").unwrap());
        assert_eq!(
            store3.existing(&second).unwrap().unwrap().status,
            "dispatched"
        );
    }

    #[test]
    fn restarting_does_not_replay_a_dispatched_command() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let generation = uuid::Uuid::new_v4().to_string();
        let signal = ControlSignal {
            generation: generation.clone(),
            pid: 123,
            idle: true,
            operation_id: None,
            status: None,
            turn_id: None,
            rename: None,
        };
        store.poll("s", &signal).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        store.begin(operation(id.clone(), &generation)).unwrap();
        store.poll("s", &signal).unwrap();
        let recovered = ControlStore::new(dir.path().into());
        assert_eq!(recovered.existing(&id).unwrap().unwrap().status, "unknown");
        assert!(recovered.poll("s", &signal).unwrap().operation.is_none());
    }

    #[test]
    fn busy_and_replaced_sessions_do_not_receive_the_message() {
        let dir = tempfile::tempdir().unwrap();
        let store = ControlStore::new(dir.path().into());
        let generation = uuid::Uuid::new_v4().to_string();
        let mut signal = ControlSignal {
            generation: generation.clone(),
            pid: 123,
            idle: false,
            operation_id: None,
            status: None,
            turn_id: None,
            rename: None,
        };
        store.poll("s", &signal).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        store.begin(operation(id, &generation)).unwrap();
        assert!(store.poll("s", &signal).unwrap().operation.is_none());
        signal.generation = uuid::Uuid::new_v4().to_string();
        signal.idle = true;
        assert!(store.poll("s", &signal).unwrap().operation.is_none());
        signal.generation = generation;
        assert!(store.poll("s", &signal).is_err());
    }

    #[test]
    fn hook_pending_recovers_to_unknown_and_never_blocks_native_operations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("receipts");
        let store = ControlStore::new(root.clone());
        let hook_id = uuid::Uuid::new_v4().to_string();
        let mut hook = operation(hook_id.clone(), "g");
        hook.status = "hookPending".into();
        hook.wakes = false;
        let saved = store.begin(hook).unwrap();
        assert_eq!(saved.status, "hookPending");
        assert!(!store.pending(saved.kind, &saved.session_id));

        let native_id = uuid::Uuid::new_v4().to_string();
        assert!(store.begin(operation(native_id, "g")).is_ok());

        let recovered = ControlStore::new(root.clone());
        assert_eq!(
            recovered.existing(&hook_id).unwrap().unwrap().status,
            "unknown"
        );

        let dir2 = tempfile::tempdir().unwrap();
        let root2 = dir2.path().join("receipts");
        let store2 = ControlStore::new(root2.clone());
        let id2 = uuid::Uuid::new_v4().to_string();
        let mut hook2 = operation(id2.clone(), "g");
        hook2.status = "hookPending".into();
        store2.begin(hook2).unwrap();
        std::fs::rename(&root2, dir2.path().join("saved")).unwrap();
        std::fs::write(&root2, b"blocked").unwrap();
        assert!(store2.finish(&id2, "hookQueued", None).is_err());
        assert_eq!(store2.existing(&id2).unwrap().unwrap().status, "unknown");
    }
}
