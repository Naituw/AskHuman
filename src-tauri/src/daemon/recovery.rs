//! Durable request identities, terminal results, and channel checkpoints across daemon updates.

mod owned;
mod process;
pub use owned::{OwnedCall, OwnedEffect};
pub(crate) use process::{alive as process_alive, birth as process_birth};

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const VERSION: u32 = 1;
const SCHEMA_VERSION: u32 = 6;
pub(super) const RENDERED_INTERJECTIONS: &str = "ask/rendered-interjections";
pub(super) const REPLAY_ANSWER: &str = "replay_answer";
// Absence denotes a legacy decision. An empty array names an ordinary batch.
pub(crate) const NUMBERED_INTERJECTION_IDS: &str = "numbered_interjection_ids";
const NUMBERED_RECIPIENT: &str = "numbered_recipient";

/// Returned when the on-disk recovery database has a newer `user_version` than this binary supports.
#[derive(Debug)]
pub struct IncompatibleSchemaError {
    pub found: u32,
    pub supported: u32,
}

impl std::fmt::Display for IncompatibleSchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "recovery database requires a newer reader (schema {}, supported {})",
            self.found, self.supported
        )
    }
}

impl std::error::Error for IncompatibleSchemaError {}
pub fn capabilities() -> Value {
    serde_json::json!({"recovery":VERSION, "minSchema":1, "maxSchema":SCHEMA_VERSION,"desktopProtocol":crate::ipc::PROTOCOL_VERSION,"multiplexCheckpoint":1})
}
static DAEMON_GENERATION: AtomicUsize = AtomicUsize::new(0);
static DAEMON_PROCESS: AtomicBool = AtomicBool::new(false);
static HANDOFF: AtomicBool = AtomicBool::new(false);

pub fn enter_daemon() {
    DAEMON_GENERATION.fetch_add(1, Ordering::SeqCst);
    DAEMON_PROCESS.store(true, Ordering::SeqCst);
}

pub fn daemon_generation() -> usize {
    DAEMON_GENERATION.load(Ordering::SeqCst)
}

pub fn set_handoff(active: bool) {
    HANDOFF.store(active, Ordering::SeqCst);
}

pub fn handoff_in_progress() -> bool {
    HANDOFF.load(Ordering::SeqCst)
}

/// A caller keeps this identity for the entire submission, including pre-accept retries.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Call {
    pub id: String,
    pub secret: String,
    pub version: u32,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birth: Option<String>,
    #[serde(default)]
    pub daemon_owned: bool,
    #[serde(default)]
    pub legacy: bool,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Call")
            .field("id", &self.id)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl Call {
    pub fn new() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            secret: uuid::Uuid::new_v4().to_string(),
            version: VERSION,
            pid: std::process::id(),
            birth: (!DAEMON_PROCESS.load(Ordering::SeqCst))
                .then(|| process::birth(std::process::id()))
                .flatten(),
            daemon_owned: DAEMON_PROCESS.load(Ordering::SeqCst),
            legacy: false,
        }
    }

    fn validate(&self) -> Result<()> {
        if self.version != VERSION
            || uuid::Uuid::parse_str(&self.id).is_err()
            || uuid::Uuid::parse_str(&self.secret).is_err()
        {
            bail!("unsupported or invalid recovery identity");
        }
        Ok(())
    }

    fn secret_hash(&self) -> String {
        format!("{:x}", Sha256::digest(self.secret.as_bytes()))
    }

    pub fn persist_cancellation(&self) -> Result<()> {
        self.validate()?;
        crate::integrations::hook_edit::atomic_write_private(
            &cancellation_directory().join(format!("{}.json", self.id)),
            &serde_json::to_vec(self)?,
        )
    }

    pub fn forget_cancellation(&self) {
        if self.validate().is_ok() {
            let _ =
                std::fs::remove_file(cancellation_directory().join(format!("{}.json", self.id)));
        }
    }
}

fn cancellation_directory() -> std::path::PathBuf {
    crate::paths::config_dir().join("state/request-cancellations")
}

impl Default for Call {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "task", rename_all = "camelCase")]
pub enum Task {
    Ask(Box<crate::ipc::TaskRequest>),
    Confirm(Box<crate::ipc::ConfirmTask>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ClientOperation {
    Popup {
        token: String,
        pid: u32,
        request_id: Option<String>,
    },
    PopupHostV7 {
        desktop_protocol: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effective_persistent: Option<bool>,
        token: String,
        pid: u32,
        known_ids: Vec<String>,
        known_refs: Vec<crate::ipc::PopupRef>,
        pending_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reload_handoff: bool,
    },
    PopupHost {
        token: String,
        pid: u32,
        known_ids: Vec<String>,
    },
    /// Request a lossless reload of the currently connected Popup Host.
    PopupHostReload {
        #[serde(default)]
        force: bool,
    },
    /// Sent by a retiring Popup Host once its reload handoff snapshot is written to disk.
    PopupHostReloadReady {
        generation: u64,
        handoff_id: String,
        #[serde(default = "default_true")]
        ok: bool,
    },
    /// Request a lossless live handoff/restart of the running daemon without entering indefinite
    /// draining. When `yield_if_idle` is true (caller runs from a different installation path),
    /// the daemon exits cleanly only if completely idle under its submission/admission locks.
    DaemonRestart {
        #[serde(default)]
        yield_if_idle: bool,
    },
    WarmPopup {
        pid: u32,
    },
    Submit {
        call: Call,
        task: Task,
    },
    Resume {
        call: Call,
    },
    Cancel {
        call: Call,
    },
    Delivered {
        call: Call,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    PopupLease {
        token: String,
    },
    Updating,
    Accepted {
        request_id: String,
    },
    Final {
        outcome: Outcome,
    },
    Updated,
    Unavailable,
    /// The connected Popup Host was kept across a daemon live update and runs an older build.
    HostOutdated,
    /// Instruct the connected Popup Host to persist its drafts and view state under `handoff_id`.
    HostReload {
        handoff_id: String,
    },
    /// Outcome of a `ClientOperation::PopupHostReload` request from CLI, tray, or popup UI.
    HostReloadResult {
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default)]
        pending_count: usize,
    },
    /// Outcome of a `ClientOperation::DaemonRestart` request from CLI or tray.
    DaemonRestartResult {
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default)]
        active_requests: usize,
    },
}

/// The original presentation is stored so restoration cannot change the question's meaning.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub task: Task,
    pub show: Option<crate::ipc::ShowPayload>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase")]
pub enum Outcome {
    Ask(crate::app::RenderOutcome),
    Confirm(crate::models::ConfirmResult),
    Fallback(crate::models::ConfirmFallbackReason),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct Resumed {
    pub request_id: String,
    pub outcome: Option<Outcome>,
    pub decided: bool,
    pub cancelled: bool,
    // Production re-derives delivery in SQL; only tests read this flag.
    #[allow(dead_code)]
    pub delivered: bool,
}

pub struct Saved {
    pub finished_at_ms: Option<u64>,
    pub request: Request,
    pub decision: Option<Value>,
    pub outcome: Option<Outcome>,
}

#[derive(Default)]
struct Finalization {
    // If every caller has left, keep the batch queued and omit it from the terminal result.
    replacement: Option<Outcome>,
    // Otherwise only a new, identical ask needs a copy without the consumed input.
    replay: Option<crate::app::RenderOutcome>,
    // A legacy connection cannot resume its saved answer after an IPC failure.
    legacy_recipient: Option<String>,
}

pub struct ProcessCall {
    pub birth: Option<String>,
    pub id: String,
    pub pid: u32,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Receipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner_device: Option<crate::history::WinnerDevice>,
    pub phone_id: String,
    pub client_msg_id: String,
    pub hash: String,
    pub result: crate::ios::store::JournalResult,
    pub at_ms: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Routing {
    ids: Vec<String>,
}

/// Shared by a restored coordinator and its delivery surfaces.
pub struct RequestContext {
    pub store: Arc<Store>,
    pub id: String,
    pub restoring: bool,
    suspended: AtomicBool,
    operations: AtomicUsize,
    ready: AtomicBool,
    recovering: AtomicBool,
    pause_draining: AtomicBool,
    finished: AtomicBool,
    // Scoped to this rendering attempt. A restored decision can carry more
    // input than the answer actually returned to the caller.
    rendered_interjections: Mutex<Option<crate::app::coordinator::RenderedInterjections>>,
    legacy_recipient: OnceLock<String>,
    replay_answer: OnceLock<crate::app::RenderOutcome>,
    pending: Mutex<std::collections::HashMap<String, serde_json::Map<String, Value>>>,
    routing: Mutex<()>,
}

impl std::fmt::Debug for RequestContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RequestContext")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl RequestContext {
    pub fn new(store: Arc<Store>, id: String, restoring: bool) -> Arc<Self> {
        Arc::new(Self {
            store,
            id,
            restoring,
            suspended: AtomicBool::new(false),
            operations: AtomicUsize::new(0),
            ready: AtomicBool::new(false),
            recovering: AtomicBool::new(restoring),
            pause_draining: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            rendered_interjections: Default::default(),
            legacy_recipient: OnceLock::new(),
            replay_answer: OnceLock::new(),
            pending: Mutex::new(std::collections::HashMap::new()),
            routing: Mutex::new(()),
        })
    }

    /// Whether this request is a card the daemon keeps for itself (see [`Store::is_owned_call`]).
    /// A store that cannot be read says no: a question is not let in on a guess.
    pub fn is_daemon_owned(&self) -> bool {
        self.store.is_owned_call(&self.id).unwrap_or(false)
    }

    pub fn load<T: serde::de::DeserializeOwned>(&self, channel: &str) -> Result<Option<T>> {
        let pending = self.pending.lock().unwrap();
        let mut saved = self.store.load_checkpoint(&self.id, channel)?;
        if let Some(patch) = pending.get(channel) {
            let mut state = saved
                .take()
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            state.extend(patch.clone());
            saved = Some(Value::Object(state));
        }
        saved
            .map(serde_json::from_value)
            .transpose()
            .map_err(Into::into)
    }

    pub fn save<T: Serialize>(&self, channel: &str, state: &T) -> Result<()> {
        let Value::Object(patch) = serde_json::to_value(state)? else {
            bail!("request checkpoints must be objects");
        };
        let mut pending = self.pending.lock().unwrap();
        let combined = pending.entry(channel.to_string()).or_default();
        combined.extend(patch);
        self.store.patch_checkpoint(&self.id, channel, combined)?;
        pending.remove(channel);
        Ok(())
    }

    pub fn flush(&self) -> Result<()> {
        let mut pending = self.pending.lock().unwrap();
        let channels = pending.keys().cloned().collect::<Vec<_>>();
        for channel in channels {
            self.store
                .patch_checkpoint(&self.id, &channel, &pending[&channel])?;
            pending.remove(&channel);
        }
        Ok(())
    }

    pub fn resume(&self) {
        self.suspended.store(false, Ordering::SeqCst);
    }

    pub fn begin_recovery(&self) {
        self.recovering.store(true, Ordering::SeqCst);
    }

    pub fn is_recovering(&self) -> bool {
        self.recovering.load(Ordering::SeqCst)
    }

    pub fn mark_ready(&self) {
        self.ready.store(true, Ordering::SeqCst);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    pub fn channels(&self) -> Result<Vec<String>> {
        Ok(self.load::<Routing>("routing")?.unwrap_or_default().ids)
    }

    pub fn remember_channel(&self, channel: &str) -> Result<()> {
        let _routing = self.routing.lock().unwrap();
        let mut routing = self.load::<Routing>("routing")?.unwrap_or_default();
        if !routing.ids.iter().any(|id| id == channel) {
            routing.ids.push(channel.to_string());
            self.save("routing", &routing)?;
        }
        Ok(())
    }

    pub fn suspend(&self) {
        self.pause_draining.store(true, Ordering::SeqCst);
        self.suspended.store(true, Ordering::SeqCst);
    }

    pub fn can_restart_surfaces(&self) -> bool {
        if self.is_suspended() {
            return false;
        }
        if !self.pause_draining.load(Ordering::SeqCst) {
            return true;
        }
        if !self.is_quiescent() {
            return false;
        }
        self.pause_draining.store(false, Ordering::SeqCst);
        true
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended.load(Ordering::SeqCst)
    }

    pub fn is_quiescent(&self) -> bool {
        self.operations.load(Ordering::SeqCst) == 0
    }

    pub(crate) fn has_waiting_call(&self) -> bool {
        self.store
            .active_calls(&self.id)
            .is_ok_and(|count| count > 0)
    }

    pub(crate) fn record_rendered_interjections(
        &self,
        batch: crate::app::coordinator::RenderedInterjections,
    ) {
        *self.rendered_interjections.lock().unwrap() = Some(batch);
    }

    pub(crate) fn update_answer_without_queue(&self, update: impl FnOnce(&mut String)) {
        if let Some(batch) = self.rendered_interjections.lock().unwrap().as_mut() {
            update(&mut batch.without_queue.stdout);
        }
    }

    pub(super) fn replay_answer(&self) -> Option<&crate::app::RenderOutcome> {
        self.replay_answer.get()
    }

    pub(crate) fn finish(&self, outcome: &Outcome) -> Result<Outcome> {
        let mut pending = self.rendered_interjections.lock().unwrap();
        let Finalization {
            replacement,
            replay,
            legacy_recipient,
        } = self
            .store
            .finish_with_interjections(&self.id, outcome, pending.as_ref())?;
        // A failed commit keeps the reservation and the checkpoint intact.
        if let Some(answer) = replay {
            let _ = self.replay_answer.set(answer);
        }
        if let Some(id) = legacy_recipient {
            let _ = self.legacy_recipient.set(id);
        }
        // Keep the reservation across repeated finalization until that socket settles.
        if self.legacy_recipient.get().is_some() {
            return Ok(outcome.clone());
        }
        let batch = pending.take();
        drop(pending);
        if let Some(batch) = batch {
            batch.finish(
                replacement.is_none()
                    && matches!(outcome, Outcome::Ask(answer) if answer.exit_code == 0),
            );
        }
        Ok(replacement.unwrap_or_else(|| outcome.clone()))
    }

    /// Serialize a legacy disconnect with selection of the single recipient.
    /// The same ordering protects a disconnect immediately before finalization.
    pub(super) fn finish_legacy(&self, call: &Call, delivered: bool) -> Result<()> {
        let mut pending = self.rendered_interjections.lock().unwrap();
        let batch = if self.legacy_recipient.get() == Some(&call.id) {
            pending.take()
        } else {
            None
        };
        let saved = if delivered {
            self.store.delivered_with_interjections(
                call,
                batch.as_ref().map(|batch| batch.ids.as_slice()),
            )
        } else {
            self.store.cancel_call(call).map(drop)
        };
        drop(pending);
        if let Some(batch) = batch {
            batch.finish(delivered);
        }
        saved
    }

    pub fn mark_finished(&self) {
        self.finished.store(true, Ordering::SeqCst);
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    pub fn operation(self: &Arc<Self>) -> Option<Operation> {
        self.operations.fetch_add(1, Ordering::SeqCst);
        if self.is_suspended() {
            self.operations.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Operation(self.clone()))
    }
}

/// An update waits for in-flight submissions and external writes to leave a recoverable boundary.
pub struct Operation(Arc<RequestContext>);

impl Drop for Operation {
    fn drop(&mut self) {
        self.0.operations.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Owned by one daemon. Every acknowledgement follows a committed SQLite transaction.
pub struct Store {
    connection: Mutex<Connection>,
}

impl Store {
    /// Run once before restoring workers. A legacy follower's identity lived
    /// only on its old IPC connection, so it cannot receive a restored answer.
    pub fn discard_unowned(&self) -> Result<()> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        // A terminal numbered answer can still be waiting for a legacy socket.
        // Retire that lost recipient without changing its saved answer.
        transaction.execute(
            "UPDATE calls SET cancelled=1
             WHERE legacy=1 AND daemon_owned=0 AND cancelled=0 AND delivered=0
               AND EXISTS (SELECT 1 FROM requests r WHERE r.id=calls.request_id
                           AND r.outcome IS NOT NULL AND json_extract(r.decision,?1)=calls.id)",
            [format!("$.{NUMBERED_RECIPIENT}")],
        )?;
        let lost_waiters: Vec<(String, String, bool)> = {
            let mut statement = transaction.prepare(
                "SELECT c.id,c.request_id,r.decision IS NOT NULL
                 FROM calls c JOIN requests r ON r.id=c.request_id
                 WHERE c.legacy=1 AND c.daemon_owned=0 AND c.cancelled=0 AND c.delivered=0
                   AND r.outcome IS NULL",
            )?;
            let rows =
                statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (call, request, decided) in lost_waiters {
            cancel_waiter(&transaction, &call, &request, false, decided)?;
        }
        transaction.execute(
            "DELETE FROM requests WHERE decision IS NULL AND NOT EXISTS(SELECT 1 FROM calls WHERE calls.request_id=requests.id)",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn open(path: &Path) -> Result<Self> {
        let parent = path.parent().context("recovery database has no parent")?;
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        // Create the database privately before SQLite has a chance to create it with the umask.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        drop(options.open(path)?);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch(
            "PRAGMA foreign_keys=ON;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             PRAGMA temp_store=MEMORY;
             PRAGMA cache_size=-8000;",
        )?;
        let version: u32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(IncompatibleSchemaError {
                found: version,
                supported: SCHEMA_VERSION,
            }
            .into());
        }
        if version == 0 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(
                "CREATE TABLE requests (
                    id TEXT PRIMARY KEY,
                    payload TEXT NOT NULL,
                    decision TEXT,
                    outcome TEXT,
                    created_at_ms INTEGER NOT NULL
                );
                CREATE TABLE calls (
                    id TEXT PRIMARY KEY,
                    secret_hash TEXT NOT NULL,
                    request_id TEXT NOT NULL REFERENCES requests(id),
                    task_hash TEXT NOT NULL,
                    caller_pid INTEGER NOT NULL,
                    daemon_owned INTEGER NOT NULL DEFAULT 0,
                    legacy INTEGER NOT NULL DEFAULT 0,
                    cancelled INTEGER NOT NULL DEFAULT 0,
                    delivered INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX calls_request ON calls(request_id);
                CREATE TABLE cancelled_calls (
                    id TEXT PRIMARY KEY,
                    secret_hash TEXT NOT NULL,
                    at_ms INTEGER NOT NULL
                );
                CREATE TABLE checkpoints (
                    request_id TEXT NOT NULL REFERENCES requests(id) ON DELETE CASCADE,
                    channel TEXT NOT NULL,
                    payload TEXT NOT NULL,
                    PRIMARY KEY (request_id, channel)
                );
                PRAGMA user_version=1;",
            )?;
            transaction.commit()?;
        }
        if version < 2 {
            connection.execute_batch(
                "BEGIN IMMEDIATE;
                CREATE TABLE metadata (key TEXT PRIMARY KEY, payload TEXT NOT NULL);
                CREATE TABLE receipts (
                    id TEXT PRIMARY KEY, phone_id TEXT NOT NULL, hash TEXT NOT NULL,
                    result TEXT NOT NULL, at_ms INTEGER NOT NULL
                );
                PRAGMA user_version=2;
                COMMIT;",
            )?;
        }
        if version < 3 {
            connection.execute_batch(
                "BEGIN IMMEDIATE;
                CREATE TABLE completed (
                    request_id TEXT PRIMARY KEY REFERENCES requests(id) ON DELETE CASCADE,
                    at_ms INTEGER NOT NULL
                );
                INSERT INTO completed(request_id,at_ms) SELECT id,created_at_ms FROM requests WHERE outcome IS NOT NULL;
                PRAGMA user_version=3;
                COMMIT;",
            )?;
        }
        if version < 4 {
            connection.execute_batch("BEGIN IMMEDIATE; ALTER TABLE calls ADD COLUMN birth TEXT; PRAGMA user_version=4; COMMIT;")?;
        }
        if version < 5 {
            // Early recovery builds used schema 1 before these fields were added.
            // Repair those databases even if later migrations already advanced them.
            let transaction = connection.transaction()?;
            for column in ["daemon_owned", "legacy"] {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('calls') WHERE name=?1)",
                    [column],
                    |row| row.get(0),
                )?;
                if !exists {
                    transaction.execute_batch(&format!(
                        "ALTER TABLE calls ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0;"
                    ))?;
                }
            }
            transaction.execute_batch(
                "CREATE TABLE IF NOT EXISTS cancelled_calls (
                    id TEXT PRIMARY KEY,
                    secret_hash TEXT NOT NULL,
                    at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS calls_request ON calls(request_id);
                PRAGMA user_version=5;",
            )?;
            transaction.commit()?;
        }
        if version < 6 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(
                "CREATE INDEX IF NOT EXISTS completed_at_ms ON completed(at_ms);
                CREATE INDEX IF NOT EXISTS receipts_at_ms ON receipts(at_ms);
                CREATE INDEX IF NOT EXISTS cancelled_calls_at_ms ON cancelled_calls(at_ms);
                CREATE INDEX IF NOT EXISTS calls_daemon_delivered ON calls(daemon_owned, delivered);
                PRAGMA user_version=6;",
            )?;
            transaction.commit()?;
        }
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    /// Transactionally downgrade a v6 recovery database back to v5 by dropping the four v6
    /// secondary indexes and resetting `user_version=5`, so an older v5 binary can open it safely.
    pub fn downgrade_v6_to_v5(path: &Path) -> Result<()> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        let version: u32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version <= 5 {
            return Ok(());
        }
        if version != 6 {
            return Err(IncompatibleSchemaError {
                found: version,
                supported: 6,
            }
            .into());
        }
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "DROP INDEX IF EXISTS completed_at_ms;
            DROP INDEX IF EXISTS receipts_at_ms;
            DROP INDEX IF EXISTS cancelled_calls_at_ms;
            DROP INDEX IF EXISTS calls_daemon_delivered;
            PRAGMA user_version=5;",
        )?;
        transaction.commit()?;
        // Checkpoint and exit WAL mode so a rollback binary sees a single self-contained file.
        connection.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;")?;
        Ok(())
    }

    /// Atomically publish a request and its initial waiter. A retry cannot create another card.
    pub fn accept(&self, request: &Request, call: &Call, task_hash: &str) -> Result<Resumed> {
        call.validate()?;
        let payload = serde_json::to_string(request)?;
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        require_uncancelled(&transaction, call)?;
        if let Some(existing) = lookup(&transaction, call, Some(task_hash))? {
            return Ok(existing);
        }
        transaction.execute(
            "INSERT INTO requests(id,payload,created_at_ms) VALUES(?1,?2,?3)",
            params![request.id, payload, request.created_at_ms],
        )?;
        transaction.execute(
            "INSERT INTO calls(id,secret_hash,request_id,task_hash,caller_pid,daemon_owned,legacy,birth) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![call.id, call.secret_hash(), request.id, task_hash, call.pid, call.daemon_owned, call.legacy, call.birth],
        )?;
        transaction.commit()?;
        Ok(Resumed {
            request_id: request.id.clone(),
            outcome: None,
            decided: false,
            cancelled: false,
            delivered: false,
        })
    }

    /// Attach an independently authenticated caller to an existing coalesced request.
    pub fn attach(&self, request_id: &str, call: &Call, task_hash: &str) -> Result<Resumed> {
        call.validate()?;
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        require_uncancelled(&transaction, call)?;
        if let Some(existing) = lookup(&transaction, call, Some(task_hash))? {
            if existing.request_id != request_id {
                bail!("recovery call already belongs to another request");
            }
            return Ok(existing);
        }
        transaction.execute(
            "INSERT INTO calls(id,secret_hash,request_id,task_hash,caller_pid,daemon_owned,legacy,birth) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![call.id, call.secret_hash(), request_id, task_hash, call.pid, call.daemon_owned, call.legacy, call.birth],
        )?;
        let resumed = lookup(&transaction, call, Some(task_hash))?
            .context("attached recovery call is missing")?;
        transaction.commit()?;
        Ok(resumed)
    }

    pub fn resume(&self, call: &Call, task_hash: Option<&str>) -> Result<Option<Resumed>> {
        call.validate()?;
        lookup(&self.connection.lock().unwrap(), call, task_hash)
    }

    pub fn present(&self, request: &Request) -> Result<()> {
        let payload = serde_json::to_string(request)?;
        let connection = self.connection.lock().unwrap();
        let changed = connection.execute(
            "UPDATE requests SET payload=?2 WHERE id=?1 AND outcome IS NULL",
            params![request.id, payload],
        )?;
        if changed != 1 {
            bail!("cannot present an unknown or finished recovery request");
        }
        Ok(())
    }

    pub fn active_calls(&self, request_id: &str) -> Result<u64> {
        self.connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM calls WHERE request_id=?1 AND cancelled=0 AND delivered=0",
                [request_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn awaiting_channel(&self, channel: &str) -> Result<Vec<String>> {
        let connection = self.connection.lock().unwrap();
        let mut statement = connection.prepare("SELECT r.id,c.payload FROM requests r JOIN checkpoints c ON c.request_id=r.id AND c.channel='routing' WHERE r.outcome IS NULL AND r.decision IS NULL AND EXISTS(SELECT 1 FROM calls w WHERE w.request_id=r.id AND w.cancelled=0 AND w.delivered=0)")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut ids = Vec::new();
        for row in rows {
            let (id, payload) = row?;
            let routing: Routing = serde_json::from_str(&payload)?;
            if routing.ids.iter().any(|id| id == channel) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub fn has_legacy_waiters(&self) -> Result<bool> {
        self.connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM calls WHERE legacy=1 AND cancelled=0 AND delivered=0)",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn coalesce(&self, from: &str, into: &str) -> Result<()> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        require_request(&transaction, into)?;
        transaction.execute(
            "UPDATE calls SET request_id=?2 WHERE request_id=?1",
            params![from, into],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Record the first terminal submission before telling any answering surface it succeeded.
    #[cfg(test)]
    pub fn decide(&self, request_id: &str, decision: &Value) -> Result<bool> {
        self.decide_with_receipt(request_id, decision, None)
    }

    pub fn decide_with_receipt(
        &self,
        request_id: &str,
        decision: &Value,
        receipt: Option<&Receipt>,
    ) -> Result<bool> {
        let decision = serde_json::to_string(decision)?;
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE requests SET decision=?2 WHERE id=?1 AND decision IS NULL AND outcome IS NULL",
            params![request_id, decision],
        )?;
        if changed == 0 {
            require_request(&transaction, request_id)?;
        } else if let Some(receipt) = receipt {
            transaction.execute(
                "INSERT INTO receipts(id,phone_id,hash,result,at_ms) VALUES(?1,?2,?3,?4,?5)",
                params![
                    receipt.client_msg_id,
                    receipt.phone_id,
                    receipt.hash,
                    serde_json::to_string(&receipt.result)?,
                    receipt.at_ms
                ],
            )?;
        }
        transaction.commit()?;
        Ok(changed == 1)
    }

    pub fn receipt(
        &self,
        id: &str,
        phone: &str,
        hash: &str,
    ) -> Result<crate::ios::store::JournalLookup> {
        use crate::ios::store::JournalLookup;
        let connection = self.connection.lock().unwrap();
        let saved: Option<(String, String, String)> = connection
            .query_row(
                "SELECT phone_id,hash,result FROM receipts WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        match saved {
            None => Ok(JournalLookup::New),
            Some((saved_phone, saved_hash, result))
                if saved_phone == phone && saved_hash == hash =>
            {
                Ok(JournalLookup::Replay(Some(serde_json::from_str(&result)?)))
            }
            Some(_) => Ok(JournalLookup::Conflict),
        }
    }

    pub fn metadata<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let value: Option<String> = self
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT payload FROM metadata WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        value
            .map(|value| serde_json::from_str(&value).map_err(Into::into))
            .transpose()
    }

    pub fn set_metadata<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.connection.lock().unwrap().execute(
            "INSERT INTO metadata(key,payload) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET payload=excluded.payload",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    /// Final results are immutable, including during a retried finalizer.
    pub fn finish(&self, request_id: &str, outcome: &Outcome) -> Result<()> {
        self.finish_with_interjections(request_id, outcome, None)
            .map(drop)
    }

    /// Commit the original call's outcome and any separate replay answer together.
    fn finish_with_interjections(
        &self,
        request_id: &str,
        outcome: &Outcome,
        batch: Option<&crate::app::coordinator::RenderedInterjections>,
    ) -> Result<Finalization> {
        let mut encoded = serde_json::to_string(outcome)?;
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let (existing, decided): (Option<String>, bool) = transaction
            .query_row(
                "SELECT outcome,decision IS NOT NULL FROM requests WHERE id=?1",
                [request_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .context("unknown recovery request")?;
        if matches!(outcome, Outcome::Cancelled) && decided {
            bail!("an accepted answer cannot be cancelled");
        }
        let mut result = Finalization::default();
        if existing.as_ref() == Some(&encoded) {
            return Ok(result);
        }
        let mut rendered = None;
        if let Some(batch) =
            batch.filter(|_| matches!(outcome, Outcome::Ask(answer) if answer.exit_code == 0))
        {
            // Cancellation can race rendering and history writes. Decide whether
            // to include the reserved batch in the same transaction as the result.
            if let Some(recipient) = interjection_recipient(&transaction, request_id)? {
                rendered = Some((batch, recipient));
            } else {
                let answer = Outcome::Ask(batch.without_queue.clone());
                encoded = serde_json::to_string(&answer)?;
                result.replacement = Some(answer);
            }
        }
        if let Some(value) = existing {
            if value != encoded {
                bail!("recovery request already has a different terminal result");
            }
            return Ok(result);
        }
        transaction.execute(
            "UPDATE requests SET outcome=?2 WHERE id=?1 AND outcome IS NULL",
            params![request_id, encoded],
        )?;
        if let Some((batch, (recipient, legacy))) =
            rendered.filter(|(batch, _)| !batch.ids.is_empty())
        {
            // A restored decision can contain numbered IDs already taken by a hook.
            // Omit the batch from future asks only if this answer actually carried one.
            let decision: Option<String> = transaction.query_row(
                "SELECT decision FROM requests WHERE id=?1",
                [request_id],
                |row| row.get(0),
            )?;
            if let Some(decision) = decision {
                let mut decision: Value = serde_json::from_str(&decision)?;
                let numbered = decision[NUMBERED_INTERJECTION_IDS]
                    .as_array()
                    .is_some_and(|ids| {
                        ids.iter()
                            .filter_map(Value::as_str)
                            .any(|id| batch.ids.iter().any(|sent| sent == id))
                    });
                if numbered {
                    if legacy {
                        result.legacy_recipient = Some(recipient.clone());
                    }
                    decision[NUMBERED_RECIPIENT] = recipient.into();
                    decision[REPLAY_ANSWER] = serde_json::to_value(&batch.without_queue)?;
                    transaction.execute(
                        "UPDATE requests SET decision=?2 WHERE id=?1",
                        params![request_id, serde_json::to_string(&decision)?],
                    )?;
                    result.replay = Some(batch.without_queue.clone());
                }
            }
            // A recoverable caller can read the committed result after reconnecting.
            // For a legacy recipient only a successful final frame proves consumption.
            if result.legacy_recipient.is_none() {
                record_consumed(&transaction, request_id, &batch.ids)?;
            }
        }
        transaction.execute("INSERT INTO completed(request_id,at_ms) VALUES(?1,?2) ON CONFLICT(request_id) DO NOTHING", params![request_id, chrono::Utc::now().timestamp_millis()])?;
        transaction.commit()?;
        Ok(result)
    }

    pub fn requests(&self) -> Result<Vec<Saved>> {
        let connection = self.connection.lock().unwrap();
        let mut statement = connection
            .prepare("SELECT payload,decision,outcome,completed.at_ms FROM requests LEFT JOIN completed ON completed.request_id=requests.id ORDER BY created_at_ms,id")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<u64>>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (request, decision, outcome, finished_at_ms) = row?;
            Ok(Saved {
                finished_at_ms,
                request: serde_json::from_str(&request)?,
                decision: decision
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                outcome: outcome
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
            })
        })
        .collect()
    }

    pub fn request(&self, request_id: &str) -> Result<Option<Saved>> {
        type RequestRow = (String, Option<String>, Option<String>, Option<u64>);
        let row: Option<RequestRow> = self
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT payload,decision,outcome,completed.at_ms FROM requests LEFT JOIN completed ON completed.request_id=requests.id WHERE requests.id=?1",
                [request_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        row.map(|(request, decision, outcome, finished_at_ms)| {
            Ok(Saved {
                finished_at_ms,
                request: serde_json::from_str(&request)?,
                decision: decision
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                outcome: outcome
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
            })
        })
        .transpose()
    }

    #[cfg(test)]
    pub fn checkpoint(&self, request_id: &str, channel: &str, payload: &Value) -> Result<()> {
        let encoded = serde_json::to_string(payload)?;
        self.connection.lock().unwrap().execute(
            "INSERT INTO checkpoints(request_id,channel,payload) VALUES(?1,?2,?3)
             ON CONFLICT(request_id,channel) DO UPDATE SET payload=excluded.payload",
            params![request_id, channel, encoded],
        )?;
        Ok(())
    }

    fn patch_checkpoint(
        &self,
        request_id: &str,
        channel: &str,
        patch: &serde_json::Map<String, Value>,
    ) -> Result<()> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let existing: Option<String> = transaction
            .query_row(
                "SELECT payload FROM checkpoints WHERE request_id=?1 AND channel=?2",
                params![request_id, channel],
                |row| row.get(0),
            )
            .optional()?;
        let mut state: serde_json::Map<String, Value> = match existing {
            Some(value) => serde_json::from_str(&value)?,
            None => Default::default(),
        };
        state.extend(patch.clone());
        transaction.execute(
            "INSERT INTO checkpoints(request_id,channel,payload) VALUES(?1,?2,?3)
             ON CONFLICT(request_id,channel) DO UPDATE SET payload=excluded.payload",
            params![request_id, channel, serde_json::to_string(&state)?],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn load_checkpoint(&self, request_id: &str, channel: &str) -> Result<Option<Value>> {
        let encoded: Option<String> = self
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT payload FROM checkpoints WHERE request_id=?1 AND channel=?2",
                params![request_id, channel],
                |row| row.get(0),
            )
            .optional()?;
        encoded
            .map(|value| serde_json::from_str(&value).map_err(Into::into))
            .transpose()
    }

    pub fn cancel_call(&self, call: &Call) -> Result<Option<String>> {
        call.validate()?;
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let Some(resumed) = lookup(&transaction, call, None)? else {
            transaction.execute(
                "INSERT INTO cancelled_calls(id,secret_hash,at_ms) VALUES(?1,?2,?3) ON CONFLICT(id) DO NOTHING",
                params![call.id, call.secret_hash(), chrono::Utc::now().timestamp_millis()],
            )?;
            transaction.commit()?;
            return Ok(None);
        };
        let cancelled = cancel_waiter(
            &transaction,
            &call.id,
            &resumed.request_id,
            resumed.outcome.is_some(),
            resumed.decided,
        )?;
        transaction.commit()?;
        Ok(cancelled.then_some(resumed.request_id))
    }

    pub fn process_calls(&self) -> Result<Vec<ProcessCall>> {
        let connection = self.connection.lock().unwrap();
        let mut statement = connection.prepare(
            "SELECT id,caller_pid,birth FROM calls WHERE cancelled=0 AND delivered=0 AND daemon_owned=0 AND legacy=0",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(ProcessCall {
                id: row.get(0)?,
                pid: row.get(1)?,
                birth: row.get(2)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// The daemon calls this only after proving the recorded owner process has exited.
    pub fn cancel_absent_call(&self, id: &str) -> Result<Option<String>> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let record: Option<(String, bool, bool)> = transaction
            .query_row(
                "SELECT c.request_id,r.outcome IS NOT NULL,r.decision IS NOT NULL
             FROM calls c JOIN requests r ON r.id=c.request_id
             WHERE c.id=?1 AND c.cancelled=0 AND c.delivered=0 AND c.daemon_owned=0",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((request_id, finished, decided)) = record else {
            return Ok(None);
        };
        let cancelled = cancel_waiter(&transaction, id, &request_id, finished, decided)?;
        transaction.commit()?;
        Ok(cancelled.then_some(request_id))
    }

    pub fn consume_cancellations(&self) -> Result<Vec<String>> {
        self.consume_cancellations_at(&cancellation_directory())
    }

    fn consume_cancellations_at(&self, directory: &Path) -> Result<Vec<String>> {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut cancelled = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            if path.metadata()?.len() > 4096 {
                bail!("oversized request cancellation record");
            }
            let call: Call = serde_json::from_slice(&std::fs::read(&path)?)?;
            call.validate()?;
            if path.file_stem().and_then(|stem| stem.to_str()) != Some(call.id.as_str()) {
                bail!("request cancellation identity does not match its file");
            }
            if let Some(id) = self.cancel_call(&call)? {
                cancelled.push(id);
            }
            std::fs::remove_file(path)?;
        }
        Ok(cancelled)
    }

    #[cfg(test)]
    pub fn prune(&self, now: i64) -> Result<()> {
        self.prune_except(now, &std::collections::HashSet::new())
    }

    pub fn prune_except(
        &self,
        now: i64,
        retained: &std::collections::HashSet<String>,
    ) -> Result<()> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        // Older versions left consumers behind on replacement. Remove them before marking
        // finished calls delivered so their requests can expire in this pass.
        transaction.execute(
            "DELETE FROM metadata WHERE key GLOB 'consumer/*' AND NOT EXISTS(
                SELECT 1 FROM metadata o
                WHERE o.key GLOB 'owned/*'
                  AND 'consumer/' || json_extract(o.payload, '$.call.id') = metadata.key
            )",
            [],
        )?;
        transaction.execute("UPDATE calls SET delivered=1 WHERE daemon_owned=1 AND delivered=0 AND NOT EXISTS(SELECT 1 FROM metadata m WHERE m.key='consumer/'||calls.id) AND EXISTS(SELECT 1 FROM requests r WHERE r.id=calls.request_id AND r.outcome IS NOT NULL)", [])?;
        let ids: Vec<String> = {
            let mut statement = transaction.prepare(
                "SELECT r.id FROM requests r JOIN completed d ON r.id=d.request_id
                 WHERE d.at_ms<?1 AND NOT EXISTS(SELECT 1 FROM calls c WHERE c.request_id=r.id AND c.cancelled=0 AND c.delivered=0)",
            )?;
            let rows = statement.query_map([now - 300_000], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in ids {
            if retained.contains(&id) {
                continue;
            }
            transaction.execute("DELETE FROM metadata WHERE key IN (SELECT 'consumer/'||id FROM calls WHERE request_id=?1)", [&id])?;
            transaction.execute("DELETE FROM calls WHERE request_id=?1", [&id])?;
            transaction.execute("DELETE FROM requests WHERE id=?1", [&id])?;
        }
        let cutoff = now - crate::ios::wire::JOURNAL_MAX_AGE_DAYS * 24 * 3600 * 1000;
        transaction.execute("DELETE FROM receipts WHERE at_ms<?1", [cutoff])?;
        transaction.execute("DELETE FROM receipts WHERE id IN (SELECT id FROM receipts ORDER BY at_ms DESC LIMIT -1 OFFSET ?1)", [crate::ios::wire::JOURNAL_MAX_ENTRIES as i64])?;
        transaction.execute("DELETE FROM cancelled_calls WHERE at_ms<?1", [cutoff])?;
        owned::prune(&transaction, cutoff)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn delivered(&self, call: &Call) -> Result<()> {
        self.delivered_with_interjections(call, None)
    }

    fn delivered_with_interjections(&self, call: &Call, ids: Option<&[String]>) -> Result<()> {
        call.validate()?;
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let resumed = lookup(&transaction, call, None)?.context("unknown recovery call")?;
        if resumed.outcome.is_none() {
            bail!("cannot acknowledge an unfinished request");
        }
        if let Some(ids) = ids {
            record_consumed(&transaction, &resumed.request_id, ids)?;
        }
        transaction.execute("UPDATE calls SET delivered=1 WHERE id=?1", [&call.id])?;
        transaction.commit()?;
        Ok(())
    }
}

fn require_request(connection: &Connection, request_id: &str) -> Result<()> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM requests WHERE id=?1)",
        [request_id],
        |row| row.get(0),
    )?;
    if !exists {
        bail!("unknown recovery request");
    }
    Ok(())
}

fn require_uncancelled(connection: &Connection, call: &Call) -> Result<()> {
    let cancelled: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM cancelled_calls WHERE id=?1)",
        [&call.id],
        |row| row.get(0),
    )?;
    if cancelled {
        bail!("the caller cancelled this recovery call");
    }
    Ok(())
}

fn record_consumed(connection: &Connection, request_id: &str, ids: &[String]) -> Result<()> {
    connection.execute(
        "INSERT INTO checkpoints(request_id,channel,payload) VALUES(?1,?2,?3)",
        params![
            request_id,
            RENDERED_INTERJECTIONS,
            serde_json::to_string(ids)?
        ],
    )?;
    Ok(())
}

/// Prefer the original call and then the earliest remaining recoverable
/// waiter. A live legacy socket may be the only receiver left.
fn interjection_recipient(
    connection: &Connection,
    request_id: &str,
) -> Result<Option<(String, bool)>> {
    Ok(connection
        .query_row(
            "SELECT id,legacy FROM calls WHERE request_id=?1 AND cancelled=0 AND delivered=0
             ORDER BY legacy, (id=?1) DESC, rowid LIMIT 1",
            [request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn cancel_waiter(
    connection: &Connection,
    call_id: &str,
    request_id: &str,
    finished: bool,
    decided: bool,
) -> Result<bool> {
    connection.execute("UPDATE calls SET cancelled=1 WHERE id=?1", [call_id])?;
    let remaining: u64 = connection.query_row(
        "SELECT COUNT(*) FROM calls WHERE request_id=?1 AND cancelled=0 AND delivered=0",
        [request_id],
        |row| row.get(0),
    )?;
    let cancelled = remaining == 0 && !finished && !decided;
    if cancelled {
        connection.execute(
            "UPDATE requests SET outcome=?2 WHERE id=?1 AND decision IS NULL AND outcome IS NULL",
            params![request_id, serde_json::to_string(&Outcome::Cancelled)?],
        )?;
        connection.execute("INSERT INTO completed(request_id,at_ms) VALUES(?1,?2) ON CONFLICT(request_id) DO NOTHING", params![request_id, chrono::Utc::now().timestamp_millis()])?;
    }
    Ok(cancelled)
}

fn lookup(
    connection: &Connection,
    call: &Call,
    task_hash: Option<&str>,
) -> Result<Option<Resumed>> {
    type CallRow = (
        String,
        String,
        String,
        bool,
        bool,
        Option<String>,
        bool,
        Option<String>,
    );
    let row: Option<CallRow> = connection
        .query_row(
            "SELECT c.secret_hash,c.task_hash,c.request_id,c.cancelled,c.delivered,r.outcome,r.decision IS NOT NULL,
                    CASE WHEN r.outcome IS NOT NULL AND EXISTS(
                        SELECT 1 FROM calls other WHERE other.request_id=r.id AND other.id<>c.id
                    ) THEN r.decision END
         FROM calls c JOIN requests r ON r.id=c.request_id WHERE c.id=?1",
            [&call.id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((secret_hash, saved_hash, request_id, cancelled, delivered, outcome, decided, shared)) =
        row
    else {
        return Ok(None);
    };
    if secret_hash != call.secret_hash() || task_hash.is_some_and(|hash| hash != saved_hash) {
        bail!("recovery identity or request content does not match");
    }
    // A single request can have multiple authenticated calls. They share the
    // human answer, but only the recorded recipient may recover numbered input.
    // Older decisions carry neither field and keep their original outcome.
    let mut outcome = outcome
        .map(|value| serde_json::from_str(&value))
        .transpose()?;
    if let Some(shared) = shared {
        let mut decision: Value = serde_json::from_str(&shared)?;
        if decision.get(NUMBERED_RECIPIENT).is_some() || decision.get(REPLAY_ANSWER).is_some() {
            let recipient = decision[NUMBERED_RECIPIENT]
                .as_str()
                .context("invalid numbered recipient")?;
            if recipient != call.id {
                let answer = serde_json::from_value(decision[REPLAY_ANSWER].take())?;
                outcome = Some(Outcome::Ask(answer));
            }
        }
    }
    Ok(Some(Resumed {
        request_id,
        decided,
        outcome,
        cancelled,
        delivered,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_request() -> Request {
        let task: crate::ipc::TaskRequest = serde_json::from_value(json!({
            "message": {"text": ""},
            "questions": [{"message": "Question", "predefinedOptions": []}],
            "isMarkdown": false,
            "source": "test",
            "lang": "en"
        }))
        .unwrap();
        let ask =
            crate::models::AskRequest::new(task.message.clone(), task.questions.clone(), false);
        let show = serde_json::from_value(json!({
            "requestId": ask.id,
            "interaction": crate::models::InteractionRequest::Ask(ask.clone()),
            "source": "test", "lang": "en", "createdAtMs": 123
        }))
        .unwrap();
        Request {
            id: ask.id,
            task: Task::Ask(Box::new(task)),
            show: Some(show),
            created_at_ms: 123,
        }
    }

    fn outcome(text: &str) -> Outcome {
        Outcome::Ask(crate::app::RenderOutcome {
            stdout: text.into(),
            stderr: None,
            exit_code: 0,
        })
    }

    #[test]
    fn ordinary_task_keeps_the_legacy_recovery_bytes_and_hash() {
        use sha2::{Digest, Sha256};
        const LEGACY: &str = concat!(
            r#"{"kind":"ask","task":{"message":{"text":"","files":[]},"#,
            r#""questions":[{"message":"Question","predefinedOptions":[]}],"#,
            r#""isMarkdown":false,"source":"test","lang":"en","project":"","#,
            r#""selectOnly":false,"single":false,"outputFormat":"text","callerPid":0}}"#,
        );
        let request = make_request();
        let bytes = serde_json::to_vec(&request.task).unwrap();
        assert_eq!(bytes, LEGACY.as_bytes());
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            "70f7e679c008b5a430b364c370862863142b7bff8de2ebde7fec7db34b9770a0"
        );
        let mut explicit_false: Value = serde_json::from_str(LEGACY).unwrap();
        explicit_false["task"]["async"] = json!(false);
        let task: Task = serde_json::from_value(explicit_false).unwrap();
        assert_eq!(serde_json::to_vec(&task).unwrap(), bytes);
    }

    #[tokio::test]
    async fn an_im_answer_waits_for_storage_to_recover_before_finishing() {
        use crate::channels::conversation::{MessagingChannel, QuestionCtx, QuestionOutcome};
        use crate::channels::{ConversationOrigin, Preemption};
        use crate::models::{AskRequest, MessagePrompt, QuestionAnswer};

        struct AnsweredChannel;
        #[async_trait::async_trait]
        impl MessagingChannel for AnsweredChannel {
            fn id(&self) -> &str {
                "test"
            }
            async fn open(&mut self) -> Result<(), String> {
                Ok(())
            }
            async fn send_message_prompt(
                &mut self,
                _: &MessagePrompt,
                _: bool,
                _: &str,
                _: crate::i18n::Lang,
            ) {
            }
            async fn ask_question(
                &mut self,
                _: &QuestionCtx<'_>,
                _: &Preemption,
            ) -> QuestionOutcome {
                QuestionOutcome::Answered(QuestionAnswer {
                    user_input: Some("retained response".into()),
                    ..QuestionAnswer::default()
                })
            }
            async fn close(&mut self) {}
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("requests.sqlite3")).unwrap());
        let saved = make_request();
        let Task::Ask(task) = &saved.task else {
            unreachable!()
        };
        let mut request = AskRequest::new(task.message.clone(), task.questions.clone(), false);
        request.id = saved.id.clone();
        request.recovery = Some(RequestContext::new(store.clone(), saved.id.clone(), false));
        store.accept(&saved, &Call::new(), "task").unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let coordinator = crate::app::coordinator::Coordinator::new_ipc(
            request.clone(),
            crate::i18n::Lang::En,
            tx,
            dir.path().to_string_lossy().into(),
            "test".into(),
            crate::app::coordinator::HistoryBinding::default(),
            false,
        );
        store
            .connection
            .lock()
            .unwrap()
            .pragma_update(None, "query_only", true)
            .unwrap();
        let runner = tokio::spawn(async move {
            crate::channels::conversation::run_conversation(
                &mut AnsweredChannel,
                &request,
                &ConversationOrigin::new("test", None, ""),
                Arc::new(Preemption::new()),
                coordinator,
            )
            .await;
        });
        tokio::task::yield_now().await;
        assert!(
            !runner.is_finished(),
            "an unsaved IM answer must stay queued for retry"
        );
        assert!(store
            .request(&saved.id)
            .unwrap()
            .unwrap()
            .decision
            .is_none());
        store
            .connection
            .lock()
            .unwrap()
            .pragma_update(None, "query_only", false)
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(result.stdout.contains("retained response"));
        assert!(store
            .request(&saved.id)
            .unwrap()
            .unwrap()
            .decision
            .is_some());
        runner.await.unwrap();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn accepted_mobile_receipts_survive_the_journal_ack_gap() {
        use crate::ios::store::{JournalLookup, JournalResult};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let request = make_request();
        let receipt = Receipt {
            winner_device: None,
            phone_id: "phone".into(),
            client_msg_id: "message".into(),
            hash: "body".into(),
            at_ms: 100,
            result: JournalResult {
                msg_type: "answer.ack".into(),
                body: json!({"status":"accepted"}),
            },
        };
        {
            let store = Store::open(&path).unwrap();
            store.accept(&request, &Call::new(), "task").unwrap();
            assert!(store
                .decide_with_receipt(&request.id, &json!({"answer":"yes"}), Some(&receipt))
                .unwrap());
            assert!(store.finish(&request.id, &Outcome::Cancelled).is_err());
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.receipt("message", "phone", "body").unwrap(),
            JournalLookup::Replay(Some(receipt.result))
        );
        assert_eq!(
            store.receipt("message", "other", "body").unwrap(),
            JournalLookup::Conflict
        );
        assert!(!store.decide(&request.id, &json!({"answer":"no"})).unwrap());
    }

    #[test]
    fn completed_results_are_retained_until_waiters_acknowledge_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let request = make_request();
        let call = Call::new();
        store.accept(&request, &call, "task").unwrap();
        store.finish(&request.id, &outcome("answer")).unwrap();
        let finished = store
            .request(&request.id)
            .unwrap()
            .unwrap()
            .finished_at_ms
            .unwrap() as i64;
        store.prune(finished + 300_001).unwrap();
        assert!(store.resume(&call, None).unwrap().is_some());
        store.delivered(&call).unwrap();
        store.prune(finished + 299_999).unwrap();
        assert!(store.resume(&call, None).unwrap().is_some());
        store.prune(finished + 300_001).unwrap();
        assert!(store.request(&request.id).unwrap().is_none());
    }

    #[test]
    fn retry_before_accept_ack_finds_the_original_card() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let call = Call::new();
        let original = make_request();
        store.accept(&original, &call, "task").unwrap();
        let retry = store.accept(&make_request(), &call, "task").unwrap();
        assert_eq!(retry.request_id, original.id);
        assert_eq!(store.requests().unwrap().len(), 1);
        let mut impostor = call.clone();
        impostor.secret = Call::new().secret;
        assert!(store.resume(&impostor, None).is_err());
        assert!(store.resume(&call, Some("different task")).is_err());
        assert!(store
            .accept(&make_request(), &call, "different task")
            .is_err());
    }

    #[test]
    fn decisions_results_and_channel_state_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let call = Call::new();
        let request = make_request();
        {
            let store = Store::open(&path).unwrap();
            store.accept(&request, &call, "task").unwrap();
            assert!(store
                .decide(&request.id, &json!({"answer": "first"}))
                .unwrap());
            assert!(!store
                .decide(&request.id, &json!({"answer": "second"}))
                .unwrap());
            store
                .checkpoint(
                    &request.id,
                    "feishu",
                    &json!({"messageId": "card", "index": 2}),
                )
                .unwrap();
            store.finish(&request.id, &outcome("first")).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let saved = store.requests().unwrap().remove(0);
        assert_eq!(saved.request.id, request.id);
        assert_eq!(saved.decision.unwrap()["answer"], "first");
        assert!(matches!(saved.outcome, Some(Outcome::Ask(_))));
        assert_eq!(
            store
                .load_checkpoint(&request.id, "feishu")
                .unwrap()
                .unwrap()["messageId"],
            "card"
        );
        let resumed = store.resume(&call, Some("task")).unwrap().unwrap();
        assert!(
            matches!(resumed.outcome, Some(Outcome::Ask(ref value)) if value.stdout == "first")
        );
        store.finish(&request.id, &outcome("first")).unwrap();
        assert!(store.finish(&request.id, &outcome("second")).is_err());
        store.delivered(&call).unwrap();
        assert!(store.resume(&call, None).unwrap().unwrap().delivered);
    }

    #[test]
    fn cancelling_a_coalesced_waiter_keeps_other_callers_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let original = Call::new();
        let follower = Call::new();
        let request = make_request();
        store.accept(&request, &original, "original").unwrap();
        store.attach(&request.id, &follower, "follower").unwrap();
        assert_eq!(store.cancel_call(&original).unwrap(), None);
        assert!(store.resume(&original, None).unwrap().unwrap().cancelled);
        assert!(!store.resume(&follower, None).unwrap().unwrap().cancelled);
        assert!(store.delivered(&follower).is_err());
        assert_eq!(
            store.cancel_call(&follower).unwrap(),
            Some(request.id.clone())
        );
        assert!(store
            .attach(&make_request().id, &follower, "follower")
            .is_err());
    }

    fn legacy_follower() -> Call {
        Call {
            legacy: true,
            daemon_owned: false,
            ..Call::new()
        }
    }

    #[test]
    fn restored_interjections_skip_lost_legacy_followers_in_either_arrival_order() {
        for legacy_first in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("requests.sqlite3");
            let original = Call::new();
            let mut request = make_request();
            request.id = original.id.clone();
            let lost = legacy_follower();
            let follower = Call::new();
            let recipient = |store: &Store| {
                interjection_recipient(&store.connection.lock().unwrap(), &request.id)
                    .unwrap()
                    .map(|(id, _)| id)
            };
            {
                let store = Store::open(&path).unwrap();
                store.accept(&request, &original, "task").unwrap();
                let calls = if legacy_first {
                    [&lost, &follower]
                } else {
                    [&follower, &lost]
                };
                for call in calls {
                    store.attach(&request.id, call, "task").unwrap();
                }
                assert_eq!(recipient(&store), Some(original.id.clone()));
                assert_eq!(store.cancel_call(&original).unwrap(), None);
                assert_eq!(recipient(&store), Some(follower.id.clone()));
            }
            let store = Store::open(&path).unwrap();
            assert_eq!(store.active_calls(&request.id).unwrap(), 2);
            store.discard_unowned().unwrap();
            assert!(store.resume(&lost, None).unwrap().unwrap().cancelled);
            assert_eq!(store.active_calls(&request.id).unwrap(), 1);
            assert_eq!(recipient(&store), Some(follower.id.clone()));

            // A new connection on this daemon remains eligible, even if a
            // separate reader opens the database while the answer is pending.
            let live = legacy_follower();
            store.attach(&request.id, &live, "task").unwrap();
            drop(Store::open(&path).unwrap());
            assert_eq!(store.cancel_call(&follower).unwrap(), None);
            assert_eq!(recipient(&store), Some(live.id));
        }
    }

    #[test]
    fn losing_the_last_legacy_waiter_cancels_only_an_undecided_request() {
        for decided in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("requests.sqlite3");
            let request = make_request();
            let original = Call::new();
            let decision = json!({"answer": "saved"});
            {
                let store = Store::open(&path).unwrap();
                store.accept(&request, &original, "task").unwrap();
                for _ in 0..2 {
                    store
                        .attach(&request.id, &legacy_follower(), "task")
                        .unwrap();
                }
                assert_eq!(store.cancel_call(&original).unwrap(), None);
                if decided {
                    assert!(store.decide(&request.id, &decision).unwrap());
                }
            }
            let store = Store::open(&path).unwrap();
            store.discard_unowned().unwrap();
            assert_eq!(store.active_calls(&request.id).unwrap(), 0);
            assert!(!store.has_legacy_waiters().unwrap());
            assert!(
                interjection_recipient(&store.connection.lock().unwrap(), &request.id)
                    .unwrap()
                    .is_none()
            );
            let saved = store.request(&request.id).unwrap().unwrap();
            if decided {
                assert_eq!(saved.decision, Some(decision));
                assert!(saved.outcome.is_none());
            } else {
                assert!(matches!(saved.outcome, Some(Outcome::Cancelled)));
                assert!(saved.finished_at_ms.is_some());
            }
        }
    }

    #[test]
    fn restarting_retires_an_unacknowledged_legacy_recipient_without_confirming_consumption() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let request = make_request();
        let recipient = legacy_follower();
        {
            let store = Store::open(&path).unwrap();
            let original = Call::new();
            store.accept(&request, &original, "task").unwrap();
            store.attach(&request.id, &recipient, "task").unwrap();
            store.cancel_call(&original).unwrap();
            let decision = json!({
                "numbered_recipient": recipient.id,
                "replay_answer": crate::app::RenderOutcome {
                    stdout: "answer".into(), stderr: None, exit_code: 0,
                }
            });
            assert!(store.decide(&request.id, &decision).unwrap());
            store
                .finish(&request.id, &outcome("answer with input"))
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        store.discard_unowned().unwrap();
        assert!(!store.has_legacy_waiters().unwrap());
        let saved = store.resume(&recipient, None).unwrap().unwrap();
        assert!(saved.cancelled && !saved.delivered);
        assert!(
            matches!(saved.outcome, Some(Outcome::Ask(result)) if result.stdout == "answer with input")
        );
        assert!(store
            .load_checkpoint(&request.id, RENDERED_INTERJECTIONS)
            .unwrap()
            .is_none());
    }

    #[test]
    fn restoring_does_not_change_legacy_calls_with_terminal_results() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let request = make_request();
        let delivered = legacy_follower();
        let unacknowledged = legacy_follower();
        {
            let store = Store::open(&path).unwrap();
            store.accept(&request, &Call::new(), "task").unwrap();
            for call in [&delivered, &unacknowledged] {
                store.attach(&request.id, call, "task").unwrap();
            }
            store.finish(&request.id, &outcome("done")).unwrap();
            store.delivered(&delivered).unwrap();
        }
        let store = Store::open(&path).unwrap();
        store.discard_unowned().unwrap();
        for (call, acknowledged) in [(&delivered, true), (&unacknowledged, false)] {
            let saved = store.resume(call, None).unwrap().unwrap();
            assert!(!saved.cancelled);
            assert_eq!(saved.delivered, acknowledged);
            assert!(matches!(saved.outcome, Some(Outcome::Ask(result)) if result.stdout == "done"));
        }
    }

    #[test]
    fn early_recovery_schemas_are_repaired_without_losing_pending_or_answered_calls() {
        for version in 1..=5 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("requests.sqlite3");
            let pending = make_request();
            let pending_call = Call::new();
            let answered = make_request();
            let answered_call = Call::new();
            {
                let connection = Connection::open(&path).unwrap();
                connection
                    .execute_batch(include_str!("recovery/fixtures/schema-v5.sql"))
                    .unwrap();
                for (request, call, hash) in [
                    (&pending, &pending_call, "pending"),
                    (&answered, &answered_call, "answered"),
                ] {
                    connection
                        .execute(
                            "INSERT INTO requests(id,payload,created_at_ms) VALUES(?1,?2,123)",
                            params![request.id, serde_json::to_string(request).unwrap()],
                        )
                        .unwrap();
                    connection.execute("INSERT INTO calls(id,secret_hash,request_id,task_hash,caller_pid,birth) VALUES(?1,?2,?3,?4,?5,?6)",
                        params![call.id, call.secret_hash(), request.id, hash, call.pid, call.birth]).unwrap();
                }
                connection
                    .execute(
                        "UPDATE requests SET decision=?1,outcome=?2 WHERE id=?3",
                        params![
                            json!({"answer": "yes"}).to_string(),
                            serde_json::to_string(&outcome("yes")).unwrap(),
                            answered.id
                        ],
                    )
                    .unwrap();
                connection
                    .execute(
                        "INSERT INTO completed(request_id,at_ms) VALUES(?1,123)",
                        [&answered.id],
                    )
                    .unwrap();
                connection
                    .execute(
                        "INSERT INTO checkpoints(request_id,channel,payload) VALUES(?1,'ios',?2)",
                        params![pending.id, json!({"card": "original"}).to_string()],
                    )
                    .unwrap();
                if version < 5 {
                    connection
                        .execute_batch(
                            "ALTER TABLE calls DROP COLUMN daemon_owned;
                    ALTER TABLE calls DROP COLUMN legacy;
                    DROP TABLE cancelled_calls;
                    DROP INDEX calls_request;",
                        )
                        .unwrap();
                }
                if version < 4 {
                    connection
                        .execute_batch("ALTER TABLE calls DROP COLUMN birth;")
                        .unwrap();
                }
                if version < 3 {
                    connection.execute_batch("DROP TABLE completed;").unwrap();
                }
                if version < 2 {
                    connection
                        .execute_batch("DROP TABLE metadata; DROP TABLE receipts;")
                        .unwrap();
                }
                connection
                    .pragma_update(None, "user_version", version)
                    .unwrap();
            }
            // Opening twice also covers an already repaired database on restart.
            for _ in 0..2 {
                let store = Store::open(&path).unwrap();
                store.discard_unowned().unwrap();
                assert_eq!(store.active_calls(&pending.id).unwrap(), 1);
                assert_eq!(
                    store
                        .resume(&pending_call, None)
                        .unwrap()
                        .unwrap()
                        .request_id,
                    pending.id
                );
                assert!(store
                    .request(&pending.id)
                    .unwrap()
                    .unwrap()
                    .outcome
                    .is_none());
                assert!(
                    matches!(store.resume(&answered_call, None).unwrap().unwrap().outcome,
                    Some(Outcome::Ask(value)) if value.stdout == "yes")
                );
                assert_eq!(
                    store.load_checkpoint(&pending.id, "ios").unwrap().unwrap()["card"],
                    "original"
                );
                store.prune(crate::history::now_ms()).unwrap();
                let cancelled = Call::new();
                store.cancel_call(&cancelled).unwrap();
                assert!(store.accept(&make_request(), &cancelled, "late").is_err());
                let fresh = Call::new();
                store.accept(&make_request(), &fresh, "new").unwrap();
            }
        }
    }

    #[test]
    fn unknown_request_and_future_schema_fail_explicitly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        {
            let store = Store::open(&path).unwrap();
            assert!(store.decide("missing", &json!({})).is_err());
            assert!(store.finish("missing", &outcome("answer")).is_err());
            assert!(store.checkpoint("missing", "ios", &json!({})).is_err());
        }
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert!(Store::open(&path).is_err());
    }

    #[test]
    fn a_cancellation_saved_before_acceptance_prevents_a_late_card() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let call = Call::new();
        assert_eq!(store.cancel_call(&call).unwrap(), None);
        assert!(store.accept(&make_request(), &call, "late").is_err());
        assert!(store.requests().unwrap().is_empty());
    }

    #[test]
    fn cancellation_cannot_replace_a_saved_human_answer() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let call = Call::new();
        let request = make_request();
        store.accept(&request, &call, "task").unwrap();
        assert!(store
            .decide(&request.id, &json!({"answer": "yes"}))
            .unwrap());
        assert_eq!(store.cancel_call(&call).unwrap(), None);
        store.finish(&request.id, &outcome("yes")).unwrap();
        assert!(
            matches!(store.resume(&call, None).unwrap().unwrap().outcome, Some(Outcome::Ask(value)) if value.stdout == "yes")
        );
    }

    #[test]
    fn cancellation_files_survive_an_unavailable_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let cancellations = dir.path().join("cancellations");
        let call = Call::new();
        crate::integrations::hook_edit::atomic_write_private(
            &cancellations.join(format!("{}.json", call.id)),
            &serde_json::to_vec(&call).unwrap(),
        )
        .unwrap();
        let store = Store::open(&dir.path().join("state/requests.sqlite3")).unwrap();
        assert!(store
            .consume_cancellations_at(&cancellations)
            .unwrap()
            .is_empty());
        assert!(store.accept(&make_request(), &call, "late").is_err());
        assert_eq!(std::fs::read_dir(cancellations).unwrap().count(), 0);
    }

    #[test]
    fn suspension_waits_for_operations_and_rejects_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("requests.sqlite3")).unwrap());
        let context = RequestContext::new(store, "request".into(), false);
        let operation = context.operation().unwrap();
        context.suspend();
        assert!(!context.is_quiescent());
        assert!(context.operation().is_none());
        drop(operation);
        assert!(context.is_quiescent());
    }

    #[test]
    fn debugging_a_call_does_not_expose_its_recovery_secret() {
        let call = Call::new();
        assert!(!format!("{call:?}").contains(&call.secret));
    }

    #[cfg(unix)]
    #[test]
    fn state_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/requests.sqlite3");
        let _store = Store::open(&path).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            path.parent()
                .unwrap()
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    #[test]
    fn coalesced_shadow_records_are_removed_only_when_a_new_daemon_restores() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let root = make_request();
        let root_call = Call::new();
        store.accept(&root, &root_call, "root").unwrap();
        let shadow = make_request();
        let follower = Call::new();
        store.accept(&shadow, &follower, "follower").unwrap();
        store.coalesce(&shadow.id, &root.id).unwrap();
        store.discard_unowned().unwrap();
        assert!(store.request(&shadow.id).unwrap().is_none());
        assert_eq!(store.active_calls(&root.id).unwrap(), 2);
        store.finish(&root.id, &outcome("one answer")).unwrap();
        let saved = store.resume(&follower, Some("follower")).unwrap().unwrap();
        assert_eq!(saved.request_id, root.id);
        assert!(
            matches!(saved.outcome, Some(Outcome::Ask(result)) if result.stdout == "one answer")
        );
    }

    fn normalized_sqlite_schema(conn: &Connection) -> Vec<(String, String, String)> {
        let mut stmt = conn
            .prepare(
                "SELECT type, name, COALESCE(sql, '') FROM sqlite_master \
                 WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
            )
            .unwrap();
        stmt.query_map([], |row| {
            let kind: String = row.get(0)?;
            let name: String = row.get(1)?;
            let sql: String = row.get(2)?;
            let compact = sql
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .replace(" ,", ",")
                .replace("( ", "(")
                .replace(" )", ")");
            Ok((kind, name, compact))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    }

    /// Enforce SQLite recovery schema migration discipline automatically:
    /// - Frozen fixtures must never be edited in place (verified by SHA-256).
    /// - Any DDL change in Store::open must increment SCHEMA_VERSION and add a matching
    ///   `recovery/fixtures/schema-v{SCHEMA_VERSION}.sql` fixture.
    #[test]
    fn recovery_schema_matches_frozen_fixture_and_preserves_fixture_hashes() {
        use sha2::{Digest, Sha256};

        const FROZEN_FIXTURES: &[(&str, &str, &str)] = &[
            (
                "schema-v5.sql",
                include_str!("recovery/fixtures/schema-v5.sql"),
                "32d353bc823fd66683e85bc37ac377063403163413f09a88de97d9fbeb7f5b55",
            ),
            (
                "schema-v6.sql",
                include_str!("recovery/fixtures/schema-v6.sql"),
                "ceb8bca184c34e831bd59e345825264cd790a502c986edae026d5e3d0e6277ab",
            ),
        ];

        for (name, sql, expected_sha256) in FROZEN_FIXTURES {
            let actual = format!("{:x}", Sha256::digest(sql.as_bytes()));
            assert_eq!(
                actual, *expected_sha256,
                "frozen recovery fixture `{name}` was modified; never edit earlier fixtures, add a new SCHEMA_VERSION migration and fixture instead"
            );
        }

        let current_name = format!("schema-v{SCHEMA_VERSION}.sql");
        let (_, current_fixture_sql, _) = FROZEN_FIXTURES
            .iter()
            .find(|(name, _, _)| *name == current_name)
            .unwrap_or_else(|| {
                panic!(
                    "missing frozen fixture `{current_name}` for SCHEMA_VERSION={SCHEMA_VERSION}; add it under src-tauri/src/daemon/recovery/fixtures/ and register its SHA-256 here"
                )
            });

        let dir = tempfile::tempdir().unwrap();
        let live_path = dir.path().join("live.sqlite3");
        let _store = Store::open(&live_path).unwrap();
        let live_conn = Connection::open(&live_path).unwrap();
        let live_version: u32 = live_conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(live_version, SCHEMA_VERSION);

        let fixture_conn = Connection::open_in_memory().unwrap();
        fixture_conn.execute_batch(current_fixture_sql).unwrap();
        let fixture_version: u32 = fixture_conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fixture_version, SCHEMA_VERSION);

        assert_eq!(
            normalized_sqlite_schema(&live_conn),
            normalized_sqlite_schema(&fixture_conn),
            "live Store::open DDL diverged from `{current_name}`; increment SCHEMA_VERSION, add a transactional migration, and add a new frozen fixture"
        );
    }

    #[test]
    fn recovery_store_uses_wal_normal_and_migrates_v5_to_v6_with_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("upgrade.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(include_str!("recovery/fixtures/schema-v5.sql"))
                .unwrap();
            conn.execute(
                "INSERT INTO requests(id,payload,created_at_ms) VALUES('req-1','{}',100)",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let conn = store.connection.lock().unwrap();
        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        let synchronous: i64 = conn
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        assert_eq!(synchronous, 2); // FULL
        assert_eq!(version, SCHEMA_VERSION);
        let preserved: i64 = conn
            .query_row("SELECT COUNT(*) FROM requests WHERE id='req-1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(preserved, 1);
        for index in [
            "completed_at_ms",
            "receipts_at_ms",
            "cancelled_calls_at_ms",
            "calls_daemon_delivered",
        ] {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                    [index],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                exists, 1,
                "expected index `{index}` after v5 -> v6 migration"
            );
        }
        drop(conn);
        drop(store);

        // Downgrading v6 -> v5 restores exact v5 schema and preserves rows.
        Store::downgrade_v6_to_v5(&path).unwrap();
        let downgraded_conn = Connection::open(&path).unwrap();
        let downgraded_version: u32 = downgraded_conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(downgraded_version, 5);
        let v5_fixture = Connection::open_in_memory().unwrap();
        v5_fixture
            .execute_batch(include_str!("recovery/fixtures/schema-v5.sql"))
            .unwrap();
        assert_eq!(
            normalized_sqlite_schema(&downgraded_conn),
            normalized_sqlite_schema(&v5_fixture)
        );
        let preserved_after: i64 = downgraded_conn
            .query_row("SELECT COUNT(*) FROM requests WHERE id='req-1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(preserved_after, 1);
    }
}
